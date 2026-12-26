mod account;
mod account_cleanup;
mod account_codex;
mod account_dsh;
mod activity;
#[cfg(unix)]
mod antigravity;
#[cfg(target_os = "macos")]
mod codex_controller;
#[cfg(unix)]
mod codex_package;
#[cfg(unix)]
mod dsh_identity;
#[cfg(unix)]
mod dsh_inference;
#[cfg(unix)]
mod dsh_install;
mod dsh_mcp;
#[cfg(target_os = "macos")]
pub(crate) mod guardian;
pub(crate) mod history;
mod inbox;
mod member;
mod member_account;
use member_account::{member_account_lock, resolve_member_account_home};
pub(crate) use member_account::{
    release_member_accounts_in_scope, release_retiring_member_account,
};
#[cfg(unix)]
mod oneshot;
mod protocol;
#[cfg(test)]
#[path = "external_agent/protocol_inbox_tests.rs"]
mod protocol_inbox_tests;
mod session_home;
#[cfg(any(unix, windows))]
mod subagents;
mod tool_content;
#[cfg(any(windows, test))]
mod windows_cli;
mod worker;
pub(crate) use account::{command as account_command, release_registration_account};
pub(crate) use account_cleanup::clear_registration_credentials;
pub(crate) use session_home::session_home_path;

use crate::collaboration::ExternalJob;
#[cfg(unix)]
use achbit_host_connection::process::OwnedHostProcess;
#[cfg(all(unix, not(target_os = "macos")))]
use achbit_host_connection::process::{
    spawn_owned_host_process, terminate_owned_process_tree_until,
};
use protocol::{Kind, Wire};
use serde_json::{json, Value};
use std::io::{BufRead, Read};
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Stdio;
#[cfg(any(unix, test))]
use std::time::Duration;
#[cfg(all(unix, not(target_os = "macos")))]
use std::time::Instant;
#[cfg(any(unix, test))]
use tokio::io::AsyncWriteExt;
#[cfg(any(unix, test, all(windows, feature = "debug-control")))]
use tokio::io::BufReader;
use tokio::io::{AsyncBufRead, AsyncBufReadExt};
use tokio::sync::watch;
pub(crate) use worker::{account_home_path, start_workers};

const MAX_LINE: usize = 1_048_576;

/// Preserve the original account directory of an existing installation. A new
/// registration gets its own CLI profile even if its user-facing ID is reused.
pub(crate) fn registration_storage_key(registration: &Value) -> Result<String, String> {
    let id = registration["id"]
        .as_str()
        .ok_or("external_agent_registration_invalid")?;
    match registration.get("instanceId") {
        None => Ok(id.to_owned()),
        Some(instance) => {
            let instance = instance
                .as_str()
                .ok_or("external_agent_registration_invalid")?;
            Ok(format!("{id}\0{instance}"))
        }
    }
}

#[cfg(all(windows, feature = "debug-control"))]
pub(crate) async fn windows_vendor_workspace_probe(
    stream: achbit_kernel_runtime::workspace_sandbox::windows::codex_probe::ProbeStream,
    workspace: PathBuf,
    instructions: PathBuf,
    acp: bool,
) -> Result<(), String> {
    let visible = achbit_kernel_runtime::file_access::process_visible_path;
    let (read, write) = tokio::io::split(stream);
    let mut wire = Wire::new(
        if acp { Kind::Dsh } else { Kind::Codex },
        BufReader::new(read),
        write,
    );
    wire.initialize()
        .await
        .map_err(|error| format!("external_agent_windows_initialize: {error}"))?;
    let method = if acp { "session/new" } else { "thread/start" };
    let params = if acp {
        json!({"cwd":visible(&workspace),"mcpServers":[]})
    } else {
        json!({"cwd":visible(&workspace),"ephemeral":true,"approvalPolicy":"never","sandbox":"read-only"})
    };
    let receipt = wire
        .request(method, params, false)
        .await
        .map_err(|error| format!("external_agent_windows_workspace_receipt: {error}"))?;
    if acp {
        if !receipt["sessionId"].as_str().is_some_and(|s| !s.is_empty()) {
            return Err("DSH ACP session identity missing".into());
        }
        eprintln!("DSH ACP initialize and session/new: verified session ID");
        return Ok(());
    }
    if !receipt
        .pointer("/thread/id")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty())
    {
        return Err("Codex thread/start did not return a thread ID".into());
    }
    let cwd = receipt["cwd"]
        .as_str()
        .ok_or("missing thread cwd receipt")?;
    if visible(Path::new(cwd)) != visible(&workspace) {
        return Err("Codex thread/start cwd receipt does not match the admitted project".into());
    }
    let observed = receipt["instructionSources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .any(|p| visible(Path::new(p)) == visible(&instructions));
    if !observed {
        return Err("Codex thread/start did not report the workspace instruction source".into());
    }
    eprintln!("Codex ephemeral thread/start: verified thread ID, cwd and instruction source");
    Ok(())
}

#[cfg(windows)]
mod windows_mailbox;

#[cfg(all(windows, feature = "debug-control"))]
pub(crate) fn inspect_windows_mailbox_frame(
    scratch: &Path,
    id: &str,
    expected_attempt: Option<&str>,
) -> Result<Value, String> {
    let scope = windows_mailbox::Scope::open(scratch).map_err(|e| e.to_string())?;
    let request = scope.request(id).map_err(|e| e.to_string())?;
    if let Some(attempt) = expected_attempt {
        // Synthetic check only. A product dispatcher will take identity from Run.
        if request["attempt"] != attempt {
            return Err("fixture mailbox attempt mismatch".into());
        }
        scope
            .reply(id, json!({"reply":format!("{attempt} adopted {id}")}))
            .map_err(|e| e.to_string())?;
    }
    Ok(request)
}

pub(crate) fn member_entry() -> Result<(), String> {
    member::entry()
}

fn read_sync_frame(input: &mut impl BufRead) -> Result<Option<Vec<u8>>, String> {
    let mut frame = Vec::new();
    let count = input
        .take((MAX_LINE + 1) as u64)
        .read_until(b'\n', &mut frame)
        .map_err(|e| e.to_string())?;
    if count == 0 {
        return Ok(None);
    }
    if count > MAX_LINE || frame.last() != Some(&b'\n') {
        return Err("external_agent_invalid_frame_length".into());
    }
    Ok(Some(frame))
}
async fn next_frame(input: &mut (impl AsyncBufRead + Unpin)) -> Result<Option<Vec<u8>>, String> {
    limited_frame(input, MAX_LINE).await
}
async fn limited_frame(
    input: &mut (impl AsyncBufRead + Unpin),
    limit: usize,
) -> Result<Option<Vec<u8>>, String> {
    let mut frame = Vec::new();
    loop {
        let part = input.fill_buf().await.map_err(|e| e.to_string())?;
        if part.is_empty() {
            return if frame.is_empty() {
                Ok(None)
            } else {
                Err("external_agent_truncated_frame".into())
            };
        }
        let newline = part.iter().position(|b| *b == b'\n');
        let length = newline.unwrap_or(part.len());
        if frame.len() + length > limit {
            return Err("external_agent_frame_too_large".into());
        }
        frame.extend_from_slice(&part[..length]);
        input.consume(length + usize::from(newline.is_some()));
        if newline.is_some() {
            return Ok(Some(frame));
        }
    }
}

#[cfg(unix)]
struct Process {
    owned: Option<OwnedHostProcess>,
    #[cfg(target_os = "macos")]
    guardian: guardian::Owner,
}
#[cfg(unix)]
impl Process {
    fn close(&mut self) -> Result<(), String> {
        if let Some(mut child) = self.owned.take() {
            #[cfg(target_os = "macos")]
            return self.guardian.close(&mut child);
            #[cfg(not(target_os = "macos"))]
            terminate_owned_process_tree_until(&mut child, Instant::now() + Duration::from_secs(4))
                .map_err(|e| format!("external_agent_cleanup_failed: {e}"))?;
        }
        Ok(())
    }
}
#[cfg(unix)]
impl Drop for Process {
    fn drop(&mut self) {
        if let Err(e) = self.close() {
            eprintln!("{e}");
        }
    }
}

fn executable(kind: Kind, installation: &str) -> Result<PathBuf, String> {
    let fallback = match kind {
        Kind::Custom => "",
        Kind::Pi => "pi",
        Kind::Dsh => "dsh",
        Kind::Codex => "codex",
    };
    let name = if installation.is_empty() {
        fallback
    } else {
        installation
    };
    let path = Path::new(name);
    if path.is_absolute() && path.is_file() {
        return Ok(path.to_path_buf());
    }
    if path.components().count() == 1 && name == fallback {
        if let Some(path) = achbit_kernel_runtime::shell_environment::find_command(name) {
            if path.is_absolute() {
                return Ok(path);
            }
        }
    }
    Err(format!("external_agent_executable_unavailable: {name}"))
}

struct Run<'a> {
    job: &'a ExternalJob,
    home: PathBuf,
    catalog: &'a Path,
    session: &'a Path,
    settings: &'a Path,
    cancel: watch::Receiver<bool>,
}

#[cfg(not(target_os = "linux"))]
pub(crate) async fn direct_once(
    _: &ExternalJob,
    _: &Path,
    _: &Path,
    _: watch::Receiver<bool>,
    _: &mut bool,
) -> Result<String, String> {
    Err("direct_program_unsupported".into())
}

#[cfg(target_os = "linux")]
pub(crate) async fn direct_once(
    job: &ExternalJob,
    catalog: &Path,
    session: &Path,
    cancel: watch::Receiver<bool>,
    released: &mut bool,
) -> Result<String, String> {
    if job.kind != "custom"
        || job.transport != "oneshot-stdio"
        || job.vendor_execution
        || job.network_access
    {
        return Err("direct_program_unsupported".into());
    }
    let home = tempfile::tempdir().map_err(|e| e.to_string())?;
    let settings = home.path().join("settings.json");
    let run = Run {
        job,
        home: home.path().into(),
        catalog,
        session,
        settings: &settings,
        cancel,
    };
    let program = executable(Kind::Custom, &job.executable)?;
    let result = launch_unix(
        Kind::Custom,
        &program,
        &job.workspace,
        Some(run),
        released,
        LaunchMode::Direct,
    )
    .await?;
    result
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "direct_program_invalid_output".into())
}

pub(crate) fn probe_oneshot(installation: &str) -> Result<Value, String> {
    let path = Path::new(installation);
    if !path.is_absolute() || !path.is_file() {
        return Err("external_agent_executable_unavailable".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if path
            .metadata()
            .map_err(|e| e.to_string())?
            .permissions()
            .mode()
            & 0o111
            == 0
        {
            return Err("external_agent_executable_permission_denied".into());
        }
    }
    Ok(
        json!({"kind":"custom","protocol":"oneshot-stdio","executable":path,"available":true,"capabilities":Kind::Custom.capabilities(false),"details":{"verified":"installation-only"}}),
    )
}

fn installed_package_version(kind: Kind, program: &Path) -> Option<String> {
    let names: &[&str] = match kind {
        Kind::Pi => &[
            "@earendil-works/pi-coding-agent",
            "@mariozechner/pi-coding-agent",
        ],
        Kind::Dsh => &["@deepseek-ai/dsh"],
        _ => return None,
    };
    let resolved = program.canonicalize().ok()?;
    for dir in resolved
        .ancestors()
        .skip(1)
        .take_while(|p| p.file_name().is_some_and(|n| n != "node_modules"))
    {
        let path = dir.join("package.json");
        if !path
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 65536)
        {
            continue;
        }
        let Some(package) = std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        else {
            continue;
        };
        if package["name"]
            .as_str()
            .is_some_and(|name| names.contains(&name))
        {
            return package["version"]
                .as_str()
                .filter(|v| v.len() <= 128 && !v.chars().any(char::is_control))
                .map(str::to_owned);
        }
    }
    None
}

/// The coordinator can discover the adapter contract before a process is started.
pub(crate) fn registered_adapter(registration: &Value) -> Option<Value> {
    if registration["launchMode"] == "manual" {
        return None;
    }
    let kind = Kind::parse(registration["kind"].as_str()?).ok()?;
    if kind == Kind::Custom && registration["transport"] != "oneshot-stdio" {
        return None;
    }
    let vendor = cfg!(target_os = "macos") && registration["executionMode"] == "vendor";
    Some(json!({"protocol":kind.protocol(), "capabilities":kind.capabilities(vendor)}))
}

pub(crate) async fn probe(kind: &str, installation: &str, vendor: bool) -> Result<Value, String> {
    let kind = Kind::parse(kind)?;
    if kind == Kind::Custom {
        return probe_oneshot(installation);
    }
    let program = executable(kind, installation)?;
    #[cfg(all(windows, feature = "debug-control"))]
    if kind == Kind::Codex {
        return windows_launch::probe_registered_codex(&program).await;
    }
    #[cfg(all(windows, feature = "debug-control"))]
    if kind == Kind::Dsh {
        // The readiness probe uses the same reaping owner as Codex. It remains
        // fail-closed: a verified handshake does not enable dispatch.
        return windows_launch::probe_registered_dsh(&program).await;
    }
    let workspace = tempfile::tempdir().map_err(|e| e.to_string())?;
    #[cfg(unix)]
    let mut result = launch_unix(
        kind,
        &program,
        workspace.path(),
        None,
        &mut true,
        LaunchMode::registered(vendor),
    )
    .await?;
    #[cfg(not(unix))]
    let mut result = {
        let _ = vendor;
        launch(kind, &program, workspace.path(), None, &mut true).await?
    };
    if let Some(version) = installed_package_version(kind, &program) {
        result["packageVersion"] = json!(version);
    }
    Ok(
        json!({"kind":match kind {Kind::Pi=>"pi",Kind::Dsh=>"dsh",Kind::Codex=>"codex",Kind::Custom=>"custom"},"executable":program,"protocol":kind.protocol(),"available":true,"capabilities":kind.capabilities(vendor),"details":result}),
    )
}

#[cfg(any(unix, windows))]
fn owned_dispatch_workdir(catalog: &Path, owner: &str, canonical: &Path) -> Result<bool, String> {
    use rusqlite::OptionalExtension;
    let store = catalog
        .parent()
        .ok_or("external_workspace_catalog_invalid")?
        .join("session-workdirs");
    if store.canonicalize().ok().as_deref() != canonical.parent() {
        return Ok(false);
    }
    let db =
        rusqlite::Connection::open_with_flags(catalog, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| e.to_string())?;
    let workspace=db.query_row("SELECT w.workspace_id,w.display_name,w.canonical_root,w.created_at FROM workspaces w JOIN session_workdirs d USING(workspace_id) WHERE w.owner_session_id=? AND w.canonical_root=?",rusqlite::params![owner,canonical.to_str()],|r|Ok(crate::conversation_catalog::ConversationWorkspaceRecord{workspace_id:r.get(0)?,display_name:r.get(1)?,canonical_root:r.get(2)?,owner_session_id:Some(owner.into()),session_workdir:true,created_at:r.get(3)?})).optional().map_err(|e|e.to_string())?;
    Ok(workspace.is_some_and(|w| {
        crate::conversation_api::registered_workdir_root(&store, &w)
            .is_ok_and(|path| path == canonical)
    }))
}

#[cfg(all(test, unix))]
#[test]
fn only_the_registered_workspace_of_the_dispatch_owner_can_open_host_data() {
    let temp = tempfile::tempdir().unwrap();
    let runtime = temp.path().canonicalize().unwrap();
    let store = runtime.join("session-workdirs");
    let own = store.join("workspace-one");
    let other = store.join("workspace-two");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let catalog = runtime.join("catalog.sqlite3");
    let db = rusqlite::Connection::open(&catalog).unwrap();
    db.execute_batch(include_str!("../../../contracts/agent-runtime/catalog.sql"))
        .unwrap();
    db.execute_batch(include_str!(
        "../../../contracts/agent-runtime/session-workdirs.sql"
    ))
    .unwrap();
    db.execute(
        "INSERT INTO workspaces VALUES('one','one',?,'root','now')",
        [own.to_str()],
    )
    .unwrap();
    db.execute(
        "INSERT INTO workspaces VALUES('two','two',?,'peer','now')",
        [other.to_str()],
    )
    .unwrap();
    db.execute("INSERT INTO session_workdirs VALUES('one'),('two')", [])
        .unwrap();
    assert!(owned_dispatch_workdir(&catalog, "root", &own).unwrap());
    assert!(!owned_dispatch_workdir(&catalog, "peer", &own).unwrap());
    assert!(!owned_dispatch_workdir(&catalog, "root", &other).unwrap());
    assert!(!owned_dispatch_workdir(&catalog, "root", &store).unwrap());
    assert!(!owned_dispatch_workdir(&catalog, "root", &runtime).unwrap());
}

#[cfg(any(unix, windows))]
fn paths_overlap(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

#[cfg(any(unix, windows))]
fn checked_workspace(workspace: &Path, run: Option<&Run<'_>>) -> Result<PathBuf, String> {
    let root = workspace
        .canonicalize()
        .map_err(|e| format!("external_workspace_unavailable: {e}"))?;
    if !root.is_dir() {
        return Err("external_workspace_not_directory".into());
    }
    let host = achbit_host_connection::UserDirectories::resolve().map_err(|e| e.to_string())?;
    for (is_data, path) in [(false, &host.config_dir), (true, &host.data_dir)] {
        if let Ok(path) = path.canonicalize() {
            if paths_overlap(&root, &path) {
                let owned = if is_data && root.starts_with(&path) {
                    match run.and_then(|r| r.job.owner_session.as_deref().map(|s| (r.catalog, s))) {
                        Some((catalog, scope)) => owned_dispatch_workdir(catalog, scope, &root)?,
                        None => false,
                    }
                } else {
                    false
                };
                if !owned {
                    return Err("external_workspace_overlaps_host_state".into());
                }
            }
        }
    }
    Ok(root)
}

#[cfg(windows)]
#[path = "external_agent/windows_launch.rs"]
mod windows_launch;
#[cfg(windows)]
use windows_launch::launch;

#[cfg(not(any(unix, windows)))]
async fn launch(
    _: Kind,
    _: &Path,
    _: &Path,
    _: Option<Run<'_>>,
    _: &mut bool,
) -> Result<Value, String> {
    Err("external_agent_interactive_sandbox_unavailable: platform backend cannot own interactive pipes".into())
}

#[cfg(unix)]
fn paths_for_vendor(node: Option<&Path>) -> Result<Vec<PathBuf>, String> {
    let mut paths: Vec<_> = std::env::split_paths(
        &achbit_kernel_runtime::shell_environment::resolved_agent_shell_path()
            .map_err(|e| e.to_string())?,
    )
    .collect();
    if let Some(dir) = node.and_then(Path::parent) {
        paths.insert(0, dir.to_owned());
    }
    Ok(paths)
}

#[cfg(unix)]
async fn launch(
    kind: Kind,
    program: &Path,
    workspace: &Path,
    run: Option<Run<'_>>,
    released: &mut bool,
) -> Result<Value, String> {
    let vendor = run.as_ref().is_some_and(|r| r.job.vendor_execution);
    launch_unix(
        kind,
        program,
        workspace,
        run,
        released,
        LaunchMode::registered(vendor),
    )
    .await
}

#[cfg(unix)]
enum LaunchMode {
    Managed,
    Vendor,
    #[cfg(target_os = "linux")]
    Direct,
}

#[cfg(unix)]
impl LaunchMode {
    fn registered(vendor: bool) -> Self {
        if vendor {
            Self::Vendor
        } else {
            Self::Managed
        }
    }
}

#[cfg(unix)]
async fn launch_unix(
    kind: Kind,
    program: &Path,
    workspace: &Path,
    mut run: Option<Run<'_>>,
    released: &mut bool,
    mode: LaunchMode,
) -> Result<Value, String> {
    let vendor = matches!(mode, LaunchMode::Vendor);
    use achbit_kernel_runtime::{
        executors::{workspace_agent_command, WorkspaceWriteTarget},
        file_access::FileAccessScope,
        shell_environment::{find_command, unix_runtime_read_roots},
    };
    let scratch = tempfile::Builder::new()
        .prefix("achbit-member-")
        .tempdir()
        .map_err(|e| e.to_string())?;
    let scratch = scratch
        .path()
        .canonicalize()
        .map_err(|e| e.to_string())
        .map(|root| (scratch, root))?;
    let temp = &scratch.1;
    let root = checked_workspace(workspace, run.as_ref())?;
    #[cfg(target_os = "linux")]
    if matches!(mode, LaunchMode::Direct) && root != workspace {
        return Err("direct_workspace_changed".into());
    }
    let helper = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .map_err(|e| e.to_string())?;
    // External tools receive the project and required runtime files. A .git
    // pointer in project content cannot extend that grant to an arbitrary host path.
    if vendor && (!cfg!(target_os = "macos") || kind == Kind::Custom) {
        return Err("unsupported_vendor_execution".into());
    }
    let mut files = FileAccessScope {
        read: std::iter::once(root.clone())
            .chain(achbit_kernel_runtime::file_access::system_read_paths())
            .collect(),
        ..Default::default()
    };
    if let Some(r) = &run {
        files.read.extend(r.job.reference_paths.iter().cloned());
    }
    let node = program
        .parent()
        .map(|dir| dir.join("node"))
        .filter(|p| p.is_file())
        .or_else(|| find_command("node").filter(|p| p.is_absolute()));
    if !vendor {
        for binary in [Some(program), node.as_deref(), Some(&helper)]
            .into_iter()
            .flatten()
        {
            files
                .read
                .extend(unix_runtime_read_roots(binary).map_err(|e| e.to_string())?);
        }
        let resolved = program.canonicalize().map_err(|e| e.to_string())?;
        if kind == Kind::Codex {
            files.read.extend(codex_package::runtime_files(&resolved));
        }
        // Node's published dependency tree includes sibling packages (DSH uses
        // multiple scoped packages; the Codex launcher delegates to a platform binary).
        if let Some(modules) = resolved
            .ancestors()
            .find(|p| p.file_name().is_some_and(|n| n == "node_modules"))
        {
            files.read.push(modules.into());
        }
    }
    let home = run.as_ref().map(|r| r.home.as_path()).unwrap_or(temp);
    if kind == Kind::Codex && !vendor {
        // CODEX_HOME must exist even for its offline initialize operation.
        // create_dir on the final component does not follow existing symlinks.
        let config = home.join(".codex");
        match std::fs::create_dir(&config) {
            Ok(()) => {}
            Err(e)
                if e.kind() == std::io::ErrorKind::AlreadyExists
                    && std::fs::symlink_metadata(&config).is_ok_and(|m| m.is_dir()) => {}
            Err(e) => return Err(format!("external_agent_codex_home: {e}")),
        }
    }
    if let Some(r) = run.as_ref() {
        files.read.push(home.to_path_buf());
        // Only this conversation member can write the vendor home.
        files.write.push(WorkspaceWriteTarget {
            path: home.to_path_buf(),
            directory: true,
        });
        files.network_access = r.job.network_access;
    }
    let mut args: Vec<String> = match kind {
        Kind::Custom => run
            .as_ref()
            .ok_or("external_oneshot_requires_attempt")?
            .job
            .args
            .clone(),
        Kind::Pi if vendor => vec!["--mode".into(), "rpc".into()],
        Kind::Pi => [
            "--mode",
            "rpc",
            "--no-extensions",
            "--no-skills",
            "--no-prompt-templates",
            "--no-themes",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        Kind::Dsh => vec!["--profile".into(), "acp".into()],
        Kind::Codex => vec!["app-server".into()],
    };
    if let Some(r) = run
        .as_ref()
        .filter(|r| r.job.transport == "antigravity-headless")
    {
        args.extend([
            "--output-format".into(),
            "stream-json".into(),
            "--input-format".into(),
            "stream-json".into(),
        ]);
        for (flag, value) in [("--model", &r.job.model), ("--effort", &r.job.effort)] {
            if !value.is_empty() {
                args.extend([flag.into(), value.clone()]);
            }
        }
    }
    let subagent_policy = run.as_ref().and_then(|r| r.job.official_subagents);
    if vendor && kind == Kind::Dsh && run.is_some() {
        let directory =
            session_home::directory(home, ".dsh".as_ref()).map_err(|e| e.to_string())?;
        let sessions =
            session_home::directory(&directory, "sessions".as_ref()).map_err(|e| e.to_string())?;
        let patch = temp.join("member-session-storage.yml");
        std::fs::write(
            &patch,
            format!(
                "- id: session-persistence-jsonl\n  config:\n    root: {}\n",
                json!(sessions)
            ),
        )
        .map_err(|e| e.to_string())?;
        args.extend(["--patch".into(), patch.to_string_lossy().into_owned()]);
    }
    let mut dsh_provider = if let Some(r) = run.as_ref().filter(|_| !vendor && kind == Kind::Dsh) {
        dsh_inference::prepare(r, program, temp, &files.read, &mut args).await?
    } else {
        None
    };
    #[cfg(target_os = "macos")]
    if dsh_provider.is_some() {
        args.extend(["--patch".into(), subagents::dsh_host_shell_patch(temp)?]);
    }
    if let Some(allow) = subagent_policy {
        match kind {
            Kind::Codex => {
                args = vec![
                    "-c".into(),
                    format!("features.multi_agent={allow}"),
                    "-c".into(),
                    format!("features.multi_agent_v2={allow}"),
                    "app-server".into(),
                ]
            }
            Kind::Dsh => args.extend(["--patch".into(), subagents::dsh_patch(temp, allow)?]),
            _ => return Err("external_agent_official_subagents_unsupported".into()),
        }
    }
    let owner = run.as_ref().filter(|r| r.job.owner_session.is_some());
    if !vendor && kind == Kind::Codex && owner.is_some() {
        args.splice(
            0..0,
            [
                "-c".to_owned(),
                r#"cli_auth_credentials_store="file""#.to_owned(),
            ],
        );
    }
    let cwd = if !vendor && run.as_ref().is_some_and(|r| r.job.owner_session.is_some()) {
        session_home::workdir(home).map_err(|e| e.to_string())?
    } else {
        root.clone()
    };
    let dsh_scoped_mcp = !vendor
        && kind == Kind::Dsh
        && owner.is_some()
        && dsh_mcp::append_args(&mut args, program, &helper, &cwd, temp)?;
    let births = if dsh_scoped_mcp {
        Some(
            tokio::net::UnixListener::bind(temp.join("birth.sock"))
                .map_err(|e| format!("dsh_lifecycle_socket: {e}"))?,
        )
    } else {
        None
    };
    let mut pi_session_dir = None;
    if kind == Kind::Pi {
        if let Some(r) = owner {
            let base =
                session_home::directory(home, "pi-sessions".as_ref()).map_err(|e| e.to_string())?;
            let dir =
                session_home::directory(&base, session_home::digest(&r.job.attempt_id).as_ref())
                    .map_err(|e| e.to_string())?;
            args.extend(["--session-dir".into(), dir.to_string_lossy().into_owned()]);
            pi_session_dir = Some(dir);
        } else {
            args.push("--no-session".into());
        }
    }
    if let Some(r) = run.as_ref() {
        if kind == Kind::Pi {
            let file = temp.join("achbit-member.js");
            std::fs::write(&file, member::pi_extension(&helper, temp))
                .map_err(|e| e.to_string())?;
            args.extend(["--extension".into(), file.to_string_lossy().into_owned()]);
            if let Some(profile) = &r.job.provider_profile {
                args.extend(["--provider".into(), profile.clone()]);
            }
            if !r.job.model.is_empty() {
                args.extend(["--model".into(), r.job.model.clone()]);
            }
        }
    }
    let mut channel = run
        .as_ref()
        .filter(|_| kind != Kind::Custom)
        .map(|_| member::Channel::create(temp))
        .transpose()?;
    let scope = achbit_kernel_runtime::executors::new_process_scope_id();
    let make_command = |arguments: &[String]| -> Result<std::process::Command, String> {
        if vendor {
            let mut command = std::process::Command::new(program);
            command.args(arguments).current_dir(&cwd).env_clear();
            Ok(command)
        } else {
            workspace_agent_command(program, arguments, &cwd, temp, &scope, &files)
                .map_err(|e| e.to_string())
        }
    };
    let mut command = make_command(&args)?;
    let mut paths = vec![PathBuf::from("/usr/bin"), PathBuf::from("/bin")];
    if let Some(dir) = node.as_ref().and_then(|p| p.parent()) {
        paths.insert(0, dir.to_path_buf());
    }
    command
        .env(
            "PATH",
            std::env::join_paths(paths).map_err(|e| e.to_string())?,
        )
        .env("ACHBIT_PROJECT_WORKSPACE", &root);
    if vendor {
        let account_home = std::env::var_os("HOME")
            .filter(|s| Path::new(s).is_absolute())
            .ok_or("vendor_home_missing")?;
        let mut path = paths_for_vendor(node.as_deref())?;
        if let Some(dir) = program.parent() {
            path.insert(0, dir.to_owned());
        }
        command
            .env(
                "PATH",
                std::env::join_paths(path).map_err(|e| e.to_string())?,
            )
            .env("HOME", account_home);
        // Pass only the selected vendor's conventional environment. Credentials are
        // consumed by the CLI, never inspected or stored in collaboration records.
        for (key, value) in std::env::vars_os() {
            let Some(name) = key.to_str() else { continue };
            let common = matches!(
                name,
                "LANG"
                    | "LC_ALL"
                    | "USER"
                    | "LOGNAME"
                    | "SHELL"
                    | "XDG_CONFIG_HOME"
                    | "HTTPS_PROXY"
                    | "HTTP_PROXY"
                    | "NO_PROXY"
                    | "SSL_CERT_FILE"
                    | "NODE_EXTRA_CA_CERTS"
            );
            let allow = match kind {
                Kind::Codex => matches!(name, "CODEX_HOME" | "OPENAI_API_KEY" | "OPENAI_BASE_URL"),
                Kind::Dsh => matches!(name, "DSH_HOME" | "DEEPSEEK_API_KEY" | "DEEPSEEK_BASE_URL"),
                Kind::Pi => matches!(
                    name,
                    "PI_CODING_AGENT_DIR"
                        | "ANTHROPIC_API_KEY"
                        | "OPENAI_API_KEY"
                        | "OPENAI_BASE_URL"
                        | "GEMINI_API_KEY"
                        | "GOOGLE_API_KEY"
                        | "DEEPSEEK_API_KEY"
                        | "OPENROUTER_API_KEY"
                ),
                Kind::Custom => false,
            };
            if common || allow {
                command.env(key, value);
            }
        }
    } else {
        command
            .env("HOME", home)
            .env("TMPDIR", temp)
            .env("TMP", temp)
            .env("TEMP", temp)
            .env("LANG", "C.UTF-8")
            .env("CODEX_HOME", home.join(".codex"))
            .env("PI_CODING_AGENT_DIR", home.join(".pi/agent"))
            .env("DSH_HOME", home.join(".dsh"));
    }
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(r) = run.as_ref() {
        command.env(
            "ACHBIT_MEMBER_REGISTRATION_REVISION",
            r.job.revision.to_string(),
        );
    }
    if let Some(allow) = subagent_policy.filter(|_| kind == Kind::Dsh) {
        let mut check_args = args.clone();
        check_args.push("--dump-config".into());
        let mut check = make_command(&check_args)?;
        check.envs(
            command
                .get_envs()
                .filter_map(|(k, v)| v.map(|value| (k, value))),
        );
        subagents::verify_dsh(check, allow).await?;
    }
    #[cfg(target_os = "macos")]
    let controller = if !vendor
        && kind == Kind::Codex
        && owner.is_some_and(|r| {
            r.job
                .provider_profile
                .as_deref()
                .is_none_or(|p| p == "openai")
                && r.job.expected_endpoint.is_none()
        }) {
        if let Some((source, identity)) = codex_controller::source(program, home).await? {
            let (controller, cmd) = codex_controller::Controller::prepare(
                program, &source, identity, home, &root, &cwd, temp, &files, &args, &scope,
                released,
            )
            .await?;
            command = cmd;
            Some(controller)
        } else {
            None
        }
    } else {
        None
    };
    #[cfg(target_os = "macos")]
    let guard_temp = controller.as_ref().map_or(temp.as_path(), |c| c.temp());
    #[cfg(target_os = "macos")]
    let mut owner = guardian::spawn(&command, &scope, guard_temp, vendor)
        .map_err(|e| format!("external_agent_launch_failed: {e}"))?;
    #[cfg(not(target_os = "macos"))]
    let mut owner = Process {
        owned: Some(
            spawn_owned_host_process(&mut command)
                .map_err(|e| format!("external_agent_launch_failed: {e}"))?,
        ),
    };
    *released = false;
    let child = &mut owner.owned.as_mut().unwrap().child;
    let input = tokio::process::ChildStdout::from_std(child.stdout.take().unwrap())
        .map_err(|e| e.to_string())?;
    let output = tokio::process::ChildStdin::from_std(child.stdin.take().unwrap())
        .map_err(|e| e.to_string())?;
    let stderr = tokio::process::ChildStderr::from_std(child.stderr.take().unwrap())
        .map_err(|e| e.to_string())?;
    // Keep stderr drained; it can contain provider diagnostics and must never
    // be interpreted as a result or persisted to the project mailbox.
    let drain = tokio::spawn(async move {
        let _ = tokio::io::copy(&mut BufReader::new(stderr), &mut tokio::io::sink()).await;
    });
    if kind == Kind::Custom {
        let r = run.as_mut().ok_or("external_oneshot_requires_attempt")?;
        let outcome = oneshot::execute(&mut owner, r, input, output).await;
        let cleanup = tokio::task::spawn_blocking(move || owner.close()).await;
        drain.abort();
        return finish_process(outcome.map(Value::String), cleanup, released);
    }
    let mut wire = Wire::new(kind, BufReader::new(input), output);
    #[cfg(target_os = "macos")]
    if let Some(c) = &controller {
        wire.codex_controller = Some((c.cwd.clone(), c.identity.clone()));
    }
    if let Some(r) = run.as_ref() {
        wire.dsh_scoped_mcp = dsh_scoped_mcp;
        wire.provider_profile = r.job.provider_profile.clone();
        if !vendor
            && kind == Kind::Dsh
            && r.job.owner_session.is_some()
            && (wire.provider_profile.is_none()
                || (dsh_provider.is_some()
                    && wire.provider_profile.as_deref() == Some("deepseek-account")))
            && (dsh_provider.is_some() || member_account::dsh_account_selected(&r.home)?)
        {
            wire.member_account_route = true;
            wire.provider_profile = Some("deepseek-account".into());
        }
        wire.expected_endpoint = r.job.expected_endpoint.clone();
    }
    wire.dsh_model_binding = dsh_provider.as_mut().and_then(|p| p.binding.take());
    wire.official_subagents = subagent_policy;
    wire.pi_session_dir = pi_session_dir;
    wire.inbox = run.as_ref().map(|r| inbox::Inbox::new(r));
    let mut cancel = run.as_ref().map(|r| r.cancel.clone());
    wire.vendor_execution = vendor;
    let operation = async {
        if let Some(r) = run.as_ref().filter(|_| vendor) {
            let (c, s, j) = (r.catalog.to_owned(), r.session.to_owned(), r.job.clone());
            let mut receipt =
                json!({"kind":"vendor-cli","transport":"native-protocol","permissions":"vendor"});
            if kind == Kind::Codex {
                let profile = std::env::var_os("CODEX_HOME")
                    .map(PathBuf::from)
                    .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".codex")))
                    .filter(|p| p.is_absolute())
                    .ok_or("vendor_codex_profile_missing")?;
                let path = match profile.canonicalize() {
                    Ok(path) => path,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => profile,
                    Err(error) => return Err(format!("vendor_codex_profile: {error}")),
                };
                receipt["profilePath"] = json!(path);
            }
            tokio::task::spawn_blocking(move || {
                crate::collaboration::activity::record_backend(&c, &s, &j, &receipt)
            })
            .await
            .map_err(|e| e.to_string())??;
        }
        let initialized = tokio::time::timeout(Duration::from_secs(25), wire.initialize())
            .await
            .map_err(|_| "external_agent_handshake_timeout")??;
        let Some(r) = run.as_mut() else {
            return Ok(initialized);
        };
        let bound = channel.take().expect("bound member channel");
        tokio::select! {
            result=wire.execute(&cwd,&helper,temp,&r.job.prompt,&r.job.model,&r.job.effort)=>result.map(Value::String),
            result=member_mailbox(bound, r)=>result,
            result=dsh_mcp::births(births,r)=>result,
        }
    };
    let protocol = tokio::select! {
        result=operation => result,
        _=async {
            if let Some(rx)=cancel.as_mut(){let _=rx.wait_for(|cancel|*cancel).await;}
            else {std::future::pending::<()>().await;}
        }=>Err("external_agent_cancelled".into()),
        _=tokio::time::sleep(Duration::from_secs(900))=>Err("external_agent_task_timeout".into()),
    };
    if protocol.is_err() {
        let _ = tokio::time::timeout(Duration::from_millis(300), wire.cancel()).await;
        if let Err(error) = wire.preserve_incomplete_output().await {
            eprintln!("external_agent_partial_activity_unavailable: {error}");
        }
    }
    let evidence = std::mem::take(&mut wire.command_evidence);
    drop(wire);
    let cleanup = tokio::task::spawn_blocking(move || {
        let control = owner.close();
        #[cfg(target_os = "macos")]
        if let Some(executor) = controller {
            if let Err(execution) = executor.close() {
                return Err(match control {
                    Ok(()) => execution,
                    Err(cause) => format!("{cause}; {execution}"),
                });
            }
        }
        control
    })
    .await;
    drain.abort();
    let result = finish_process(protocol, cleanup, released);
    settle_command_evidence(run.as_ref(), evidence, result).await
}

#[cfg(unix)]
fn finish_process(
    outcome: Result<Value, String>,
    cleanup: Result<Result<(), String>, tokio::task::JoinError>,
    released: &mut bool,
) -> Result<Value, String> {
    let cleanup = cleanup.unwrap_or_else(|error| Err(error.to_string()));
    *released = cleanup.is_ok();
    match (outcome, cleanup) {
        (outcome, Ok(())) => outcome,
        (Ok(_), Err(error)) => Err(error),
        (Err(original), Err(error)) => Err(format!("{original}; {error}")),
    }
}

#[cfg(any(unix, windows))]
async fn settle_command_evidence(
    run: Option<&Run<'_>>,
    evidence: Vec<Value>,
    result: Result<Value, String>,
) -> Result<Value, String> {
    if let Some(run) = run.filter(|_| !evidence.is_empty()) {
        let (catalog, session, job) = (
            run.catalog.to_owned(),
            run.session.to_owned(),
            run.job.clone(),
        );
        let saved = tokio::task::spawn_blocking(move || {
            crate::collaboration::record_external_commands(&catalog, &session, &job, evidence)
        })
        .await;
        if let Err(error) = saved.map_err(|e| e.to_string()).and_then(|r| r) {
            let message = format!("external_command_evidence_failed: {error}");
            return Err(match result {
                Err(original) => format!("{original}; {message}"),
                Ok(_) => message,
            });
        }
    }
    result
}

#[cfg(unix)]
async fn member_mailbox(channel: member::Channel, run: &Run<'_>) -> Result<Value, String> {
    let mut reader = BufReader::new(channel.reader);
    let mut writer = channel.writer;
    loop {
        let bytes = next_frame(&mut reader)
            .await?
            .ok_or("member_channel_closed")?;
        let Some((id, command)) = member::decode_request(&bytes) else {
            continue;
        };
        let result = dispatch_member_command(run, command).await;
        let data = member::encode_response(&id, result)?;
        writer.write_all(&data).await.map_err(|e| e.to_string())?;
    }
}

#[cfg(any(unix, windows))]
async fn dispatch_member_command(run: &Run<'_>, command: Value) -> Result<Value, String> {
    if matches!(
        command["action"].as_str(),
        Some("evidence.read" | "file.write")
    ) {
        return member_effect(run, &command).await;
    }
    let catalog = run.catalog.to_owned();
    let session = run.session.to_owned();
    let job = run.job.clone();
    tokio::task::spawn_blocking(move || {
        let read_mail = matches!(
            command["action"].as_str(),
            Some("message.recv" | "message.wait")
        );
        let mut reply = crate::collaboration::external_message(
            &catalog,
            &session,
            &job.project_id,
            &job.member_id,
            &job.attempt_id,
            command,
        )?;
        if read_mail {
            for mail in reply["deliveries"].as_array_mut().into_iter().flatten() {
                // Explicit readers may acknowledge a delivery or refer to a message later.
                *mail = crate::collaboration::model_delivery(mail);
            }
        }
        Ok(reply)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(any(unix, windows))]
async fn member_effect(run: &Run<'_>, command: &Value) -> Result<Value, String> {
    use crate::collaboration::network;
    let job = run.job;
    let store = network::EvidenceStore {
        catalog: run.catalog.to_owned(),
        session: run.session.to_owned(),
        settings: run.settings.to_owned(),
    };
    if command["action"] == "file.write" {
        if job.owner_session.is_none() || !matches!(job.kind.as_str(), "dsh" | "codex") {
            return Err("external_file_write_unsupported_for_attempt".into());
        }
        return store
            .write_file(&job.project_id, &job.member_id, &job.attempt_id, command)
            .await;
    }
    store
        .read(&job.project_id, &job.member_id, &job.attempt_id, command)
        .await
}

// The opt-in network test drives the installed member subcommand over real stdio and per-attempt FIFOs.
#[cfg(all(test, unix))]
pub(crate) async fn read_evidence_via_mcp(
    store: &crate::collaboration::network::EvidenceStore,
    job: &ExternalJob,
    command: Value,
) -> Result<Value, String> {
    use tokio::io::AsyncWriteExt;
    let area = tempfile::tempdir().map_err(|e| e.to_string())?;
    let channel = member::Channel::create(area.path())?;
    let run = Run {
        job,
        home: area.path().to_owned(),
        catalog: &store.catalog,
        session: &store.session,
        settings: &store.settings,
        cancel: watch::channel(false).1,
    };
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let binary = exe
        .parent()
        .and_then(Path::parent)
        .ok_or("missing target directory")?
        .join("achbit-kernel-daemon");
    let mut helper = tokio::process::Command::new(binary)
        .arg("--collaboration-member")
        .arg("mcp")
        .arg(area.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| e.to_string())?;
    let request = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"project_mailbox","arguments":command}});
    let mut input = helper.stdin.take().unwrap();
    input
        .write_all(format!("{request}\n").as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    drop(input);
    let output = tokio::select! {
        error=member_mailbox(channel,&run)=>return Err(format!("mailbox ended: {error:?}")),
        result=helper.wait_with_output()=>result.map_err(|e|e.to_string())?,
    };
    if !output.status.success() {
        return Err(format!("member exited {}", output.status));
    }
    let frame: Value = serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
    if frame["id"] != 2 || frame["result"]["isError"] == true {
        return Err(format!("member MCP read failed: {frame}"));
    }
    serde_json::from_str(
        frame["result"]["content"][0]["text"]
            .as_str()
            .ok_or("missing MCP receipt")?,
    )
    .map_err(|e| e.to_string())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn process_release_reports_execution_and_cleanup_failures_in_order() {
        let failed = || Err("delivery failed".to_owned());
        let mut released = true;
        let result = finish_process(failed(), Ok(Err("close failed".into())), &mut released);
        assert_eq!(result.unwrap_err(), "delivery failed; close failed");
        assert!(!released);
        let pending = tokio::spawn(std::future::pending::<Result<(), String>>());
        pending.abort();
        let error = finish_process(failed(), pending.await, &mut released).unwrap_err();
        assert!(error.starts_with("delivery failed; ") && error.contains("cancelled"));
        assert!(!released);
        assert_eq!(
            finish_process(failed(), Ok(Ok(())), &mut released),
            failed()
        );
        assert!(released);
        let result = finish_process(
            Ok(json!("delivered")),
            Ok(Err("close failed".into())),
            &mut released,
        );
        assert_eq!(result.unwrap_err(), "close failed");
        assert!(!released);
    }

    // This integration test needs the actual platform sandbox (container user
    // namespaces or macOS Seatbelt). Ordinary parser tests run everywhere.
    #[tokio::test]
    #[ignore = "requires an available native workspace sandbox"]
    async fn offline_registration_probe_denies_workspace_writes_and_reaps_the_process() {
        let area = tempfile::tempdir().unwrap();
        let program = area.path().join("probe");
        let workspace = area.path().join("project");
        std::fs::create_dir(&workspace).unwrap();
        std::fs::write(&program, r#"#!/bin/sh
read -r request || exit 11
test -z "$ACHBIT_HOST_SHELL_TOKEN" || exit 12
test -z "$OPENAI_API_KEY" || exit 13
if touch workspace-write; then exit 14; fi
printf '%s\n' '{"type":"response","command":"get_state","id":"1","success":true,"data":{"isStreaming":false,"model":{"id":"offline-probe"}}}'
read -r more
"#).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let result = launch(Kind::Pi, &program, &workspace, None, &mut true)
            .await
            .unwrap();
        assert_eq!(result["model"], "offline-probe");
        assert!(!workspace.join("workspace-write").exists());
    }

    #[tokio::test]
    #[ignore = "requires an available native workspace sandbox"]
    async fn oneshot_requires_an_exact_nonempty_successful_utf8_delivery() {
        let root = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let make_job = |script: &str, timeout_ms| ExternalJob {
            independent_report: false,
            inbox_wake: false,
            owner_session: None,
            workspace: root.path().into(),
            kind: "custom".into(),
            provider_profile: None,
            expected_endpoint: None,
            official_subagents: None,
            executable: "/bin/sh".into(),
            vendor_execution: false,
            network_access: false,
            timeout_ms,
            transport: "oneshot-stdio".into(),
            args: vec!["-c".into(), script.into()],
            prompt: "A\nB\n".into(),
            reference_paths: Vec::new(),
            project_id: "p".into(),
            member_id: "m".into(),
            task_id: "t".into(),
            attempt_id: "a".into(),
            registration_id: "r".into(),
            storage_key: "r".into(),
            account_profile: "managed".into(),
            revision: 1,
            model: String::new(),
            effort: String::new(),
        };
        for (script, timeout, expect, ok) in [
            ("cat; echo diagnostic >&2", 5000, "A\nB\n", true),
            ("cat; exit 3", 5000, "oneshot_nonzero_exit", false),
            ("cat >/dev/null", 5000, "oneshot_empty_delivery", false),
            ("sleep 30", 150, "oneshot_timeout", false),
        ] {
            let job = make_job(script, timeout);
            let (_send, cancel) = watch::channel(false);
            let run = Run {
                job: &job,
                home: home.path().into(),
                catalog: root.path(),
                session: root.path(),
                settings: &root.path().join("settings.json"),
                cancel,
            };
            let result = launch(
                Kind::Custom,
                Path::new("/bin/sh"),
                root.path(),
                Some(run),
                &mut true,
            )
            .await;
            if ok {
                assert_eq!(result.unwrap(), expect);
            } else {
                assert!(result.unwrap_err().contains(expect));
            }
        }
        #[cfg(target_os = "linux")]
        crate::collaboration::direct_chat::tests::native_round_trip().await;
    }
    #[tokio::test]
    async fn private_member_fifo_round_trip() {
        let area = tempfile::tempdir().unwrap();
        let member::Channel { reader, mut writer } = member::Channel::create(area.path()).unwrap();
        let root = area.path().to_owned();
        let request = tokio::task::spawn_blocking(move || {
            member::call(&root, &json!({"action":"message.recv"}))
        });
        let mut reader = BufReader::new(reader);
        assert!(next_frame(&mut reader).await.unwrap().unwrap().is_empty());
        let frame = next_frame(&mut reader).await.unwrap().unwrap();
        let call: Value = serde_json::from_slice(&frame).unwrap();
        assert_eq!(call["command"]["action"], "message.recv");
        writer
            .write_all(b"truncated\n{\"id\":\"old\",\"result\":\"stale\"}\n")
            .await
            .unwrap();
        let reply = json!({"id":call["id"],"result":{"deliveries":[]}});
        writer
            .write_all(format!("{reply}\n").as_bytes())
            .await
            .unwrap();
        assert_eq!(request.await.unwrap().unwrap(), json!({"deliveries":[]}));
    }
}

#[cfg(all(windows, test, feature = "debug-control"))]
mod windows_pi_fixture;
