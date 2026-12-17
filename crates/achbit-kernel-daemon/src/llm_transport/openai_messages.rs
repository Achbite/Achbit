use super::*;

pub(crate) fn openai_compatible_request_body(
    profile: &ResolvedLlmProfile,
    messages: &[LocalProviderMessage],
    tools: &[LlmToolDefinition],
    stream: bool,
) -> Value {
    let compatibility = provider_thinking_compatibility(profile);
    // Older frozen Kimi search receipts used an envelope. Only the originating
    // search call owns that encoding; arbitrary file text is always literal.
    let mut searches = std::collections::HashSet::new();
    let wire_messages: Vec<_> = messages
        .iter()
        .map(|message| {
            let mut wire = openai_compatible_message(message, compatibility);
            if compatibility == ProviderThinkingCompatibility::Moonshot {
                if let Some(calls) = &message.tool_calls {
                    searches.extend(
                        calls
                            .iter()
                            .filter(|call| call.name == "web_search")
                            .map(|call| call.provider_call_id.as_str()),
                    );
                }
                if message.role == "tool"
                    && message
                        .provider_call_id
                        .as_deref()
                        .is_some_and(|id| searches.remove(id))
                {
                    wire["content"] = json!(provider_tool_content(&message.content, compatibility));
                }
            }
            wire
        })
        .collect();
    let mut body = json!({
        "model": profile.model,
        "messages": wire_messages,
        "stream": stream,
        "max_tokens": profile
            .max_output_tokens
            .expect("resolved Provider runtime has maxOutputTokens")
    });
    if !matches!(
        compatibility,
        ProviderThinkingCompatibility::DeepSeek | ProviderThinkingCompatibility::Moonshot
    ) && !openai_reasoning_enabled(profile)
    {
        if let Some(temperature) = profile.temperature {
            body["temperature"] = json!(temperature);
        }
    }
    if compatibility == ProviderThinkingCompatibility::DashScopeQwen {
        if let Some(thinking) = &profile.thinking {
            body["enable_thinking"] = json!(thinking == "enabled");
        }
        if profile.thinking.as_deref() != Some("disabled") {
            if let Some(effort) = &profile.reasoning_effort {
                body["reasoning_effort"] = json!(effort);
            }
        }
    } else {
        let effort_only = (compatibility == ProviderThinkingCompatibility::Moonshot
            && kimi_supports_reasoning_effort(&profile.model))
            || is_openai_gpt6(profile);
        let effort = if effort_only && profile.thinking.as_deref() == Some("disabled") {
            Some("none")
        } else {
            profile.reasoning_effort.as_deref()
        };
        if let Some(effort) = effort
            .filter(|_| compatibility != ProviderThinkingCompatibility::Moonshot || effort_only)
        {
            body["reasoning_effort"] = json!(effort);
        }
        if let Some(thinking) = profile
            .thinking
            .as_ref()
            .filter(|_| !effort_only && crate::llm_protocol::gemini_chat_efforts(profile).is_none())
        {
            body["thinking"] = if compatibility == ProviderThinkingCompatibility::Moonshot
                && profile.model.starts_with("kimi-k2.7-code")
                && thinking == "enabled"
            {
                json!({ "type": "enabled", "keep": "all" })
            } else {
                json!({ "type": thinking })
            };
        }
    }
    if is_openai_gpt6(profile) {
        let output = body.as_object_mut().unwrap().remove("max_tokens").unwrap();
        body["max_completion_tokens"] = output;
    }
    if compatibility == ProviderThinkingCompatibility::Glm && stream && !tools.is_empty() {
        body["tool_stream"] = json!(true);
    }
    if !tools.is_empty() {
        body["tools"] = json!(tools
            .iter()
            .map(|tool| json!({
                "type": "function",
                "function": {
                    "name": tool.name,
                    "description": tool.description,
                    "parameters": tool.input_schema
                }
            }))
            .collect::<Vec<_>>());
    }
    body
}

fn effort_enabled(profile: &ResolvedLlmProfile) -> bool {
    profile.thinking.as_deref() != Some("disabled")
        && profile
            .reasoning_effort
            .as_deref()
            .is_some_and(|effort| effort != "none")
}

pub(super) fn responses_request_body(
    profile: &ResolvedLlmProfile,
    messages: &[LocalProviderMessage],
    tools: &[LlmToolDefinition],
    hosted_tools: &[LocalProviderHostedTool],
    stream: bool,
) -> Result<Value, ProviderTransportError> {
    let policy = crate::llm_protocol::ResponsesPolicy::resolve(profile);
    let mut provider_tools = tools
        .iter()
        .map(|tool| {
            json!({
                "type": "function",
                "name": tool.name,
                "description": tool.description,
                "parameters": tool.input_schema,
                // Preserve optional Kernel arguments, including explicit terminal opt-in.
                "strict": false,
            })
        })
        .collect::<Vec<_>>();
    for tool in hosted_tools {
        if tool.tool_type != "webSearch" || tool.provider_tool_type != "web_search" {
            return Err(ProviderTransportError::message(
                "provider_hosted_tool_invalid",
                "Invalid Responses hosted tool contract.",
            ));
        }
        provider_tools.push(json!({ "type": "web_search" }));
    }
    let mut input = responses_input(messages)?;
    join_leading_system_text(&mut input);
    let mut body = json!({
        "model": profile.model,
        "input": input,
        "stream": stream,
        "max_output_tokens": profile
            .max_output_tokens
            .expect("resolved Provider runtime has maxOutputTokens"),
    });
    let effort = if profile.thinking.as_deref() == Some("disabled") {
        Some("none")
    } else {
        profile.reasoning_effort.as_deref()
    };
    if let Some(effort) = effort {
        body["reasoning"] = json!({ "effort": effort });
    }
    if !matches!(
        provider_thinking_compatibility(profile),
        ProviderThinkingCompatibility::DeepSeek | ProviderThinkingCompatibility::Moonshot
    ) && !openai_reasoning_enabled(profile)
    {
        if let Some(temperature) = profile.temperature {
            body["temperature"] = json!(temperature);
        }
    }
    if !provider_tools.is_empty() {
        body["tools"] = Value::Array(provider_tools);
    }
    let mut include = Vec::new();
    if policy.codex {
        let instructions = messages
            .iter()
            .take_while(|m| m.role == "system")
            .map(|m| m.content.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        body["instructions"] = json!(instructions);
        let input = body["input"].as_array_mut().expect("Responses input");
        let prefix_len = input
            .iter()
            .take_while(|item| item["role"] == "system")
            .count();
        input.drain(..prefix_len);
        for item in input {
            // Codex accepts reasoning content, but not its output-only status.
            // Encode a request copy; the original Provider item stays in the journal.
            if item["type"] == "reasoning" {
                item.as_object_mut()
                    .expect("validated reasoning item")
                    .remove("status");
            }
            if item["role"] == "system" {
                item["role"] = json!("developer");
            }
        }
        body.as_object_mut().unwrap().remove("max_output_tokens");
        body.as_object_mut().unwrap().remove("temperature");
        body["parallel_tool_calls"] = json!(true);
    } else {
        for item in body["input"].as_array_mut().expect("Responses input") {
            if item["role"] != "system" {
                continue;
            }
            item["role"] = json!(policy.instruction_role);
            if let Some(text) = item["content"]
                .as_array()
                .filter(|parts| parts.len() == 1)
                .and_then(|parts| parts[0].get("text"))
                .and_then(Value::as_str)
                .map(str::to_owned)
            {
                item["content"] = json!(text);
            }
        }
    }
    if policy.stateless_metadata {
        body["store"] = json!(false);
        include.push("reasoning.encrypted_content");
        if effort_enabled(profile) {
            body["reasoning"]["summary"] = json!("auto");
        }
    }
    if !hosted_tools.is_empty()
        && matches!(
            profile.connection.adapter_id.as_str(),
            "openai" | "openai-codex"
        )
    {
        include.push("web_search_call.action.sources");
    }
    if !include.is_empty() {
        body["include"] = json!(include);
    }
    Ok(body)
}

// Session retains one receipt per slice. Only the leading plain-text instructions share a wire item.
fn join_leading_system_text(input: &mut Vec<Value>) {
    let sections: Vec<_> = input
        .iter()
        .map_while(|item| {
            let [part] = item["content"].as_array()?.as_slice() else {
                return None;
            };
            if item["role"] == "system" && part["type"] == "input_text" {
                part["text"].as_str()
            } else {
                None
            }
        })
        .collect();
    let count = sections.len();
    if count > 1 {
        input[0]["content"][0]["text"] = json!(sections.join("\n\n"));
        input.drain(1..count);
    }
}

pub(super) fn responses_input(
    messages: &[LocalProviderMessage],
) -> Result<Vec<Value>, ProviderTransportError> {
    let mut input = Vec::new();
    for message in messages {
        if let Some(blocks) = &message.provider_output_blocks {
            if message.role != "assistant" {
                return Err(ProviderTransportError::message(
                    "provider_envelope_invalid",
                    "Responses providerOutputBlocks require an assistant message.",
                ));
            }
            if blocks.is_empty() {
                return Err(ProviderTransportError::message(
                    "provider_envelope_invalid",
                    "Responses providerOutputBlocks cannot be empty.",
                ));
            }
            for block in blocks {
                let item = block.get("item").ok_or_else(|| {
                    ProviderTransportError::message(
                        "provider_envelope_invalid",
                        "Responses providerOutputBlock lacks a native item.",
                    )
                })?;
                if !valid_responses_replay_item(item) {
                    return Err(ProviderTransportError::message(
                        "provider_envelope_invalid",
                        "Invalid native item in Responses providerOutputBlock.",
                    ));
                }
                input.push(item.clone());
            }
            continue;
        }
        if let Some(provider_items) = &message.provider_items {
            for item in provider_items {
                if !valid_responses_hosted_search_item(item) {
                    return Err(ProviderTransportError::message(
                        "provider_envelope_invalid",
                        "Invalid Responses providerItems contract.",
                    ));
                }
                input.push(item.clone());
            }
        }
        let role = message.role.as_str();
        let content = &message.content;
        if role == "tool" {
            let call_id = message
                .provider_call_id
                .as_deref()
                .filter(|call_id| !call_id.trim().is_empty())
                .ok_or_else(|| {
                    ProviderTransportError::message(
                        "provider_envelope_invalid",
                        "Responses tool message lacks providerCallId.",
                    )
                })?;
            input.push(json!({"type":"function_call_output","call_id":call_id,"output":content}));
            continue;
        }
        if !content.is_empty() || !message.image_data.is_empty() {
            let mut parts = Vec::new();
            if !content.is_empty() {
                parts.push(json!({"type": if role == "assistant" {"output_text"} else {"input_text"}, "text":content}));
            }
            parts.extend(message.image_data.iter().map(
                |image| json!({"type":"input_image","image_url":image.data_url(),"detail":"auto"}),
            ));
            input.push(json!({
                "type": "message",
                "role": role,
                "content": parts,
            }));
        }
        for call in message.tool_calls.iter().flatten() {
            let arguments = match &call.input {
                Value::String(text) => text.clone(),
                value => serde_json::to_string(value).map_err(|error| {
                    ProviderTransportError::message(
                        "provider_request_encode_failed",
                        format!("Cannot encode Responses function_call arguments: {error}"),
                    )
                })?,
            };
            input.push(json!({
                "type": "function_call",
                "call_id": call.provider_call_id,
                "name": call.name,
                "arguments": arguments,
            }));
        }
    }
    Ok(input)
}

pub(crate) fn valid_responses_hosted_search_item(item: &Value) -> bool {
    item.get("type").and_then(Value::as_str) == Some("web_search_call")
        && item
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| !id.trim().is_empty())
        && matches!(
            item.get("status").and_then(Value::as_str),
            Some("completed" | "failed")
        )
        // Responses may complete a search without exposing its action details.
        && item.get("action").is_none_or(Value::is_object)
}

fn valid_responses_replay_item(item: &Value) -> bool {
    match item.get("type").and_then(Value::as_str) {
        Some("message") => {
            item.get("role").and_then(Value::as_str) == Some("assistant")
                && item.get("content").is_some_and(Value::is_array)
        }
        Some("reasoning") => item.is_object(),
        Some("function_call") => {
            item.get("call_id")
                .and_then(Value::as_str)
                .is_some_and(|value| !value.trim().is_empty())
                && item
                    .get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|value| !value.trim().is_empty())
                && item.get("arguments").and_then(Value::as_str).is_some()
        }
        Some("web_search_call") => valid_responses_hosted_search_item(item),
        _ => false,
    }
}

pub(super) fn openai_compatible_message(
    message: &LocalProviderMessage,
    compatibility: ProviderThinkingCompatibility,
) -> Value {
    let role = message.role.as_str();
    match role {
        "assistant" => {
            let mut output = json!({
                "role": "assistant",
                "content": message.content
            });
            if let Some(reasoning) = &message.reasoning_content {
                output[if matches!(
                    compatibility,
                    ProviderThinkingCompatibility::DeepSeek
                        | ProviderThinkingCompatibility::Glm
                        | ProviderThinkingCompatibility::Moonshot
                        | ProviderThinkingCompatibility::DashScopeQwen
                ) {
                    "reasoning_content"
                } else {
                    "reasoning"
                }] = json!(reasoning);
            }
            let calls = message
                .tool_calls
                .iter()
                .flatten()
                .map(openai_tool_call)
                .collect::<Vec<_>>();
            if !calls.is_empty() {
                output["tool_calls"] = Value::Array(calls);
                if compatibility == ProviderThinkingCompatibility::DeepSeek
                    && output.get("reasoning_content").is_none()
                {
                    // DeepSeek V4 rejects both an omitted field and JSON null
                    // when a thinking-mode tool-call message is replayed. An
                    // empty string is the accepted wire representation for a
                    // sub-turn where the Provider emitted no reasoning text;
                    // this does not invent reasoning in Session state.
                    output["reasoning_content"] = json!("");
                }
            }
            output
        }
        "tool" => json!({
            "role": "tool",
            "tool_call_id": message.provider_call_id.as_deref()
                .expect("validated tool message has providerCallId"),
            "content": message.content
        }),
        "user" if !message.image_data.is_empty() || !message.file_data.is_empty() => {
            let mut parts = vec![json!({"type":"text","text":message.content})];
            parts.extend(
                message
                    .image_data
                    .iter()
                    .map(|image| json!({"type":"image_url","image_url":{"url":image.data_url()}})),
            );
            parts.extend(message.file_data.iter().map(|file| {
                json!({
                    "type":"file", "file":{"filename":file.filename, "file_data":file.data_url()}
                })
            }));
            json!({"role":role,"content":parts})
        }
        _ => json!({
            "role": role,
            "content": message.content
        }),
    }
}

pub(super) fn provider_tool_content(
    content: &str,
    compatibility: ProviderThinkingCompatibility,
) -> String {
    let text = content.to_owned();
    if compatibility == ProviderThinkingCompatibility::Moonshot {
        if let Ok(result) = serde_json::from_str::<Value>(&text) {
            if result["outcome"] == "completed" && result["output"]["provider"] == "kimi-formula" {
                if let Some(output) = result["output"]["providerContent"].as_str() {
                    return output.to_string();
                }
            }
        }
    }
    text
}

pub(super) fn openai_tool_call(call: &LocalProviderToolCall) -> Value {
    let mut value = json!({
        "id": call.provider_call_id,
        "type": "function",
        "function": {
            "name": call.name,
            "arguments": match &call.input {
                Value::String(text) => text.clone(),
                value => value.to_string(),
            }
        }
    });
    if let Some(signature) = &call.thought_signature {
        value["extra_content"] = json!({"google": {"thought_signature": signature}});
    }
    value
}
