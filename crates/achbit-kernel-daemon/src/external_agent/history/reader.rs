//! Launch a passive vendor reader in an empty profile with read access only to
//! its owning member's session files. No model prompt, resume or account lookup.
use super::{Kind, Page};
use crate::external_agent::{
    account::AccountProcess, account_dsh, executable, protocol::Wire, registration_storage_key,
    session_home,
};
use achbit_host_connection::process::spawn_owned_host_process;
use achbit_kernel_runtime::{
    executors::{new_process_scope_id, workspace_agent_command},
    file_access::{system_read_paths, FileAccessScope},
    shell_environment::{find_command, unix_runtime_read_roots},
};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use tokio::io::BufReader;

fn existing(path: PathBuf) -> Result<PathBuf, String> {
    if path.canonicalize().map_err(|e| e.to_string())? != path {
        return Err("history_source_not_private".into());
    }
    Ok(path)
}
fn command(
    kind: Kind,
    program: &Path,
    source: &Path,
    temp: &Path,
    args: &[String],
) -> Result<Command, String> {
    profile_command(kind, program, source, temp, args, false)
}
fn profile_command(
    kind: Kind,
    program: &Path,
    source: &Path,
    temp: &Path,
    args: &[String],
    allow_profile_write: bool,
) -> Result<Command, String> {
    let node = program
        .parent()
        .map(|p| p.join("node"))
        .filter(|p| p.is_file())
        .or_else(|| find_command("node").filter(|p| p.is_absolute()));
    let mut files = FileAccessScope {
        read: system_read_paths(),
        network_access: kind == Kind::Dsh,
        ..Default::default()
    };
    files.read.push(source.to_owned());
    if allow_profile_write {
        files
            .write
            .push(achbit_kernel_runtime::executors::WorkspaceWriteTarget {
                path: source.to_owned(),
                directory: true,
            });
    }
    for binary in [Some(program), node.as_deref()].into_iter().flatten() {
        files
            .read
            .extend(unix_runtime_read_roots(binary).map_err(|e| e.to_string())?);
    }
    let resolved = program.canonicalize().map_err(|e| e.to_string())?;
    if let Some(root) = resolved
        .ancestors()
        .find(|p| p.file_name().is_some_and(|s| s == "node_modules"))
    {
        files.read.push(root.to_owned());
    }
    let mut cmd =
        workspace_agent_command(program, args, temp, temp, &new_process_scope_id(), &files)
            .map_err(|e| e.to_string())?;
    let mut path = vec![PathBuf::from("/usr/bin"), PathBuf::from("/bin")];
    for dir in [program.parent(), node.as_ref().and_then(|p| p.parent())]
        .into_iter()
        .flatten()
    {
        path.insert(0, dir.to_owned());
    }
    cmd.env(
        "PATH",
        std::env::join_paths(path).map_err(|e| e.to_string())?,
    )
    .env("HOME", temp)
    .env("TMPDIR", temp)
    .env("TMP", temp)
    .env("TEMP", temp)
    .env("DSH_HOME", temp.join(".dsh"))
    .env("CODEX_HOME", temp.join(".codex"))
    .env("PI_CODING_AGENT_DIR", temp.join(".pi"))
    .env("NO_COLOR", "1")
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    Ok(cmd)
}

async fn load(catalog: &Path, cmd: &Value, attempt: &Value) -> Result<Page, String> {
    let reg = &attempt["registration"];
    let src = &attempt["historySource"];
    let kind = Kind::parse(reg["kind"].as_str().ok_or("history_registration_missing")?)?;
    if reg["kind"] != src["driver"] {
        return Err("history_driver_mismatch".into());
    }
    let home = session_home::existing(
        catalog.parent().ok_or("history_runtime_missing")?,
        cmd["scopeSessionId"]
            .as_str()
            .ok_or("history_scope_missing")?,
        cmd["memberId"].as_str().ok_or("history_member_missing")?,
        &registration_storage_key(reg)?,
    )
    .map_err(|e| e.to_string())?;
    let program = executable(
        kind,
        reg["executable"]
            .as_str()
            .ok_or("history_program_missing")?,
    )?;
    let session = src["sessionId"].as_str().ok_or("history_session_missing")?;
    let scratch = tempfile::Builder::new()
        .prefix("achbit-history-")
        .tempdir()
        .map_err(|e| e.to_string())?;
    let temp = scratch.path().canonicalize().map_err(|e| e.to_string())?;
    let mut page = Page::default();
    let source = match kind {
        Kind::Codex => existing(home.join(".codex/sessions"))?,
        Kind::Dsh => existing(home.join(".dsh/sessions"))?,
        Kind::Pi => {
            let file = src["file"].as_str().ok_or("history_file_missing")?;
            if Path::new(file).file_name().and_then(|p| p.to_str()) != Some(file)
                || !file.ends_with(".jsonl")
            {
                return Err("history_file_invalid".into());
            }
            existing(
                home.join("pi-sessions")
                    .join(session_home::digest(
                        attempt["id"].as_str().ok_or("history_attempt_missing")?,
                    ))
                    .join(file),
            )?
        }
        Kind::Custom => return Err("history_unsupported".into()),
    };
    let args = match kind {
        Kind::Dsh => {
            let mut host = dsh_reader(&program, &source, &temp).await?;
            let tool = cmd["action"] == "attempt.tool.read";
            let mut before = cmd["beforeActivitySequence"].as_i64().map(|s| s - 1);
            let mut cut = None;
            loop {
                let mut args =
                    json!({"address":{"kind":"session","sessionId":session},"maxMessages":25});
                if let Some(seq) = before {
                    args["beforeSeq"] = json!(seq);
                }
                if let Some(seq) = cut {
                    args["throughSeq"] = json!(seq);
                }
                let result = host
                    .endpoint(
                        "session",
                        "events",
                        json!({"request":args}),
                        16 * 1024 * 1024,
                    )
                    .await?;
                let records = result["records"]
                    .as_array()
                    .ok_or("history_invalid_records")?;
                cut = result["cursor"].as_i64();
                let mut min = None;
                for r in records.iter().filter(|r| r["type"] == "event") {
                    if let Some(seq) = page.dsh(&r["event"]) {
                        min = Some(min.map_or(seq, |old: i64| old.min(seq)));
                    }
                }
                let more = result["hasMore"].as_bool().ok_or("history_invalid_page")?;
                let found = page
                    .parts
                    .iter()
                    .any(|p| cmd["itemId"] == p.item && cmd["part"] == p.part);
                if !more || (!tool && !page.rows.is_empty()) || (tool && found) {
                    page.before = if more { min } else { None };
                    page.dsh_phases();
                    return Ok(page);
                }
                let next = min.ok_or("history_invalid_cursor")? - 1;
                if before.is_some_and(|b| next >= b) {
                    return Err("history_invalid_cursor".into());
                }
                before = Some(next);
                page.rows.clear();
                page.parts.clear();
            }
        }
        Kind::Codex => {
            std::fs::create_dir(temp.join(".codex")).map_err(|e| e.to_string())?;
            std::os::unix::fs::symlink(&source, temp.join(".codex/sessions"))
                .map_err(|e| e.to_string())?;
            vec!["app-server".into()]
        }
        Kind::Pi => vec![
            "--mode".into(),
            "rpc".into(),
            "--session".into(),
            source.to_string_lossy().into_owned(),
            "--no-extensions".into(),
            "--no-prompt-templates".into(),
            "--no-skills".into(),
            "--no-themes".into(),
        ],
        Kind::Custom => unreachable!(),
    };
    let mut launch = command(kind, &program, &source, &temp, &args)?;
    let mut owner =
        AccountProcess::new(spawn_owned_host_process(&mut launch).map_err(|e| e.to_string())?);
    let stdout = tokio::process::ChildStdout::from_std(
        owner
            .0
            .child
            .stdout
            .take()
            .ok_or("history_stdout_missing")?,
    )
    .map_err(|e| e.to_string())?;
    let stdin = tokio::process::ChildStdin::from_std(
        owner.0.child.stdin.take().ok_or("history_stdin_missing")?,
    )
    .map_err(|e| e.to_string())?;
    let mut wire = Wire::new(kind, BufReader::new(stdout), stdin);
    wire.read_limit = 16 * 1024 * 1024;
    wire.initialize().await?;
    if kind == Kind::Pi {
        let identity = wire.request("get_state", json!({}), false).await?;
        if identity["sessionId"] != session {
            return Err("history_session_mismatch".into());
        }
        let result = wire.request("get_messages", json!({}), false).await?;
        page.pi(&result["messages"])?;
    } else {
        let Some(turn) = src["turnId"].as_str() else {
            return Ok(page);
        };
        let result = wire
            .request(
                "thread/read",
                json!({"threadId":session,"includeTurns":true}),
                false,
            )
            .await?;
        page.codex(&result["thread"], session, turn)?;
    }
    Ok(page)
}
async fn read_with_capacity<T>(
    capacity: &tokio::sync::Semaphore,
    budget: Duration,
    load: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    // Time queued behind other attempt readers is part of this user's read.
    tokio::time::timeout(budget, async {
        let _lease = capacity
            .acquire()
            .await
            .map_err(|_| "history_reader_closed")?;
        load.await
    })
    .await
    .map_err(|_| "history_reader_timeout".to_owned())?
}

pub(super) async fn read(catalog: &Path, cmd: &Value, attempt: &Value) -> Result<Page, String> {
    static CAPACITY: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    read_with_capacity(
        &CAPACITY,
        Duration::from_secs(75),
        load(catalog, cmd, attempt),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(start_paused = true)]
    async fn history_reader_timeout_includes_queue_and_never_starts_a_timed_out_read() {
        let capacity = tokio::sync::Semaphore::new(1);
        let permit = capacity.acquire().await.unwrap();
        let start = tokio::time::Instant::now();
        let result = read_with_capacity(&capacity, Duration::from_secs(3), async {
            panic!("timed-out queued read must not launch the CLI");
            #[allow(unreachable_code)]
            Ok(())
        })
        .await;
        assert_eq!(result.unwrap_err(), "history_reader_timeout");
        assert_eq!(start.elapsed(), Duration::from_secs(3));
        drop(permit);
        assert_eq!(
            read_with_capacity(&capacity, Duration::from_secs(3), async { Ok("available") })
                .await
                .unwrap(),
            "available"
        );
    }

    #[tokio::test]
    #[ignore = "requires the registered official DSH executable"]
    async fn official_dsh_reads_only_its_committed_acp_session_after_exit() {
        let program = std::env::var_os("ACHBIT_TEST_EXTERNAL_HISTORY_DSH")
            .expect("set the official DSH executable");
        let program = Path::new(&program);
        let runtime = tempfile::tempdir().unwrap();
        let catalog = runtime.path().join("catalog");
        let home =
            session_home::private_home(runtime.path(), "owner", "member", "registration").unwrap();
        let dsh = session_home::directory(&home, ".dsh".as_ref()).unwrap();
        let work = session_home::workdir(&home).unwrap();
        let mut launch = std::process::Command::new(program);
        launch
            .env_clear()
            .env("HOME", &home)
            .env("DSH_HOME", dsh)
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", program.parent().unwrap().display()),
            )
            .current_dir(&work)
            .args(["--profile", "acp"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut running = AccountProcess::new(spawn_owned_host_process(&mut launch).unwrap());
        let stdout =
            tokio::process::ChildStdout::from_std(running.0.child.stdout.take().unwrap()).unwrap();
        let stdin =
            tokio::process::ChildStdin::from_std(running.0.child.stdin.take().unwrap()).unwrap();
        let mut wire = Wire::new(Kind::Dsh, BufReader::new(stdout), stdin);
        wire.initialize().await.unwrap();
        let session = wire
            .request("session/new", json!({"cwd":work,"mcpServers":[]}), false)
            .await
            .unwrap()["sessionId"]
            .clone();
        drop(wire);
        running.stop().unwrap();
        let cmd = json!({"memberId":"member","scopeSessionId":"owner","action":"attempt.read"});
        let mut attempt = json!({"id":"a","registration":{"id":"registration","kind":"dsh","executable":program},"historySource":{"kind":"official","driver":"dsh","sessionId":session}});
        assert!(read(&catalog, &cmd, &attempt)
            .await
            .is_ok_and(|page| page.rows.is_empty()));
        attempt["historySource"]["sessionId"] = json!("071b29a7-f113-4418-a075-86e5a41498db");
        assert!(read(&catalog, &cmd, &attempt).await.is_err());
    }

    #[tokio::test]
    #[ignore = "requires the registered official Codex executable"]
    async fn official_codex_reads_a_persisted_turn_from_its_scoped_rollout() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let program = std::env::var_os("ACHBIT_TEST_EXTERNAL_HISTORY_CODEX")
            .expect("set the official Codex executable");
        let program = Path::new(&program);
        let runtime = tempfile::tempdir().unwrap();
        let catalog = runtime.path().join("catalog");
        let home = session_home::private_home(runtime.path(), "owner", "member", "reg").unwrap();
        let profile = session_home::directory(&home, ".codex".as_ref()).unwrap();
        let cwd = session_home::workdir(&home).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        std::fs::write(profile.join("config.toml"),format!("model='offline'\nmodel_provider='fixture'\n[model_providers.fixture]\nname='Fixture'\nbase_url='{url}'\nwire_api='responses'\nrequires_openai_auth=false\n")).unwrap();
        let server = tokio::spawn(async move {
            while let Ok((mut client, _)) = listener.accept().await {
                let mut bytes = [0u8; 8192];
                let _ = client.read(&mut bytes).await;
                let _=client.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
            }
        });
        let mut cmd = Command::new(program);
        cmd.env_clear()
            .env("HOME", &home)
            .env("CODEX_HOME", &profile)
            .env("PATH", "/usr/bin:/bin")
            .current_dir(&cwd)
            .arg("app-server")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut process = AccountProcess::new(spawn_owned_host_process(&mut cmd).unwrap());
        let stdout =
            tokio::process::ChildStdout::from_std(process.0.child.stdout.take().unwrap()).unwrap();
        let stdin =
            tokio::process::ChildStdin::from_std(process.0.child.stdin.take().unwrap()).unwrap();
        let mut wire = Wire::new(Kind::Codex, BufReader::new(stdout), stdin);
        wire.experimental_api = true;
        wire.provider_profile = Some("fixture".into());
        wire.expected_endpoint = Some(url);
        wire.initialize().await.unwrap();
        let session=wire.request("thread/start",json!({"cwd":cwd,"modelProvider":"fixture","ephemeral":false,"historyMode":"legacy","approvalPolicy":"never","sandbox":"read-only"}),false).await.unwrap()["thread"]["id"].clone();
        let turn = wire
            .request(
                "turn/start",
                json!({"threadId":session,"input":[{"type":"text","text":"bound offline item"}]}),
                true,
            )
            .await
            .unwrap()["turn"]["id"]
            .clone();
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let event = wire.read().await.unwrap();
                if event["method"] == "turn/completed" && event["params"]["turn"]["id"] == turn {
                    break;
                }
            }
        })
        .await
        .unwrap();
        drop(wire);
        process.stop().unwrap();
        server.abort();
        let cmd = json!({"memberId":"member","scopeSessionId":"owner","action":"attempt.read"});
        let attempt = json!({"id":"a","registration":{"id":"reg","kind":"codex","executable":program},"historySource":{"kind":"official","driver":"codex","sessionId":session,"turnId":turn}});
        let page = read(&catalog, &cmd, &attempt).await.unwrap();
        assert!(page
            .rows
            .iter()
            .any(|r| r["role"] == "user" && r["text"] == "bound offline item"));
    }
}

/// Ask this member's official app-server to release the exact thread and its
/// vendor-owned descendants. The only writable vendor state is this member's own.
pub(crate) async fn delete_codex(
    catalog: &Path,
    scope: &str,
    member: &str,
    storage: &str,
    program: &str,
    thread: &str,
) -> Result<(), String> {
    let home = session_home::existing(
        catalog.parent().ok_or("missing_catalog_directory")?,
        scope,
        member,
        storage,
    )
    .map_err(|e| e.to_string())?;
    let profile = existing(home.join(".codex"))?;
    let program = executable(Kind::Codex, program)?;
    let scratch = tempfile::Builder::new()
        .prefix("achbit-release-")
        .tempdir()
        .map_err(|e| e.to_string())?;
    let temp = scratch.path().canonicalize().map_err(|e| e.to_string())?;
    let mut cmd = profile_command(
        Kind::Codex,
        &program,
        &profile,
        &temp,
        &["app-server".into()],
        true,
    )?;
    cmd.env("CODEX_HOME", &profile);
    let mut owner =
        AccountProcess::new(spawn_owned_host_process(&mut cmd).map_err(|e| e.to_string())?);
    let output = tokio::process::ChildStdout::from_std(
        owner
            .0
            .child
            .stdout
            .take()
            .ok_or("cleanup_stdout_missing")?,
    )
    .map_err(|e| e.to_string())?;
    let input = tokio::process::ChildStdin::from_std(
        owner.0.child.stdin.take().ok_or("cleanup_stdin_missing")?,
    )
    .map_err(|e| e.to_string())?;
    let mut wire = Wire::new(Kind::Codex, BufReader::new(output), input);
    tokio::time::timeout(Duration::from_secs(45), async {
        wire.initialize().await?;
        match wire
            .request("thread/delete", json!({"threadId":thread}), false)
            .await
        {
            Ok(value) if value.is_object() => Ok(()),
            Ok(_) => Err("codex_delete_invalid_receipt".into()),
            Err(err) if err == format!("thread/delete: thread not found: {thread}") => Ok(()),
            Err(err) => Err(err),
        }
    })
    .await
    .map_err(|_| "codex_delete_timeout".to_owned())?
}

async fn dsh_reader(
    program: &Path,
    source: &Path,
    temp: &Path,
) -> Result<account_dsh::Host, String> {
    let dsh = temp.join(".dsh");
    std::fs::create_dir(&dsh).map_err(|e| e.to_string())?;
    // JSON strings form quoted YAML scalars, including paths containing spaces.
    let patch = format!(
        "- id: session-persistence-jsonl\n  config:\n    root: {}\n",
        json!(source)
    );
    std::fs::write(dsh.join("cordis.patch.yml"), patch).map_err(|e| e.to_string())?;
    let args = [
        "--profile",
        "web",
        "--no-open",
        "--host",
        "127.0.0.1",
        "--port",
        "0",
    ]
    .map(String::from);
    let command = command(Kind::Dsh, program, source, temp, &args)?;
    account_dsh::Host::attach(command, program).await
}
/// DSH registers children in the parent's durable subagentCatalog projection.
pub(crate) async fn dsh_children(
    catalog: &Path,
    j: &crate::collaboration::ExternalJob,
    root: &str,
) -> Result<Vec<(String, Vec<String>)>, String> {
    let scope = j.owner_session.as_deref().ok_or("history_scope_missing")?;
    let home = session_home::existing(
        catalog.parent().ok_or("history_runtime_missing")?,
        scope,
        &j.member_id,
        &j.storage_key,
    )
    .map_err(|e| e.to_string())?;
    let program = executable(Kind::Dsh, &j.executable)?;
    let scratch = tempfile::Builder::new()
        .prefix("achbit-dsh-catalog-")
        .tempdir()
        .map_err(|e| e.to_string())?;
    let temp = scratch.path().canonicalize().map_err(|e| e.to_string())?;
    let source = existing(home.join(".dsh/sessions"))?;
    let mut host = dsh_reader(&program, &source, &temp).await?;
    let mut queue = std::collections::VecDeque::from([root.to_owned()]);
    let mut visited = std::collections::HashSet::from([root.to_owned()]);
    let mut links = Vec::new();
    while let Some(parent) = queue.pop_front() {
        let projection = host
            .endpoint(
                "session",
                "projections",
                json!({"request":{"sessionId":parent}}),
                4 * 1024 * 1024,
            )
            .await?;
        if projection["kind"] != "sequenced" {
            continue;
        }
        let mut direct = Vec::new();
        for child in projection["values"]["subagentCatalog"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if let Some(id) = child["id"].as_str().filter(|s| !s.is_empty()) {
                if visited.insert(id.to_owned()) {
                    direct.push(id.to_owned());
                    if child["mode"] != "external" {
                        queue.push_back(id.to_owned());
                    }
                }
            }
        }
        if !direct.is_empty() {
            links.push((parent, direct));
        }
    }
    Ok(links)
}
