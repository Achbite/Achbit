//! Credentials stay in the Host. Capture only a bounded token, never gh diagnostics.
use super::*;
use crate::github_account::{self, Account};
use achbit_host_connection::process::{
    spawn_owned_host_process, terminate_owned_process_tree_checked,
};
use std::{
    process::Stdio,
    thread,
    time::{Duration, Instant},
};

pub(super) fn token(account: &Account, check: &dyn Fn() -> ToolResult<()>) -> ToolResult<String> {
    if !github_account::valid_login(&account.login) || !account.executable.is_absolute() {
        return Err(ToolError::new(
            "github_account_invalid",
            "Invalid GitHub account connection",
        ));
    }
    check()?;
    let mut command = github_account::command(&account.executable);
    command
        .args([
            "auth",
            "token",
            "--hostname",
            "github.com",
            "--user",
            &account.login,
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut process = spawn_owned_host_process(&mut command).map_err(|_| api::auth_required())?;
    let stdout = process
        .child
        .stdout
        .take()
        .expect("credential stdout is piped");
    const MAX_TOKEN: usize = 16 * 1024;
    let output = thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.take(MAX_TOKEN as u64 + 1).read_to_end(&mut bytes)?;
        Ok::<_, std::io::Error>(bytes)
    });
    let start = Instant::now();
    let status = loop {
        match process.child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Err(_) => break Err(api::auth_required()),
            Ok(None) => {}
        }
        if start.elapsed() >= Duration::from_secs(5) {
            break Err(ToolError::new(
                "github_timeout",
                "GitHub credential lookup timed out",
            ));
        }
        if let Err(error) = check() {
            break Err(error);
        }
        thread::sleep(Duration::from_millis(30));
    };
    if terminate_owned_process_tree_checked(&mut process).is_err() && !output.is_finished() {
        return Err(ToolError::new(
            "github_credential_cleanup_failed",
            "Could not release the GitHub credential process",
        ));
    }
    let bytes = output
        .join()
        .ok()
        .and_then(Result::ok)
        .ok_or_else(api::auth_required)?;
    if !status?.success() || bytes.len() > MAX_TOKEN {
        return Err(api::auth_required());
    }
    let token = std::str::from_utf8(&bytes)
        .map_err(|_| api::auth_required())?
        .trim();
    if token.is_empty()
        || token
            .bytes()
            .any(|c| c.is_ascii_whitespace() || c.is_ascii_control())
    {
        return Err(api::auth_required());
    }
    Ok(token.to_owned())
}
