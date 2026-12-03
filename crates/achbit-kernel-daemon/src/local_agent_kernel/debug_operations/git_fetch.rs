//! One internal Debug operation, never an Agent/Session catalog binding. Reuse the
//! Debug owner, one-shot decision, cancellation token, workspace lock and record store.
use super::*;
use crate::debug_git_fetch as fetch;
fn eligible(p: &LocalAgentPermissionPolicy) -> bool {
    p.network != PermissionMode::Deny
        && p.workspace_mutation != WorkspaceMutationMode::Plan
        && p.requested_plan.is_none()
        && p.file_scope.is_none()
        && p.constraints.allow_external_tools
}
fn problem(code: &str) -> Value {
    let message = match code {
        "git_fetch_fixture_not_registered" => "This Debug Host has no registered loopback TLS fixture.",
        "git_fetch_policy_denied" => "The current network, mutation or file policy does not permit this direct operation.",
        "git_fetch_remote_unsupported" => "Origin does not match the registered anonymous HTTPS repository.",
        "git_fetch_layout_unsupported" => "Requires a complete ordinary loose-ref repository, its own .git directory, and an existing origin tracking directory; linked/shared, packed and symbolic targets are unsupported.",
        "git_fetch_config_unsupported" => "The prototype cannot honor this repository configuration (including default remote reflogs or custom helpers).",
        "git_fetch_hooks_unsupported" => "The prototype does not run repository-defined hooks.",
        "git_fetch_target_changed" => "The repository, configuration or old tracking reference changed. Approval is stale; no retry was issued.",
        "git_fetch_non_fast_forward" => "The approved old commit is not an ancestor of the advertised branch tip.",
        "git_fetch_ref_locked" => "Another writer owns the tracking reference lock. Installed objects were not rolled back.",
        "git_fetch_https_failed" => "The registered TLS connection or response body could not be verified or read.",
        "git_fetch_transport_rejected" => "The response did not match the approved Git read service, peer, status or protocol.",
        "git_fetch_verify_failed" => "Offline verification of the complete Git object graph failed.",
        "git_fetch_cancelled" => "The operation was cancelled. Inspect the object and reference receipts for completed effects.",
        other => other,
    };
    json!({"code":code,"message":message})
}
impl LocalAgentKernel {
    pub(super) fn execute_debug_git_fetch(
        &self,
        op: &Arc<DebugOperation>,
        approval: Option<Value>,
    ) -> Result<(), LocalAgentKernelError> {
        let check = || -> fetch::Res<()> {
            if op.control.cancellation().is_cancelled() {
                return Err("git_fetch_cancelled");
            }
            let p = (op.owner.permission_reader)().map_err(|_| "git_fetch_policy_unavailable")?;
            eligible(&p).then_some(()).ok_or("git_fetch_policy_denied")
        };
        let finish = |code: &str| {
            self.debug_finish(
                op,
                match code {
                    "git_fetch_cancelled" => "cancelled",
                    "git_fetch_policy_denied" => "denied",
                    _ => "failed",
                },
                None,
                Some(problem(code)),
            )
        };
        if let Err(code) = check() {
            return finish(code);
        }
        let holder = op.fetch.as_ref().expect("Debug Git operation owner");
        if approval.is_none() {
            let plan = match fetch::prepare(
                &op.owner.workspace,
                op.input["branch"].as_str().unwrap_or(""),
            ) {
                Ok(p) => p,
                Err(e) => return finish(e),
            };
            let mut effect = plan.effect();
            effect["callId"] = json!(op.call_id);
            effect["attemptId"] = json!(op.attempt_id);
            effect["workspaceId"] = json!(op.owner.workspace_id);
            effect["service"] = json!("git-upload-pack");
            effect["writesFetchHead"] = json!(false);
            *holder.lock().map_err(|_| lock_error())? = Some(plan);
            let decision = random_id("debug-decision")?;
            *op.approval_started.lock().map_err(|_| lock_error())? = Some(Instant::now());
            let preview = json!({"workspace":op.owner.workspace, "remote":"origin", "url":effect["url"],
                "branch":op.input["branch"], "target":effect["target"], "oldOid":effect["oldOid"],
                "service":"git-upload-pack", "authorizationScope":"operation", "writesFetchHead":false});
            self.debug_update(op, |record| {
                record["preparedEffect"] = effect.clone();
                record["status"] = json!("approvalRequired");
                record["decision"] = json!({"decisionId":decision, "scope":"operation", "effect":effect,
                    "preview":preview, "requestedAt":crate::now_text(), "allowedDecisions":["allow","deny"]});
            })?;
            if op.control.cancellation().is_cancelled() {
                return finish("git_fetch_cancelled");
            }
            return Ok(());
        }
        let plan = holder
            .lock()
            .map_err(|_| lock_error())?
            .take()
            .ok_or_else(|| {
                failure(
                    "git_fetch_plan_missing",
                    "Frozen fetch plan no longer available",
                )
            })?;
        let _guard = self.file_mutations.acquire(
            &op.call_id,
            vec![op.owner.workspace.join(".git")],
            &op.control.cancellation(),
        )?;
        if let Err(e) = check().and_then(|_| plan.check()) {
            return finish(e);
        }
        let expected = op.record.lock().map_err(|_| lock_error())?["preparedEffect"].clone();
        if approval.as_ref() != Some(&expected) {
            return finish("git_fetch_target_changed");
        }
        if !op.control.start_execution() {
            return finish("git_fetch_cancelled");
        }
        self.debug_update(op, |r| {
            r["authority"] =
                json!({"decision":"allow","source":"debugOperationDecision","scope":"operation"});
            r["status"] = json!("executing");
            r["startedAt"] = json!(crate::now_text());
        })?;
        let mut result = fetch::execute(&plan, &check, &|facts| {
            self.debug_update(op, |r| r["output"] = facts.clone())
                .map(|_| ())
                .map_err(|_| "git_fetch_record_failed")
        });
        let cancelled = op.control.claim_outcome().is_some();
        let published = matches!(
            result.output["refUpdate"].as_str(),
            Some("created" | "fastForwarded" | "unchanged")
        );
        if cancelled {
            result.output["cancellationRequested"] = json!(true);
        }
        let uncertain = ["pack", "packIndex", "refUpdate"]
            .iter()
            .any(|k| result.output[*k] == "unknown");
        let status = if uncertain {
            "indeterminate"
        } else if result.error == Some("git_fetch_cancelled") && !published {
            "cancelled"
        } else if result.error.is_some() {
            "failed"
        } else {
            "completed"
        };
        drop(plan);
        drop(_guard);
        self.debug_finish(op, status, Some(result.output), result.error.map(problem))
    }
}
