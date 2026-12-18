use super::*;

pub(crate) async fn local_agent_provider_stream(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    provider_stream(state, headers, body, false).await
}

/// The Host constructs every byte of the model request from the live single-use ticket.
/// This path accepts only the ticket identity and lease, never free-form model input or tools.
pub(crate) async fn evidence_reviewer_stream(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
    Json(ticket): Json<Value>,
) -> Response {
    let request_id = format!(
        "evidence-review-{}",
        ticket["approvalId"].as_str().unwrap_or("unknown")
    );
    if !state.local_agent.authorize(&headers) {
        return local_provider_error(
            &request_id,
            "session_service_unauthorized",
            "Session Service authorization required",
        );
    }
    let (lease, body) = match crate::collaboration::network::begin_review(&state, ticket).await {
        Ok(body) => body,
        Err(reason) => {
            return local_provider_error(&request_id, "evidence_review_unavailable", &reason)
        }
    };
    let (parts, mut upstream) = provider_stream(state, headers, body, true)
        .await
        .into_parts();
    // Dropping the actual upstream response closes the provider connection when the user revokes
    // the ticket, the attempt ends, or the approval lease expires.
    let stream = async_stream::stream! {
        use axum::body::HttpBody;
        if !matches!(lease.active().await,Ok(true)){return}
        let revoked=lease.revoked();
        tokio::pin!(revoked);
        loop {
            let frame=tokio::select! {biased;
                _=&mut revoked=>break,
                frame=std::future::poll_fn(|cx|std::pin::Pin::new(&mut upstream).poll_frame(cx))=>frame,
            };
            match frame {
                Some(Ok(frame))=>if let Ok(bytes)=frame.into_data(){yield Ok(bytes)},
                Some(Err(error))=>{yield Err(error);break},
                None=>break,
            }
        }
    };
    Response::from_parts(parts, axum::body::Body::from_stream(stream))
}

async fn provider_stream(
    state: AppState,
    headers: HeaderMap,
    body: Value,
    ledger_review: bool,
) -> Response {
    if !state.local_agent.authorize(&headers) {
        return local_provider_error(
            body.get("requestId")
                .and_then(Value::as_str)
                .unwrap_or("unknown"),
            "session_service_unauthorized",
            "Invalid session service transport token.",
        );
    }
    let rejected_request_id = body
        .get("requestId")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or("unknown")
        .to_string();
    let body: LocalProviderRequest = match serde_json::from_value(body) {
        Ok(body) => body,
        Err(_) => {
            return local_provider_error(
                &rejected_request_id,
                "provider_request_shape_invalid",
                "Provider request fields differ from the closed protocol.",
            )
        }
    };
    if body.protocol_version != "achbit.local-agent" {
        return local_provider_error(
            &body.request_id,
            "provider_request_version_invalid",
            "Invalid provider request version.",
        );
    }
    if let Err(message) = validate_local_provider_request(&body) {
        return local_provider_error(&body.request_id, "provider_request_shape_invalid", &message);
    }
    let request_id = body.request_id.clone();
    match state
        .local_agent
        .journal
        .run_is_settled(&body.session_id, &body.run_id)
    {
        Ok(true) => {
            return local_provider_error(
                &request_id,
                "provider_run_settled",
                "Provider request references a finished run.",
            );
        }
        Ok(false) => {}
        Err(error) => {
            return local_provider_error(&request_id, error.code, &error.message);
        }
    }
    let frozen_provider_runtime = match state.local_agent.journal.run_provider_runtime(
        &body.session_id,
        &body.run_id,
        &body.purpose,
    ) {
        Ok(runtime) => runtime,
        Err(error) => {
            return local_provider_error(&request_id, error.code, &error.message);
        }
    };
    if body.provider_runtime_ref != frozen_provider_runtime.provider_runtime_ref
        || body.profile_id != frozen_provider_runtime.profile_id
        || !output_budget_allowed(
            &body.purpose,
            body.max_output_tokens,
            frozen_provider_runtime.max_output_tokens,
        )
    {
        return local_provider_error(
            &request_id,
            "provider_runtime_snapshot_mismatch",
            "Provider request differs from the runtime snapshot pinned at run.started.",
        );
    }
    if frozen_provider_runtime.api_surface != "responses"
        && body.messages.iter().any(|message| {
            message
                .provider_items
                .as_ref()
                .is_some_and(|items| !items.is_empty())
                || message
                    .provider_output_blocks
                    .as_ref()
                    .is_some_and(|blocks| !blocks.is_empty())
        })
    {
        return local_provider_error(
            &request_id,
            "provider_item_api_surface_mismatch",
            "Native provider response items can only be replayed on the Responses API surface.",
        );
    }
    if let Err((code, message)) = validate_provider_search_binding(
        &frozen_provider_runtime,
        &body.purpose,
        &body.hosted_tools,
    ) {
        return local_provider_error(&request_id, code, message);
    }
    // The separately authenticated collaboration grant already fixed a zero-resource, answer-only request.
    if !ledger_review {
        let frozen_workspace_ids = match state.local_agent.journal.provider_workspace_binding_ids(
            &body.session_id,
            &body.run_id,
            &body.request_id,
        ) {
            Ok(bindings) => bindings,
            Err(error) => {
                return local_provider_error(&request_id, error.code, &error.message);
            }
        };
        let request_workspace_ids = body
            .workspace_bindings
            .iter()
            .map(|binding| binding.workspace_id.clone())
            .collect::<Vec<_>>();
        if request_workspace_ids != frozen_workspace_ids {
            return local_provider_error(
                &request_id,
                "provider_workspace_snapshot_mismatch",
                "Provider request resources differ from its committed resource view.",
            );
        }
    }
    let runtime = state.local_agent.provider_runtimes.resolve(
        &body.session_id,
        &body.run_id,
        &body.provider_runtime_ref,
        &body.profile_id,
        frozen_provider_runtime.reasoning_effort_override.as_deref(),
    );
    let runtime = match runtime {
        Ok(runtime) => runtime,
        Err(error) => {
            return local_provider_error(&request_id, "provider_runtime_unavailable", &error);
        }
    };
    if runtime.snapshot().max_output_tokens != frozen_provider_runtime.max_output_tokens {
        return local_provider_error(
            &request_id,
            "provider_output_budget_mismatch",
            "Provider runtime output limit differs from the limit pinned at run.started.",
        );
    }
    if runtime
        .snapshot()
        .minimum_output_tokens
        .is_some_and(|floor| body.max_output_tokens < floor)
    {
        return local_provider_error(
            &request_id,
            "provider_output_budget_mismatch",
            "Requested output limit below the minimum for this provider route.",
        );
    }
    if runtime.snapshot().file_input_media_types != frozen_provider_runtime.file_input_media_types {
        return local_provider_error(
            &request_id,
            "provider_file_capability_mismatch",
            "Provider file input capabilities differ from the runtime pinned at run.started.",
        );
    }
    let mut request_envelope = ProviderRequestInput {
        request_context: Some(ProviderRequestContext {
            session_id: body.session_id.clone(),
            purpose: body.purpose.clone(),
        }),
        answer_only: body.response_constraint == "answerOnly",
        response_format: body.response_format,
        messages: body.messages,
        tools: body.tools,
        hosted_tools: body.hosted_tools,
    };
    if let Err(error) = crate::conversation_api::resolve_provider_images(
        &state,
        &body.session_id,
        &mut request_envelope.messages,
        runtime.profile().image_input,
    )
    .await
    {
        return local_provider_error(&request_id, "provider_image_input_failed", &error);
    }
    if let Err(error) = crate::conversation_api::resolve_provider_files(
        &state,
        &body.session_id,
        &mut request_envelope.messages,
        &runtime.snapshot().file_input_media_types,
    ) {
        return local_provider_error(&request_id, "provider_file_input_failed", &error);
    }
    let archive_directory = state
        .local_agent
        .kernel
        .session_output_directory(&body.session_id)
        .join(format!(
            "provider-{}",
            crate::local_agent_kernel::output_directory_key(&request_id)
        ));
    let archive_directory = if let Some(attempt) = &body.provider_attempt_id {
        archive_directory.join(format!(
            "attempt-{}",
            crate::local_agent_kernel::output_directory_key(attempt)
        ))
    } else {
        archive_directory
    };
    let archive_identity = json!({
        "providerAttemptId": body.provider_attempt_id, "attempt": body.attempt,
        "sessionId": body.session_id,
        "runId": body.run_id,
        "requestId": request_id,
        "purpose": body.purpose,
        "profileId": body.profile_id,
    });
    let mut profile = runtime.profile();
    // Only this request's transport copy changes. A later turn can use the full ceiling.
    profile.max_output_tokens = Some(body.max_output_tokens);
    if let Err(error) = crate::model_auth::authorize(&state, &mut profile).await {
        return local_provider_error(&request_id, "provider_authentication_failed", &error);
    }
    local_agent_provider_stream_response(
        state.local_agent.provider_transport.client.clone(),
        body.provider_attempt_id,
        profile,
        if body.purpose == "approvalReview" {
            runtime.review_request_context(&body.session_id, &request_id)
        } else {
            runtime.codex_request_context(&body.session_id)
        },
        request_envelope,
        request_id,
        archive_directory,
        archive_identity,
        state.model_usage.clone(),
    )
}

pub(super) fn output_budget_allowed(purpose: &str, requested: u32, ceiling: u32) -> bool {
    requested > 0
        && match purpose {
            "agent" | "contextCompaction" => requested <= ceiling,
            "approvalReview" => requested == ceiling,
            _ => false,
        }
}

fn valid_provider_text(value: &str) -> bool {
    !value.is_empty()
        && value.trim() == value
        && value.len() <= 512
        && !value.chars().any(char::is_control)
}

fn valid_provider_tool_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

pub(super) fn validate_local_provider_request(body: &LocalProviderRequest) -> Result<(), String> {
    if body.provider_attempt_id.is_some() != body.attempt.is_some()
        || body
            .provider_attempt_id
            .as_deref()
            .is_some_and(|id| !valid_provider_text(id))
        || body.attempt.is_some_and(|n| n == 0)
    {
        return Err("Invalid provider attempt identity or sequence number.".into());
    }

    for (name, value) in [
        ("requestId", body.request_id.as_str()),
        ("sessionId", body.session_id.as_str()),
        ("runId", body.run_id.as_str()),
    ] {
        if !valid_provider_text(value) {
            return Err(format!("Invalid provider request field {name}."));
        }
    }
    if !valid_provider_text(&body.profile_id) || !valid_provider_text(&body.provider_runtime_ref) {
        return Err("Invalid provider request profileId.".to_string());
    }
    if !matches!(body.response_constraint.as_str(), "normal" | "answerOnly") {
        return Err("Invalid provider request responseConstraint.".to_string());
    }
    if body.response_format.as_ref().is_some_and(|format| {
        !valid_provider_text(&format.name)
            || !format.schema.is_object()
            || body.response_constraint != "answerOnly"
            || !body.tools.is_empty()
            || !body.hosted_tools.is_empty()
    }) {
        return Err(
            "Structured output requires a name, object schema and a tool-free answerOnly request."
                .into(),
        );
    }
    match body.purpose.as_str() {
        "agent" => {
            if body.response_constraint != "normal" || body.max_output_tokens == 0 {
                return Err(
                    "Agent requests require normal and a positive output budget.".to_string(),
                );
            }
        }
        "contextCompaction" => {
            if body.response_constraint != "answerOnly" || body.max_output_tokens == 0 {
                return Err(
                    "Context compaction requires answerOnly and a positive output budget."
                        .to_string(),
                );
            }
        }
        "approvalReview" => {
            // Wire tool names are aliases; the Session resolves them against the
            // frozen run catalog and admits only fs.read/session.read evidence.
            let reading = body.response_constraint == "normal"
                && !body.tools.is_empty()
                && body.response_format.is_none();
            let deciding = body.response_constraint == "answerOnly"
                && body.tools.is_empty()
                && body.response_format.is_some();
            if (!reading && !deciding)
                || !body.hosted_tools.is_empty()
                || body.max_output_tokens == 0
            {
                return Err("Approval evidence collection requires normal and read tools. Final decisions require tool-free answerOnly and a structured decision format.".into());
            }
        }
        _ => return Err("Invalid provider request purpose.".to_string()),
    }
    let mut workspace_ids = std::collections::HashSet::new();
    for binding in &body.workspace_bindings {
        if !valid_provider_text(&binding.workspace_id)
            || binding.display_name.trim().is_empty()
            || binding.display_name.chars().count() > 120
            || !workspace_ids.insert(binding.workspace_id.as_str())
        {
            return Err("Invalid or duplicate provider request workspaceBindings.".to_string());
        }
    }
    let mut call_ids = std::collections::HashSet::new();
    for message in &body.messages {
        if !message.files.is_empty()
            && (message.role != "user"
                || message.files.len() > 8
                || message.files.iter().any(|file| {
                    !body
                        .workspace_bindings
                        .iter()
                        .any(|binding| binding.workspace_id == file.workspace_id)
                        || file.logical_path.trim().is_empty()
                        || file.display_name.trim().is_empty()
                        || file.media_type != "application/pdf"
                }))
        {
            return Err(
                "Files must reference user PDF attachments in the current directory set.".into(),
            );
        }
        if !message.images.is_empty()
            && (message.role != "user"
                || message.images.len() > 8
                || message.images.iter().any(|image| {
                    !body
                        .workspace_bindings
                        .iter()
                        .any(|binding| binding.workspace_id == image.workspace_id)
                        || image.logical_path.trim().is_empty()
                        || !matches!(
                            image.media_type.as_str(),
                            "image/png" | "image/jpeg" | "image/gif" | "image/webp"
                        )
                }))
        {
            return Err(
                "Images must reference user image attachments in the current directory set.".into(),
            );
        }
        if !matches!(
            message.role.as_str(),
            "system" | "user" | "assistant" | "tool"
        ) {
            return Err("Invalid provider request message role.".to_string());
        }
        if matches!(message.role.as_str(), "system" | "user")
            && (message.content.trim().is_empty()
                || message.reasoning_content.is_some()
                || message.reasoning_signature.is_some()
                || message.tool_call_id.is_some()
                || message.provider_call_id.is_some()
                || message.tool_calls.is_some()
                || message.provider_items.is_some()
                || message.provider_output_blocks.is_some())
        {
            return Err("Invalid provider system or user message structure.".to_string());
        }
        if message.role == "tool" {
            if message.reasoning_content.is_some()
                || message.reasoning_signature.is_some()
                || message.tool_calls.is_some()
                || message.provider_items.is_some()
                || message.provider_output_blocks.is_some()
                || message
                    .tool_call_id
                    .as_deref()
                    .is_none_or(|call_id| !valid_provider_text(call_id))
                || message
                    .provider_call_id
                    .as_deref()
                    .is_none_or(|call_id| !valid_provider_text(call_id))
            {
                return Err("Invalid provider tool message structure.".to_string());
            }
        } else if message.tool_call_id.is_some() || message.provider_call_id.is_some() {
            return Err("Only tool messages may carry toolCallId and providerCallId.".to_string());
        }
        if message.role != "tool" && message.tool_outcome.is_some() {
            return Err("Only tool messages may carry toolOutcome.".into());
        }
        if let Some(replay) = &message.provider_replay {
            replay.validate()?;
            if message.role != "assistant"
                || message.provider_output_blocks.is_some()
                || message.reasoning_signature.is_some()
                || message.provider_items.is_some()
            {
                return Err("provider_native_replay_message_invalid".into());
            }
            let ids: Vec<_> = replay
                .content
                .iter()
                .filter(|block| block["type"] == "tool_use")
                .map(|block| block["id"].as_str().unwrap())
                .collect();
            if ids
                != message
                    .tool_calls
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .map(|call| call.provider_call_id.as_str())
                    .collect::<Vec<_>>()
            {
                return Err("provider_native_replay_calls_mismatch".into());
            }
        }
        if message.role != "assistant" && message.reasoning_content.is_some() {
            return Err("Only assistant messages may carry reasoningContent.".to_string());
        }
        if message.role != "assistant" && message.reasoning_signature.is_some() {
            return Err("Only assistant messages may carry reasoningSignature.".to_string());
        }
        if message
            .reasoning_content
            .as_deref()
            .is_some_and(|reasoning| reasoning.trim().is_empty())
        {
            return Err("Provider reasoningContent cannot be empty.".to_string());
        }
        if message
            .reasoning_signature
            .as_deref()
            .is_some_and(|signature| signature.trim().is_empty())
        {
            return Err("Provider reasoningSignature cannot be empty.".to_string());
        }
        if message.reasoning_signature.is_some() && message.reasoning_content.is_none() {
            return Err("reasoningSignature requires reasoningContent.".to_string());
        }
        if message.role != "assistant" && message.tool_calls.is_some() {
            return Err("Only assistant messages may carry toolCalls.".to_string());
        }
        if message.role != "assistant" && message.provider_items.is_some() {
            return Err("Only assistant messages may carry providerItems.".to_string());
        }
        if message.role != "assistant" && message.provider_output_blocks.is_some() {
            return Err("Only assistant messages may carry providerOutputBlocks.".to_string());
        }
        let provider_items = message.provider_items.as_deref().unwrap_or_default();
        if body.purpose == "approvalReview"
            && (!provider_items.is_empty()
                || message
                    .provider_output_blocks
                    .as_ref()
                    .is_some_and(|blocks| {
                        blocks.iter().any(|block| block["kind"] == "providerHosted")
                    }))
        {
            return Err("Automatic approval cannot replay provider-hosted search.".into());
        }
        let mut provider_item_ids = std::collections::HashSet::new();
        for item in provider_items {
            let item_id = item.get("id").and_then(Value::as_str).unwrap_or_default();
            if !crate::llm_transport::valid_responses_hosted_search_item(item)
                || !valid_provider_text(item_id)
                || !provider_item_ids.insert(item_id)
            {
                return Err("Invalid or duplicate providerItems in provider request.".to_string());
            }
        }
        for call in message.tool_calls.as_deref().unwrap_or_default() {
            if !valid_provider_text(&call.call_id)
                || !valid_provider_text(&call.provider_call_id)
                || !valid_provider_tool_name(&call.name)
                || !(call.input.is_object() || call.input.is_string())
                || call
                    .thought_signature
                    .as_deref()
                    .is_some_and(|value| value.trim().is_empty())
                || !call_ids.insert(call.call_id.as_str())
            {
                return Err("Invalid or duplicate toolCalls in provider request.".to_string());
            }
        }
        if let Some(blocks) = message.provider_output_blocks.as_deref() {
            validate_provider_output_blocks(blocks)?;
            if !message.content.is_empty()
                || message.reasoning_content.is_some()
                || message.reasoning_signature.is_some()
                || message.tool_calls.is_some()
                || message.provider_items.is_some()
            {
                return Err(
                    "providerOutputBlocks cannot be combined with aggregate assistant fields."
                        .to_string(),
                );
            }
        }
        if message.role == "assistant"
            && message.content.is_empty()
            && message.reasoning_content.is_none()
            && message.provider_replay.is_none()
            && message.tool_calls.as_ref().is_none_or(Vec::is_empty)
            && provider_items.is_empty()
            && message
                .provider_output_blocks
                .as_ref()
                .is_none_or(Vec::is_empty)
        {
            return Err(
                "Provider request assistant message has neither content nor tool calls."
                    .to_string(),
            );
        }
    }
    let mut tool_names = std::collections::HashSet::new();
    for tool in &body.tools {
        if !valid_provider_tool_name(&tool.name)
            || tool.description.trim().is_empty()
            || !tool.input_schema.is_object()
            || !tool_names.insert(tool.name.as_str())
        {
            return Err(
                "Invalid or duplicate tool catalog entries in provider request.".to_string(),
            );
        }
    }
    if body.hosted_tools.len() > 1
        || body
            .hosted_tools
            .iter()
            .any(|tool| tool.tool_type != "webSearch" || tool.provider_tool_type != "web_search")
    {
        return Err("Invalid hostedTools in provider request.".to_string());
    }
    Ok(())
}

fn validate_provider_output_blocks(blocks: &[Value]) -> Result<(), String> {
    if blocks.is_empty() {
        return Err("providerOutputBlocks cannot be empty.".to_string());
    }
    let mut previous_output_index = None;
    let mut reference_ids = std::collections::HashSet::new();
    for block in blocks {
        let output_index = block
            .get("outputIndex")
            .and_then(Value::as_u64)
            .ok_or_else(|| "providerOutputBlock lacks outputIndex.".to_string())?;
        if previous_output_index.is_some_and(|previous| output_index <= previous) {
            return Err(
                "providerOutputBlocks are not in increasing outputIndex order.".to_string(),
            );
        }
        previous_output_index = Some(output_index);
        let kind = block
            .get("kind")
            .and_then(Value::as_str)
            .ok_or_else(|| "providerOutputBlock lacks kind.".to_string())?;
        let item = block
            .get("item")
            .filter(|item| item.is_object())
            .ok_or_else(|| "providerOutputBlock lacks a native item.".to_string())?;
        let valid = match kind {
            "reasoning" => item.get("type").and_then(Value::as_str) == Some("reasoning"),
            "narrative" => {
                item.get("type").and_then(Value::as_str) == Some("message")
                    && block
                        .get("narrativeId")
                        .and_then(Value::as_str)
                        .is_some_and(|id| valid_provider_text(id) && reference_ids.insert(id))
            }
            "finalMessage" => {
                item.get("type").and_then(Value::as_str) == Some("message")
                    && block
                        .get("messageId")
                        .and_then(Value::as_str)
                        .is_some_and(|id| valid_provider_text(id) && reference_ids.insert(id))
            }
            "toolCall" | "toolCallRejected" => {
                let provider_call_id = block.get("providerCallId").and_then(Value::as_str);
                item.get("type").and_then(Value::as_str) == Some("function_call")
                    && block
                        .get("callId")
                        .and_then(Value::as_str)
                        .is_some_and(valid_provider_text)
                    && block
                        .get("toolName")
                        .and_then(Value::as_str)
                        .is_some_and(valid_provider_text)
                    && provider_call_id.is_some_and(valid_provider_text)
                    && item.get("call_id").and_then(Value::as_str) == provider_call_id
            }
            "providerHosted" => {
                let provider_call_id = block.get("providerCallId").and_then(Value::as_str);
                block.get("providerToolType").and_then(Value::as_str) == Some("web_search")
                    && provider_call_id.is_some_and(valid_provider_text)
                    && item.get("id").and_then(Value::as_str) == provider_call_id
                    && crate::llm_transport::valid_responses_hosted_search_item(item)
            }
            _ => false,
        };
        if !valid {
            return Err("Invalid providerOutputBlock contract.".to_string());
        }
    }
    Ok(())
}

pub(super) fn validate_provider_search_binding(
    runtime: &RunProviderRuntime,
    purpose: &str,
    hosted_tools: &[LocalProviderHostedTool],
) -> Result<(), (&'static str, &'static str)> {
    let hosted_search_requested = hosted_tools.len() == 1
        && hosted_tools[0].tool_type == "webSearch"
        && hosted_tools[0].provider_tool_type == "web_search";
    match runtime.web_search_owner.as_str() {
        "providerHosted" => {
            let request_matches_purpose = match purpose {
                // The frozen binding is a capability ceiling, not a requirement to
                // expose search in every request. History handoff and unconfirmed
                // Plans narrow the tool surface; their compaction uses that surface.
                "agent" | "contextCompaction" => hosted_tools.is_empty() || hosted_search_requested,
                "approvalReview" => hosted_tools.is_empty(),
                _ => false,
            };
            if runtime.api_surface != "responses"
                || runtime.hosted_web_search != "web_search"
                || !request_matches_purpose
            {
                return Err((
                    "provider_hosted_search_binding_mismatch",
                    "Provider request differs from the hosted search binding pinned at run.started.",
                ));
            }
            Ok(())
        }
        "kernelAdapter" | "unavailable" if hosted_tools.is_empty() => Ok(()),
        "kernelAdapter" | "unavailable" => Err((
            "provider_hosted_search_binding_mismatch",
            "The provider does not own search execution in this run.",
        )),
        _ => Err((
            "provider_hosted_search_binding_invalid",
            "Invalid search execution owner at run.started.",
        )),
    }
}
