//! Run the signed OpenAI controller with its own config and histories. Its only
//! executor is a separate workspace-sandboxed vendor process. The private stdio
//! connection carries executor RPC, never the official account credential.
use super::{account_codex, codex_package, guardian, session_home, Process};
use achbit_kernel_runtime::{
    executors::{
        new_process_scope_id, workspace_agent_command, workspace_atomic_writer_command,
        WorkspaceWriteTarget,
    },
    file_access::FileAccessScope,
    shell_environment::unix_runtime_read_roots,
};
use serde_json::json;
use std::{
    io,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use tokio::{io::AsyncWriteExt, net::UnixListener, task::JoinHandle};

pub(super) const EXECUTOR: &str = "achbit-member";
pub(super) fn official_home() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|p| p.join(".codex")))
}
fn regular_file(path: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => Ok(true),
        Ok(_) => Err("codex_account_profile_invalid".into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err("codex_account_profile_unavailable".into()),
    }
}
pub(super) async fn source(
    program: &Path,
    member: &Path,
) -> Result<Option<(PathBuf, account_codex::Identity)>, String> {
    let private = member.join(".codex");
    let Some(home) = official_home() else {
        return Ok(None);
    };
    match home.join("auth.json").canonicalize() {
        Ok(file) if file.is_file() => {}
        Ok(_) => return Err("codex_account_profile_invalid".into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("codex_account_profile_unavailable".into()),
    }
    // An arbitrary registered shim keeps its existing private-account path.
    if verify_vendor(program).is_err() {
        return Ok(None);
    }
    let probe = tempfile::tempdir().map_err(|_| "codex_account_profile_unavailable")?;
    if regular_file(&private.join("auth.json"))?
        && account_codex::member_signed_in(program, probe.path(), &private).await?
    {
        return Ok(None);
    }
    let Some(identity) = account_codex::official_identity(program, probe.path()).await? else {
        return Ok(None);
    };
    Ok(Some((
        home.canonicalize()
            .map_err(|_| "codex_account_profile_unavailable")?,
        identity,
    )))
}
pub(super) fn verify_vendor(program: &Path) -> Result<(), String> {
    // A custom executable declaring kind=codex cannot inherit a personal login.
    let result=Command::new("/usr/bin/codesign").args(["--verify","--strict","-R=anchor apple generic and identifier \"codex\" and certificate leaf[subject.OU] = \"2DC432GLL2\""]).arg(program).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    if result.is_ok_and(|r| r.success()) {
        Ok(())
    } else {
        Err("codex_official_controller_unverified".into())
    }
}

fn check_tool_scope(
    files: &FileAccessScope,
    source: &Path,
    document: &Path,
    control: &Path,
    history: &Path,
) -> Result<(), String> {
    let protected = [source, document, control, history];
    for path in files.read.iter().chain(files.write.iter().map(|v| &v.path)) {
        let resolved = path.canonicalize().unwrap_or_else(|_| path.clone());
        if protected
            .iter()
            .any(|p| resolved.starts_with(p) || p.starts_with(&resolved))
        {
            return Err("codex_workspace_overlaps_official_profile".into());
        }
    }
    Ok(())
}

pub(super) struct Controller {
    _scratch: tempfile::TempDir,
    pub(super) cwd: PathBuf,
    pub(super) identity: account_codex::Identity,
    executable: Process,
    ferry: JoinHandle<()>,
    drain: JoinHandle<()>,
}
impl Drop for Controller {
    fn drop(&mut self) {
        self.ferry.abort();
        self.drain.abort();
        // Process::drop confirms teardown on early return or cancellation.
    }
}
impl Controller {
    pub(super) fn close(mut self) -> Result<(), String> {
        self.ferry.abort();
        self.drain.abort();
        self.executable.close()
    }
    pub(super) fn temp(&self) -> &Path {
        self.cwd.parent().expect("owned controller workspace")
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn prepare(
        program: &Path,
        source: &Path,
        identity: account_codex::Identity,
        member: &Path,
        workspace: &Path,
        cwd: &Path,
        tools_temp: &Path,
        files: &FileAccessScope,
        args: &[String],
        scope: &str,
        released: &mut bool,
    ) -> Result<(Self, Command), String> {
        let scratch = tempfile::Builder::new()
            .prefix("achbit-member-codex-")
            .tempdir()
            .map_err(|e| e.to_string())?;
        let control = scratch.path().canonicalize().map_err(|e| e.to_string())?;
        let control_cwd =
            session_home::directory(&control, "work".as_ref()).map_err(|e| e.to_string())?;
        let profile =
            session_home::directory(&control, ".codex".as_ref()).map_err(|e| e.to_string())?;
        let protected = source
            .join("auth.json")
            .canonicalize()
            .map_err(|_| "codex_shared_auth_unavailable")?;
        // Neither a wide project root nor a delegated attachment can introduce
        // these files into the model's execution environment.
        let mut tool_files = files.clone();
        tool_files.read.retain(|p| p != member);
        tool_files.write.retain(|p| p.path != member);
        tool_files.read.push(cwd.into());
        tool_files.write.push(WorkspaceWriteTarget {
            path: cwd.into(),
            directory: true,
        });
        check_tool_scope(
            &tool_files,
            source,
            &protected,
            &control,
            &member.join(".codex"),
        )?;
        let socket = control.join("e");
        let listener =
            UnixListener::bind(&socket).map_err(|e| format!("codex_executor_socket: {e}"))?;
        let dirs = member.join(".codex");
        let sessions =
            session_home::directory(&dirs, "sessions".as_ref()).map_err(|e| e.to_string())?;
        let mut grants = FileAccessScope {
            network_access: files.network_access,
            read: achbit_kernel_runtime::file_access::system_read_paths(),
            ..Default::default()
        };
        grants
            .read
            .extend(unix_runtime_read_roots(program).map_err(|e| e.to_string())?);
        grants.read.extend(codex_package::runtime_files(program));
        grants
            .read
            .extend([protected.clone(), source.join("auth.json")]);
        let lock = source.join("auth.lock");
        let commit_lock = protected.with_extension("json.lock");
        for lock in [&lock, &commit_lock] {
            match std::fs::symlink_metadata(lock) {
                Ok(m) if !m.is_file() => return Err("codex_account_lock_invalid".into()),
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    return Err("codex_account_lock_invalid".into())
                }
                _ => {}
            }
        }
        for p in [&protected, &lock, &commit_lock] {
            grants.write.push(WorkspaceWriteTarget {
                path: p.to_path_buf(),
                directory: false,
            })
        }
        // Persist only the owned vendor conversation/SQLite state. The personal
        // profile directory is never mounted as a readable or writable tree.
        let db = dirs;
        for p in [&sessions, &db] {
            grants.write.push(WorkspaceWriteTarget {
                path: p.to_path_buf(),
                directory: true,
            })
        }
        symlink(&sessions, profile.join("sessions")).map_err(|e| e.to_string())?;
        symlink(source.join("auth.json"), profile.join("auth.json")).map_err(|e| e.to_string())?;
        symlink(&lock, profile.join("auth.lock")).map_err(|e| e.to_string())?;
        let socket_path = socket
            .to_str()
            .ok_or("codex_executor_socket_path_invalid")?;
        std::fs::write(profile.join("environments.toml"),format!(
            "include_local=false\ndefault=\"{EXECUTOR}\"\n[[environments]]\nid=\"{EXECUTOR}\"\nprogram=\"/usr/bin/nc\"\nargs={}\n",
            json!(["-U",socket_path])
        )).map_err(|e|e.to_string())?;
        let mut controller = workspace_atomic_writer_command(
            program,
            args,
            &control_cwd,
            &control,
            scope,
            &grants,
            &protected,
            ".auth-",
        )
        .map_err(|e| e.to_string())?;
        controller
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &control)
            .env("CODEX_HOME", &profile)
            .env("CODEX_SQLITE_HOME", &db)
            .env("TMPDIR", &control)
            .env("LANG", "C.UTF-8")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let executor_scope = new_process_scope_id();
        let mut exec = workspace_agent_command(
            program,
            &["exec-server".into(), "--listen".into(), "stdio".into()],
            cwd,
            tools_temp,
            &executor_scope,
            &tool_files,
        )
        .map_err(|e| e.to_string())?;
        let exec_home =
            session_home::directory(tools_temp, "executor".as_ref()).map_err(|e| e.to_string())?;
        let own =
            session_home::directory(&exec_home, ".codex".as_ref()).map_err(|e| e.to_string())?;
        exec.env("PATH", "/usr/bin:/bin")
            .env("HOME", exec_home)
            .env("CODEX_HOME", own)
            .env("TMPDIR", tools_temp)
            .env("ACHBIT_PROJECT_WORKSPACE", workspace)
            .env("LANG", "C.UTF-8")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut executable = guardian::spawn(&exec, &executor_scope, tools_temp, false)
            .map_err(|e| e.to_string())?;
        *released = false;
        let child = &mut executable
            .owned
            .as_mut()
            .ok_or("codex_executor_unavailable")?
            .child;
        let mut stdin =
            tokio::process::ChildStdin::from_std(child.stdin.take().ok_or("codex_executor_stdin")?)
                .map_err(|e| e.to_string())?;
        let mut stdout = tokio::process::ChildStdout::from_std(
            child.stdout.take().ok_or("codex_executor_stdout")?,
        )
        .map_err(|e| e.to_string())?;
        let mut stderr = tokio::process::ChildStderr::from_std(
            child.stderr.take().ok_or("codex_executor_stderr")?,
        )
        .map_err(|e| e.to_string())?;
        let drain = tokio::spawn(async move {
            let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
        });
        let ferry = tokio::spawn(async move {
            let Ok(Ok((stream, _))) =
                tokio::time::timeout(Duration::from_secs(75), listener.accept()).await
            else {
                return;
            };
            drop(listener);
            let (mut rx, mut tx) = stream.into_split();
            let upstream = async {
                tokio::io::copy(&mut rx, &mut stdin).await?;
                stdin.shutdown().await
            };
            let downstream = async {
                tokio::io::copy(&mut stdout, &mut tx).await?;
                tx.shutdown().await
            };
            let _ = tokio::try_join!(upstream, downstream);
        });
        Ok((
            Self {
                _scratch: scratch,
                cwd: control_cwd,
                identity,
                executable,
                ferry,
                drain,
            },
            controller,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn executor_grants_reject_shared_source_controller_and_other_turn_histories() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let user = root.join("official");
        let member = root.join("member");
        let control = root.join("controller");
        for path in [&user, &member, &control] {
            std::fs::create_dir(path).unwrap();
        }
        let history = member.join(".codex");
        let workspace = member.join("work");
        std::fs::create_dir(&workspace).unwrap();
        std::fs::create_dir(&history).unwrap();
        let doc = user.join("auth.json");
        std::fs::write(&doc, b"nonsecret test marker").unwrap();
        let alias = root.join("alias");
        symlink(&doc, &alias).unwrap();
        let accepts = |p: &Path| {
            check_tool_scope(
                &FileAccessScope {
                    read: vec![p.to_path_buf()],
                    ..Default::default()
                },
                &user,
                &doc,
                &control,
                &history,
            )
            .is_ok()
        };
        assert!(accepts(&workspace));
        for path in [&alias, &root, &member, &history, &control, &user, &doc] {
            assert!(!accepts(path));
        }
    }
    #[test]
    fn shared_identity_requires_official_chatgpt_user_and_matching_workspace() {
        let a = json!({"account":{"type":"chatgpt"},"userId":"synthetic","workspaceRouting":{"chatgptAccountId":"work"}});
        assert!(account_codex::Identity::from_reply(&a).is_ok());
        let mut b = a.clone();
        b["workspaceRouting"]["chatgptAccountId"] = json!("other");
        assert!(
            account_codex::Identity::from_reply(&a).unwrap()
                != account_codex::Identity::from_reply(&b).unwrap()
        );
        b["userId"] = serde_json::Value::Null;
        assert!(account_codex::Identity::from_reply(&b).is_err());
    }
}
