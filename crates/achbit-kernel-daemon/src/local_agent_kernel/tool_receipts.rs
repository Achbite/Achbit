use super::*;

fn effect_names(scope: PreparedEffectScope) -> Vec<&'static str> {
    match scope {
        PreparedEffectScope::LocalRead => vec!["localRead"],
        PreparedEffectScope::WorkspaceRead => vec!["workspaceRead"],
        PreparedEffectScope::WorkspaceMutation => vec!["workspaceMutation"],
        PreparedEffectScope::Process => vec!["process"],
        PreparedEffectScope::Network => vec!["network"],
        PreparedEffectScope::External => vec!["external"],
    }
}

pub(super) fn process_effect_names(prepared: &PreparedEffect) -> Vec<&'static str> {
    if prepared.binding.is_browser_service() && prepared.is_host_process() {
        return vec!["process", "external"];
    }
    if prepared.scope != PreparedEffectScope::Process {
        return effect_names(prepared.scope);
    }
    let mut effects = vec!["process"];
    if prepared.process_workspace_mode.as_deref() == Some("write") {
        effects.push("workspaceMutation");
    }
    if prepared.process_execution_scope.as_deref() == Some("host") {
        effects.push("external");
    }
    effects
}

pub(super) fn effect_summary(
    tool_name: &str,
    targets: &[String],
    canonical_arguments: &Value,
) -> String {
    if is_shell_tool(tool_name) {
        let command = canonical_arguments
            .get("command")
            .and_then(Value::as_str)
            .expect("canonical bash arguments include command");
        return format!("Run {tool_name}: {command}");
    }
    if tool_name == "browser.service" && canonical_arguments["action"] == "start" {
        return format!(
            "Start service: {} {} in {}",
            canonical_arguments["command"],
            canonical_arguments["args"],
            canonical_arguments["directory"]
        );
    }
    if targets.is_empty() {
        format!("Run {tool_name}")
    } else {
        format!("Run {tool_name}: {}", targets.join(", "))
    }
}

pub(super) fn tool_record_from_execution_result(
    request: &LocalToolExecutionRequest,
    prepared: &PreparedEffect,
    authority: Value,
    started_at: &str,
    completed_at: &str,
    result: KernelToolExecutionResult,
) -> Result<Value, LocalAgentKernelError> {
    match result.outcome {
        KernelToolExecutionOutcome::Completed => {
            if result.error.is_some() {
                return Err(LocalAgentKernelError::new(
                    "tool_execution_result_invalid",
                    "Completed Kernel result cannot include a failure.",
                ));
            }
            tool_record(
                request,
                prepared,
                authority,
                started_at,
                completed_at,
                "completed",
                Some(result.output),
                None,
            )
        }
        KernelToolExecutionOutcome::Failed => {
            let error = result.error.ok_or_else(|| {
                LocalAgentKernelError::new(
                    "tool_execution_result_invalid",
                    "Failed Kernel result is missing a failure.",
                )
            })?;
            tool_record(
                request,
                prepared,
                authority,
                started_at,
                completed_at,
                if prepared.is_github_write() && error.code == "github_write_unconfirmed" {
                    "indeterminate"
                } else {
                    "failed"
                },
                Some(result.output),
                Some(json!({
                    "code": error.code,
                    "message": error.message,
                })),
            )
        }
    }
}

pub(super) fn tool_record(
    request: &LocalToolExecutionRequest,
    prepared: &PreparedEffect,
    authority: Value,
    started_at: &str,
    completed_at: &str,
    outcome: &str,
    output: Option<Value>,
    error: Option<Value>,
) -> Result<Value, LocalAgentKernelError> {
    let mut record = json!({
        "recordId": random_id("record")?,
        "sessionId": request.session_id,
        "runId": request.run_id,
        "extensionGenerationRef": request.extension_generation_ref,
        "kernelCatalogSnapshotRef": request.kernel_catalog_snapshot_ref,
        "toolBindingRef": request.tool_binding_ref,
        "callId": request.call_id,
        "attemptId": request.attempt_id,
        "toolName": request.tool_name,
        "input": request.input,
        "preparedEffect": prepared.projection(request),
        "authority": authority,
        "startedAt": started_at,
        "completedAt": completed_at,
        "outcome": outcome,
    });
    if let Some(output) = output {
        record["output"] = output;
    }
    if let Some(error) = error {
        record["error"] = error;
    }
    Ok(record)
}

pub(super) fn input_rejection(
    request: &LocalToolExecutionRequest,
    error: LocalAgentKernelError,
) -> Value {
    json!({
        "sessionId": request.session_id,
        "runId": request.run_id,
        "extensionGenerationRef": request.extension_generation_ref,
        "kernelCatalogSnapshotRef": request.kernel_catalog_snapshot_ref,
        "toolBindingRef": request.tool_binding_ref,
        "callId": request.call_id,
        "attemptId": request.attempt_id,
        "toolName": request.tool_name,
        "input": request.input,
        "rejectedAt": crate::now_text(),
        "error": { "code": error.code, "message": error.message, "issues": error.input_issues }
    })
}

pub(super) fn input_rejection_reply(
    request: &LocalToolExecutionRequest,
    error: LocalAgentKernelError,
) -> Value {
    json!({
        "schemaVersion": KERNEL_REPLY_VERSION,
        "type": "tool.execution",
        "requestId": request.request_id,
        "callId": request.call_id,
        "status": "inputRejected",
        "rejection": input_rejection(request, error),
    })
}

/// Only the pinned first-party reader and pre-write identity probe may request a
/// connection. The CLI has exited; Session owns its normal per-call wait, not a
/// long-lived tool process. An ambiguous or dispatched mutation never enters here.
pub(super) fn github_connection_reply(
    kernel: &LocalAgentKernel,
    request: &LocalToolExecutionRequest,
    prepared: &PreparedEffect,
    code: &str,
) -> Result<Option<Value>, LocalAgentKernelError> {
    if prepared.binding.provider_ref() != "tool-provider:first-party:github"
        || prepared.source_binding.is_some()
        || !matches!(
            code,
            "github_auth_required" | "github_code_search_auth_required"
        )
    {
        return Ok(None);
    }
    let mut preview = prepared.preview(&prepared.operation);
    if let Some(grant) = &request.non_workspace_authority {
        if kernel
            .journal
            .github_connection_decided(&request.session_id, &grant.authority_id)?
        {
            return Ok(None);
        }
        preview["revalidation"] =
            json!({"authorityId":grant.authority_id,"reason":"githubAuthentication"});
    }
    if let Some(object) = preview.as_object_mut() {
        object.remove("authorizationScope");
        object.remove("authorizationScopes");
    }
    preview["approvalReviewer"] = json!("user");
    preview["reviewPolicy"] = json!({"subject":prepared.review_policy().0,"mode":"ask","reviewGrant":"thisCallOnly", "githubConnection":true,"cause":code});
    preview["summary"] = json!(format!("Connect GitHub in Settings or run `achbit-cli plugins github login` on the connected Host, then allow this call once. {}",preview["summary"].as_str().unwrap_or_default()));
    Ok(Some(
        json!({"schemaVersion":KERNEL_REPLY_VERSION,"type":"tool.execution","requestId":request.request_id,
        "callId":request.call_id,"status":"approvalRequired","approvalId":random_id("approval")?,"preview":preview}),
    ))
}

pub(super) fn approval_reply(
    kernel: &LocalAgentKernel,
    request: &LocalToolExecutionRequest,
    prepared: &PreparedEffect,
) -> Result<Value, LocalAgentKernelError> {
    let mut preview = prepared.preview(&prepared.operation);
    if let Some(authority) = &request.non_workspace_authority {
        let reason = kernel
            .call_authority_invalidation(request, prepared)?
            .ok_or_else(|| {
                LocalAgentKernelError::new(
                    "approval_no_progress",
                    "Approval requested again for an operation with a valid grant. The operation was not reviewed or executed again.",
                )
            })?;
        preview["revalidation"] = json!({"authorityId":authority.authority_id,"reason":reason});
    }
    let (subject, mode) = prepared.review_policy();
    preview["reviewPolicy"] = json!({"subject":subject,"mode":mode,
        "commandRule":prepared.command_rule(),"constraints":prepared.permissions.constraints,
        "reviewGrant":"thisCallOnly"});
    preview["approvalReviewer"] = json!(if prepared.agent_can_review() {
        "agent"
    } else {
        "user"
    });
    if prepared.file_authority_required
        && crate::local_agent_authorities::allows_delegated_read_grant(&preview)
    {
        preview["reviewPolicy"]["reviewGrant"] = json!("runFiles");
    }
    Ok(json!({
        "schemaVersion": KERNEL_REPLY_VERSION,
        "type": "tool.execution",
        "requestId": request.request_id,
        "callId": request.call_id,
        "status": "approvalRequired",
        "approvalId": random_id("approval")?,
        "preview": preview,
    }))
}

pub(super) fn execution_reply(request: &LocalToolExecutionRequest, record: &Value) -> Value {
    json!({
        "schemaVersion": KERNEL_REPLY_VERSION,
        "type": "tool.execution",
        "requestId": request.request_id,
        "callId": request.call_id,
        "status": record.get("outcome").cloned().unwrap_or(Value::Null),
        "record": record,
    })
}

pub(super) fn cancel_reply(
    call_id: &str,
    attempt_id: &str,
    status: &str,
    record: Option<Value>,
) -> Value {
    let mut reply = json!({
        "schemaVersion": KERNEL_REPLY_VERSION,
        "type": "tool.cancelled",
        "requestId": format!("cancel:{call_id}"),
        "callId": call_id,
        "attemptId": attempt_id,
        "status": status,
    });
    if let Some(record) = record {
        reply["record"] = record;
    }
    reply
}

pub(super) fn validate_record_replay(
    record: &Value,
    request: &LocalToolExecutionRequest,
) -> Result<(), LocalAgentKernelError> {
    let exact = [
        ("sessionId", request.session_id.as_str()),
        ("runId", request.run_id.as_str()),
        (
            "extensionGenerationRef",
            request.extension_generation_ref.as_str(),
        ),
        (
            "kernelCatalogSnapshotRef",
            request.kernel_catalog_snapshot_ref.as_str(),
        ),
        ("toolBindingRef", request.tool_binding_ref.as_str()),
        ("callId", request.call_id.as_str()),
        ("attemptId", request.attempt_id.as_str()),
        ("toolName", request.tool_name.as_str()),
    ]
    .into_iter()
    .all(|(field, expected)| record.get(field).and_then(Value::as_str) == Some(expected));
    if !exact || record.get("input") != Some(&request.input) {
        return Err(LocalAgentKernelError::new(
            "tool_call_identity_conflict",
            "callId is already bound to another tool call.",
        ));
    }
    Ok(())
}

pub(super) fn required_record_string<'a>(
    record: &'a Value,
    field: &str,
) -> Result<&'a str, LocalAgentKernelError> {
    record.get(field).and_then(Value::as_str).ok_or_else(|| {
        LocalAgentKernelError::new(
            "tool_record_invalid",
            format!("Missing {field} in ToolRecord."),
        )
    })
}
