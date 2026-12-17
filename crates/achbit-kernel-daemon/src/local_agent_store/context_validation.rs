use super::*;

pub(super) fn validate_output_audience(payload: &Value) -> Result<(), LocalAgentStoreError> {
    if let Some(audience) = payload.get("outputAudience") {
        if payload["purpose"] != "agent"
            || !matches!(
                audience.as_str(),
                Some("user" | "internal" | "progress" | "acceptance")
            )
        {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Invalid publication audience for this agent turn.",
            ));
        }
    }
    Ok(())
}

pub(super) fn validate_context_model_view(value: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(value, &["throughSequence", "additions"], &[])?;
    required_u64(value, "throughSequence")?;
    let additions = value["additions"].as_array().ok_or_else(|| {
        LocalAgentStoreError::new(
            "session_event_invalid",
            "modelView additions must be an array.",
        )
    })?;
    for contribution in additions {
        exact_object(
            contribution,
            &[
                "contributionId",
                "contributionKind",
                "label",
                "sourceSequence",
                "message",
            ],
            &[],
        )?;
        for field in ["contributionId", "contributionKind", "label"] {
            required_string(contribution, field)?;
        }
        required_u64(contribution, "sourceSequence")?;
        // Shape only: Session admission owns source selection and immutability.
        serde_json::from_value::<crate::local_agent_api::LocalProviderMessage>(
            contribution["message"].clone(),
        )
        .map_err(|error| {
            LocalAgentStoreError::new(
                "session_event_invalid",
                format!("Invalid modelView message: {error}"),
            )
        })?;
    }
    Ok(())
}

pub(super) fn validate_context_messages(value: &Value) -> Result<(), LocalAgentStoreError> {
    let messages = value.as_array().ok_or_else(|| {
        LocalAgentStoreError::new(
            "session_event_invalid",
            "Context messages must be an array.",
        )
    })?;
    let mut contribution_ids = std::collections::HashSet::new();
    let mut call_ids = std::collections::HashSet::new();
    for (message_index, message) in messages.iter().enumerate() {
        exact_object(
            message,
            &[
                "messageIndex",
                "contributionId",
                "contributionKind",
                "label",
                "role",
                "blocks",
                "filesystemReferences",
            ],
            &[],
        )?;
        if required_u64(message, "messageIndex")? != message_index as u64 {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Context messageIndex must match provider request order.",
            ));
        }
        let contribution_id = required_string(message, "contributionId")?;
        validate_id("contributionId", contribution_id)?;
        if !contribution_ids.insert(contribution_id) {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Duplicate context contributionId.",
            ));
        }
        if ![
            "instructions",
            "workspaceBindings",
            "sessionControls",
            "journalMessages",
            "contextProviders",
        ]
        .contains(&required_string(message, "contributionKind")?)
        {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Invalid context contributionKind.",
            ));
        }
        required_string(message, "label")?;
        let role = required_string(message, "role")?;
        if !["system", "user", "assistant", "tool"].contains(&role) {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Invalid context message role.",
            ));
        }
        let blocks = message
            .get("blocks")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Context message blocks must be an array.",
                )
            })?;
        let mut result_count = 0usize;
        let mut hosted_search_ids = std::collections::HashSet::new();
        for (block_index, block) in blocks.iter().enumerate() {
            if required_u64(block, "blockIndex")? != block_index as u64 {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Context blockIndex must be consecutive in message order.",
                ));
            }
            match required_string(block, "kind")? {
                "text" => {
                    exact_object(block, &["blockIndex", "kind"], &[])?;
                    if role == "tool" {
                        return Err(LocalAgentStoreError::new(
                            "session_event_invalid",
                            "Tool messages can project only toolResult blocks.",
                        ));
                    }
                }
                "reasoning" => {
                    exact_object(block, &["blockIndex", "kind"], &[])?;
                    if role != "assistant" {
                        return Err(LocalAgentStoreError::new(
                            "session_event_invalid",
                            "Reasoning blocks require assistant messages.",
                        ));
                    }
                }
                "toolCall" => {
                    exact_object(block, &["blockIndex", "kind", "callId", "toolName"], &[])?;
                    if role != "assistant" {
                        return Err(LocalAgentStoreError::new(
                            "session_event_invalid",
                            "toolCall blocks require assistant messages.",
                        ));
                    }
                    let call_id = required_string(block, "callId")?;
                    validate_id("callId", call_id)?;
                    if !call_ids.insert(call_id) {
                        return Err(LocalAgentStoreError::new(
                            "session_event_invalid",
                            "Duplicate context tool callId.",
                        ));
                    }
                    required_string(block, "toolName")?;
                }
                "toolResult" => {
                    exact_object(block, &["blockIndex", "kind", "resultForCallId"], &[])?;
                    if role != "tool" {
                        return Err(LocalAgentStoreError::new(
                            "session_event_invalid",
                            "toolResult blocks require tool messages.",
                        ));
                    }
                    let result_for_call_id = required_string(block, "resultForCallId")?;
                    validate_id("resultForCallId", result_for_call_id)?;
                    if !call_ids.contains(result_for_call_id) {
                        return Err(LocalAgentStoreError::new(
                            "session_event_invalid",
                            "Context toolResult lacks a preceding toolCall in the same request.",
                        ));
                    }
                    result_count += 1;
                }
                "hostedWebSearch" => {
                    exact_object(block, &["blockIndex", "kind", "providerCallId"], &[])?;
                    if role != "assistant" {
                        return Err(LocalAgentStoreError::new(
                            "session_event_invalid",
                            "hostedWebSearch blocks require assistant messages.",
                        ));
                    }
                    let call_id = required_string(block, "providerCallId")?;
                    validate_runtime_identity("providerHostedSearchCallId", call_id)?;
                    if !hosted_search_ids.insert(call_id) {
                        return Err(LocalAgentStoreError::new(
                            "session_event_invalid",
                            "Duplicate hosted search call ID in context.",
                        ));
                    }
                }
                _ => {
                    return Err(LocalAgentStoreError::new(
                        "session_event_invalid",
                        "Invalid context message block kind.",
                    ))
                }
            }
        }
        if role == "tool" && (blocks.len() != 1 || result_count != 1) {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Tool messages must contain exactly one toolResult block.",
            ));
        }
        validate_context_items(
            message
                .get("filesystemReferences")
                .expect("validated filesystem references"),
            "filesystemReferences",
        )?;
        if role != "user"
            && message
                .get("filesystemReferences")
                .and_then(Value::as_array)
                .is_some_and(|references| !references.is_empty())
        {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Context filesystemReferences require user messages.",
            ));
        }
    }
    Ok(())
}

pub(super) fn validate_truncated_call_inputs(payload: &Value) -> Result<(), LocalAgentStoreError> {
    let invalid = || {
        LocalAgentStoreError::new(
            "provider_truncated_calls_invalid",
            "Only rejected raw calls may accompany a truncated Agent failure.",
        )
    };
    if payload["outcome"] != "failed"
        || payload["purpose"] != "agent"
        || payload["error"]["code"] != "provider_output_truncated"
    {
        return Err(invalid());
    }
    let calls = payload["toolCallInputs"]
        .as_array()
        .filter(|calls| !calls.is_empty())
        .ok_or_else(invalid)?;
    let mut ids = std::collections::HashSet::new();
    let mut provider_ids = std::collections::HashSet::new();
    for call in calls {
        exact_object(
            call,
            &["callId", "providerCallId", "toolName", "arguments", "error"],
            &["thoughtSignature"],
        )?;
        let id = required_string(call, "callId")?;
        let provider_id = required_string(call, "providerCallId")?;
        validate_id("callId", id)?;
        validate_runtime_identity("providerCallId", provider_id)?;
        required_string(call, "toolName")?;
        if !call["arguments"].is_string()
            || !ids.insert(id)
            || !provider_ids.insert(provider_id)
            || !matches!(
                call["error"]["code"].as_str(),
                Some("provider_output_truncated" | "provider_tool_alias_unknown")
            )
        {
            return Err(invalid());
        }
        if call.get("thoughtSignature").is_some() {
            required_string(call, "thoughtSignature")?;
        }
        validate_input_rejection_error(&call["error"])?;
    }
    Ok(())
}

pub(super) fn validate_provider_turn_output_blocks(
    value: &Value,
    ordered_call_ids: &Value,
) -> Result<(), LocalAgentStoreError> {
    let blocks = value
        .as_array()
        .filter(|blocks| !blocks.is_empty())
        .ok_or_else(|| {
            LocalAgentStoreError::new(
                "session_event_invalid",
                "provider.turn.settled orderedOutputBlocks must be a nonempty array.",
            )
        })?;
    let expected_call_ids = ordered_call_ids
        .as_array()
        .expect("validated orderedCallIds")
        .iter()
        .map(|value| value.as_str().expect("validated orderedCallId"))
        .collect::<Vec<_>>();
    let mut previous_output_index = None;
    let mut call_ids = Vec::new();
    let mut all_call_ids = std::collections::HashSet::new();
    let mut provider_call_ids = std::collections::HashSet::new();
    let mut projection_refs = std::collections::HashSet::new();
    let mut final_message_count = 0usize;
    for block in blocks {
        let output_index = block
            .get("outputIndex")
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Provider output block lacks a nonnegative integer outputIndex.",
                )
            })?;
        if previous_output_index.is_some_and(|previous| output_index <= previous) {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Provider output blocks are not in increasing outputIndex order.",
            ));
        }
        previous_output_index = Some(output_index);
        let kind = required_string(block, "kind")?;
        let item = block
            .get("item")
            .filter(|item| item.is_object())
            .ok_or_else(|| {
                LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Provider output block lacks a native item.",
                )
            })?;
        match kind {
            "reasoning" => {
                exact_object(block, &["outputIndex", "kind", "item"], &[])?;
                if item.get("type").and_then(Value::as_str) != Some("reasoning") {
                    return Err(LocalAgentStoreError::new(
                        "session_event_invalid",
                        "Reasoning block type differs from native item.",
                    ));
                }
            }
            "narrative" => {
                exact_object(block, &["outputIndex", "kind", "narrativeId", "item"], &[])?;
                let id = required_string(block, "narrativeId")?;
                validate_id("narrativeId", id)?;
                if item.get("type").and_then(Value::as_str) != Some("message")
                    || !projection_refs.insert(("narrative", id))
                {
                    return Err(LocalAgentStoreError::new(
                        "session_event_invalid",
                        "Invalid or duplicate narrative block.",
                    ));
                }
            }
            "finalMessage" => {
                exact_object(block, &["outputIndex", "kind", "messageId", "item"], &[])?;
                let id = required_string(block, "messageId")?;
                validate_id("messageId", id)?;
                final_message_count += 1;
                if item.get("type").and_then(Value::as_str) != Some("message")
                    || !projection_refs.insert(("message", id))
                {
                    return Err(LocalAgentStoreError::new(
                        "session_event_invalid",
                        "Invalid or duplicate finalMessage block.",
                    ));
                }
            }
            "toolCall" | "toolCallRejected" => {
                let mut fields = vec![
                    "outputIndex",
                    "kind",
                    "callId",
                    "providerCallId",
                    "toolName",
                    "item",
                ];
                if kind == "toolCallRejected" {
                    fields.push("error");
                    validate_input_rejection_error(&block["error"])?;
                }
                exact_object(block, &fields, &[])?;
                let call_id = required_string(block, "callId")?;
                let provider_call_id = required_string(block, "providerCallId")?;
                validate_id("callId", call_id)?;
                validate_runtime_identity("providerCallId", provider_call_id)?;
                required_string(block, "toolName")?;
                required_string(item, "name")?;
                if item.get("type").and_then(Value::as_str) != Some("function_call")
                    || item.get("call_id").and_then(Value::as_str) != Some(provider_call_id)
                    || !item.get("arguments").is_some_and(Value::is_string)
                    || !all_call_ids.insert(call_id)
                    || !provider_call_ids.insert(provider_call_id)
                {
                    return Err(LocalAgentStoreError::new(
                        "session_event_invalid",
                        "toolCall block differs from native item.",
                    ));
                }
                if kind == "toolCall" {
                    call_ids.push(call_id);
                }
            }
            "providerHosted" => {
                exact_object(
                    block,
                    &[
                        "outputIndex",
                        "kind",
                        "activityId",
                        "providerCallId",
                        "providerToolType",
                        "item",
                    ],
                    &[],
                )?;
                let activity_id = required_string(block, "activityId")?;
                let provider_call_id = required_string(block, "providerCallId")?;
                validate_id("activityId", activity_id)?;
                validate_runtime_identity("providerCallId", provider_call_id)?;
                if required_string(block, "providerToolType")? != "web_search"
                    || item.get("id").and_then(Value::as_str) != Some(provider_call_id)
                    || !crate::llm_transport::valid_responses_hosted_search_item(item)
                    || !provider_call_ids.insert(provider_call_id)
                    || !projection_refs.insert(("activity", activity_id))
                {
                    return Err(LocalAgentStoreError::new(
                        "session_event_invalid",
                        "providerHosted block differs from native item.",
                    ));
                }
            }
            _ => {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Invalid provider output block kind.",
                ));
            }
        }
    }
    let narratives = blocks
        .iter()
        .filter(|block| block.get("kind").and_then(Value::as_str) == Some("narrative"))
        .collect::<Vec<_>>();
    let commentary_only = !narratives.is_empty()
        && narratives.iter().all(|block| {
            block
                .get("item")
                .and_then(|item| item.get("phase"))
                .and_then(Value::as_str)
                == Some("commentary")
        });
    if call_ids != expected_call_ids
        || final_message_count > 1
        || all_call_ids.is_empty() && final_message_count != 1 && !commentary_only
        || !all_call_ids.is_empty() && final_message_count != 0
    {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "Provider output blocks differ from completion record.",
        ));
    }
    Ok(())
}

pub(super) fn validate_context_items(
    value: &Value,
    field: &str,
) -> Result<(), LocalAgentStoreError> {
    let items = value.as_array().ok_or_else(|| {
        LocalAgentStoreError::new(
            "session_event_invalid",
            format!("Context {field} must be an array."),
        )
    })?;
    let mut item_ids = std::collections::HashSet::new();
    for item in items {
        exact_object(item, &["itemId", "label"], &[])?;
        let item_id = required_string(item, "itemId")?;
        validate_id("itemId", item_id)?;
        if !item_ids.insert(item_id) {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                format!("Duplicate context {field} itemId."),
            ));
        }
        required_string(item, "label")?;
    }
    Ok(())
}

pub(super) fn validate_context_tools(value: &Value) -> Result<(), LocalAgentStoreError> {
    let tools = value.as_array().ok_or_else(|| {
        LocalAgentStoreError::new("session_event_invalid", "Context tools must be an array.")
    })?;
    let mut canonical_names = std::collections::HashSet::new();
    let mut wire_names = std::collections::HashSet::new();
    for tool in tools {
        let has_plugin_uri = tool.get("pluginUri").is_some();
        exact_object(
            tool,
            &[
                "itemId",
                "label",
                "canonicalName",
                "wireName",
                "origin",
                "availability",
            ],
            if has_plugin_uri { &["pluginUri"] } else { &[] },
        )?;
        let item_id = required_string(tool, "itemId")?;
        let label = required_string(tool, "label")?;
        let canonical_name = required_string(tool, "canonicalName")?;
        let wire_name = required_string(tool, "wireName")?;
        validate_id("canonicalName", canonical_name)?;
        validate_id("wireName", wire_name)?;
        if item_id != canonical_name || label != wire_name {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Context tool itemId and label must match canonicalName and wireName exactly.",
            ));
        }
        if !canonical_names.insert(canonical_name) || !wire_names.insert(wire_name) {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Duplicate canonicalName or wireName in context tools.",
            ));
        }
        let origin = required_string(tool, "origin")?;
        if !matches!(
            origin,
            "coreBuiltin" | "extension" | "sessionControl" | "providerHosted"
        ) || required_string(tool, "availability")? != "callable"
        {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Invalid context tool origin or availability.",
            ));
        }
        if origin == "providerHosted"
            && (canonical_name != "web.search" || wire_name != "web_search" || has_plugin_uri)
        {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Provider-hosted context tool must be web_search.",
            ));
        } else if origin == "extension" {
            let plugin_uri = required_string(tool, "pluginUri")?;
            if !plugin_uri.starts_with("plugin://")
                || plugin_uri.split('@').count() != 2
                || plugin_uri.chars().any(char::is_whitespace)
            {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Extension context tool lacks a valid pluginUri.",
                ));
            }
        } else if has_plugin_uri {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Core and session control context tools cannot include pluginUri.",
            ));
        }
    }
    Ok(())
}

pub(super) fn validate_context_partitions(value: &Value) -> Result<(), LocalAgentStoreError> {
    const ORDER: [&str; 7] = [
        "instructions",
        "sessionControls",
        "tools",
        "workspaceBindings",
        "contextProviders",
        "journalMessages",
        "filesystemReferences",
    ];
    let partitions = value.as_array().ok_or_else(|| {
        LocalAgentStoreError::new(
            "session_event_invalid",
            "Context partitions must be an array.",
        )
    })?;
    if partitions.len() != ORDER.len() {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "Expected seven context partitions in fixed order.",
        ));
    }
    let mut total_shape_units = 0_u64;
    for (index, partition) in partitions.iter().enumerate() {
        exact_object(partition, &["kind", "itemCount", "requestShapeUnits"], &[])?;
        if required_string(partition, "kind")? != ORDER[index] {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Invalid context partition order or kind.",
            ));
        }
        required_u64(partition, "itemCount")?;
        total_shape_units = total_shape_units
            .checked_add(required_u64(partition, "requestShapeUnits")?)
            .ok_or_else(|| {
                LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Context partition requestShapeUnits overflow.",
                )
            })?;
    }
    if total_shape_units == 0 {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "Context partition requestShapeUnits cannot all be zero.",
        ));
    }
    Ok(())
}
