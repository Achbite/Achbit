use super::super::is_normalized_logical_path;
use super::{
    ExecutionPlanStep, PendingPlanProjection, PlanOperation, PlanProjection, PlanReviewProjection,
    PlanWorkspaceRequest,
};
use std::collections::HashSet;

pub(super) fn valid_plan_projection(plan: &PlanProjection) -> bool {
    valid_plan_review(plan.review.as_ref())
        && valid_workspace_requests(&plan.workspace_requests)
        && !plan.plan_id.is_empty()
        && plan.revision > 0
        && !plan.run_id.is_empty()
        && !plan.call_id.is_empty()
        && !plan.title.is_empty()
        && !plan.summary.is_empty()
        && !plan.steps.is_empty()
        && matches!(
            plan.status.as_str(),
            "published"
                | "revisionRequested"
                | "confirmed"
                | "superseded"
                | "cancelled"
                | "invalidated"
        )
        && plan.sequence > 0
        && !plan.created_at.is_empty()
        && !plan.updated_at.is_empty()
        && valid_plan_body(&plan.steps, &plan.mutation_manifest)
}

pub(super) fn valid_pending_plan_projection(plan: &PendingPlanProjection) -> bool {
    valid_plan_review(plan.review.as_ref())
        && valid_workspace_requests(&plan.workspace_requests)
        && !plan.plan_id.is_empty()
        && plan.revision > 0
        && !plan.run_id.is_empty()
        && !plan.call_id.is_empty()
        && !plan.title.is_empty()
        && !plan.summary.is_empty()
        && plan.status == "published"
        && plan.response_mode == "confirmReviseOrCancel"
        && plan.decision_id.is_none()
        && plan.sequence > 0
        && !plan.created_at.is_empty()
        && !plan.updated_at.is_empty()
        && valid_plan_body(&plan.steps, &plan.mutation_manifest)
}

fn valid_plan_review(review: Option<&PlanReviewProjection>) -> bool {
    review.is_none_or(|review| {
        !review.provider_request_id.is_empty()
            && match review.status.as_str() {
                "reviewing" => {
                    review.decision.is_none() && review.reason.is_none() && review.error.is_none()
                }
                "completed" => {
                    matches!(review.decision.as_deref(), Some("allow" | "deny" | "ask"))
                        && review
                            .reason
                            .as_deref()
                            .is_some_and(|reason| !reason.trim().is_empty())
                }
                _ => false,
            }
    })
}

fn valid_workspace_requests(requests: &[PlanWorkspaceRequest]) -> bool {
    let mut ids = HashSet::new();
    requests.iter().all(|request| {
        !request.workspace_id.is_empty()
            && !request.root_path.is_empty()
            && ids.insert(&request.workspace_id)
    })
}

fn valid_plan_body(steps: &[ExecutionPlanStep], operations: &[PlanOperation]) -> bool {
    let mut step_ids = HashSet::new();
    !steps.is_empty()
        && steps.iter().all(|step| {
            !step.step_id.is_empty()
                && !step.title.is_empty()
                && !step.details.is_empty()
                && step_ids.insert(step.step_id.as_str())
                && step
                    .verification
                    .as_ref()
                    .is_none_or(|items| items.iter().all(|item| !item.trim().is_empty()))
        })
        && operations.iter().all(|operation| {
            !operation.workspace_id.is_empty()
                && match operation.operation.as_str() {
                    "fs.delete" => {
                        matches!(
                            operation.target_kind.as_deref(),
                            Some("file" | "directoryTree")
                        ) && operation
                            .target
                            .as_deref()
                            .is_some_and(|target| !target.is_empty())
                            && operation.command.is_none()
                            && operation.terminal.is_none()
                            && operation.writable_paths.is_none()
                    }
                    "fs.write" | "fs.edit" | "document.render" | "browser.capture" => {
                        operation
                            .target
                            .as_deref()
                            .is_some_and(|target| !target.is_empty())
                            && matches!(
                                operation.target_kind.as_deref(),
                                None | Some("file" | "directoryTree")
                            )
                            && operation.command.is_none()
                            && operation.terminal.is_none()
                            && operation.writable_paths.is_none()
                    }
                    "bash" | "powershell" => {
                        operation.target.is_none()
                            && operation.target_kind.is_none()
                            && operation
                                .command
                                .as_deref()
                                .is_none_or(|command| !command.is_empty())
                            && operation.writable_paths.as_ref().is_some_and(|paths| {
                                paths.iter().all(|target| {
                                    target.path != "."
                                        && is_normalized_logical_path(&target.path)
                                        && matches!(target.kind.as_str(), "file" | "directory")
                                })
                            })
                            && operation
                                .terminal
                                .as_ref()
                                .is_none_or(|terminal| terminal.stdin.len() <= 65_536)
                    }
                    _ => false,
                }
        })
}
