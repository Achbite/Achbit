//! Offline Debug verification for a pinned official Codex executable.
//! No prompt, credentials, provider, mailbox tool, or project state is loaded.
use super::{Sandbox, Trace, finish, member_bridge::Bridge};
use crate::file_access::FileAccessScope;
use std::{
    future::Future,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use tokio::io::{DuplexStream, Join};

pub type ProbeStream = Join<DuplexStream, DuplexStream>;

pub fn run<F: Future<Output = Result<(), String>>>(
    binary: &Path,
    scratch: &Path,
    runtime: tokio::runtime::Handle,
    script: Option<&Path>,
    handshake: impl FnOnce(ProbeStream, PathBuf, PathBuf) -> F,
) -> Result<(), String> {
    run_vendor(binary, scratch, runtime, script, true, handshake)
}

/// No stderr is stored for the normal registered probe. The received user
/// protocol frame and Job cleanup decide readiness; stdout/stderr are not receipts.
pub fn run_registered<F: Future<Output = Result<(), String>>>(
    binary: &Path,
    scratch: &Path,
    runtime: tokio::runtime::Handle,
    script: Option<&Path>,
    handshake: impl FnOnce(ProbeStream, PathBuf, PathBuf) -> F,
) -> Result<(), String> {
    run_vendor(binary, scratch, runtime, script, false, handshake)
}

fn run_vendor<F: Future<Output = Result<(), String>>>(
    binary: &Path,
    scratch: &Path,
    runtime: tokio::runtime::Handle,
    script: Option<&Path>,
    diagnostics: bool,
    handshake: impl FnOnce(ProbeStream, PathBuf, PathBuf) -> F,
) -> Result<(), String> {
    if !binary.is_absolute() || !scratch.is_absolute() {
        return Err("Codex LPAC probe requires absolute executable and scratch".into());
    }
    let program = binary.canonicalize().map_err(|e| e.to_string())?;
    let scratch = scratch.canonicalize().map_err(|e| e.to_string())?;
    let system = std::env::var_os("SystemRoot").ok_or("SystemRoot missing")?;
    let workspace = scratch.with_file_name("fixture project \u{4e2d}\u{6587}");
    std::fs::create_dir(&workspace).map_err(|e| format!("Create read-only probe project: {e}"))?;
    let instructions = workspace.join("AGENTS.md");
    std::fs::write(
        &instructions,
        b"# Offline Path Fixture\nNo model call or tools.\n",
    )
    .map_err(|e| e.to_string())?;
    let home = scratch.with_file_name("isolated-codex-home");
    let local = home.join("local");
    let roaming = home.join("roaming");
    for dir in [&home, &local, &roaming] {
        std::fs::create_dir(dir).map_err(|e| format!("Create isolated probe directory: {e}"))?;
    }
    super::private_temp::prepare(&local, false)?;
    let visible = crate::file_access::process_visible_path;
    let mut cmd = Command::new(&program);
    let bundle = if let Some(entry) = script {
        let p = entry.canonicalize().map_err(|e| e.to_string())?;
        let bundle = p
            .ancestors()
            .find(|parent| {
                parent
                    .file_name()
                    .is_some_and(|name| name == "node_modules")
            })
            .ok_or("DSH offline probe requires an installed node_modules bundle")?;
        cmd.args(["--preserve-symlinks", "--preserve-symlinks-main", "--input-type=module",
                  "--eval", "import {pathToFileURL} from 'node:url'; await (await import(pathToFileURL(process.argv[1]).href)).runCli();",
                  "--"])
            .arg(crate::file_access::process_visible_path(&p))
            .args(["--profile", "acp"]);
        Some(bundle.to_owned())
    } else {
        if program
            .file_name()
            .is_some_and(|name| name == "codex-app-server.exe")
        {
            cmd.args(["--listen", "stdio://"]);
        } else {
            cmd.arg("app-server");
        }
        None
    };
    cmd.current_dir(&scratch)
        .env_clear()
        .env("SystemRoot", &system)
        .env("WINDIR", &system)
        .env("PATH", std::path::PathBuf::from(system).join("System32"))
        .env("HOME", visible(&home))
        .env("USERPROFILE", visible(&home))
        .env("APPDATA", visible(&roaming))
        .env("LOCALAPPDATA", visible(&local))
        .env("CODEX_HOME", visible(&home))
        .env("DSH_HOME", visible(&home))
        .env("TEMP", visible(&scratch))
        .env("TMP", visible(&scratch));
    let scope = FileAccessScope {
        read: bundle.into_iter().collect(),
        home: Some(home),
        ..Default::default()
    };
    run_child(
        &cmd,
        &workspace,
        &scratch,
        &program,
        &scope,
        "external-codex-probe",
        diagnostics,
        runtime,
        Duration::from_secs(20),
        |stream| handshake(stream, workspace.clone(), instructions),
    )
}

/// Diagnostic for the exact official DSH entry with a Host-owned preload.
/// The preload only supplies the lexical fallback for an AppContainer-denied
/// canonicalization; it never grants a path or changes the project scope.
pub fn run_dsh_entry<F: Future<Output = Result<(), String>>>(
    binary: &Path,
    scratch: &Path,
    runtime: tokio::runtime::Handle,
    carrier: &Path,
    entry: &Path,
    handshake: impl FnOnce(ProbeStream, PathBuf, PathBuf) -> F,
) -> Result<(), String> {
    let program = binary.canonicalize().map_err(|e| e.to_string())?;
    let scratch = scratch.canonicalize().map_err(|e| e.to_string())?;
    let carrier = carrier.canonicalize().map_err(|e| e.to_string())?;
    let entry = entry.canonicalize().map_err(|e| e.to_string())?;
    if entry.file_name().is_none_or(|name| name != "bin.js") {
        return Err("DSH entry diagnostic requires the official lib/bin.js".into());
    }
    let bundle = entry
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "node_modules"))
        .ok_or("DSH entry diagnostic requires an installed node_modules bundle")?
        .to_owned();
    if !carrier.is_file() {
        return Err("DSH carrier must be an existing owned file".into());
    }
    let workspace = scratch.with_file_name("fixture project \u{4e2d}\u{6587}");
    std::fs::create_dir(&workspace).map_err(|e| format!("Create read-only DSH project: {e}"))?;
    let instructions = workspace.join("AGENTS.md");
    std::fs::write(
        &instructions,
        b"# Offline Path Fixture\nNo model call or tools.\n",
    )
    .map_err(|e| e.to_string())?;
    let home = scratch.with_file_name("isolated-dsh-home");
    let local = home.join("local");
    let roaming = home.join("roaming");
    for dir in [&home, &local, &roaming] {
        std::fs::create_dir(dir).map_err(|e| format!("Create isolated DSH directory: {e}"))?;
    }
    super::private_temp::prepare(&local, false)?;
    let system = std::path::PathBuf::from(
        std::env::var_os("SystemRoot").ok_or("SystemRoot is missing")?,
    );
    let visible = crate::file_access::process_visible_path;
    let mut cmd = Command::new(&program);
    cmd.args(["--preserve-symlinks", "--preserve-symlinks-main", "--require"])
        .arg(&carrier)
        .arg(&entry)
        .args(["--profile", "acp"])
        .current_dir(&scratch)
        .env_clear()
        .env("SystemRoot", &system)
        .env("WINDIR", &system)
        .env("PATH", system.join("System32"))
        .env("HOME", visible(&home))
        .env("USERPROFILE", visible(&home))
        .env("APPDATA", visible(&roaming))
        .env("LOCALAPPDATA", visible(&local))
        .env("DSH_HOME", visible(&home))
        .env("ACHBIT_DSH_PACKAGE_ROOT", visible(&bundle))
        .env("TEMP", visible(&scratch))
        .env("TMP", visible(&scratch))
        .env("NO_COLOR", "1");
    let scope = FileAccessScope {
        read: vec![bundle, carrier.clone()],
        home: Some(home),
        ..Default::default()
    };
    let probe_workspace = workspace.clone();
    run_child(
        &cmd,
        &workspace,
        &scratch,
        &program,
        &scope,
        "external-dsh-entry-probe",
        false,
        runtime,
        Duration::from_secs(45),
        |stream| handshake(stream, probe_workspace, instructions),
    )
}

fn run_child<F: Future<Output = Result<(), String>>>(
    cmd: &Command,
    workspace: &Path,
    scratch: &Path,
    program: &Path,
    scope: &FileAccessScope,
    profile: &str,
    diagnostics: bool,
    runtime: tokio::runtime::Handle,
    deadline: Duration,
    probe: impl FnOnce(ProbeStream) -> F,
) -> Result<(), String> {
    let mut trace = Trace::native(false);
    let mut sandbox = Sandbox::prepare(
        workspace, "read", None, scratch, program, scope, profile, &mut trace,
    )
    .map_err(|e| e.to_string())?;
    let mut child = sandbox.spawn(cmd, false, &mut trace)?;
    let (stream, bridge) =
        Bridge::open_with_stderr(&mut child, &runtime, if diagnostics { 8192 } else { 0 });
    let result = runtime.block_on(async {
        tokio::time::timeout(deadline, probe(stream))
            .await
            .map_err(|_| "external CLI LPAC handshake timed out".to_string())?
    });
    let observed = child.poll();
    let release = bridge.close_with_diagnostics(&mut child).map(|stderr| {
        if diagnostics && result.is_err() {
            eprintln!("External CLI offline probe exit before cleanup: {observed:?}");
            eprintln!(
                "External CLI offline probe stderr: {}",
                String::from_utf8_lossy(&stderr)
            );
        }
    });
    let release = release.and_then(|()| match child.poll()? {
        Some(_) => Ok(()),
        None => Err("external CLI still live after Job release".into()),
    });
    let cleanup = sandbox.cleanup();
    finish(finish(result, release), cleanup)
}

/// Offline Win64 Pi history diagnostic. The vendor can write startup metadata
/// only to a disposable copy; the Host never makes the original read-write.
pub fn run_pi_history<F: Future<Output = Result<(), String>>>(
    binary: &Path,
    script: &Path,
    snapshot: &[u8],
    workspace: &Path,
    scratch: &Path,
    runtime: tokio::runtime::Handle,
    read_history: impl FnOnce(ProbeStream) -> F,
) -> Result<(), String> {
    use std::io::Write;
    if ![binary, script, workspace, scratch]
        .iter()
        .all(|p| p.is_absolute())
    {
        return Err("Pi history diagnostic requires absolute owned paths".into());
    }
    let program = binary.canonicalize().map_err(|e| e.to_string())?;
    let entry = script.canonicalize().map_err(|e| e.to_string())?;
    let scratch = scratch.canonicalize().map_err(|e| e.to_string())?;
    let bundle = entry
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "node_modules"))
        .ok_or("Pi diagnostic requires a vendor package")?
        .to_owned();
    let home = scratch.join("isolated-home");
    let workspace = workspace.canonicalize().map_err(|e| e.to_string())?;
    let source = scratch.join("transcript.jsonl");
    std::fs::create_dir(&home).map_err(|e| e.to_string())?;

    if snapshot.is_empty() || snapshot.len() > 8 * 1024 * 1024 {
        return Err("Pi snapshot size invalid".into());
    }
    std::fs::File::options()
        .write(true)
        .create_new(true)
        .open(&source)
        .and_then(|mut f| f.write_all(snapshot))
        .map_err(|e| e.to_string())?;
    let system = PathBuf::from(std::env::var_os("SystemRoot").ok_or("SystemRoot missing")?);
    let visible = crate::file_access::process_visible_path;
    let mut cmd = Command::new(&program);
    cmd.args(["--preserve-symlinks", "--preserve-symlinks-main"])
        .arg(visible(&entry))
        .args(["--mode", "rpc", "--session"])
        .arg(visible(&source))
        .args([
            "--no-extensions",
            "--no-prompt-templates",
            "--no-skills",
            "--no-themes",
        ])
        .current_dir(&workspace)
        .env_clear()
        .env("SystemRoot", &system)
        .env("WINDIR", &system)
        .env("PATH", system.join("System32"))
        .env("TEMP", visible(&scratch))
        .env("TMP", visible(&scratch))
        .env("HOME", visible(&home))
        .env("USERPROFILE", visible(&home))
        .env("APPDATA", visible(&home))
        .env("LOCALAPPDATA", visible(&home))
        .env("PI_CODING_AGENT_DIR", visible(&home))
        .env("NO_COLOR", "1");
    let scope = FileAccessScope {
        read: vec![bundle],
        home: Some(home),
        ..Default::default()
    };
    run_child(
        &cmd,
        &workspace,
        &scratch,
        &program,
        &scope,
        "external-pi-history-probe",
        false,
        runtime,
        Duration::from_secs(20),
        read_history,
    )
}

#[cfg(feature = "debug-git-verifier")]
pub fn run_pi_offline_fixture<F: Future<Output = Result<(), String>>>(
    node: &Path,
    entry: &Path,
    fixture: &Path,
    sdk_carrier: bool,
    workspace: &Path,
    home: &Path,
    session_dir: &Path,
    scratch: &Path,
    runtime: tokio::runtime::Handle,
    run: impl FnOnce(ProbeStream) -> F,
) -> Result<(), String> {
    let norm = |p: &Path| p.canonicalize().map_err(|e| e.to_string());
    let node = norm(node)?;
    let entry = norm(entry)?;
    let fixture = norm(fixture)?;
    let workspace = norm(workspace)?;
    let home = norm(home)?;
    let session_dir = norm(session_dir)?;
    let scratch = norm(scratch)?;
    if !session_dir.starts_with(&home) {
        return Err("Pi fixture session directory outside owned home".into());
    }
    let bundle = entry
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "node_modules"))
        .ok_or("Pi fixture requires a vendor package")?
        .to_owned();
    if fixture.parent() != bundle.parent()
        || fixture
            .file_name()
            .is_none_or(|n| n != "offline-provider.mjs")
    {
        return Err("Pi fixture requires exact diagnostic extension".into());
    }
    let system = PathBuf::from(std::env::var_os("SystemRoot").ok_or("SystemRoot missing")?);
    let visible = crate::file_access::process_visible_path;
    let mut cmd = Command::new(&node);
    // Keep the Windows process home short; only vendor session data belongs in the deep owner-scoped path.
    let cli_home = scratch.join("cli-home");
    std::fs::create_dir(&cli_home).map_err(|e| e.to_string())?;
    let mut read = vec![bundle, fixture.clone()];
    cmd.args(["--preserve-symlinks", "--preserve-symlinks-main"]);
    if sdk_carrier {
        let sdk = norm(&fixture.with_file_name("offline-rpc-sdk.mjs"))?;
        if sdk.parent() != fixture.parent() {
            return Err("Pi SDK fixture resolved outside its trusted directory".into());
        }
        cmd.arg(visible(&sdk)).arg(visible(&session_dir));
        read.push(sdk);
    } else {
        cmd.arg(visible(&entry))
            .args(["--mode", "rpc", "--session-dir"])
            .arg(visible(&session_dir))
            .args([
                "--no-extensions",
                "--no-prompt-templates",
                "--no-skills",
                "--no-themes",
                "--no-tools",
                "--extension",
            ])
            .arg(visible(&fixture))
            .args(["--provider", "pc0-offline", "--model", "pc0-fixture"]);
    }
    cmd.current_dir(&workspace)
        .env_clear()
        .env("SystemRoot", &system)
        .env("WINDIR", &system)
        .env("PATH", system.join("System32"))
        .env("TEMP", visible(&scratch))
        .env("TMP", visible(&scratch))
        .env("HOME", visible(&cli_home))
        .env("USERPROFILE", visible(&cli_home))
        .env("APPDATA", visible(&cli_home))
        .env("LOCALAPPDATA", visible(&cli_home))
        .env("PI_CODING_AGENT_DIR", visible(&cli_home))
        .env("NO_COLOR", "1");
    let scope = FileAccessScope {
        read,
        home: Some(home),
        ..Default::default()
    };
    run_child(
        &cmd,
        &workspace,
        &scratch,
        &node,
        &scope,
        "external-pi-offline-fixture",
        true,
        runtime,
        Duration::from_secs(20),
        run,
    )
}
