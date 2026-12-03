//! Read only the finished attempt. Program messages describe what a program
//! reported, not an OS decision, proof of script entry or a reason to retry.
use crate::executors::{KernelToolExecutionOutcome, KernelToolExecutionResult};
use serde_json::Value;

pub(super) fn workspace_failure<'a>(
    result: &'a KernelToolExecutionResult,
    os: &str,
) -> Option<&'a Value> {
    let out = &result.output;
    (result.outcome == KernelToolExecutionOutcome::Failed
        && out["executionScope"] == "workspace"
        && out["environment"]["executionTarget"]["kind"] == "native"
        && out["environment"]["os"] == os
        && out["terminal"] == false
        && out["timedOut"] == false
        && out["truncated"] == false
        && out["success"] == false)
        .then_some(out)
}

// Deliberately narrower than Git's full ref grammar. Neither the ref name
// nor the new object name needs shell expansion or revision lookup.
pub(super) fn literal_tag_target(reference: &str, oid: &str) -> bool {
    reference.strip_prefix("refs/tags/").is_some_and(|tag| {
        !tag.is_empty()
            && !tag.starts_with('.')
            && !tag.ends_with('.')
            && !tag.ends_with(".lock")
            && !tag.contains("..")
            && tag
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    }) && matches!(oid.len(), 40 | 64)
        && oid.bytes().all(|c| c.is_ascii_hexdigit())
}

pub(super) fn reported_lock_path<'a>(
    line: &'a str,
    reference: &str,
    denial: &str,
) -> Option<&'a str> {
    if line.len() > 4096 || line.chars().any(char::is_control) {
        return None;
    }
    let prefix = format!("fatal: update_ref failed for ref '{reference}': cannot lock ref '{reference}': Unable to create '");
    line.strip_prefix(&prefix)?
        .strip_suffix(denial)?
        .strip_suffix("': ")
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn macos_report(result: &KernelToolExecutionResult) -> Option<&'static str> {
    let out = workspace_failure(result, "macos")?;
    let shell = out["environment"]["shell"].as_str()?;
    if result.error.as_ref()?.code != "bash_exit_nonzero"
        || out["exitCode"].as_i64() != Some(128)
        || out["stdout"] != ""
        || out["cwd"] != "."
        || !shell.starts_with('/')
        || !shell.ends_with("/bash")
    {
        return None;
    }
    // A single literal Bash command. Do not interpret quoting, command lists,
    // Git options or PowerShell's optional exit-status propagation here.
    let command = out["command"].as_str()?;
    if command.len() > 1024 {
        return None;
    }
    let mut words = command.split([' ', '\t']).filter(|s| !s.is_empty());
    let (Some("git"), Some("update-ref"), Some(reference), Some(oid), None) = (
        words.next(),
        words.next(),
        words.next(),
        words.next(),
        words.next(),
    ) else {
        return None;
    };
    if !literal_tag_target(reference, oid) || oid.bytes().all(|b| b == b'0') {
        return None; // A null OID requests deletion rather than setting this tag.
    }
    let stderr = out["stderr"].as_str()?;
    let line = stderr.strip_suffix('\n').unwrap_or(stderr);
    let lock = reported_lock_path(line, reference, "Operation not permitted")?;
    // The producer launches in the canonical paths.workspace (logical cwd '.').
    // Compare its spelling, without inspecting the filesystem or resolving aliases.
    let parent = lock.strip_suffix(&format!("/.git/{reference}.lock"))?;
    let workspace = out["paths"]["workspace"].as_str()?;
    // Joining under '/' produces '/.git/...', not '//.git/...'.
    if parent != workspace.strip_suffix('/').unwrap_or(workspace) {
        return None;
    }
    let relative = workspace.strip_prefix('/')?;
    (relative.is_empty() || relative.split('/').all(|c| !matches!(c, "" | "." | "..")))
        .then_some("macos_git_tag_lock_reported")
}
