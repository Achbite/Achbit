use super::*;

pub(super) fn agent_task_created(payload: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(
        payload,
        &[
            "taskId",
            "agentSessionId",
            "capabilities",
            "createsAgent",
            "displayName",
            "text",
            "delivery",
        ],
        &["helperId"],
    )?;
    if let Some(id) = payload.get("helperId") {
        validate_team_key(id)?;
    }
    for field in ["taskId", "agentSessionId"] {
        validate_id(field, required_string(payload, field)?)?;
    }
    required_string(payload, "displayName")?;
    required_string(payload, "text")?;
    validate_agent_capabilities(&payload["capabilities"])?;
    if !payload["createsAgent"].is_boolean()
        || !matches!(payload["delivery"].as_str(), Some("wait" | "async"))
    {
        return Err(LocalAgentStoreError::new(
            "agent_task_invalid",
            "Invalid agent task creation flag or delivery mode.",
        ));
    }

    Ok(())
}

pub(super) fn agent_task_completed(payload: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(payload, &["taskId", "result"], &[])?;
    validate_id("taskId", required_string(payload, "taskId")?)?;
    let result = &payload["result"];
    exact_object(
        result,
        &["outcome"],
        &["content", "error", "finalMessageId"],
    )?;
    if !matches!(
        result["outcome"].as_str(),
        Some("completed" | "failed" | "cancelled" | "indeterminate")
    ) || result
        .get("content")
        .is_some_and(|content| !content.is_string())
    {
        return Err(LocalAgentStoreError::new(
            "agent_task_result_invalid",
            "Invalid agent task result.",
        ));
    }
    if let Some(error) = result.get("error") {
        validate_local_agent_error(error)?;
    }
    if result.get("finalMessageId").is_some() {
        validate_id("finalMessageId", required_string(result, "finalMessageId")?)?;
    }

    Ok(())
}

pub(super) fn agent_capacity_settled(payload: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(payload, &["approvalId", "result"], &[])?;
    validate_id("approvalId", required_string(payload, "approvalId")?)?;
    if !payload["result"].is_object() {
        return Err(LocalAgentStoreError::new(
            "agent_capacity_result_invalid",
            "Invalid subagent capacity result.",
        ));
    }

    Ok(())
}

pub(super) fn control_completion(payload: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(payload, &["providerCallId", "operation", "result"], &[])?;
    if !payload["operation"].is_object() || !payload["result"].is_object() {
        return Err(LocalAgentStoreError::new(
            "agent_control_result_invalid",
            "Agent control operation and result must be objects.",
        ));
    }

    Ok(())
}

pub(super) fn agent_message_received(payload: &Value) -> Result<(), LocalAgentStoreError> {
    if payload.get("deliveryId").is_some() {
        exact_object(
            payload,
            &["sourceMemberId", "text", "deliveryId", "messageId"],
            &[
                "sourceMemberName",
                "senderAwaitingReply",
                "inboxWake",
                "deliveryMode",
                "reviewStatus",
                "replyTo",
                "messageType",
                "resultRef",
                "outcome",
                "replyMessageId",
                "tags",
            ],
        )?;
        if payload
            .get("senderAwaitingReply")
            .is_some_and(|value| value != true)
        {
            return Err(LocalAgentStoreError::new(
                "project_message_wait_invalid",
                "A project delivery can only mark a waiting sender with true.",
            ));
        }
        if payload.get("inboxWake").is_some_and(|value| value != true)
            || payload
                .get("deliveryMode")
                .is_some_and(|value| !matches!(value.as_str(), Some("notify" | "text" | "work")))
        {
            return Err(LocalAgentStoreError::new(
                "project_delivery_invalid",
                "Invalid inbox wake or delivery mode.",
            ));
        }
        if let Some(reference) = payload.get("resultRef") {
            exact_object(reference, &["taskId", "attemptId"], &[])?;
            for field in ["taskId", "attemptId"] {
                validate_id(field, required_string(reference, field)?)?;
            }
        }
        for field in ["sourceMemberName", "messageType", "outcome", "reviewStatus"] {
            if payload.get(field).is_some() {
                required_string(payload, field)?;
            }
        }
        if payload.get("tags").is_some_and(|tags| {
            !tags
                .as_array()
                .is_some_and(|items| items.iter().all(Value::is_string))
        }) {
            return Err(LocalAgentStoreError::new(
                "project_message_tags_invalid",
                "Invalid message tags",
            ));
        }
        for key in [
            "sourceMemberId",
            "deliveryId",
            "messageId",
            "replyTo",
            "replyMessageId",
        ] {
            if let Some(value) = payload.get(key) {
                validate_id(key, value.as_str().unwrap_or(""))?;
            }
        }
    } else {
        exact_object(payload, &["sourceSessionId", "text"], &[])?;
        validate_id(
            "sourceSessionId",
            required_string(payload, "sourceSessionId")?,
        )?;
    }
    required_string(payload, "text")?;

    Ok(())
}

pub(super) fn wake_change(payload: &Value, event_type: &str) -> Result<(), LocalAgentStoreError> {
    let fields = match event_type {
        "wake.scheduled" => vec!["scheduleId", "dueAt", "text"],
        "wake.triggered" => vec!["scheduleId", "text"],
        _ => vec!["scheduleId"],
    };
    exact_object(payload, &fields, &[])?;
    validate_id("scheduleId", required_string(payload, "scheduleId")?)?;
    if event_type != "wake.cancelled" {
        required_string(payload, "text")?;
    }
    if event_type == "wake.scheduled" {
        required_u64(payload, "dueAt")?;
    }

    Ok(())
}
