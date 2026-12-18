use super::*;

pub(super) fn plan_review(payload: &Value, event_type: &str) -> Result<(), LocalAgentStoreError> {
    if event_type == "plan.review.requested" {
        exact_object(payload, &["planId", "revision", "providerRequestId"], &[])?;
    } else {
        exact_object(
            payload,
            &[
                "planId",
                "revision",
                "providerRequestId",
                "decision",
                "reason",
            ],
            &["error"],
        )?;
        if !matches!(payload["decision"].as_str(), Some("allow" | "deny" | "ask")) {
            return Err(LocalAgentStoreError::new(
                "plan_review_invalid",
                "Invalid plan approval decision.",
            ));
        }
        required_string(payload, "reason")?;
        if let Some(error) = payload.get("error") {
            validate_local_agent_error(error)?;
        }
    }
    validate_id("planId", required_string(payload, "planId")?)?;
    required_positive_revision(payload, "revision")?;
    validate_id(
        "providerRequestId",
        required_string(payload, "providerRequestId")?,
    )?;

    Ok(())
}

pub(super) fn plan_published(payload: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(
        payload,
        &[
            "providerCallId",
            "planId",
            "revision",
            "title",
            "summary",
            "steps",
            "mutationManifest",
        ],
        &["workspaceRequests"],
    )?;
    if let Some(requests) = payload.get("workspaceRequests") {
        let requests = requests
            .as_array()
            .filter(|items| !items.is_empty())
            .ok_or_else(|| {
                LocalAgentStoreError::new(
                    "plan_workspace_request_invalid",
                    "Invalid directory to add.",
                )
            })?;
        let mut ids = std::collections::HashSet::new();
        for request in requests {
            exact_object(request, &["workspaceId", "rootPath"], &[])?;
            let id = required_string(request, "workspaceId")?;
            validate_id("workspaceId", id)?;
            if !ids.insert(id) || !Path::new(required_string(request, "rootPath")?).is_absolute() {
                return Err(LocalAgentStoreError::new(
                    "plan_workspace_request_invalid",
                    "New directories require unique absolute paths.",
                ));
            }
        }
    }
    validate_id("planId", required_string(payload, "planId")?)?;
    required_positive_revision(payload, "revision")?;
    validate_display_text(payload, "title", 240)?;
    required_string(payload, "summary")?;
    validate_plan_steps(payload.get("steps").expect("validated steps"))?;
    validate_plan_operations(
        payload
            .get("mutationManifest")
            .expect("validated mutation manifest"),
    )?;

    Ok(())
}

pub(super) fn approval_reviewed(payload: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(
        payload,
        &["approvalId", "providerRequestId", "decision", "reason"],
        &["error"],
    )?;
    validate_id("approvalId", required_string(payload, "approvalId")?)?;
    validate_id(
        "providerRequestId",
        required_string(payload, "providerRequestId")?,
    )?;
    if !matches!(
        required_string(payload, "decision")?,
        "allow" | "deny" | "ask"
    ) {
        return Err(LocalAgentStoreError::new(
            "approval_review_invalid",
            "Invalid review result.",
        ));
    }
    required_string(payload, "reason")?;
    if let Some(error) = payload.get("error") {
        validate_local_agent_error(error)?;
    }

    Ok(())
}

pub(super) fn plan_confirmed(event: &Value, session_id: &str) -> Result<(), LocalAgentStoreError> {
    let payload = &event["payload"];
    exact_object(
        payload,
        &[
            "planId",
            "revision",
            "commandId",
            "decisionId",
            "authorities",
        ],
        &["source"],
    )?;
    if payload.get("source").is_some_and(|source| {
        !matches!(
            source.as_str(),
            Some("user" | "agent" | "parent" | "sessionWorkdir")
        )
    }) {
        return Err(LocalAgentStoreError::new(
            "plan_source_invalid",
            "Invalid plan confirmation source.",
        ));
    }
    validate_id("planId", required_string(payload, "planId")?)?;
    required_positive_revision(payload, "revision")?;
    validate_id("commandId", required_string(payload, "commandId")?)?;
    validate_id("decisionId", required_string(payload, "decisionId")?)?;
    validate_plan_authorities(payload, session_id, required_string(event, "runId")?)?;

    Ok(())
}

pub(super) fn plan_superseded(payload: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(
        payload,
        &[
            "planId",
            "revision",
            "supersededByPlanId",
            "supersededByRevision",
        ],
        &[],
    )?;
    validate_id("planId", required_string(payload, "planId")?)?;
    required_positive_revision(payload, "revision")?;
    validate_id(
        "supersededByPlanId",
        required_string(payload, "supersededByPlanId")?,
    )?;
    required_positive_revision(payload, "supersededByRevision")?;

    Ok(())
}

pub(super) fn plan_invalidated(payload: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(
        payload,
        &["planId", "revision", "reason", "sourceFactRef"],
        &[],
    )?;
    validate_id("planId", required_string(payload, "planId")?)?;
    required_positive_revision(payload, "revision")?;
    required_string(payload, "reason")?;
    validate_id("sourceFactRef", required_string(payload, "sourceFactRef")?)?;

    Ok(())
}
