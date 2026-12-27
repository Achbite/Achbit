use super::{RunProjection, SessionProjection, AUTHORIZATION_OPTIONS};
use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionOption {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionProjection {
    pub mode: Option<String>,
    pub status: String,
    pub response: Option<String>,
    pub interaction_id: String,
    pub run_id: String,
    pub call_id: String,
    pub kind: String,
    pub prompt: String,
    pub options: Option<Vec<InteractionOption>>,
    pub allow_freeform: bool,
    pub sequence: u64,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectOperation {
    pub tool_name: String,
    pub arguments: serde_json::Map<String, Value>,
    pub workspace_root: Option<String>,
    pub execution_scope: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectPreview {
    pub operation: Option<EffectOperation>,
    pub summary: String,
    pub effects: Vec<String>,
    pub logical_targets: Vec<String>,
    pub authorization_scope: Option<String>,
    pub authorization_context: Option<Value>,
    pub authorization_scopes: Option<Vec<String>>,
    pub file_access: Option<Value>,
    pub approval_reviewer: Option<String>,
    pub review_policy: Option<Value>,
    pub review: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShellAuthorizationProjection {
    pub authority_id: String,
    pub run_id: String,
    pub scope: String,
    pub summary: String,
    pub context: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalProjection {
    pub approval_id: String,
    pub run_id: String,
    pub call_id: String,
    pub preview: EffectPreview,
    pub sequence: u64,
    pub created_at: String,
}

impl ApprovalProjection {
    /// Only the review of this approval can hand it off; a sibling may already be waiting.
    pub fn is_model_reviewing(&self, run: Option<&RunProjection>) -> bool {
        run.is_some_and(|run| {
            run.approval_recovery.is_none()
                && run.run_id == self.run_id
                && matches!(run.status.as_str(), "running" | "waiting")
        }) && self.preview.approval_reviewer.as_deref() == Some("agent")
            && self
                .preview
                .review
                .as_ref()
                .and_then(|r| r["decision"].as_str())
                != Some("ask")
    }
}

impl SessionProjection {
    pub(super) fn validate_decisions(&self) -> Result<(), String> {
        if self
            .interactions
            .iter()
            .chain(self.pending_interaction.iter())
            .any(|interaction| {
                !matches!(interaction.kind.as_str(), "question" | "confirmation")
                    || !matches!(
                        interaction.status.as_str(),
                        "pending" | "answered" | "closed"
                    )
                    || interaction
                        .mode
                        .as_deref()
                        .is_some_and(|mode| !matches!(mode, "wait" | "continue"))
                    || interaction.interaction_id.is_empty()
                    || interaction.run_id.is_empty()
                    || interaction.call_id.is_empty()
            })
        {
            return Err("shared Session projection has an invalid interaction".to_string());
        }
        if self
            .pending_approval
            .iter()
            .chain(self.pending_approvals.iter().flatten())
            .any(|approval| {
                approval.approval_id.is_empty()
                    || approval.call_id.is_empty()
                    || approval.run_id.is_empty()
                    || approval.preview.summary.is_empty()
                    || approval
                        .preview
                        .authorization_scope
                        .as_deref()
                        .is_some_and(|scope| {
                            scope != "sessionBrowser"
                                && !AUTHORIZATION_OPTIONS
                                    .iter()
                                    .any(|(candidate, _)| *candidate == scope)
                        })
            })
        {
            return Err("shared Session projection has an invalid approval".to_string());
        }
        Ok(())
    }
}
