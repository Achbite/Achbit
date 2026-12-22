//! Bounded descriptions of what a Windows program **reported**, not why Windows
//! enforced access. Never inspect another process, retry a command, or change scope.
use super::program::{literal_tag_target, reported_lock_path, workspace_failure};
use crate::executors::{KernelToolExecutionOutcome, KernelToolExecutionResult};
use regex::Regex;
use std::sync::LazyLock;

#[cfg(test)]
mod tests;

pub(crate) const CWD: &str = "windows_git_cwd_reported";
pub(crate) const TAG_LOCK: &str = "windows_git_tag_lock_reported";
pub(crate) const MSYS: &str = "windows_msys_init_reported";
const GIT_CWD_STDERR: &str = "fatal: Unable to read current working directory: Permission denied";
// Observed outer process exit, distinct from the status printed by MSYS (0xC0000022).
const MSYS_PROCESS_EXIT: i64 = -1_073_741_502; // 0xC0000142
static MSYS_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[0-9]+ +\[main\] bash \([0-9]+\) [^\r\n]+[\\/]bash\.exe: \*\*\* fatal error - NtCreateDirectoryObject\(\\BaseNamedObjects\\msys-[A-Za-z0-9.-]+\): 0xC0000022$").expect("fixed MSYS error format")
});

enum GitCommand<'a> {
    Read,
    UpdateTag(&'a str),
}

/// Recognize only standalone literal invocations in the native acceptance suite.
/// Never interpret PowerShell syntax or use this recognizer to authorize execution.
fn git_command(command: &str) -> Option<GitCommand<'_>> {
    let command = command.trim();
    if command.len() > 1024 || command.contains(['\r', '\n']) {
        return None;
    }
    let mut parts = command.trim_end_matches(';').split(';').map(str::trim);
    let mut words = parts.next().unwrap_or_default().split_ascii_whitespace();
    if !matches!(words.next(), Some("git" | "git.exe"))
        || !parts
            .next()
            .is_none_or(|s| s.eq_ignore_ascii_case("exit $LASTEXITCODE"))
        || parts.next().is_some()
    {
        return None;
    }
    match (words.next(), words.next(), words.next(), words.next()) {
        (Some("branch"), Some("--show-current"), None, None)
        | (Some("rev-parse"), Some("--show-toplevel"), None, None) => Some(GitCommand::Read),
        (Some("update-ref"), Some(reference), Some(oid), None) => {
            literal_tag_target(reference, oid).then_some(GitCommand::UpdateTag(reference))
        }
        _ => None,
    }
}

fn tag_lock_message(stderr: &str, reference: &str) -> bool {
    let Some(path) = reported_lock_path(stderr, reference, "Permission denied") else {
        return false;
    };
    let path = path.replace('\\', "/");
    matches!(path.as_bytes(), [drive, b':', b'/', ..] if drive.is_ascii_alphabetic())
        && path.ends_with(&format!("/.git/{reference}.lock"))
}

pub(crate) fn report(result: &KernelToolExecutionResult) -> Option<&'static str> {
    let out = workspace_failure(result, "windows")?;
    let env = &out["environment"];
    if !out["stdout"].as_str()?.trim().is_empty() {
        return None;
    }
    let shell = env["shell"].as_str()?.rsplit(['/', '\\']).next()?;
    let stderr = out["stderr"].as_str()?.trim();
    let exit = out["exitCode"].as_i64()?;
    match result.error.as_ref()?.code.as_str() {
        "powershell_exit_nonzero"
            if exit == 128
                && (shell.eq_ignore_ascii_case("pwsh.exe")
                    || shell.eq_ignore_ascii_case("powershell.exe")) =>
        {
            match git_command(out["command"].as_str()?)? {
                _ if stderr == GIT_CWD_STDERR => Some(CWD),
                GitCommand::UpdateTag(reference) if tag_lock_message(stderr, reference) => {
                    Some(TAG_LOCK)
                }
                _ => None,
            }
        }
        // Even this exact signature is just program output. Do not assert that the
        // user's first instruction did not run: e.g. a nested Bash could emit it.
        "bash_exit_nonzero"
            if exit == MSYS_PROCESS_EXIT
                && shell.eq_ignore_ascii_case("bash.exe")
                && stderr.len() <= 2048
                && MSYS_LINE.is_match(stderr) =>
        {
            Some(MSYS)
        }
        _ => None,
    }
}

pub(crate) const PROBE_MARKER: &str = "achbit-workspace-shell-started";

/// No project, subprocess or write is needed to prove the selected interpreter
/// executed the fixture. A zero exit from a launcher alone does not suffice.
pub(crate) fn probe_command(tool: &str) -> &'static str {
    if tool == "bash" {
        "printf '%s\\n' 'achbit-workspace-shell-started'"
    } else {
        "Write-Output 'achbit-workspace-shell-started'"
    }
}

pub(crate) fn verify_probe(result: &KernelToolExecutionResult) -> Result<(), String> {
    let out = &result.output;
    if result.outcome == KernelToolExecutionOutcome::Completed
        && out["success"] == true
        && out["exitCode"] == 0
        && out["truncated"] == false
        && out["stdout"]
            .as_str()
            .is_some_and(|s| s.lines().eq([PROBE_MARKER]))
    {
        return Ok(());
    }
    if report(result) == Some(MSYS) {
        return Err(format!("Git Bash startup check failed in the Windows workspace sandbox (exit {}, MSYS reported NtCreateDirectoryObject: 0xC0000022). The check script did not produce its marker. Check the selected Git Bash installation or explicitly choose an already configured WSL project; no target or permission was changed.", out["exitCode"]));
    }
    if out["success"] == true {
        return Err(
            "Selected Windows workspace shell exited without confirming the startup check script."
                .into(),
        );
    }
    Err(format!(
        "Selected Windows workspace shell failed its startup check (exit {}): {}; {}{}",
        out["exitCode"],
        result
            .error
            .as_ref()
            .map(|e| e.message.as_str())
            .unwrap_or_default(),
        out["stdout"].as_str().unwrap_or_default(),
        out["stderr"].as_str().unwrap_or_default()
    ))
}
