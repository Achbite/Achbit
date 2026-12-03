use super::*;
use crate::executors::KernelToolExecutionFailure;

const ROOT: &str = "/private/tmp/fixture/work tree";
const REF: &str = "refs/tags/t065-boundary";
const OID: &str = "0123456789abcdef0123456789abcdef01234567";
const PRIMARY: &str = "bash_exit_nonzero";
const REPORT: &str = "macos_git_tag_lock_reported";

fn command() -> String {
    format!("git update-ref {REF} {OID}")
}
fn message() -> String {
    format!("fatal: update_ref failed for ref '{REF}': cannot lock ref '{REF}': Unable to create '{ROOT}/.git/{REF}.lock': Operation not permitted\n")
}
fn failure() -> KernelToolExecutionResult {
    KernelToolExecutionResult {
        invocation_id: "tag-attempt".into(),
        outcome: KernelToolExecutionOutcome::Failed,
        output: json!({"environment":{"shell":"/bin/bash","os":"macos","executionTarget":{"kind":"native"}},
            "command":command(),"cwd":".","paths":{"workspace":ROOT},"executionScope":"workspace","terminal":false,
            "success":false,"exitCode":128,"timedOut":false,"truncated":false,"stdout":"","stderr":message()}),
        error: Some(KernelToolExecutionFailure {
            code: PRIMARY.into(),
            message: "original exit 128".into(),
        }),
    }
}
fn trace() -> Trace<'static> {
    let mut trace = Trace::selected("sandbox-exec", false);
    trace.actual_backend = Some("sandbox-exec");
    trace.launched();
    trace.reaped();
    trace
}
fn reason(mut trace: Trace<'_>, result: KernelToolExecutionResult) -> Value {
    trace.finish(Ok(result), Ok(())).unwrap().output["details"]["sandbox"]["reasonCode"].clone()
}

#[test]
fn exact_tag_lock_report_refines_only_the_reason() {
    let mut result = trace().finish(Ok(failure()), Ok(())).unwrap();
    let facts = result.output["details"]["sandbox"].clone();
    assert_eq!(facts["reasonCode"], REPORT);
    assert_eq!(facts["phase"], "run");
    assert_eq!(facts["operation"], "wait");
    assert_eq!(facts["commandStarted"], "unknown");
    assert_eq!(facts["processReaped"], true);
    assert_eq!(facts["tempCleanup"], "removed");
    assert!(facts.get("nativeError").is_none());
    assert!(!facts.to_string().contains(ROOT));
    result.output.as_object_mut().unwrap().remove("details");
    assert_eq!(result.output, failure().output);
    let error = result.error.unwrap();
    assert_eq!(error.code, PRIMARY);
    assert_eq!(error.message, "original exit 128");
    assert_eq!(result.outcome, KernelToolExecutionOutcome::Failed);
}

#[test]
fn command_and_complete_git_message_must_describe_the_same_local_lock() {
    for command in [
        "git branch --show-current".into(),
        format!("{}; exit $LASTEXITCODE", command()),
        format!("{} | cat", command()),
        format!("echo '{}'; exit 128", message()),
        command().replace("git ", "git.exe "),
        command().replace("git ", "git\n"),
        command().replace(REF, "refs/tags/other"),
        command().replace(REF, "refs/tags/$TAG"),
        command().replace(OID, "HEAD"),
        command().replace(OID, &"0".repeat(40)),
        format!("{}{}", " ".repeat(1024), command()),
    ] {
        let mut r = failure();
        r.output["command"] = json!(command);
        assert_eq!(reason(trace(), r), PRIMARY, "{command:?}");
    }
    for stderr in [
        message().replace(ROOT, "/other/work tree"),
        message().replace(ROOT, "."),
        message().replace(ROOT, &format!("{ROOT}/../work tree")),
        message().replace(
            "cannot lock ref 'refs/tags/t065-boundary'",
            "cannot lock ref 'refs/tags/another'",
        ),
        message().replace("boundary.lock", "boundary.lock.bak"),
        message().replace("Operation not permitted", "Permission denied"),
        "fatal: Unable to read current working directory: Permission denied".into(),
        format!("extra\n{}", message()),
        format!("{}\n", message()),
    ] {
        let mut r = failure();
        r.output["stderr"] = json!(stderr);
        assert_eq!(reason(trace(), r), PRIMARY, "{stderr:?}");
    }
    for root in [
        "relative/work tree",
        "/path/../work tree",
        &format!("/{}", "x".repeat(4096)),
    ] {
        let mut r = failure();
        r.output["paths"]["workspace"] = json!(root);
        r.output["stderr"] = json!(message().replace(ROOT, root));
        assert_eq!(reason(trace(), r), PRIMARY);
    }
}

#[test]
fn incomplete_or_different_execution_facts_keep_the_primary_reason() {
    for (pointer, value) in [
        ("/exitCode", json!(7)),
        ("/cwd", json!("subdir")),
        ("/paths/workspace", Value::Null),
        ("/executionScope", json!("host")),
        ("/environment/executionTarget/kind", json!("wsl")),
        ("/environment/os", json!("windows")),
        ("/environment/shell", json!("/bin/zsh")),
        ("/terminal", json!(true)),
        ("/timedOut", json!(true)),
        ("/truncated", json!(true)),
        ("/success", json!(true)),
        ("/stdout", json!(" \n")),
    ] {
        let mut r = failure();
        *r.output.pointer_mut(pointer).unwrap() = value;
        assert_eq!(reason(trace(), r), PRIMARY, "{pointer}");
    }
    let mut r = failure();
    r.outcome = KernelToolExecutionOutcome::Completed;
    r.error = None;
    assert!(reason(trace(), r).is_null());
    let mut r = failure();
    r.error.as_mut().unwrap().code = "tool_execution_cancelled".into();
    assert_eq!(reason(trace(), r), "tool_execution_cancelled");
    let mut t = trace();
    t.process_reaped = None;
    assert_eq!(reason(t, failure()), PRIMARY);
    let mut t = trace();
    t.at(Phase::Launch, "spawn");
    assert_eq!(reason(t, failure()), PRIMARY);
    let mut t = trace();
    t.selected_backend = "windows-lpac";
    assert_eq!(reason(t, failure()), PRIMARY);
    let mut t = trace();
    t.actual_backend = None;
    assert_eq!(reason(t, failure()), PRIMARY);
}
