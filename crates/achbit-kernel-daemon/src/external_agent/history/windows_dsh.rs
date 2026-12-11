//! Read one registered member's committed DSH events in an offline LPAC Job.
use super::{DshPages, Page};
use crate::external_agent::{registration_storage_key, session_home, windows_cli, Kind};
use achbit_kernel_runtime::{
    file_access::{process_visible_path, FileAccessScope},
    workspace_sandbox::windows::{member_stdio, private_temp},
};
use serde_json::Value;
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

fn field<'a>(object: &'a Value, name: &str) -> Result<&'a str, String> {
    object[name]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("history_{name}_missing"))
}

pub(super) fn read(
    runtime: &Path,
    command: &Value,
    attempt: &Value,
    handle: &tokio::runtime::Handle,
) -> Result<Page, String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(75);
    let registration = &attempt["registration"];
    let resolved =
        windows_cli::member_command(Kind::Dsh, Path::new(field(registration, "executable")?))?;
    let entry = windows_cli::member_entry(&resolved)?;
    let modules = entry
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "node_modules"))
        .ok_or("history_dsh_package_missing")?;
    let _install = windows_cli::pin_entry(entry)?;
    let storage = registration_storage_key(registration)?;
    let home = session_home::existing(
        runtime,
        field(command, "scopeSessionId")?,
        field(command, "memberId")?,
        &storage,
    )
    .map_err(|_| "history_scope_missing_or_remapped")?;
    let sessions = home.join(".dsh/sessions");
    let _scope = sessions
        .ancestors()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(crate::windows_publish::pin_directory)
        .collect::<std::io::Result<Vec<_>>>()
        .map_err(|_| "history_scope_missing_or_remapped")?;
    let expected = Path::new(field(&attempt["workspaceSnapshot"], "cwd")?);
    if !expected.is_absolute() {
        return Err("history_workspace_missing".into());
    }
    let session = field(&attempt["historySource"], "sessionId")?;
    let scratch = tempfile::Builder::new()
        .prefix("achbit-dsh-history-")
        .tempdir()
        .map_err(|e| e.to_string())?;
    let temp = scratch.path().canonicalize().map_err(|e| e.to_string())?;
    let reader = temp.join("reader.mjs");
    let preload = temp.join("dsh-realpath.cjs");
    let local = temp.join("local");
    let roaming = temp.join("roaming");
    let private = temp.join("profile");
    for dir in [&local, &roaming, &private] {
        std::fs::create_dir(dir).map_err(|e| e.to_string())?;
    }
    private_temp::prepare(&local, false)?;
    for (path, code) in [
        (&reader, include_bytes!("dsh_windows_reader.mjs").as_slice()),
        (
            &preload,
            include_bytes!("../dsh_realpath_compat.cjs").as_slice(),
        ),
    ] {
        std::fs::File::create_new(path)
            .and_then(|mut f| f.write_all(code))
            .map_err(|e| e.to_string())?;
    }
    let visible = process_visible_path;
    let system = PathBuf::from(std::env::var_os("SystemRoot").ok_or("SystemRoot is missing")?);
    let mut node = Command::new(resolved.get_program());
    node.args([
        "--preserve-symlinks",
        "--preserve-symlinks-main",
        "--require",
    ])
    .arg(visible(&preload))
    .arg(visible(&reader))
    .arg(visible(entry))
    .arg(visible(&sessions))
    .arg(session)
    .arg(visible(expected))
    .current_dir(visible(&temp))
    .env_clear()
    .env("SystemRoot", &system)
    .env("WINDIR", &system)
    .env("PATH", system.join("System32"))
    .env("HOME", visible(&private))
    .env("USERPROFILE", visible(&private))
    .env("DSH_HOME", visible(&private))
    .env("LOCALAPPDATA", visible(&local))
    .env("APPDATA", visible(&roaming))
    .env("TEMP", visible(&temp))
    .env("TMP", visible(&temp))
    .env("ACHBIT_DSH_PACKAGE_ROOT", visible(modules));
    let files = FileAccessScope {
        read: vec![modules.to_owned(), sessions.clone()],
        ..Default::default()
    };
    // The read workspace itself is the admitted session store. The original
    // project path is compared with its persisted header, without granting it.
    let launch = member_stdio::Launch {
        command: &node,
        workspace: &sessions,
        scratch: &temp,
        files: &files,
        record_ready: &|| Ok(()),
    };
    let mut released = true;
    let result = member_stdio::interact(
        &launch,
        handle,
        || false,
        &mut released,
        |stream| async move {
            let (input, mut output) = tokio::io::split(stream);
            let mut input = BufReader::new(input);
            tokio::time::timeout_at(deadline, async {
                let mut pages = DshPages::new(command);
                loop {
                    let request = pages.request(session);
                    let mut bytes = serde_json::to_vec(&request).map_err(|e| e.to_string())?;
                    bytes.push(b'\n');
                    output.write_all(&bytes).await.map_err(|e| e.to_string())?;
                    output.flush().await.map_err(|e| e.to_string())?;
                    let mut line = Vec::new();
                    let cap = 16 * 1024 * 1024;
                    (&mut input)
                        .take(cap + 1)
                        .read_until(b'\n', &mut line)
                        .await
                        .map_err(|e| e.to_string())?;
                    if line.is_empty() {
                        return Err("history_reader_closed".into());
                    }
                    if line.len() > cap as usize || line.last() != Some(&b'\n') {
                        return Err("history_page_too_large_or_incomplete".into());
                    }
                    let result: Value =
                        serde_json::from_slice(&line).map_err(|_| "history_invalid_records")?;
                    if let Some(error) = result.get("error") {
                        return Err(match error.as_str() {
                            Some("history_session_missing") => "history_session_missing",
                            Some("history_session_or_workspace_mismatch") => {
                                "history_session_or_workspace_mismatch"
                            }
                            Some("history_page_too_large") => "history_page_too_large",
                            Some("history_invalid_cursor") => "history_invalid_cursor",
                            _ => "history_vendor_read_failed",
                        }
                        .into());
                    }
                    if pages.accept(command, result)? {
                        return Ok(pages.page);
                    }
                }
            })
            .await
            .map_err(|_| "history_reader_timeout".to_owned())?
        },
    );
    if !released {
        let _ = scratch.keep();
    }
    result
}
