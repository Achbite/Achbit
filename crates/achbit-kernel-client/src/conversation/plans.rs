mod validation;

use super::{ConversationError, RunProjection, SessionProjection};
use serde::Deserialize;
use std::collections::HashSet;
use validation::{valid_pending_plan_projection, valid_plan_projection};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanOperation {
    pub workspace_id: String,
    pub operation: String,
    pub target: Option<String>,
    pub target_kind: Option<String>,
    pub command: Option<String>,
    pub terminal: Option<PlanTerminalInput>,
    pub writable_paths: Option<Vec<PlanWritePath>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanWritePath {
    pub path: String,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanTerminalInput {
    pub stdin: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExecutionPlanStep {
    pub step_id: String,
    pub title: String,
    pub details: String,
    pub verification: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanProjection {
    pub review: Option<PlanReviewProjection>,
    #[serde(default)]
    pub workspace_requests: Vec<PlanWorkspaceRequest>,
    pub plan_id: String,
    pub revision: u64,
    pub run_id: String,
    pub call_id: String,
    pub title: String,
    pub summary: String,
    pub steps: Vec<ExecutionPlanStep>,
    pub mutation_manifest: Vec<PlanOperation>,
    pub status: String,
    pub decision_id: Option<String>,
    pub confirmation_source: Option<String>,
    pub sequence: u64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanRef {
    pub plan_id: String,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanWorkspaceRequest {
    pub workspace_id: String,
    pub root_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanReviewProjection {
    pub provider_request_id: String,
    pub status: String,
    pub decision: Option<String>,
    pub reason: Option<String>,
    pub error: Option<ConversationError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingPlanProjection {
    pub review: Option<PlanReviewProjection>,
    #[serde(default)]
    pub workspace_requests: Vec<PlanWorkspaceRequest>,
    pub plan_id: String,
    pub revision: u64,
    pub run_id: String,
    pub call_id: String,
    pub title: String,
    pub summary: String,
    pub steps: Vec<ExecutionPlanStep>,
    pub mutation_manifest: Vec<PlanOperation>,
    pub status: String,
    pub decision_id: Option<String>,
    pub confirmation_source: Option<String>,
    pub response_mode: String,
    pub sequence: u64,
    pub created_at: String,
    pub updated_at: String,
}

impl PendingPlanProjection {
    pub fn is_model_reviewing(&self, run: Option<&RunProjection>) -> bool {
        self.review
            .as_ref()
            .is_some_and(|review| review.status == "reviewing")
            && run.is_some_and(|run| run.status == "running")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TodoListProjection {
    pub run_id: String,
    pub revision: u64,
    pub items: Vec<TodoItem>,
    pub sequence: u64,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TodoItem {
    pub text: String,
    pub status: String,
}

impl SessionProjection {
    pub(super) fn validate_plans(&self) -> Result<(), String> {
        let mut plan_revisions = HashSet::new();
        if self.plans.iter().any(|plan| {
            !valid_plan_projection(plan)
                || !plan_revisions.insert((plan.plan_id.as_str(), plan.revision))
        }) {
            return Err("shared Session projection has an invalid plan".to_string());
        }
        if self.active_plan_ref.as_ref().is_some_and(|active| {
            active.plan_id.is_empty()
                || active.revision == 0
                || self.plans.iter().all(|plan| {
                    plan.plan_id != active.plan_id
                        || plan.revision != active.revision
                        || plan.status != "confirmed"
                })
        }) {
            return Err("shared Session projection has an invalid active plan".to_string());
        }
        if self.pending_plan.as_ref().is_some_and(|plan| {
            !valid_pending_plan_projection(plan)
                || self.plans.iter().all(|published| {
                    published.plan_id != plan.plan_id
                        || published.revision != plan.revision
                        || published.status != "published"
                })
        }) {
            return Err("shared Session projection has an invalid pending plan".to_string());
        }
        if self.todo_list.as_ref().is_some_and(|todo_list| {
            todo_list.run_id.is_empty()
                || todo_list.revision == 0
                || todo_list.sequence == 0
                || todo_list.sequence > self.revision
                || todo_list.updated_at.is_empty()
                || todo_list.items.iter().any(|item| {
                    item.text.trim().is_empty()
                        || !matches!(
                            item.status.as_str(),
                            "pending" | "inProgress" | "completed" | "blocked"
                        )
                })
        }) {
            return Err("shared Session projection has an invalid todo list".to_string());
        }
        Ok(())
    }
}
