//! Invocation-local evidence, not an authorization or a second execution record.
use crate::executors::{KernelToolExecutionOutcome, KernelToolExecutionResult};
use achbit_kernel_abi::{KernelError, KernelResult};
use serde::Serialize;
use serde_json::{json, Value};

#[cfg(test)]
mod macos_tests;
#[cfg(any(windows, target_os = "macos", test))]
mod program;
#[cfg(any(windows, test))]
pub(crate) mod windows_program;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Phase {
    Resolve,
    Policy,
    Launch,
    Run,
    Cleanup,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Trace<'a> {
    v: u8,
    selected_backend: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    actual_backend: Option<&'a str>,
    phase: Phase,
    operation: &'static str,
    command_started: &'static str,
    network_granted: bool,
    #[cfg(all(windows, feature = "windows-mxc"))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) mxc_probe: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    native_error: Option<NativeError>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) process_reaped: Option<bool>,
    // A later process-tree/output error must not erase an already observed outer exit.
    // Never serialize these Host facts as a workspace backend diagnostic.
    #[serde(skip)]
    pub(crate) observed_exit: Option<ObservedExit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_archived: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temp_cleanup: Option<&'static str>,
}

pub(crate) struct ObservedExit {
    pub code: Option<i32>,
    pub timed_out: bool,
    pub cancelled: bool,
    pub duration_ms: u64,
}

#[derive(Serialize)]
struct NativeError {
    domain: &'static str,
    code: i32,
}

impl<'a> Trace<'a> {
    pub(crate) fn selected(id: &'a str, network: bool) -> Self {
        Self {
            v: 1,
            selected_backend: if !id.is_empty()
                && id.len() <= 96
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            {
                id
            } else {
                "unrecognized"
            },
            actual_backend: None,
            phase: Phase::Resolve,
            operation: "resolveBackend",
            command_started: "no",
            network_granted: network,
            #[cfg(all(windows, feature = "windows-mxc"))]
            mxc_probe: None,
            native_error: None,
            process_reaped: None,
            observed_exit: None,
            output_archived: None,
            temp_cleanup: None,
        }
    }
    pub(crate) fn native(network: bool) -> Self {
        Self::prepared(super::native_backend_id(), network)
    }
    pub(crate) fn prepared(id: &'a str, network: bool) -> Self {
        let mut trace = Self::selected(id, network);
        if id == super::native_backend_id() {
            trace.actual_backend = Some(id);
        }
        trace.at(Phase::Launch, "prepare");
        trace
    }
    pub(crate) fn at(&mut self, phase: Phase, operation: &'static str) {
        self.phase = phase;
        self.operation = operation;
    }
    /// Creation of sandbox-exec, or even resumption of the LPAC interpreter, is
    /// not a handshake from the user's script. Output/exit status is not one either.
    pub(crate) fn launched(&mut self) {
        self.actual_backend = Some(self.selected_backend);
        self.at(Phase::Run, "wait");
        self.command_started = "unknown";
    }
    pub(crate) fn observe_exit(
        &mut self,
        code: Option<i32>,
        timed_out: bool,
        cancelled: bool,
        elapsed: std::time::Duration,
    ) {
        self.observed_exit = Some(ObservedExit {
            code: code.filter(|_| !timed_out && !cancelled),
            timed_out,
            cancelled,
            duration_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
        });
    }
    pub(crate) fn reaped(&mut self) {
        self.process_reaped = Some(true);
    }
    pub(crate) fn os_error(&mut self, domain: &'static str, code: Option<i32>) {
        self.native_error = code.map(|code| NativeError { domain, code });
    }
    fn value(&self, reason: Option<&str>) -> Value {
        let mut value = json!(self);
        if let Some(code) = reason {
            value["reasonCode"] = json!(code);
        }
        value
    }
    pub(crate) fn error(&self, error: KernelError) -> KernelError {
        let (code, stage, message, mut details) = match error {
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
        if !details.is_object() {
            details = if details.is_null() {
                json!({})
            } else {
                json!({"original": details})
            };
        }
        details["sandbox"] = self.value(Some(code));
        KernelError::Structured {
            code,
            stage,
            message,
            details,
        }
    }
    pub(crate) fn record_temp_cleanup(&mut self, cleanup: &KernelResult<()>) {
        self.temp_cleanup = Some(if cleanup.is_ok() { "removed" } else { "failed" });
    }

    /// Scratch cleanup is independent of execution, retained output and persistent Windows ACLs.
    pub(crate) fn finish(
        &mut self,
        result: KernelResult<KernelToolExecutionResult>,
        cleanup: KernelResult<()>,
    ) -> KernelResult<KernelToolExecutionResult> {
        self.record_temp_cleanup(&cleanup);
        let mut result = match result {
            Err(primary) => {
                return crate::executors::combine_shell_results(Err(self.error(primary)), cleanup)
                    .map(|(value, ())| value)
            }
            Ok(value) => value,
        };
        // Only the archive owner emits fullOutput, after finishing the streams.
        if result.output["fullOutput"].is_object() {
            self.output_archived = Some(true);
        }
        if let Err(error) = cleanup {
            let failure = result.error.get_or_insert_with(|| {
                self.at(Phase::Cleanup, "scratch");
                crate::executors::KernelToolExecutionFailure {
                    code: "shell_cleanup_failed".into(),
                    message: "Shell finished".into(),
                }
            });
            failure
                .message
                .push_str(&format!("; scratch cleanup failed: {error}"));
            result.outcome = KernelToolExecutionOutcome::Failed;
        }
        let reason = result.error.as_ref().map(|e| e.code.as_str());
        // The primary tool error (including nonzero exit) remains untouched. Refine
        // only the diagnostic reason, not the observed wait phase or native OS error.
        #[cfg(any(windows, target_os = "macos", test))]
        let reason = if self.actual_backend == Some(self.selected_backend)
            && matches!(self.phase, Phase::Run)
            && self.operation == "wait"
            && self.command_started == "unknown"
            && self.process_reaped == Some(true)
        {
            match self.selected_backend {
                #[cfg(any(windows, test))]
                "windows-lpac" | "windows-mxc" => windows_program::report(&result),
                #[cfg(any(target_os = "macos", test))]
                "sandbox-exec" => program::macos_report(&result),
                _ => None,
            }
            .or(reason)
        } else {
            reason
        };
        result.output["details"]["sandbox"] = self.value(reason);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::executors::KernelToolExecutionFailure;

    #[test]
    fn policy_refusal_preserves_primary_and_secondary_facts_without_an_exit_status() {
        let mut trace = Trace::native(false);
        trace.at(Phase::Policy, "writeScope");
        let primary = KernelError::Structured {
            code: "workspace_shell_write_scope_protected",
            stage: "execution",
            message: "protected".into(),
            details: json!({"original": 7}),
        };
        let error = trace
            .finish(
                Err(primary),
                Err(KernelError::Other("fixture cleanup".into())),
            )
            .unwrap_err();
        let KernelError::Structured {
            code,
            details,
            message,
            ..
        } = error
        else {
            panic!("lost policy error")
        };
        assert_eq!(code, "workspace_shell_write_scope_protected");
        assert_eq!(details["original"], 7);
        assert!(message.contains("fixture cleanup"));
        assert_eq!(details["sandbox"]["commandStarted"], "no");
        assert_eq!(details["sandbox"]["tempCleanup"], "failed");
        assert!(details.get("exitCode").is_none());
        assert!(details["sandbox"].get("processReaped").is_none());
    }

    #[test]
    fn scratch_failure_never_discards_nonzero_exit_or_completed_output() {
        let mut trace = Trace::native(true);
        trace.launched();
        trace.reaped();
        let result = KernelToolExecutionResult {
            invocation_id: "attempt".into(),
            outcome: KernelToolExecutionOutcome::Failed,
            error: Some(KernelToolExecutionFailure {
                code: "bash_exit_nonzero".into(),
                message: "exit 7".into(),
            }),
            output: json!({"exitCode":7,"stdout":"written","fullOutput":{"stdout":{"bytes":7}}}),
        };
        let result = trace
            .finish(Ok(result), Err(KernelError::Other("scratch".into())))
            .unwrap();
        assert_eq!(result.error.unwrap().code, "bash_exit_nonzero");
        assert_eq!(result.output["exitCode"], 7);
        assert_eq!(result.output["stdout"], "written");
        let facts = &result.output["details"]["sandbox"];
        assert_eq!(facts["phase"], "run");
        assert_eq!(facts["commandStarted"], "unknown");
        assert_eq!(facts["processReaped"], true);
        assert_eq!(facts["outputArchived"], true);
        assert_eq!(facts["tempCleanup"], "failed");
    }
}
