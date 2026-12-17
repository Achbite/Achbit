use super::*;

pub(super) fn tool_started(payload: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(payload, &["attemptId", "startedAt"], &[])?;
    validate_id("attemptId", required_string(payload, "attemptId")?)?;
    required_string(payload, "startedAt")?
        .parse::<u64>()
        .map_err(|_| {
            LocalAgentStoreError::new(
                "tool_started_invalid",
                "startedAt must use kernel epoch milliseconds.",
            )
        })?;

    Ok(())
}

pub(super) fn tool_not_executed(payload: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(payload, &["attemptId", "reason"], &["predecessorCallId"])?;
    validate_id("attemptId", required_string(payload, "attemptId")?)?;
    let reason = required_string(payload, "reason")?;
    if !matches!(
        reason,
        "cancelled" | "dependencyFailed" | "dependencyPending" | "approvalRequired"
    ) || matches!(reason, "dependencyFailed" | "dependencyPending")
        != payload.get("predecessorCallId").is_some()
    {
        return Err(LocalAgentStoreError::new(
            "tool_not_executed_invalid",
            "Non-execution reason differs from predecessor reference.",
        ));
    }
    if let Some(id) = payload.get("predecessorCallId") {
        validate_id("predecessorCallId", id.as_str().unwrap_or_default())?;
    }

    Ok(())
}

pub(super) fn tool_input_rejected(event: &Value) -> Result<(), LocalAgentStoreError> {
    let payload = &event["payload"];
    exact_object(payload, &["rejection"], &[])?;
    let rejection = &payload["rejection"];
    exact_object(
        rejection,
        &[
            "sessionId",
            "runId",
            "extensionGenerationRef",
            "kernelCatalogSnapshotRef",
            "toolBindingRef",
            "callId",
            "attemptId",
            "toolName",
            "input",
            "rejectedAt",
            "error",
        ],
        &[],
    )?;
    for field in ["sessionId", "runId", "callId"] {
        if required_string(rejection, field)? != required_string(event, field)? {
            return Err(LocalAgentStoreError::new(
                "tool_rejection_identity_mismatch",
                "Rejected tool input identity differs from the session event.",
            ));
        }
    }
    for field in [
        "extensionGenerationRef",
        "kernelCatalogSnapshotRef",
        "toolBindingRef",
        "attemptId",
        "toolName",
        "rejectedAt",
    ] {
        required_string(rejection, field)?;
    }
    validate_input_rejection_error(&rejection["error"])?;
    if !rejection["input"].is_object() {
        return Err(LocalAgentStoreError::new(
            "tool_rejection_invalid",
            "Rejected tool arguments must retain the original input object.",
        ));
    }

    Ok(())
}
