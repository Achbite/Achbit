//! Finish an admitted Host call. Keep its command result and archive in place; scratch
//! removal is neither a second execution nor proof of reaping/permission revocation.
use super::*;
use serde_json::json;

pub(super) fn finish(
    invocation_id: String,
    execution: KernelResult<KernelToolExecutionResult>,
    cleanup: std::io::Result<()>,
    trace: &Trace<'_>,
) -> KernelToolExecutionResult {
    let mut result = execution.unwrap_or_else(|error| {
        let (code, stage, message, details) = match error {
            KernelError::Structured {
                code,
                stage,
                message,
                details,
            } => (code, stage, message, details),
            other => (
                "tool_execution_failed",
                "execution",
                other.to_string(),
                Value::Null,
            ),
        };
        known_failure(
            invocation_id,
            json!({"stage":stage, "details":details}),
            code,
            message,
        )
    });
    let output = &mut result.output;
    output["executionScope"] = json!("host");
    let mut host = json!({"v":1, "tempCleanup":if cleanup.is_ok() { "removed" } else { "failed" }});
    host["commandOutcome"] = json!(match &trace.observed_exit {
        Some(exit) => {
            // The regular result already contains these fields. Also retain them if a
            // later reader/archive/tree operation returned an error instead of that result.
            if output.get("exitCode").is_none() {
                output["exitCode"] = json!(exit.code);
                output["timedOut"] = json!(exit.timed_out);
                output["durationMs"] = json!(exit.duration_ms);
            }
            if exit.cancelled {
                "cancelled"
            } else if exit.timed_out {
                "timedOut"
            } else if exit.code.is_some() {
                "exited"
            } else {
                "unknown"
            }
        }
        None => "unknown",
    });
    if trace.process_reaped == Some(true) {
        host["processReaped"] = json!(true);
    }
    if output["fullOutput"].is_object() {
        host["outputArchived"] = json!(true);
    }
    if let Err(error) = cleanup {
        if let Some(code) = error.raw_os_error() {
            host["cleanupOsError"] = json!(code);
        }
        if result.error.is_some() {
            host["secondaryError"] = json!({"code":"shell_cleanup_failed"});
        } else {
            result.error = Some(KernelToolExecutionFailure {
                code: "shell_cleanup_failed".into(),
                message: "Shell temporary directory cleanup failed.".into(),
            });
        }
        result.outcome = KernelToolExecutionOutcome::Failed;
    }
    if !output["details"].is_object() && !output["details"].is_null() {
        let original = output["details"].take();
        output["details"] = json!({"original":original});
    }
    output["details"]["host"] = host;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scratch_failure_preserves_command_error_exit_and_archive_without_nesting_the_result() {
        for (code, timed_out, cancelled, primary, outcome) in [
            (Some(0), false, false, None, "exited"),
            (
                Some(7),
                false,
                false,
                Some("powershell_exit_nonzero"),
                "exited",
            ),
            (None, true, false, Some("powershell_timed_out"), "timedOut"),
            (
                None,
                false,
                true,
                Some("tool_execution_cancelled"),
                "cancelled",
            ),
        ] {
            let output = json!({"stdout":"out", "stderr":"err", "fullOutput":{"stdout":{"bytes":3}},
                "exitCode":code, "timedOut":timed_out, "durationMs":4});
            let execution = match primary {
                Some(code) => known_failure("a".into(), output.clone(), code, "primary"),
                None => ok("a".into(), output.clone()),
            };
            let mut trace = Trace::native(false);
            trace.observe_exit(code, timed_out, cancelled, Duration::from_millis(1));
            trace.reaped();
            let result = finish(
                "a".into(),
                Ok(execution),
                Err(std::io::Error::from_raw_os_error(32)),
                &trace,
            );
            assert_eq!(result.outcome, KernelToolExecutionOutcome::Failed);
            let error = result.error.unwrap();
            assert_eq!(error.code, primary.unwrap_or("shell_cleanup_failed"));
            if primary.is_some() {
                assert_eq!(error.message, "primary");
            }
            for key in [
                "stdout",
                "stderr",
                "fullOutput",
                "exitCode",
                "timedOut",
                "durationMs",
            ] {
                assert_eq!(result.output[key], output[key]);
            }
            assert_eq!(result.output["executionScope"], "host");
            let details = &result.output["details"];
            assert!(details.get("executionResult").is_none() && details.get("sandbox").is_none());
            let host = &details["host"];
            assert_eq!(host["tempCleanup"], "failed");
            assert_eq!(host["commandOutcome"], outcome);
            assert_eq!(host["cleanupOsError"], 32);
            assert_eq!(host["processReaped"], true);
            assert_eq!(host["outputArchived"], true);
            assert_eq!(
                host["secondaryError"].get("code").and_then(Value::as_str),
                primary.map(|_| "shell_cleanup_failed")
            );
        }
    }

    #[test]
    fn post_wait_error_keeps_only_observed_facts_and_prelaunch_never_invents_exit() {
        let mut trace = Trace::native(false);
        let failed = |trace: &Trace<'_>| {
            finish(
                "a".into(),
                Err(KernelError::Structured {
                    code: "fixture_primary",
                    stage: "execution",
                    message: "primary".into(),
                    details: json!({"original":7}),
                }),
                Ok(()),
                trace,
            )
        };
        let before = failed(&trace);
        assert!(before.output.get("exitCode").is_none());
        assert_eq!(
            before.output["details"]["host"]["commandOutcome"],
            "unknown"
        );
        assert_eq!(before.output["details"]["original"], 7);
        trace.observe_exit(Some(7), false, false, Duration::from_millis(9));
        let after = failed(&trace);
        assert_eq!(after.output["exitCode"], 7);
        let facts = &after.output["details"]["host"];
        assert_eq!(facts["tempCleanup"], "removed");
        assert!(facts.get("processReaped").is_none() && facts.get("outputArchived").is_none());
    }
}
