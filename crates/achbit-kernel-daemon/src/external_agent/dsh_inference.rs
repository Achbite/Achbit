//! The vendor's model adapter and its credential store run in a separate process.
//! The ACP process receives just this attempt's model socket and keeps its own DSH_HOME.
use super::{dsh_identity, worker, Run};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

const ADAPTER: &str = include_str!("dsh_inference.mjs");

pub(super) struct Provider {
    _process: Child,
    _home: tempfile::TempDir,
    pub binding: Option<Binding>,
}

pub(super) struct Binding {
    input: ChildStdin,
    response: BufReader<ChildStdout>,
}

impl Binding {
    pub async fn bind(&mut self, actual: Option<&[String; 2]>) -> Result<(), String> {
        let [provider, model] = actual.ok_or("dsh_inference_model_unconfirmed")?;
        if provider != "deepseek-account" || model.is_empty() {
            return Err("dsh_inference_model_unconfirmed".into());
        }
        let mut body = serde_json::to_vec(&json!({"model":model})).map_err(|e| e.to_string())?;
        body.push(b'\n');
        self.input
            .write_all(&body)
            .await
            .map_err(|_| "dsh_inference_control_closed")?;
        let mut reply = String::new();
        tokio::time::timeout(Duration::from_secs(5), self.response.read_line(&mut reply))
            .await
            .map_err(|_| "dsh_inference_bind_timeout")?
            .map_err(|_| "dsh_inference_control_closed")?;
        if reply.trim_end() != "bound" {
            return Err("dsh_inference_model_unconfirmed".into());
        }
        Ok(())
    }
}

pub(super) async fn prepare(
    run: &Run<'_>,
    program: &Path,
    scratch: &Path,
    member_readable: &[PathBuf],
    args: &mut Vec<String>,
) -> Result<Option<Provider>, String> {
    if run.job.owner_session.is_none()
        || run
            .job
            .provider_profile
            .as_deref()
            .is_some_and(|s| s != "deepseek-account")
        || run.job.expected_endpoint.is_some()
    {
        return Ok(None);
    }
    let Some(install) = super::dsh_install::Install::for_member(program, run.catalog) else {
        return Ok(None);
    };
    let data = run
        .catalog
        .parent()
        .and_then(Path::parent)
        .ok_or("external_agent_runtime_directory_invalid")?;
    let registration = worker::account_home_path(data, &run.job.storage_key);
    let Some(credential) = dsh_identity::credential_path(
        &install.entry,
        run.catalog,
        &registration,
        &run.home,
        &run.job.storage_key,
        &run.job.account_profile,
    )
    .await?
    else {
        return Ok(None);
    };
    if !run.job.network_access {
        return Err("dsh_inference_network_disabled".into());
    }
    let credential = protected_source(&credential, member_readable)?;
    let modules = install.modules;
    let node = install.node;
    if [&modules, &node]
        .iter()
        .any(|p| p.starts_with(&run.home) || p.starts_with(scratch))
    {
        return Err("dsh_inference_untrusted_installation".into());
    }

    let private = tempfile::Builder::new()
        .prefix("achbit-account-")
        .tempdir()
        .map_err(|e| e.to_string())?;
    let socket = scratch.join("llm.sock");
    let mut child = Command::new(&node)
        .args([
            "--input-type=module",
            "--eval",
            ADAPTER,
            "achbit-dsh-provider",
        ])
        .arg(&modules)
        .arg(&credential)
        .arg(&socket)
        .current_dir(private.path())
        .env_clear()
        .env("HOME", private.path())
        .env("DSH_HOME", private.path())
        .env("TMPDIR", private.path())
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "dsh_inference_provider_start_failed")?;
    let mut ready = String::new();
    let mut stdout = BufReader::new(child.stdout.take().ok_or("dsh_inference_start_pipe")?);
    tokio::time::timeout(Duration::from_secs(15), stdout.read_line(&mut ready))
        .await
        .map_err(|_| "dsh_inference_start_timeout")?
        .map_err(|_| "dsh_inference_provider_start_failed")?;
    if ready.trim_end() != "ready" {
        return Err("dsh_inference_provider_start_failed".into());
    }

    let plugin = scratch.join("achbit-dsh-inference.mjs");
    std::fs::write(&plugin, ADAPTER).map_err(|e| e.to_string())?;
    let patch = scratch.join("achbit-dsh-inference.yml");
    let document = json!([
        {"id":"llm-deepseek-account","disabled":true},
        {"insert":[{"id":"achbit-dsh-inference","name":plugin,"config":{"socket":socket,"modules":modules}}]}
    ]);
    std::fs::write(&patch, document.to_string()).map_err(|e| e.to_string())?;
    args.extend(["--patch".into(), patch.to_string_lossy().into()]);
    let binding = Some(Binding {
        input: child.stdin.take().ok_or("dsh_inference_control_closed")?,
        response: stdout,
    });
    Ok(Some(Provider {
        _process: child,
        _home: private,
        binding,
    }))
}

fn protected_source(source: &Path, readable: &[PathBuf]) -> Result<PathBuf, String> {
    let canonical = source
        .canonicalize()
        .map_err(|_| "dsh_inference_account_unavailable")?;
    if readable
        .iter()
        .filter_map(|p| p.canonicalize().ok())
        .any(|dir| canonical.starts_with(dir))
    {
        return Err("dsh_inference_account_inside_member_scope".into());
    }
    Ok(canonical)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dsh_shared_credential_stays_outside_every_readable_member_root() {
        let temp = tempfile::tempdir().unwrap();
        let member = temp.path().join("member");
        let identity = temp.path().join("official");
        std::fs::create_dir(&member).unwrap();
        std::fs::create_dir(&identity).unwrap();
        let source = identity.join("account.yaml");
        std::fs::write(&source, []).unwrap();
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(&identity, &alias).unwrap();
        assert!(protected_source(&source, &[member]).is_ok());
        for path in [identity, source.clone(), alias, temp.path().to_owned()] {
            assert_eq!(
                protected_source(&source, &[path]).unwrap_err(),
                "dsh_inference_account_inside_member_scope"
            );
        }
    }
}
