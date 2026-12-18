use super::*;

pub(super) fn conversation_revised(payload: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(
        payload,
        &["commandId", "messageId", "fromSequence", "throughSequence"],
        &[],
    )?;
    validate_id("commandId", required_string(payload, "commandId")?)?;
    validate_id("messageId", required_string(payload, "messageId")?)?;
    let from = payload["fromSequence"].as_u64().unwrap_or(0);
    let through = payload["throughSequence"].as_u64().unwrap_or(0);
    if from < 2 || through < from || through > 9_007_199_254_740_991 {
        return Err(LocalAgentStoreError::new(
            "conversation_revision_range_invalid",
            "Invalid edit and rerun scope.",
        ));
    }

    Ok(())
}

pub(super) fn input_message(payload: &Value, event_type: &str) -> Result<(), LocalAgentStoreError> {
    exact_object(
        payload,
        &["commandId", "messageId", "text"],
        if event_type == "input.queued" {
            &[
                "filesystemReferences",
                "pluginSelections",
                "guidanceReferences",
                "interactionId",
            ]
        } else {
            &["pluginSelections", "guidanceReferences"]
        },
    )?;
    validate_id("commandId", required_string(payload, "commandId")?)?;
    validate_id("messageId", required_string(payload, "messageId")?)?;
    if payload.get("interactionId").is_some() {
        validate_id("interactionId", required_string(payload, "interactionId")?)?;
    }
    if !payload.get("text").is_some_and(Value::is_string) {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "Input text must be a string. Attachment messages may have empty text.",
        ));
    }
    if let Some(selections) = payload.get("pluginSelections") {
        validate_plugin_selection_list(selections)?;
    }
    if let Some(references) = payload.get("filesystemReferences") {
        validate_filesystem_references(references, "session_event_invalid")?;
    }

    Ok(())
}

pub(super) fn message_committed(event: &Value) -> Result<(), LocalAgentStoreError> {
    let payload = &event["payload"];
    exact_object(
        payload,
        &["messageId", "role", "content"],
        &[
            "filesystemReferences",
            "pluginSelections",
            "guidanceReferences",
            "providerRequestId",
            "assignmentTaskId",
        ],
    )?;
    validate_id("messageId", required_string(payload, "messageId")?)?;
    let role = required_string(payload, "role")?;
    if !matches!(role, "user" | "assistant" | "tool" | "system") {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "Invalid message.committed role.",
        ));
    }
    if payload.get("assignmentTaskId").is_some() {
        validate_id(
            "assignmentTaskId",
            required_string(payload, "assignmentTaskId")?,
        )?;
        if role != "user" {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "assignmentTaskId is only valid on input assigned to a subagent.",
            ));
        }
    }
    if role == "assistant" {
        validate_id("runId", required_string(event, "runId")?)?;
        validate_runtime_identity(
            "providerRequestId",
            required_string(payload, "providerRequestId")?,
        )?;
    } else if payload.get("providerRequestId").is_some() {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "Only provider-generated assistant messages may carry providerRequestId.",
        ));
    }
    if payload.get("content").and_then(Value::as_str).is_none() {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "message.committed content must be a string.",
        ));
    }
    if let Some(references) = payload.get("filesystemReferences") {
        validate_filesystem_references(references, "session_event_invalid")?;
    }
    if let Some(selections) = payload.get("pluginSelections") {
        validate_plugin_selection_list(selections)?;
    }

    Ok(())
}

pub(super) fn narrative_committed(payload: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(
        payload,
        &["narrativeId", "content", "providerRequestId"],
        &[],
    )?;
    validate_id("narrativeId", required_string(payload, "narrativeId")?)?;
    validate_runtime_identity(
        "providerRequestId",
        required_string(payload, "providerRequestId")?,
    )?;
    if payload.get("content").and_then(Value::as_str).is_none() {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "narrative.committed content must be a string.",
        ));
    }

    Ok(())
}

pub(super) fn artifacts_presented(payload: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(payload, &["providerCallId", "items"], &[])?;
    let items = payload["items"]
        .as_array()
        .filter(|items| !items.is_empty())
        .ok_or_else(|| {
            LocalAgentStoreError::new(
                "session_event_invalid",
                "Deliveries must be a nonempty array.",
            )
        })?;
    let mut deliveries = std::collections::HashSet::new();
    let mut artifacts = std::collections::HashSet::new();
    for item in items {
        exact_object(item, &["artifactId", "deliveryId", "label"], &[])?;
        let artifact = required_string(item, "artifactId")?;
        let delivery = required_string(item, "deliveryId")?;
        validate_id("artifactId", artifact)?;
        validate_id("deliveryId", delivery)?;
        if required_string(item, "label")?.trim().is_empty()
            || !deliveries.insert(delivery)
            || !artifacts.insert(artifact)
        {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Deliveries require unique IDs and nonempty names.",
            ));
        }
    }

    Ok(())
}
