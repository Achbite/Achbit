use super::*;

pub(super) fn provider_attempt_updated(payload: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(
        payload,
        &[
            "providerRequestId",
            "providerAttemptId",
            "attempt",
            "purpose",
            "phase",
        ],
        &["error", "retryAt", "timing"],
    )?;
    for field in ["providerRequestId", "providerAttemptId"] {
        validate_id(field, required_string(payload, field)?)?;
    }
    let phase = required_string(payload, "phase")?;
    if !payload["attempt"].as_u64().is_some_and(|n| n >= 1)
        || !matches!(
            payload["purpose"].as_str(),
            Some("agent" | "contextCompaction" | "approvalReview")
        )
        || !matches!(phase, "started" | "completed" | "failed" | "retryWaiting")
        || matches!(phase, "failed" | "retryWaiting") != payload.get("error").is_some()
        || (phase == "retryWaiting") != payload.get("retryAt").is_some()
    {
        return Err(LocalAgentStoreError::new(
            "provider_attempt_invalid",
            "Provider 尝试字段无效。",
        ));
    }
    if let Some(timing) = payload.get("timing") {
        validate_session_timing(timing, false)?;
    }
    if let Some(error) = payload.get("error") {
        validate_local_agent_error(error)?;
    }
    if payload.get("retryAt").is_some() {
        required_string(payload, "retryAt")?
            .parse::<u64>()
            .map_err(|_| {
                LocalAgentStoreError::new("provider_retry_time_invalid", "重试时刻无效。")
            })?;
    }

    Ok(())
}

pub(super) fn provider_turn_settled(event: &Value) -> Result<(), LocalAgentStoreError> {
    let payload = &event["payload"];
    validate_output_audience(payload)?;
    validate_runtime_identity(
        "providerRequestId",
        required_string(payload, "providerRequestId")?,
    )?;
    if !matches!(
        required_string(payload, "purpose")?,
        "agent" | "contextCompaction" | "approvalReview"
    ) {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "provider.turn.settled purpose 无效。",
        ));
    }
    validate_runtime_identity(
        "providerRuntimeRef",
        required_string(payload, "providerRuntimeRef")?,
    )?;
    match required_string(payload, "outcome")? {
        "completed" => {
            exact_object(
                payload,
                &[
                    "providerRequestId",
                    "purpose",
                    "providerRuntimeRef",
                    "outcome",
                    "orderedCallIds",
                ],
                &[
                    "reasoningContent",
                    "reasoningSignature",
                    "providerReplay",
                    "hostedWebSearchCalls",
                    "orderedOutputBlocks",
                    "toolCallInputs",
                    "processResults",
                    "outputAudience",
                ],
            )?;
            if let Some(results) = payload.get("processResults") {
                let invalid = || {
                    LocalAgentStoreError::new(
                        "session_event_invalid",
                        "Invalid managed process delivery receipt.",
                    )
                };
                let results = results.as_array().ok_or_else(invalid)?;
                if payload["purpose"] != "agent" {
                    return Err(invalid());
                }
                let mut seen = std::collections::HashSet::new();
                for reference in results {
                    exact_object(
                        reference,
                        &["sessionId", "runId", "callId", "jobId", "revision"],
                        &["attemptId"],
                    )?;
                    if reference["sessionId"] != event["sessionId"]
                        || reference["runId"] != event["runId"]
                        || required_u64(reference, "revision")? == 0
                    {
                        return Err(invalid());
                    }
                    for key in ["callId", "jobId", "attemptId"] {
                        if key != "attemptId" || reference.get(key).is_some() {
                            validate_runtime_identity(key, required_string(reference, key)?)?;
                        }
                    }
                    if !seen.insert((
                        required_string(reference, "jobId")?,
                        required_u64(reference, "revision")?,
                    )) {
                        return Err(invalid());
                    }
                }
            }
            let ordered_call_ids = payload
                .get("orderedCallIds")
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    LocalAgentStoreError::new(
                        "session_event_invalid",
                        "provider.turn.settled orderedCallIds 必须是数组。",
                    )
                })?;
            let mut seen = std::collections::HashSet::with_capacity(ordered_call_ids.len());
            for value in ordered_call_ids {
                let call_id = value.as_str().ok_or_else(|| {
                    LocalAgentStoreError::new(
                        "session_event_invalid",
                        "provider.turn.settled orderedCallIds 必须只包含标识。",
                    )
                })?;
                validate_runtime_identity("orderedCallId", call_id)?;
                if !seen.insert(call_id) {
                    return Err(LocalAgentStoreError::new(
                        "session_event_invalid",
                        "provider.turn.settled orderedCallIds 不能重复。",
                    ));
                }
            }
            if let Some(value) = payload.get("providerReplay") {
                let native: crate::llm_protocol::ProviderNativeReplay =
                    serde_json::from_value(value.clone()).map_err(|error| {
                        LocalAgentStoreError::new("session_event_invalid", error.to_string())
                    })?;
                native
                    .validate()
                    .map_err(|error| LocalAgentStoreError::new("session_event_invalid", error))?;
                if payload.get("orderedOutputBlocks").is_some()
                    || payload.get("reasoningSignature").is_some()
                    || payload.get("hostedWebSearchCalls").is_some()
                {
                    return Err(LocalAgentStoreError::new(
                        "session_event_invalid",
                        "providerReplay 不能与其他原生回放形式混用。",
                    ));
                }
                let ids: Vec<_> = native
                    .content
                    .iter()
                    .filter(|block| block["type"] == "tool_use")
                    .map(|block| &block["id"])
                    .collect();
                let calls: Vec<_> = payload
                    .get("toolCallInputs")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .map(|call| &call["providerCallId"])
                    .collect();
                if ids != calls {
                    return Err(LocalAgentStoreError::new(
                        "session_event_invalid",
                        "providerReplay 与原始调用身份不一致。",
                    ));
                }
            }
            for field in ["reasoningContent", "reasoningSignature"] {
                if let Some(value) = payload.get(field) {
                    let text = value
                        .as_str()
                        .filter(|text| !text.trim().is_empty())
                        .ok_or_else(|| {
                            LocalAgentStoreError::new(
                                "session_event_invalid",
                                format!("provider.turn.settled {field} 必须是非空字符串。"),
                            )
                        })?;
                    if text.contains('\0') {
                        return Err(LocalAgentStoreError::new(
                            "session_event_invalid",
                            format!("provider.turn.settled {field} 包含无效字符。"),
                        ));
                    }
                }
            }
            if payload.get("reasoningSignature").is_some()
                && payload.get("reasoningContent").is_none()
            {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "provider.turn.settled reasoningSignature 缺少 reasoningContent。",
                ));
            }
            if let Some(calls) = payload.get("hostedWebSearchCalls") {
                if required_string(payload, "purpose")? != "agent" {
                    return Err(LocalAgentStoreError::new(
                        "session_event_invalid",
                        "只有普通 Agent turn 可以记录 Provider hosted search。",
                    ));
                }
                let calls = calls
                    .as_array()
                    .filter(|calls| !calls.is_empty())
                    .ok_or_else(|| {
                        LocalAgentStoreError::new(
                            "session_event_invalid",
                            "provider.turn.settled hostedWebSearchCalls 必须是非空数组。",
                        )
                    })?;
                let mut seen = std::collections::HashSet::with_capacity(calls.len());
                for call in calls {
                    if !crate::llm_transport::valid_responses_hosted_search_item(call) {
                        return Err(LocalAgentStoreError::new(
                            "session_event_invalid",
                            "Provider hosted search item 结构无效。",
                        ));
                    }
                    let call_id = required_string(call, "id")?;
                    validate_runtime_identity("providerHostedSearchCallId", call_id)?;
                    if !seen.insert(call_id) {
                        return Err(LocalAgentStoreError::new(
                            "session_event_invalid",
                            "Provider hosted search call id 不能重复。",
                        ));
                    }
                }
            }
            if let Some(calls) = payload.get("toolCallInputs") {
                if !matches!(
                    required_string(payload, "purpose")?,
                    "agent" | "approvalReview"
                ) || payload.get("orderedOutputBlocks").is_some()
                {
                    return Err(LocalAgentStoreError::new(
                        "session_event_invalid",
                        "聚合工具输入只能属于 Agent 或审批取证 turn，不能与有序原生项混用。",
                    ));
                }
                let calls = calls
                    .as_array()
                    .filter(|calls| !calls.is_empty())
                    .ok_or_else(|| {
                        LocalAgentStoreError::new(
                            "session_event_invalid",
                            "toolCallInputs 必须是非空数组。",
                        )
                    })?;
                let mut ids = std::collections::HashSet::new();
                let mut provider_ids = std::collections::HashSet::new();
                let mut accepted = Vec::new();
                for call in calls {
                    exact_object(
                        call,
                        &["callId", "providerCallId", "toolName", "arguments"],
                        &["error", "thoughtSignature"],
                    )?;
                    if call.get("thoughtSignature").is_some() {
                        required_string(call, "thoughtSignature")?;
                    }
                    let id = required_string(call, "callId")?;
                    let provider_id = required_string(call, "providerCallId")?;
                    validate_id("callId", id)?;
                    validate_runtime_identity("providerCallId", provider_id)?;
                    required_string(call, "toolName")?;
                    if !call["arguments"].is_string()
                        || !ids.insert(id)
                        || !provider_ids.insert(provider_id)
                    {
                        return Err(LocalAgentStoreError::new(
                            "session_event_invalid",
                            "toolCallInputs 参数类型或调用身份无效。",
                        ));
                    }
                    if let Some(error) = call.get("error") {
                        validate_input_rejection_error(error)?;
                    } else {
                        if payload["purpose"] == "approvalReview"
                            && !matches!(
                                call["toolName"].as_str(),
                                Some("fs.read" | "session.read")
                            )
                        {
                            return Err(LocalAgentStoreError::new(
                                "approval_review_tool_invalid",
                                "Approval review can only execute fs.read or session.read.",
                            ));
                        }
                        accepted.push(json!(id));
                    }
                }
                if accepted != *ordered_call_ids {
                    return Err(LocalAgentStoreError::new(
                        "provider_turn_call_order_mismatch",
                        "通过校验的输入必须与调用事实同序一致。",
                    ));
                }
            }
            if let Some(blocks) = payload.get("orderedOutputBlocks") {
                if !matches!(
                    required_string(payload, "purpose")?,
                    "agent" | "approvalReview"
                ) {
                    return Err(LocalAgentStoreError::new(
                        "session_event_invalid",
                        "只有 Agent 或审批取证 turn 可以记录 orderedOutputBlocks。",
                    ));
                }
                if payload["purpose"] == "approvalReview"
                    && blocks.as_array().is_some_and(|blocks| {
                        blocks.iter().any(|block| {
                            block["kind"] == "providerHosted"
                                || block["kind"] == "toolCall"
                                    && !matches!(
                                        block["toolName"].as_str(),
                                        Some("fs.read" | "session.read")
                                    )
                        })
                    })
                {
                    return Err(LocalAgentStoreError::new("approval_review_tool_invalid",
                    "Approval review can only execute fs.read or session.read without hosted search."));
                }
                validate_provider_turn_output_blocks(
                    blocks,
                    payload
                        .get("orderedCallIds")
                        .expect("validated orderedCallIds"),
                )?;
            }
        }
        "cancelled" => {
            exact_object(
                payload,
                &[
                    "providerRequestId",
                    "purpose",
                    "providerRuntimeRef",
                    "outcome",
                ],
                &["outputAudience"],
            )?;
        }
        "failed" | "indeterminate" => {
            exact_object(
                payload,
                &[
                    "providerRequestId",
                    "purpose",
                    "providerRuntimeRef",
                    "outcome",
                    "error",
                ],
                &["toolCallInputs", "outputAudience"],
            )?;
            validate_local_agent_error(payload.get("error").expect("validated error"))?;
            if payload.get("toolCallInputs").is_some() {
                validate_truncated_call_inputs(payload)?;
            }
        }
        _ => {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "provider.turn.settled outcome 无效。",
            ))
        }
    }

    Ok(())
}
