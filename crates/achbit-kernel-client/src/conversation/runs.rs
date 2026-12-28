use super::{CollaborationRole, PlanRef, SessionProjection, WorkspaceBindingDisplay};
use serde::Deserialize;
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ApprovalRecovery {
    Reassess,
    Stop,
    Retry,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunProjection {
    pub approval_recovery: Option<ApprovalRecovery>,
    pub mode: Option<String>,
    pub collaboration_role: Option<CollaborationRole>,
    pub run_id: String,
    pub host_binding: Option<HostWindowBinding>,
    pub profile_id: String,
    #[serde(default)]
    pub file_input_media_types: Vec<String>,
    pub reasoning_effort: Option<String>,
    pub thinking: Option<String>,
    pub waiting_reason: Option<String>,
    pub workspace_bindings: Vec<WorkspaceBindingDisplay>,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostWindowBinding {
    pub host_instance_id: String,
    pub window_label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionModelSettings {
    pub profile_id: String,
    pub reasoning_effort_override: Option<String>,
}

fn is_reasoning_effort(value: &str) -> bool {
    matches!(value, "low" | "medium" | "high" | "xhigh" | "max")
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationError {
    pub code: String,
    pub message: String,
    pub diagnostics: Option<ErrorDiagnostics>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ErrorDiagnostics {
    pub source: String,
    pub phase: String,
    pub category: String,
    pub retryable: bool,
    pub causes: Vec<DiagnosticCause>,
    pub is_connect: Option<bool>,
    pub is_timeout: Option<bool>,
    pub is_body: Option<bool>,
    pub stop_reason: Option<String>,
    pub archive_path: Option<String>,
    pub provider_error: Option<ProviderErrorDetails>,
    #[serde(default)]
    pub secondary: Vec<DiagnosticSecondary>,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderErrorDetails {
    pub code: Option<String>,
    pub r#type: Option<String>,
    pub status: Option<String>,
    pub http_status: Option<u16>,
    pub retry_directive: Option<String>,
    pub retry_at: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiagnosticCause {
    pub message: String,
    pub kind: Option<String>,
    pub os_code: Option<i64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiagnosticSecondary {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderAttemptProjection {
    pub provider_request_id: String,
    pub provider_attempt_id: String,
    pub attempt: u8,
    pub purpose: String,
    pub phase: String,
    pub run_id: String,
    pub updated_at: String,
    pub error: Option<ConversationError>,
    pub retry_at: Option<String>,
    pub timing: Option<ProviderAttemptTiming>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderAttemptTiming {
    pub clock_domain: String,
    pub started_at: String,
    pub completed_at: Option<String>,
    pub duration_ms: Option<f64>,
    pub text_segments: Option<Vec<ProviderTextSegmentTiming>>,
    pub first_content_at: Option<String>,
    pub first_content_ms: Option<f64>,
    pub first_content_kind: Option<String>,
    pub first_text_at: Option<String>,
    pub first_text_ms: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderTextSegmentTiming {
    pub output_item_id: String,
    pub output_index: Option<u64>,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub duration_ms: Option<f64>,
    pub characters: u64,
    pub outcome: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunTimingProjection {
    pub run_id: String,
    pub clock_domain: String,
    pub accepted_at: String,
    pub started_at: Option<String>,
    pub first_response_at: Option<String>,
    pub first_response_kind: Option<String>,
    pub first_response_ms: Option<f64>,
    pub first_text_at: Option<String>,
    pub first_text_ms: Option<f64>,
    pub settled_at: Option<String>,
    pub total_ms: Option<f64>,
    pub response_elapsed_ms: Option<f64>,
    pub coverage: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunFailureSnapshot {
    pub revision: u64,
    pub phase: String,
    pub error: ConversationError,
    pub provider_request_id: Option<String>,
    pub provider_attempt_ids: Vec<String>,
    pub last_message_id: Option<String>,
    pub tool_record_ids: Vec<String>,
    pub pending_call_ids: Vec<String>,
    pub queued_message_ids: Vec<String>,
    pub plan_ref: Option<PlanRef>,
}

pub fn is_terminal_run_status(status: &str) -> bool {
    matches!(
        status,
        "completed" | "failed" | "cancelled" | "indeterminate" | "releaseFailed"
    )
}

/// An explicit cancel retries the original settlement after a failed release.
/// Observers still stop waiting and report that failure.
pub fn can_cancel_run(status: &str) -> bool {
    matches!(
        status,
        "running" | "waiting" | "releasing" | "releaseFailed"
    )
}

fn is_run_status(status: &str) -> bool {
    is_terminal_run_status(status) || can_cancel_run(status)
}

fn invalid_durations(values: &[Option<f64>]) -> bool {
    values
        .iter()
        .flatten()
        .any(|value| !value.is_finite() || *value < 0.0)
}

impl SessionProjection {
    pub(super) fn validate_provider_attempts(&self) -> Result<(), String> {
        if self.provider_attempts.iter().any(|attempt| {
            attempt.attempt == 0
                || !matches!(
                    attempt.purpose.as_str(),
                    "agent" | "contextCompaction" | "approvalReview"
                )
                || !matches!(
                    attempt.phase.as_str(),
                    "started" | "completed" | "failed" | "retryWaiting"
                )
                || matches!(attempt.phase.as_str(), "failed" | "retryWaiting")
                    != attempt.error.is_some()
                || (attempt.phase == "retryWaiting") != attempt.retry_at.is_some()
                || attempt.timing.as_ref().is_some_and(|timing| {
                    timing.clock_domain.is_empty()
                        || timing.started_at.is_empty()
                        || invalid_durations(&[
                            timing.duration_ms,
                            timing.first_content_ms,
                            timing.first_text_ms,
                        ])
                        || timing
                            .first_content_kind
                            .as_deref()
                            .is_some_and(|kind| !matches!(kind, "text" | "tool" | "reasoning"))
                        || timing.text_segments.iter().flatten().any(|segment| {
                            segment.output_item_id.is_empty()
                                || segment.started_at.is_empty()
                                || invalid_durations(&[segment.duration_ms])
                                || segment.outcome.as_deref().is_some_and(|outcome| {
                                    !matches!(outcome, "completed" | "interrupted")
                                })
                        })
                })
        }) {
            return Err("shared Provider attempt projection is invalid".into());
        }
        Ok(())
    }

    pub(super) fn validate_run_timings(&self) -> Result<(), String> {
        if self.run_timings.iter().any(|timing| {
            timing.run_id.is_empty()
                || timing.clock_domain.is_empty()
                || timing.accepted_at.is_empty()
                || !matches!(timing.coverage.as_str(), "complete" | "partial")
                || timing
                    .first_response_kind
                    .as_deref()
                    .is_some_and(|kind| !matches!(kind, "text" | "tool"))
                || invalid_durations(&[
                    timing.first_response_ms,
                    timing.first_text_ms,
                    timing.total_ms,
                    timing.response_elapsed_ms,
                ])
        }) {
            return Err("shared run timing projection is invalid".into());
        }
        Ok(())
    }

    pub(super) fn validate_run(&self) -> Result<(), String> {
        if self.run.as_ref().is_some_and(|run| {
            let mut run_workspace_ids = HashSet::new();
            run.profile_id.is_empty()
                || run
                    .reasoning_effort
                    .as_deref()
                    .is_some_and(|effort| !is_reasoning_effort(effort))
                || run
                    .thinking
                    .as_deref()
                    .is_some_and(|thinking| !matches!(thinking, "enabled" | "disabled"))
                || !is_run_status(&run.status)
                || run.workspace_bindings.iter().any(|binding| {
                    binding.workspace_id.is_empty()
                        || binding.display_name.is_empty()
                        || !run_workspace_ids.insert(binding.workspace_id.as_str())
                })
        }) {
            return Err("shared Session projection has an invalid run status".to_string());
        }
        if self
            .mode
            .as_deref()
            .is_some_and(|mode| !matches!(mode, "minimal" | "full"))
            || self
                .run
                .as_ref()
                .and_then(|run| run.mode.as_deref())
                .is_some_and(|mode| !matches!(mode, "minimal" | "full"))
        {
            return Err("shared Session projection has an invalid mode".into());
        }
        if self.model_settings.as_ref().is_some_and(|settings| {
            settings.profile_id.is_empty()
                || settings
                    .reasoning_effort_override
                    .as_deref()
                    .is_some_and(|effort| !is_reasoning_effort(effort))
        }) {
            return Err("shared Session projection has invalid model settings".to_string());
        }
        if self.run.as_ref().is_some_and(|run| {
            run.waiting_reason
                .as_deref()
                .is_some_and(|reason| !matches!(reason, "approval" | "userInput" | "plan"))
                || (run.waiting_reason.is_some() && run.status != "waiting")
        }) {
            return Err("shared Session projection has an invalid waiting reason".to_string());
        }
        Ok(())
    }
}
