use super::*;
use crate::executors::KernelToolExecutionFailure;
use crate::workspace_sandbox::diagnostics::{Phase, Trace};
use achbit_kernel_abi::KernelError;
use serde_json::{json, Value};

const MSYS_STDERR: &str = r"      0 [main] bash (1234) X:\Git\bin\..\usr\bin\bash.exe: *** fatal error - NtCreateDirectoryObject(\BaseNamedObjects\msys-2.0S5-0123456789abcdef): 0xC0000022";

fn failed(
    code: &str,
    shell: &str,
    command: &str,
    exit: i64,
    stderr: &str,
) -> KernelToolExecutionResult {
    KernelToolExecutionResult {
        invocation_id: "fixture".into(),
        outcome: KernelToolExecutionOutcome::Failed,
        output: json!({"environment":{"shell":shell,"os":"windows","executionTarget":{"kind":"native"}},
            "executionScope":"workspace","command":command,"terminal":false,"stdout":"","stderr":stderr,
            "timedOut":false,"truncated":false,"success":false,"exitCode":exit}),
        error: Some(KernelToolExecutionFailure {
            code: code.into(),
            message: "original error".into(),
        }),
    }
}
fn cwd() -> KernelToolExecutionResult {
    failed(
        "powershell_exit_nonzero",
        r"C:\Tools\pwsh.exe",
        "git branch --show-current; exit $LASTEXITCODE",
        128,
        GIT_CWD_STDERR,
    )
}
fn msys() -> KernelToolExecutionResult {
    failed(
        "bash_exit_nonzero",
        r"X:\Git\bin\bash.exe",
        probe_command("bash"),
        MSYS_PROCESS_EXIT,
        MSYS_STDERR,
    )
}
fn traced(
    backend: &'static str,
    phase: Phase,
    result: KernelToolExecutionResult,
) -> KernelToolExecutionResult {
    let mut trace = Trace::selected(backend, false);
    trace.actual_backend = Some(backend);
    if matches!(phase, Phase::Run) {
        trace.launched();
        trace.reaped();
    } else {
        trace.at(phase, "prepare");
    }
    trace.finish(Ok(result), Ok(())).unwrap()
}

#[test]
fn direct_git_reads_refine_only_the_report_and_keep_original_error_facts() {
    for command in [
        "git branch --show-current; exit $LASTEXITCODE",
        "git rev-parse --show-toplevel; exit $LASTEXITCODE",
        "git.exe branch --show-current",
    ] {
        let mut r = cwd();
        r.output["command"] = json!(command);
        let r = traced("windows-lpac", Phase::Run, r);
        let d = &r.output["details"]["sandbox"];
        assert_eq!(r.outcome, KernelToolExecutionOutcome::Failed);
        assert_eq!(r.output["exitCode"], 128);
        assert_eq!(r.output["stderr"], GIT_CWD_STDERR);
        assert_eq!(r.error.unwrap().code, "powershell_exit_nonzero");
        assert_eq!(d["reasonCode"], CWD);
        assert_eq!(d["phase"], "run");
        assert_eq!(d["operation"], "wait");
        assert_eq!(d["commandStarted"], "unknown");
        assert_eq!(d["networkGranted"], false);
        assert!(d.get("nativeError").is_none());
    }
}

#[test]
fn tag_update_reports_a_cwd_error_not_a_denied_tag_write() {
    for oid in ["e".repeat(40), "F".repeat(64)] {
        let mut r = cwd();
        r.output["command"] = json!(format!(
            "git update-ref refs/tags/qa-1.2 {oid}; exit $LASTEXITCODE"
        ));
        let r = traced("windows-lpac", Phase::Run, r);
        let facts = &r.output["details"]["sandbox"];
        assert_eq!(facts["reasonCode"], CWD);
        assert_eq!(r.output["exitCode"], 128);
        assert_eq!(r.error.unwrap().code, "powershell_exit_nonzero");
        assert!(facts.get("blockedBy").is_none());
    }
    let oid = "f".repeat(40);
    for cmd in [
        format!("git update-ref refs/tags/tag {oid} | another"),
        format!("git update-ref refs/tags/tag {oid}; exit 128"),
        format!("git update-ref refs/tags/$env:TAG {oid}"),
        format!("git update-ref refs/tags/tag..name {oid}"),
        format!("git update-ref refs/heads/main {oid}"),
        format!("git update-ref refs/tags/temp.lock {oid}"),
        format!("git\nupdate-ref refs/tags/temp {oid}"),
        "git update-ref refs/tags/qa HEAD".to_owned(),
    ] {
        let mut r = cwd();
        r.output["command"] = json!(cmd);
        assert_eq!(report(&r), None, "{cmd}");
    }
    let mut r = cwd();
    r.output["command"] = json!(format!("git update-ref refs/tags/qa {oid}"));
    r.output["stderr"] = json!("fatal: cannot lock ref 'refs/tags/qa': Permission denied");
    assert_eq!(report(&r), None); // No observed cwd failure or proven ACL rule.
}

#[test]
fn tag_lock_report_requires_a_matching_ref_and_lock_not_just_permission_denied() {
    let reference = "refs/tags/qa";
    let message=format!("fatal: update_ref failed for ref '{reference}': cannot lock ref '{reference}': Unable to create 'X:/repo/.git/{reference}.lock': Permission denied");
    let mut r = cwd();
    r.output["command"] = json!(format!("git.exe update-ref {reference} {}", "F".repeat(40)));
    for (text, expected) in [
        (message.clone(), Some(TAG_LOCK)),
        (message.replace("X:/repo", r"X:\repo"), Some(TAG_LOCK)),
        (
            message.replace(".git/refs/tags/qa.lock", ".git/refs/tags/other.lock"),
            None,
        ),
        (message.replace("Permission denied", "File exists"), None),
        (format!("extra\n{message}"), None),
    ] {
        r.output["stderr"] = json!(text);
        assert_eq!(report(&r), expected);
    }
    r.output["stderr"] = json!(message);
    r.output["command"] = json!("git branch --show-current");
    assert_eq!(report(&r), None);
}

#[test]
fn not_an_access_or_ownership_classifier_and_not_a_shell_parser() {
    for error in [
        "",
        "Permission denied",
        "fatal: not a git repository",
        "fatal: detected dubious ownership in repository at 'fixture'",
        "schannel: SEC_E_SECPKG_NOT_FOUND",
        "fatal: cannot open '.git/FETCH_HEAD': Permission denied",
        "context\nfatal: Unable to read current working directory: Permission denied",
    ] {
        let mut r = cwd();
        r.output["stderr"] = json!(error);
        assert_eq!(report(&r), None, "{error}");
    }
    for cmd in ["exit 128", "git fetch", "git --version", "Write-Error 'fatal: Unable to read current working directory: Permission denied'; exit 128", "git branch --show-current | other", "git branch --show-current; Write-Error fixture; exit 128", "git branch --show-current; exit 128"] {
        let mut r = cwd(); r.output["command"] = json!(cmd); assert_eq!(report(&r),None,"{cmd}");
    }
    for (field, v) in [
        ("exitCode", json!(7)),
        ("exitCode", Value::Null),
        ("executionScope", json!("host")),
        ("success", json!(true)),
        ("stdout", json!("ordinary output")),
        ("timedOut", json!(true)),
        ("terminal", json!(true)),
        ("truncated", json!(true)),
    ] {
        let mut r = cwd();
        r.output[field] = v;
        assert_eq!(report(&r), None, "{field}");
    }
    let mut r = cwd();
    r.output["environment"]["executionTarget"]["kind"] = json!("wsl");
    assert_eq!(report(&r), None);
    for primary in [
        "tool_execution_cancelled",
        "powershell_timed_out",
        "workspace_shell_write_scope_protected",
        "shell_cleanup_failed",
        "powershell_workspace_sandbox_unavailable",
    ] {
        let mut r = cwd();
        r.error.as_mut().unwrap().code = primary.into();
        assert_eq!(report(&r), None);
    }
    for (backend, phase) in [
        ("sandbox-exec", Phase::Run),
        ("windows-lpac", Phase::Policy),
        ("windows-lpac", Phase::Launch),
        ("windows-lpac", Phase::Cleanup),
    ] {
        assert_eq!(
            traced(backend, phase, cwd()).output["details"]["sandbox"]["reasonCode"],
            "powershell_exit_nonzero"
        );
    }
}

#[test]
fn reported_msys_status_is_not_the_process_exit_or_an_os_launch_error() {
    let r = traced("windows-lpac", Phase::Run, msys());
    assert_eq!(r.output["exitCode"], MSYS_PROCESS_EXIT);
    let facts = &r.output["details"]["sandbox"];
    assert_eq!(facts["reasonCode"], MSYS);
    assert_eq!(facts["commandStarted"], "unknown");
    assert!(facts.get("nativeError").is_none());
    assert!(!facts.to_string().contains("BaseNamedObjects"));
    assert!(verify_probe(&msys())
        .unwrap_err()
        .contains("MSYS reported NtCreateDirectoryObject: 0xC0000022"));
    for (field, v) in [
        ("exitCode", json!(1)),
        ("exitCode", json!(7)),
        ("stderr", json!("0xC0000022")),
        ("stderr", json!(format!("error:\n{MSYS_STDERR}"))),
        (
            "stderr",
            json!(MSYS_STDERR.replace("0xC0000022", "0xC0000001")),
        ),
        ("stdout", json!(PROBE_MARKER)),
        ("terminal", json!(true)),
    ] {
        let mut r = msys();
        r.output[field] = v;
        assert_eq!(report(&r), None, "{field}");
    }
    let mut r = msys();
    r.output["environment"]["shell"] = json!(r"C:\pwsh.exe");
    assert_eq!(report(&r), None);
    let mut trace = Trace::selected("windows-lpac", false);
    trace.actual_backend = Some("windows-lpac");
    trace.at(Phase::Launch, "spawn");
    trace.os_error("win32", Some(2));
    let Err(KernelError::Structured { details, .. }) =
        trace.finish(Err(KernelError::Other("fixture".into())), Ok(()))
    else {
        panic!()
    };
    assert_eq!(details["sandbox"]["phase"], "launch");
    assert_eq!(
        details["sandbox"]["nativeError"],
        json!({"domain":"win32","code":2})
    );
    assert_ne!(details["sandbox"]["reasonCode"], MSYS);
    assert!(details.get("exitCode").is_none());
}

#[test]
fn only_a_successful_fixed_startup_script_can_confirm_the_sample() {
    for tool in ["bash", "powershell"] {
        assert!(probe_command(tool).contains(PROBE_MARKER));
    }
    let mut r = msys();
    r.outcome = KernelToolExecutionOutcome::Completed;
    r.error = None;
    r.output["exitCode"] = json!(0);
    r.output["success"] = json!(true);
    r.output["stderr"] = json!("");
    for stdout in [
        "",
        "unrelated",
        "not-achbit-workspace-shell-started",
        "fixture\nachbit-workspace-shell-started",
    ] {
        r.output["stdout"] = json!(stdout);
        assert!(verify_probe(&r).is_err());
    }
    r.output["stdout"] = json!(format!("{PROBE_MARKER}\r\n"));
    verify_probe(&r).unwrap();
    r.output["truncated"] = json!(true);
    assert!(verify_probe(&r).is_err());
    let mut r = msys();
    r.output["stdout"] = json!(PROBE_MARKER);
    assert!(verify_probe(&r).is_err());
}
