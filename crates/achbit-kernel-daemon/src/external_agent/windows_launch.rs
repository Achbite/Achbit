//! Windows registration worker. Each attempt owns its LPAC process, pipes and private mailbox.
use super::{Kind, Run, Value, Wire, MAX_LINE};
use achbit_kernel_runtime::{
    file_access::{process_visible_path, system_read_paths, FileAccessScope},
    workspace_sandbox::windows::member_stdio,
};
use std::{path::Path, process::Command, time::Duration};
use tokio::io::BufReader;

const DSH_CARRIER: &str = include_str!("dsh_realpath_compat.cjs");

pub(super) fn require_dispatch_support(kind: Kind, transport: &str) -> Result<(), String> {
    if kind == Kind::Custom && transport == "oneshot-stdio" {
        Ok(())
    } else {
        Err("external_agent_interactive_sandbox_unavailable: Windows supports managed dispatch only for a custom native .exe using oneshot-stdio".into())
    }
}

pub(super) async fn launch(
    kind: Kind,
    program: &Path,
    workspace: &Path,
    run: Option<Run<'_>>,
    released: &mut bool,
) -> Result<Value, String> {
    let run = run.ok_or("external_agent_windows_managed_attempt_required")?;
    require_dispatch_support(kind, &run.job.transport)?;
    let helper = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .map_err(|e| e.to_string())?;
    launch_attempt(kind, program, workspace, run, helper, released).await
}

async fn launch_attempt(
    kind: Kind,
    program: &Path,
    workspace: &Path,
    run: Run<'_>,
    helper: std::path::PathBuf,
    released: &mut bool,
) -> Result<Value, String> {
    let root = super::checked_workspace(workspace, Some(&run))?;
    let mut command = match kind {
        Kind::Custom => Command::new(program.canonicalize().map_err(|e| e.to_string())?),
        _ => super::windows_cli::member_command(kind, program)?,
    };
    if !Path::new(command.get_program())
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return Err("external_agent_native_executable_required".into());
    }
    let home = run.home.canonicalize().map_err(|e| e.to_string())?;
    if run.job.owner_session.is_some() && home != run.home {
        return Err("external_agent_member_home_invalid".into());
    }
    let scratch = tempfile::Builder::new()
        .prefix("achbit-member-")
        .tempdir()
        .map_err(|e| e.to_string())?;
    let temp = scratch.path().canonicalize().map_err(|e| e.to_string())?;
    if super::paths_overlap(&root, &home) || super::paths_overlap(&root, &temp) {
        return Err("external_workspace_overlaps_member_state".into());
    }
    let mut files = FileAccessScope {
        read: system_read_paths(),
        home: Some(home.clone()),
        network_access: run.job.network_access,
        ..Default::default()
    };
    files.read.extend(run.job.reference_paths.iter().cloned());
    let os = std::env::var_os("SystemRoot").ok_or("SystemRoot is missing")?;
    let system = std::path::PathBuf::from(&os).join("System32");
    let directory = |parent: &Path, name: &str| {
        let p = super::session_home::directory(parent, name.as_ref()).map_err(|e| e.to_string())?;
        if p.canonicalize().ok().as_ref() != Some(&p) {
            return Err("external_agent_member_home_invalid".to_owned());
        }
        Ok(p)
    };
    // Native startup rejects some of the long canonical member-home paths.
    // Keep the one-shot cwd and Win32 application-data paths attempt-local;
    // durable state belongs to HOME, never to the project or Host profile.
    let app = directory(&temp, "AppData")?;
    let local = directory(&app, "Local")?;
    let roaming = directory(&app, "Roaming")?;
    let visible = process_visible_path;
    command.env_clear();
    let mut install_pins = Vec::new();
    let cwd = match kind {
        Kind::Custom => {
            command.args(&run.job.args);
            temp.clone()
        }
        Kind::Codex | Kind::Dsh => {
            files.read.push(helper.clone());
            install_pins = configure_vendor(
                kind,
                &mut command,
                &temp,
                &mut files,
                run.job.official_subagents,
            )?;
            root.clone()
        }
        Kind::Pi => return Err("external_agent_windows_pi_worker_unavailable".into()),
    };
    command
        .current_dir(visible(&cwd))
        .env("SystemRoot", &os)
        .env("WINDIR", &os)
        .env("PATH", system)
        .env("HOME", visible(&home))
        .env("USERPROFILE", visible(&home))
        .env("APPDATA", visible(&roaming))
        .env("LOCALAPPDATA", visible(&local))
        .env("ACHBIT_PROJECT_WORKSPACE", visible(&root))
        .env(
            "ACHBIT_MEMBER_REGISTRATION_REVISION",
            run.job.revision.to_string(),
        );
    for name in ["TEMP", "TMP", "TMPDIR"] {
        command.env(name, visible(&temp));
    }
    if matches!(kind, Kind::Codex | Kind::Dsh) {
        achbit_kernel_runtime::workspace_sandbox::windows::private_temp::prepare(
            &local,
            files.network_access,
        )?;
    }
    match kind {
        Kind::Codex => {
            let profile = directory(&home, ".codex")?;
            command.env("CODEX_HOME", visible(&profile));
        }
        Kind::Dsh => {
            command
                .env("DSH_HOME", visible(&directory(&home, ".dsh")?))
                .env("NO_COLOR", "1");
        }
        _ => {}
    }
    let settings = run.settings.to_owned();
    let runtime = tokio::runtime::Handle::current();
    let timeout = if kind == Kind::Custom {
        Duration::from_millis(run.job.timeout_ms)
    } else {
        Duration::from_secs(900)
    };
    let (catalog, session, job) = (
        run.catalog.to_owned(),
        run.session.to_owned(),
        run.job.clone(),
    );
    let cancel = run.cancel;
    // Once handed off, remain conservative until the worker confirms release.
    *released = false;
    let (result, cleanup_confirmed) = tokio::task::spawn_blocking(move || {
        let _install_pins = install_pins;
        let mut confirmed = true;
        let record_ready = || {
            crate::collaboration::activity::record_windows_member_backend(&catalog, &session, &job)
        };
        let launch = member_stdio::Launch {
            command: &command,
            workspace: &root,
            scratch: &temp,
            files: &files,
            record_ready: &record_ready,
        };
        let cancelled = || *cancel.borrow();
        let result = if kind == Kind::Custom {
            member_stdio::execute(
                member_stdio::Request {
                    launch,
                    payload: job.prompt.as_bytes(),
                    timeout,
                    max_output: MAX_LINE,
                },
                cancelled,
                &mut confirmed,
            )
            .map(Value::String)
        } else {
            let run = Run {
                job: &job,
                catalog: &catalog,
                session: &session,
                settings: &settings,
                home,
                cancel: cancel.clone(),
            };
            let preflight = if kind == Kind::Dsh {
                verify_dsh_config(&launch, &run, &mut confirmed)
            } else {
                Ok(())
            };
            preflight.and_then(|()| {
                member_stdio::interact(&launch, &runtime, cancelled, &mut confirmed, |stream| {
                    run_protocol(kind, stream, &run, &cwd, &helper, &temp, timeout)
                })
            })
        };
        if !confirmed {
            // The directory must survive if Job termination was not confirmed.
            let _ = scratch.keep();
        }
        (result, confirmed)
    })
    .await
    .map_err(|e| format!("external_agent_worker_join: {e}"))?;
    *released = cleanup_confirmed;
    result
}

#[cfg(all(test, feature = "debug-control"))]
mod tests {
    use super::*;
    use crate::collaboration::{self, tests::Store};
    use serde_json::json;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "native Windows acceptance with a registered DSH package and bundled Node"]
    async fn dsh_lpac_attempt_reports_its_session_before_cancellation() {
        let entry = std::env::var_os("ACHBIT_TEST_DSH_ENTRY")
            .map(std::path::PathBuf::from)
            .expect("provide the installed DSH entry");
        // libtest owns this executable's main. MCP must reach the normal daemon entry.
        let helper = std::path::PathBuf::from(
            std::env::var_os("ACHBIT_TEST_MEMBER_HELPER")
                .expect("provide the daemon built from the same source as this test"),
        )
        .canonicalize()
        .unwrap();
        let area = tempfile::tempdir().unwrap();
        let root = area.path().canonicalize().unwrap();
        let workspace =
            super::super::session_home::directory(&root, "project 中文".as_ref()).unwrap();
        let home = super::super::session_home::directory(&root, "member-home".as_ref()).unwrap();
        std::fs::write(workspace.join("AGENTS.md"), "# Synthetic test project").unwrap();
        achbit_kernel_runtime::workspace_sandbox::windows::configure(&root.join("sandbox"))
            .unwrap();
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                if let Err(error) = achbit_kernel_runtime::workspace_sandbox::windows::reset() {
                    eprintln!("fixture sandbox reset: {error}");
                }
            }
        }
        let _reset = Reset;
        let store = Store::new();
        store.run_command(
            json!({"action":"registry.save","expectedRevision":0,"entity":{
            "id":"cli","kind":"dsh","name":"ACP","enabled":true,"executable":entry}}),
            false,
        );
        rusqlite::Connection::open(&store.c)
            .unwrap()
            .execute(
                "UPDATE workspaces SET canonical_root=? WHERE workspace_id='w'",
                [workspace.to_str().unwrap()],
            )
            .unwrap();
        store.fact(
            "a",
            1,
            "run.started",
            "active",
            json!({"runtimeSnapshot":{"collaborationRole":"planner"}}),
        );
        store.run_command(
            json!({"action":"coordinator.bind","projectId":"p","sessionId":"a","runId":"active"}),
            true,
        );
        store.save("worker", "cli", Some("coordinator-a"), None);
        store.run_command(
            json!({"action":"message.send","projectId":"p","sessionId":"a","runId":"active",
            "requestId":"shell-probe","to":["worker"],"text":"Test local session"}),
            true,
        );
        let job = collaboration::claimed_external(&store.c, &store.s)
            .unwrap()
            .unwrap();
        assert_eq!(job.owner_session.as_deref(), Some("a"));
        assert!(!job.network_access);
        let (stop, cancel) = tokio::sync::watch::channel(false);
        let mut changes = collaboration::subscribe_changes();
        let settings = root.join("settings.json");
        let run = Run {
            job: &job,
            home,
            catalog: &store.c,
            session: &store.s,
            settings: &settings,
            cancel,
        };
        let mut released = true;
        let observe = async {
            loop {
                let db = rusqlite::Connection::open(&store.c).unwrap();
                let (session, transport): (Option<String>, Option<String>) = db.query_row(
                    "SELECT json_extract(data,'$.historySource.sessionId'),json_extract(data,'$.executionBackend.transport') FROM collab_attempts WHERE project=? AND id=?",
                    (&job.project_id,&job.attempt_id),|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
                if let Some(id) = session.filter(|id| !id.is_empty()) {
                    assert_eq!(transport.as_deref(), Some("native-protocol"));
                    return id;
                }
                drop(db);
                changes.changed().await.unwrap();
            }
        };
        let receipt;
        {
            let operation =
                launch_attempt(Kind::Dsh, &entry, &workspace, run, helper, &mut released);
            tokio::pin!(operation);
            receipt = tokio::select! {
                result = &mut operation => panic!("worker settled before the session receipt: {result:?}"),
                id = tokio::time::timeout(Duration::from_secs(145), observe) => id,
            };
            stop.send_replace(true);
            let result = tokio::time::timeout(Duration::from_secs(35), operation)
                .await
                .unwrap();
            assert_eq!(result.unwrap_err(), "external_agent_cancelled");
        }
        assert!(released);
        let id = receipt.expect("session receipt deadline");
        eprintln!("registered DSH entry: actual session {id}, LPAC native-protocol, cancelled, Job released");
    }
}

fn configure_vendor(
    kind: Kind,
    command: &mut Command,
    scratch: &Path,
    files: &mut FileAccessScope,
    subagents: Option<bool>,
) -> Result<Vec<std::fs::File>, String> {
    let visible = process_visible_path;
    if kind == Kind::Codex {
        let binary = Path::new(command.get_program());
        if command.get_args().next().is_some() {
            return Err("external_agent_windows_native_codex_required".into());
        }
        let dedicated = binary
            .file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case("codex-app-server.exe"));
        if !dedicated
            && !binary
                .file_name()
                .is_some_and(|s| s.eq_ignore_ascii_case("codex.exe"))
        {
            return Err("external_agent_windows_native_codex_required".into());
        }
        if let Some(allow) = subagents {
            for flag in ["multi_agent", "multi_agent_v2"] {
                command.args(["-c", &format!("features.{flag}={allow}")]);
            }
        }
        if dedicated {
            command.args(["--listen", "stdio://"]);
        } else {
            command.arg("app-server");
        }
        return Ok(Vec::new());
    }
    let entry = super::windows_cli::member_entry(command)?.to_owned();
    let modules = entry
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "node_modules"))
        .ok_or("external_agent_windows_package_bin_invalid")?;
    let install_pins = super::windows_cli::pin_entry(&entry)?;
    files.read.push(modules.to_owned());
    let preload = scratch.join("achbit-dsh-realpath.cjs");
    std::fs::write(&preload, DSH_CARRIER).map_err(|e| e.to_string())?;
    let node = command.get_program().to_owned();
    *command = Command::new(node);
    command
        .env_clear()
        .env("ACHBIT_DSH_PACKAGE_ROOT", visible(modules));
    command
        .args([
            "--preserve-symlinks",
            "--preserve-symlinks-main",
            "--require",
        ])
        .arg(visible(&preload))
        .arg(visible(&entry))
        .args(["--profile", "acp"]);
    let patch = scratch.join("achbit-pwsh.yml");
    let mut rows = vec![
        serde_json::json!({"id":"pwsh-sandbox","disabled":true}),
        serde_json::json!({"insert":[{"id":"achbit-pwsh","name":"@deepseek-ai/dsh-pwsh-local"}]}),
    ];
    if let Some(allow) = subagents {
        for row in super::subagents::DSH_ROWS {
            rows.push(serde_json::json!({"id":row,"disabled":!allow}));
        }
    }
    std::fs::write(
        &patch,
        serde_json::to_vec(&rows).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    command.arg("--patch").arg(visible(&patch));
    Ok(install_pins)
}

fn verify_dsh_config(
    launch: &member_stdio::Launch<'_>,
    run: &Run<'_>,
    released: &mut bool,
) -> Result<(), String> {
    let mut check = Command::new(launch.command.get_program());
    check
        .args(launch.command.get_args())
        .arg("--dump-config")
        .env_clear()
        .envs(
            launch
                .command
                .get_envs()
                .filter_map(|(k, v)| v.map(|value| (k, value))),
        );
    if let Some(cwd) = launch.command.get_current_dir() {
        check.current_dir(cwd);
    }
    let dump = member_stdio::execute(
        member_stdio::Request {
            launch: member_stdio::Launch {
                command: &check,
                workspace: launch.workspace,
                scratch: launch.scratch,
                files: launch.files,
                record_ready: &|| Ok(()),
            },
            payload: &[],
            timeout: Duration::from_secs(60),
            max_output: 2 * 1024 * 1024,
        },
        || *run.cancel.borrow(),
        released,
    )?;
    use super::subagents::{effective, plugin_enabled};
    if !plugin_enabled(
        &dump,
        "pwsh-sandbox",
        "@deepseek-ai/dsh-pwsh-sandbox",
        false,
    ) || !plugin_enabled(&dump, "achbit-pwsh", "@deepseek-ai/dsh-pwsh-local", true)
    {
        return Err("dsh_member_shell_backend_unconfirmed".into());
    }
    if run
        .job
        .official_subagents
        .is_some_and(|allow| !effective(&dump, allow))
    {
        return Err("dsh_subagent_policy_unverified".into());
    }
    Ok(())
}

async fn run_protocol(
    kind: Kind,
    stream: member_stdio::Stream,
    run: &Run<'_>,
    workspace: &Path,
    helper: &Path,
    scratch: &Path,
    timeout: Duration,
) -> Result<Value, String> {
    let channel = super::windows_mailbox::AttemptChannel::create(scratch, run)
        .map_err(|e| format!("external_agent_member_ipc: {e}"))?;
    let (read, write) = tokio::io::split(stream);
    let mut wire = Wire::new(kind, BufReader::new(read), write);
    wire.inbox = Some(super::inbox::Inbox::new(run));
    wire.provider_profile = run.job.provider_profile.clone();
    wire.expected_endpoint = run.job.expected_endpoint.clone();
    wire.official_subagents = run.job.official_subagents;
    wire.windows_lpac_network = Some(run.job.network_access);
    if kind == Kind::Dsh && super::member_account::dsh_account_selected(&run.home)? {
        wire.member_account_route = true;
        wire.provider_profile = Some("deepseek-account".into());
    }
    let mut cancel = run.cancel.clone();
    let workspace = process_visible_path(workspace);
    let helper = process_visible_path(helper);
    let scratch = process_visible_path(scratch);
    let operation = async {
        let deadline = if kind == Kind::Dsh { 60 } else { 25 };
        tokio::time::timeout(Duration::from_secs(deadline), wire.initialize())
            .await
            .map_err(|_| "external_agent_handshake_timeout")??;
        tokio::select! {
            result = wire.execute(&workspace, &helper, &scratch, &run.job.prompt, &run.job.model, &run.job.effort) => result.map(Value::String),
            result = channel.serve() => result,
        }
    };
    let result = tokio::select! {
        result = operation => result,
        _ = cancel.wait_for(|stopped| *stopped) => Err("external_agent_cancelled".into()),
        _ = tokio::time::sleep(timeout) => Err("external_agent_task_timeout".into()),
    };
    if result.is_err() {
        let _ = tokio::time::timeout(Duration::from_millis(300), wire.cancel()).await;
        if let Err(error) = wire.preserve_incomplete_output().await {
            eprintln!("external_agent_partial_activity_unavailable: {error}");
        }
    }
    super::settle_command_evidence(Some(run), wire.command_evidence, result).await
}

/// Honor the authoritative registration without accessing its login profile.
/// A verified handshake alone must not mark an unimplemented execution path
/// available. This probe never offers an inbox item or creates vendor work.
#[cfg(feature = "debug-control")]
pub(super) async fn probe_registered_codex(program: &Path) -> Result<Value, String> {
    use achbit_kernel_runtime::workspace_sandbox::windows::codex_probe;
    use std::{
        path::PathBuf,
        sync::{Arc, OnceLock},
    };
    use tokio::sync::Semaphore;
    let command = super::windows_cli::command(Kind::Codex, program)?;
    if command.get_args().next().is_some() {
        return Err("external_agent_windows_probe_entry_unsupported".into());
    }
    let binary = PathBuf::from(command.get_program());
    static SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
    let permit = tokio::time::timeout(
        Duration::from_secs(3),
        SLOTS
            .get_or_init(|| Arc::new(Semaphore::new(2)))
            .clone()
            .acquire_owned(),
    )
    .await
    .map_err(|_| "external_agent_windows_probe_busy")?
    .map_err(|_| "external_agent_windows_probe_unavailable")?;
    let handle = tokio::runtime::Handle::current();
    let owner = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let base = tempfile::Builder::new()
            .prefix("achbit-registry-probe-")
            .tempdir()
            .map_err(|_| "external_agent_windows_probe_scratch")?;
        let scratch = base.path().join("scratch");
        std::fs::create_dir(&scratch).map_err(|_| "external_agent_windows_probe_scratch")?;
        // Make cleanup conservative: the enclosing owner is released only when
        // run_registered has waited for the Job (or returned its cleanup error).
        let result = codex_probe::run_registered(
            &binary,
            &scratch,
            handle,
            None,
            |stream, workspace, instructions| {
                super::windows_vendor_workspace_probe(stream, workspace, instructions, false)
            },
        );
        match result {
            Ok(()) => Err("external_agent_interactive_sandbox_unavailable: verified Windows handshake; member execution transport is not implemented".into()),
            Err(error) => {
                // Raw protocol and process messages are not suitable for
                // the durable registry. Report only the stage and safe class.
                let class = if error.starts_with("external_agent_windows_initialize:") {
                    if error.contains("external_agent_unexpected_eof") {
                        "initialize_eof"
                    } else {
                        "initialize_failed"
                    }
                } else if error.starts_with("external_agent_windows_workspace_receipt:") {
                    "workspace_receipt"
                } else if error.contains("timed out") {
                    "deadline"
                } else {
                    "launch_or_release"
                };
                Err(format!("external_agent_windows_registry_probe: {class}"))
            },
        }
    });
    // Never hold the registry HTTP request behind a Windows filesystem or
    // shutdown stall. The blocking owner retains its permit and scratch
    // until it has finished; dropping this wait does not release the Job.
    tokio::time::timeout(Duration::from_secs(24), owner)
        .await
        .map_err(|_| "external_agent_windows_registry_probe: deadline_owner_pending")?
        .map_err(|_| "external_agent_windows_probe_worker")?
}

/// Same fail-closed readiness contract for the official DSH entry. The
/// Host-owned preload is written into the disposable scratch and only supplies
/// the lexical fallback for an AppContainer-denied canonicalization. A verified
/// handshake still does not enable the member execution transport.
#[cfg(feature = "debug-control")]
pub(super) async fn probe_registered_dsh(program: &Path) -> Result<Value, String> {
    use achbit_kernel_runtime::workspace_sandbox::windows::codex_probe;
    use std::{
        io::Write as _,
        path::PathBuf,
        sync::{Arc, OnceLock},
    };
    use tokio::sync::Semaphore;
    let command = super::windows_cli::member_command(Kind::Dsh, program)?;
    let binary = PathBuf::from(command.get_program());
    let mut args = command.get_args();
    let Some(entry) = args.next().map(PathBuf::from) else {
        return Err("external_agent_windows_probe_entry_unsupported".into());
    };
    if args.next().is_some() {
        return Err("external_agent_windows_probe_entry_unsupported".into());
    }
    static SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
    let permit = tokio::time::timeout(
        Duration::from_secs(3),
        SLOTS
            .get_or_init(|| Arc::new(Semaphore::new(1)))
            .clone()
            .acquire_owned(),
    )
    .await
    .map_err(|_| "external_agent_windows_probe_busy")?
    .map_err(|_| "external_agent_windows_probe_unavailable")?;
    let handle = tokio::runtime::Handle::current();
    let owner = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let base = tempfile::Builder::new()
            .prefix("achbit-dsh-registry-probe-")
            .tempdir()
            .map_err(|_| "external_agent_windows_probe_scratch")?;
        let scratch = base.path().join("scratch");
        std::fs::create_dir(&scratch).map_err(|_| "external_agent_windows_probe_scratch")?;
        let carrier = scratch.join("achbit-dsh-realpath-compat.cjs");
        let mut file = std::fs::File::options()
            .write(true)
            .create_new(true)
            .open(&carrier)
            .map_err(|_| "external_agent_windows_probe_scratch")?;
        file.write_all(DSH_CARRIER.as_bytes())
            .map_err(|_| "external_agent_windows_probe_scratch")?;
        drop(file);
        let result = codex_probe::run_dsh_entry(
            &binary,
            &scratch,
            handle,
            &carrier,
            &entry,
            |stream, workspace, instructions| {
                super::windows_vendor_workspace_probe(stream, workspace, instructions, true)
            },
        );
        match result {
            Ok(()) => Err("external_agent_interactive_sandbox_unavailable: verified Windows DSH handshake; member execution transport is not implemented".into()),
            Err(error) => {
                let class = if error.starts_with("external_agent_windows_initialize:") {
                    if error.contains("external_agent_unexpected_eof") {
                        "initialize_eof"
                    } else {
                        "initialize_failed"
                    }
                } else if error.starts_with("external_agent_windows_workspace_receipt:") {
                    "workspace_receipt"
                } else if error.contains("timed out") {
                    "deadline"
                } else {
                    "launch_or_release"
                };
                Err(format!("external_agent_windows_dsh_registry_probe: {class}"))
            },
        }
    });
    // DSH plugin boot is measured at 37 s on PC0; keep the owner beyond that
    // bound but do not hold the registry request indefinitely.
    tokio::time::timeout(Duration::from_secs(60), owner)
        .await
        .map_err(|_| "external_agent_windows_dsh_registry_probe: deadline_owner_pending")?
        .map_err(|_| "external_agent_windows_probe_worker")?
}
