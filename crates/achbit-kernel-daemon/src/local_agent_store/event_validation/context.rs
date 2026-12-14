use super::*;

pub(super) fn context_compaction_scheduled(event: &Value) -> Result<(), LocalAgentStoreError> {
    let payload = &event["payload"];
    exact_object(
        payload,
        &["compactionId", "requestedBySessionId"],
        &["focus"],
    )?;
    validate_id("compactionId", required_string(payload, "compactionId")?)?;
    validate_id(
        "requestedBySessionId",
        required_string(payload, "requestedBySessionId")?,
    )?;
    if payload.get("focus").is_some() {
        validate_focus_text(required_string(payload, "focus")?)?;
    }
    if event.get("runId").is_some() || event.get("callId").is_some() {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "Scheduled compaction is a Session request, not a running call.",
        ));
    }

    Ok(())
}

pub(super) fn context_compaction_requested(event: &Value) -> Result<(), LocalAgentStoreError> {
    let payload = &event["payload"];
    let trigger = required_string(payload, "trigger")?;
    match trigger {
        "pressure" => {
            exact_object(
                payload,
                &[
                    "compactionId",
                    "providerRequestId",
                    "trigger",
                    "coveredThroughSequence",
                ],
                &[],
            )?;
            if event.get("callId").is_some() {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Pressure compaction 不能携带 callId。",
                ));
            }
        }
        "automatic" | "agent" => {
            exact_object(
                payload,
                &[
                    "compactionId",
                    "providerRequestId",
                    "trigger",
                    "coveredThroughSequence",
                ],
                &["focus"],
            )?;
            if payload.get("focus").is_some() {
                validate_focus_text(required_string(payload, "focus")?)?;
            }
            if event.get("callId").is_some() {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Context compaction cannot carry callId.",
                ));
            }
        }
        "userFocus" => {
            exact_object(
                payload,
                &[
                    "compactionId",
                    "providerRequestId",
                    "trigger",
                    "coveredThroughSequence",
                    "focus",
                    "commandId",
                ],
                &[],
            )?;
            validate_id("commandId", required_string(payload, "commandId")?)?;
            validate_focus_text(required_string(payload, "focus")?)?;
            if event.get("callId").is_some() {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "User focus compaction 不能携带 callId。",
                ));
            }
        }
        _ => {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "context.compaction.requested trigger 无效。",
            ))
        }
    }
    validate_id("compactionId", required_string(payload, "compactionId")?)?;
    validate_id(
        "providerRequestId",
        required_string(payload, "providerRequestId")?,
    )?;
    required_u64(payload, "coveredThroughSequence")?;

    Ok(())
}

pub(super) fn context_compacted(event: &Value) -> Result<(), LocalAgentStoreError> {
    let payload = &event["payload"];
    exact_object(
        payload,
        &[
            "compactionId",
            "providerRequestId",
            "trigger",
            "coveredThroughSequence",
            "summary",
        ],
        &["contextFormat", "segment"],
    )?;
    if let Some(segment) = payload.get("segment") {
        exact_object(
            segment,
            &["fromSequence", "revision"],
            &["firstMessageId", "firstCallId", "firstRunId"],
        )?;
        let from = required_u64(segment, "fromSequence")?;
        let through = required_u64(payload, "coveredThroughSequence")?;
        if from == 0 || from > through || through > required_u64(segment, "revision")? {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Invalid compaction segment.",
            ));
        }
        for field in ["firstMessageId", "firstCallId", "firstRunId"] {
            if segment.get(field).is_some() {
                validate_id(field, required_string(segment, field)?)?;
            }
        }
    }
    if payload
        .get("contextFormat")
        .is_some_and(|v| v != "referencesThenSummary")
    {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "Unknown checkpoint format.",
        ));
    }
    validate_id("compactionId", required_string(payload, "compactionId")?)?;
    validate_id(
        "providerRequestId",
        required_string(payload, "providerRequestId")?,
    )?;
    if !matches!(
        required_string(payload, "trigger")?,
        "pressure" | "userFocus" | "automatic" | "agent"
    ) {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "context.compacted trigger 无效。",
        ));
    }
    required_u64(payload, "coveredThroughSequence")?;
    let summary = required_string(payload, "summary")?;
    if summary.trim().is_empty() {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "context.compacted summary 不能为空。",
        ));
    }
    if event.get("callId").is_some() {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "context.compacted 不能携带 callId。",
        ));
    }

    Ok(())
}

pub(super) fn context_composed(payload: &Value) -> Result<(), LocalAgentStoreError> {
    validate_output_audience(payload)?;
    exact_object(
        payload,
        &[
            "providerRequestId",
            "purpose",
            "responseConstraint",
            "dynamicInstructionBytes",
            "messages",
            "workspaceBindings",
            "tools",
            "partitions",
        ],
        &[
            "kernelCatalogSnapshotRef",
            "modelView",
            "reviewInput",
            "outputAudience",
        ],
    )?;
    validate_id(
        "providerRequestId",
        required_string(payload, "providerRequestId")?,
    )?;
    if !matches!(
        required_string(payload, "purpose")?,
        "agent" | "contextCompaction" | "approvalReview"
    ) {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "context.composed purpose 无效。",
        ));
    }
    if !matches!(
        required_string(payload, "responseConstraint")?,
        "normal" | "answerOnly"
    ) {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "context.composed responseConstraint 无效。",
        ));
    }
    required_u64(payload, "dynamicInstructionBytes")?;
    validate_context_messages(payload.get("messages").expect("validated messages"))?;
    validate_context_items(
        payload
            .get("workspaceBindings")
            .expect("validated workspace bindings"),
        "workspaceBindings",
    )?;
    validate_context_tools(payload.get("tools").expect("validated tools"))?;
    validate_context_partitions(payload.get("partitions").expect("validated partitions"))?;
    if let Some(view) = payload.get("modelView") {
        validate_context_model_view(view)?;
    }
    if let Some(input) = payload.get("reviewInput") {
        exact_object(input, &["instructions", "content"], &[])?;
        required_string(input, "instructions")?;
        required_string(input, "content")?;
        if payload["purpose"] != "approvalReview" {
            return Err(LocalAgentStoreError::new(
                "approval_review_input_invalid",
                "Approval input must belong to an independent review.",
            ));
        }
        // The Session composer owns the selected reviewer's token budget.
        // The journal preserves the exact sent input without a second character cap.
    }

    Ok(())
}

pub(super) fn context_updated(payload: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(
        payload,
        &[
            "providerRequestId",
            "providerRuntimeRef",
            "inputTokens",
            "outputTokens",
            "contextWindowTokens",
        ],
        &[
            "cacheReadInputTokens",
            "cacheMissInputTokens",
            "reasoningOutputTokens",
        ],
    )?;
    validate_id(
        "providerRequestId",
        required_string(payload, "providerRequestId")?,
    )?;
    validate_runtime_identity(
        "providerRuntimeRef",
        required_string(payload, "providerRuntimeRef")?,
    )?;
    let input_tokens = required_u64(payload, "inputTokens")?;
    let output_tokens = required_u64(payload, "outputTokens")?;
    if payload.get("reasoningOutputTokens").is_some() {
        let reasoning = required_u64(payload, "reasoningOutputTokens")?;
        if reasoning > output_tokens {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                format!("reasoningOutputTokens={reasoning} 超过 outputTokens={output_tokens}。"),
            ));
        }
    }
    let context_window_tokens = required_u64(payload, "contextWindowTokens")?;
    if context_window_tokens == 0 {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "contextWindowTokens=0，需要正整数。",
        ));
    }
    // The receipt contains response totals, including any provider-hosted steps.
    if input_tokens.checked_add(output_tokens).is_none() {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            format!("inputTokens={input_tokens} 与 outputTokens={output_tokens} 之和溢出。"),
        ));
    }
    let cache_read = payload.get("cacheReadInputTokens");
    let cache_miss = payload.get("cacheMissInputTokens");
    if cache_read.is_some() != cache_miss.is_some() {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "context.updated 缓存读取和未命中字段必须同时存在。",
        ));
    }
    if cache_read.is_some() {
        let read = required_u64(payload, "cacheReadInputTokens")?;
        let miss = required_u64(payload, "cacheMissInputTokens")?;
        if read
            .checked_add(miss)
            .is_none_or(|total| total != input_tokens)
        {
            return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            format!("cacheReadInputTokens={read} 与 cacheMissInputTokens={miss} 之和必须等于 inputTokens={input_tokens}。"),
        ));
        }
    }

    Ok(())
}
