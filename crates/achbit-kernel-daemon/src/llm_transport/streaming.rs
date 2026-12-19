use super::*;
use crate::provider_transport::STREAM_IDLE_TIMEOUT;
use tokio::time::{timeout_at, Instant};

pub(crate) fn local_agent_provider_stream_response(
    client: reqwest::Client,
    provider_attempt_id: Option<String>,
    profile: ResolvedLlmProfile,
    codex: crate::provider_transport::CodexRequestContext,
    request_envelope: ProviderRequestInput,
    request_id: String,
    archive_directory: std::path::PathBuf,
    archive_identity: Value,
    usage_store: Arc<crate::model_usage::UsageStore>,
) -> Response {
    let response_request_id = request_id.clone();
    let response_attempt_id = provider_attempt_id.clone();
    let stream = async_stream::stream! {
        let mut archive = match achbit_kernel_runtime::execution_archive::ExecutionArchive::open(
            Some(&archive_directory),
            archive_identity.clone(),
        ) {
            Ok(archive) => archive,
            Err(error) => {
                yield Ok::<Bytes, Infallible>(Bytes::from(provider_event(
                    &request_id, provider_attempt_id.as_deref(),
                    "failed",
                    json!({"code": "execution_archive_failed", "message": error.to_string()}),
                )));
                return;
            }
        };
        let prepared = match prepare_provider_request(&profile, &request_envelope, Some(&codex)) {
            Ok(prepared) => prepared,
            Err(error) => {
                let (packet, _) = archived_provider_event(
                    &mut archive,
                    &request_id, provider_attempt_id.as_deref(),
                    "failed",
                    json!({ "code": error.code, "message": error.safe_message() }),
                );
                yield Ok::<Bytes, Infallible>(Bytes::from(packet));
                return;
            }
        };
        let kind = prepared.kind;
        // Retain the wire body, never the credential-bearing profile or headers.
        if let Err(error) = archive
            .record(
                "request.started",
                json!({
                    "method": "POST", "url": provider_request_url(&profile, kind),
                    "model": profile.model, "apiSurface": profile.kind,
                    "codexTurnStateSent": prepared.codex.as_ref().map(|context| context.turn_state.get().is_some()),
                }),
            )
            .and_then(|()| archive.bytes("request.body", &prepared.body))
        {
            yield Ok::<Bytes, Infallible>(Bytes::from(provider_event(
                &request_id, provider_attempt_id.as_deref(),
                "failed",
                json!({"code": "execution_archive_failed", "message": error.to_string()}),
            )));
            return;
        }
        let request = match build_provider_request(&client, &profile, &prepared) {
            Ok(request) => request,
            Err(error) => {
                let (packet, _) = archived_provider_event(
                    &mut archive,
                    &request_id, provider_attempt_id.as_deref(),
                    "failed",
                    json!({ "code": error.code, "message": error.safe_message() }),
                );
                yield Ok::<Bytes, Infallible>(Bytes::from(packet));
                return;
            }
        };
        let mut usage_call = match usage_store.begin(&profile, &archive_identity) {
            Ok(call) => call,
            Err(error) => {
                let (packet, _) = archived_provider_event(
                    &mut archive,
                    &request_id, provider_attempt_id.as_deref(),
                    "failed",
                    json!({"code":"usage_record_failed","message":error}),
                );
                yield Ok::<Bytes, Infallible>(Bytes::from(packet));
                return;
            }
        };
        let mut response = match request.send().await {
            Ok(response) => response,
            Err(error) => {
                let (packet, _) = archived_provider_event(
                    &mut archive,
                    &request_id, provider_attempt_id.as_deref(),
                    "failed",
                    crate::provider_transport::network_failure(error, "send", profile.api_key.as_deref()),
                );
                yield Ok::<Bytes, Infallible>(Bytes::from(packet));
                return;
            }
        };
        if let Err(error) = archive.record("response.headers", json!({
                "statusCode": response.status().as_u16(),
                "url": crate::provider_transport::safe_detail(response.url().as_str(), profile.api_key.as_deref()),
                "contentType": response.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()),
                "codexTurnStateReceived": prepared.codex.as_ref().map(|_| response.headers().contains_key("x-codex-turn-state")),
            })) {
                yield Ok::<Bytes, Infallible>(Bytes::from(provider_event(&request_id, provider_attempt_id.as_deref(), "failed",
                    json!({"code": "execution_archive_failed", "message": error.to_string()}))));
                return;
            }
        let response_advice = crate::provider_transport::RetryAdvice::http(response.headers());
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let failure = match read_provider_http_failure(&mut response, status, &mut archive, profile.api_key.as_deref()).await {
                Ok(failure) => failure,
                Err(error) => {
                    yield Ok::<Bytes, Infallible>(Bytes::from(provider_event(
                        &request_id, provider_attempt_id.as_deref(),
                        "failed",
                        crate::provider_transport::secondary_failure(
                            json!({"code":"provider_http_failed", "message":format!("Provider returned HTTP {status}.")}),
                            "execution_archive_failed", error.to_string()),
                    )));
                    return;
                }
            };
            let (packet, _) = archived_provider_event(
                &mut archive,
                &request_id, provider_attempt_id.as_deref(),
                "failed",
                failure,
            );
            yield Ok::<Bytes, Infallible>(Bytes::from(packet));
            return;
        }
        if let Some(context) = &prepared.codex {
            if let Some(token) = response.headers().get("x-codex-turn-state") {
                // Codex retains the first token for the turn, including across retries.
                let _ = context.turn_state.set(token.clone());
            }
        }
        let mut framer = ProviderEnvelopeFramer::new(kind);
        let mut accumulator = ProviderStreamAccumulator::new(kind);
        // Each HTTP attempt owns its wait for the next framed event. A socket read
        // can contain just an SSE comment or a fragment of an unfinished event.
        let mut event_deadline = Instant::now() + STREAM_IDLE_TIMEOUT;
        'provider: loop {
            let read = match timeout_at(event_deadline, response.chunk()).await {
                Ok(result) => result.map_err(|error| {
                    crate::provider_transport::network_failure(error, "responseBody", profile.api_key.as_deref())
                }),
                Err(_) => Err(crate::provider_transport::stream_idle_failure()),
            };
            let (payloads, eof) = match read {
                Ok(Some(chunk)) => {
                    if let Err(error) = archive.bytes("response.chunk", &chunk) {
                        yield Ok::<Bytes, Infallible>(Bytes::from(provider_event(
                            &request_id, provider_attempt_id.as_deref(),
                            "failed",
                            json!({"code": "execution_archive_failed", "message": error.to_string()}),
                        )));
                        return;
                    }
                    match framer.push(&chunk) {
                        Ok(payloads) => (payloads, false),
                        Err(error) => {
                            let (packet, _) = archived_provider_event(
                                &mut archive,
                                &request_id, provider_attempt_id.as_deref(),
                                "failed",
                                json!({ "code": error.code, "message": error.safe_message() }),
                            );
                            yield Ok::<Bytes, Infallible>(Bytes::from(packet));
                            return;
                        }
                    }
                }
                Ok(None) => match framer.finish() {
                    Ok(payloads) => (payloads, true),
                    Err(error) => {
                        let (packet, _) = archived_provider_event(
                            &mut archive,
                            &request_id, provider_attempt_id.as_deref(),
                            "failed",
                            json!({ "code": error.code, "message": error.safe_message() }),
                        );
                        yield Ok::<Bytes, Infallible>(Bytes::from(packet));
                        return;
                    }
                },
                Err(failure) => {
                    let (packet, _) = archived_provider_event(
                        &mut archive,
                        &request_id, provider_attempt_id.as_deref(),
                        "failed", failure,
                    );
                    yield Ok::<Bytes, Infallible>(Bytes::from(packet));
                    return;
                }
            };
            if payloads.is_empty() && !eof {
                continue;
            }
            for payload in payloads {
                let emissions = match accumulator.ingest_payload(&payload) {
                    Ok(emissions) => emissions,
                    Err(error) => {
                        let (packet, _) = archived_provider_event(
                            &mut archive,
                            &request_id, provider_attempt_id.as_deref(),
                            "failed",
                            error.into_failure(profile.api_key.as_deref(), Some(&response_advice)),
                        );
                        yield Ok::<Bytes, Infallible>(Bytes::from(packet));
                        return;
                    }
                };
                let observed = match accumulator.observed_usage() {
                    Ok(observed) => observed,
                    Err(error) => {
                        let (packet, _) = archived_provider_event(
                            &mut archive,
                            &request_id, provider_attempt_id.as_deref(),
                            "failed",
                            error.into_failure(profile.api_key.as_deref(), Some(&response_advice)),
                        );
                        yield Ok::<Bytes, Infallible>(Bytes::from(packet));
                        return;
                    }
                };
                if let Err(error) = usage_call.observe(observed) {
                    let (packet, _) = archived_provider_event(
                        &mut archive,
                        &request_id, provider_attempt_id.as_deref(),
                        "failed",
                        json!({"code":"usage_record_failed","message":error}),
                    );
                    yield Ok::<Bytes, Infallible>(Bytes::from(packet));
                    return;
                }
                for emission in emissions {
                    let event_type = emission.event.get("type").and_then(Value::as_str);
                    match event_type {
                        Some("tool_call_delta") => {
                            let mut data = emission.event;
                            data.as_object_mut()
                                .expect("tool delta object")
                                .remove("type");
                            let (packet, archive_failed) = archived_provider_event(
                                &mut archive,
                                &request_id, provider_attempt_id.as_deref(),
                                "tool.call.delta",
                                data,
                            );
                            yield Ok::<Bytes, Infallible>(Bytes::from(packet));
                            if archive_failed {
                                return;
                            }
                        }
                        Some("text_delta") | Some("reasoning_delta") => {
                            let Some(text) = emission.event.get("content").and_then(Value::as_str)
                            else {
                                continue;
                            };
                            let provider_type = if event_type == Some("text_delta") {
                                "text.delta"
                            } else {
                                "reasoning.delta"
                            };
                            let mut data =
                                match emission.event.get("output_index").and_then(Value::as_i64) {
                                    Some(output_index) => {
                                        json!({ "text": text, "outputIndex": output_index })
                                    }
                                    None => json!({ "text": text }),
                                };
                            if emission.event.get("kind").and_then(Value::as_str) == Some("summary") {
                                data["kind"] = json!("summary");
                            }
                            let (packet, archive_failed) =
                                archived_provider_event(&mut archive, &request_id, provider_attempt_id.as_deref(), provider_type, data);
                            yield Ok::<Bytes, Infallible>(Bytes::from(packet));
                            if archive_failed {
                                return;
                            }
                        }
                        Some("output_item_completed") => {
                            let Some(output_index) =
                                emission.event.get("output_index").and_then(Value::as_i64)
                            else {
                                let (packet, _) = archived_provider_event(
                                    &mut archive,
                                    &request_id, provider_attempt_id.as_deref(),
                                    "failed",
                                    json!({
                                        "code": "provider_stream_emission_invalid",
                                        "message": "Kernel stream parser produced a completed item without output_index.",
                                    }),
                                );
                                yield Ok::<Bytes, Infallible>(Bytes::from(packet));
                                return;
                            };
                            let Some(item) = emission.event.get("item") else {
                                let (packet, _) = archived_provider_event(
                                    &mut archive,
                                    &request_id, provider_attempt_id.as_deref(),
                                    "failed",
                                    json!({
                                        "code": "provider_stream_emission_invalid",
                                        "message": "Kernel stream parser produced a completion without an item.",
                                    }),
                                );
                                yield Ok::<Bytes, Infallible>(Bytes::from(packet));
                                return;
                            };
                            if item.get("type").and_then(Value::as_str) == Some("web_search_call")
                                && !prepared.hosted_web_search_enabled
                            {
                                let (packet, _) = archived_provider_event(
                                    &mut archive,
                                    &request_id, provider_attempt_id.as_deref(),
                                    "failed",
                                    json!({
                                        "code": "provider_hosted_search_unrequested",
                                        "message": "Provider returned hosted search data when search was disabled for this request.",
                                    }),
                                );
                                yield Ok::<Bytes, Infallible>(Bytes::from(packet));
                                return;
                            }
                            let (packet, archive_failed) = archived_provider_event(
                                &mut archive,
                                &request_id, provider_attempt_id.as_deref(),
                                "output.item.completed",
                                json!({
                                    "outputIndex": output_index,
                                    "item": item,
                                }),
                            );
                            yield Ok::<Bytes, Infallible>(Bytes::from(packet));
                            if archive_failed {
                                return;
                            }
                        }
                        _ => {}
                    }
                }
            }
            if accumulator.source_done() || eof {
                // This owner observed the response boundary. Persist physical-request
                // timing before publishing completion; dropping an unfinished stream
                // still leaves its completion fields unknown.
                if let Err(error) = usage_call.finish_timing() {
                    let (packet, _) = archived_provider_event(
                        &mut archive,
                        &request_id, provider_attempt_id.as_deref(), "failed",
                        json!({"code":"usage_record_failed","message":error}),
                    );
                    yield Ok::<Bytes, Infallible>(Bytes::from(packet));
                    return;
                }
                break 'provider;
            }
            // Complete keepalive events count even when the parser emits no text.
            event_deadline = Instant::now() + STREAM_IDLE_TIMEOUT;
        }
        let result = match accumulator.finalize_for_request(&request_id) {
            Ok(result) => result,
            Err(error) => {
                let (packet, _) = archived_provider_event(
                    &mut archive,
                    &request_id, provider_attempt_id.as_deref(),
                    "failed",
                    error.into_failure(profile.api_key.as_deref(), Some(&response_advice)),
                );
                yield Ok::<Bytes, Infallible>(Bytes::from(packet));
                return;
            }
        };
        if !prepared.hosted_web_search_enabled && !result.output.hosted_web_search_calls.is_empty() {
            let (packet, _) = archived_provider_event(
                &mut archive,
                &request_id, provider_attempt_id.as_deref(),
                "failed",
                json!({
                    "code": "provider_hosted_search_unrequested",
                    "message": "Provider returned hosted search data when search was disabled for this request.",
                }),
            );
            yield Ok::<Bytes, Infallible>(Bytes::from(packet));
            return;
        }
        if result.completion.provider_kind != ProviderStreamKind::Responses
            && (!result.output.content.is_empty()
                || result
                    .output
                    .reasoning
                    .as_deref()
                    .is_some_and(|reasoning| !reasoning.trim().is_empty())
                || result.output.provider_replay.is_some())
        {
            let mut message = json!({
                "messageId": format!("provider-message:{request_id}"),
                "content": result.output.content,
            });
            if let Some(reasoning) = result
                .output
                .reasoning
                .as_deref()
                .filter(|reasoning| !reasoning.trim().is_empty())
            {
                message["reasoningContent"] = json!(reasoning);
            }
            if let Some(signature) = result
                .output
                .reasoning_signature
                .as_deref()
                .filter(|signature| !signature.trim().is_empty())
            {
                message["reasoningSignature"] = json!(signature);
            }
            if let Some(replay) = &result.output.provider_replay { message["providerReplay"] = json!(replay); }
            let (packet, archive_failed) =
                archived_provider_event(&mut archive, &request_id, provider_attempt_id.as_deref(), "assistant.message", message);
            yield Ok::<Bytes, Infallible>(Bytes::from(packet));
            if archive_failed {
                return;
            }
        }
        let completed_data = match (result.completion.usage, profile.context_window_tokens) {
            (Some(usage), Some(context_window_tokens)) => {
                let mut usage_data = json!({
                    "inputTokens": usage.input_tokens,
                    "outputTokens": usage.output_tokens,
                    "contextWindowTokens": context_window_tokens,
                });
                if let Some(reasoning) = usage.reasoning_output_tokens { usage_data["reasoningOutputTokens"] = json!(reasoning); }
                if let (Some(cache_read), Some(cache_miss)) =
                    (usage.cache_read_input_tokens, usage.cache_miss_input_tokens)
                {
                    usage_data["cacheReadInputTokens"] = json!(cache_read);
                    usage_data["cacheMissInputTokens"] = json!(cache_miss);
                }
                json!({ "usage": usage_data })
            }
            _ => json!({}),
        };
        if result.completion.provider_kind != ProviderStreamKind::Responses {
            for call in result.output.tool_calls {
                let mut data = json!({"callId": call.id, "name": call.name, "arguments": call.arguments});
                if let Some(signature) = call.thought_signature { data["thoughtSignature"] = json!(signature); }
                let (packet, archive_failed) = archived_provider_event(
                    &mut archive,
                    &request_id, provider_attempt_id.as_deref(),
                    "tool.call",
                    data,
                );
                yield Ok::<Bytes, Infallible>(Bytes::from(packet));
                if archive_failed {
                    return;
                }
            }
            for item in result.output.hosted_web_search_calls {
                let (packet, archive_failed) = archived_provider_event(
                    &mut archive,
                    &request_id, provider_attempt_id.as_deref(),
                    "hosted.web-search.completed",
                    json!({ "item": item }),
                );
                yield Ok::<Bytes, Infallible>(Bytes::from(packet));
                if archive_failed {
                    return;
                }
            }
        }
        let (packet, archive_failed) =
            archived_provider_event(&mut archive, &request_id, provider_attempt_id.as_deref(), "completed", completed_data);
        if !archive_failed {
            // The raw timeline is already complete. A storage optimization
            // failure must not turn a completed request into a Provider retry.
            match tokio::task::spawn_blocking(move || archive.compress_completed()).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => eprintln!("Provider archive compression failed: {error}"),
                Err(error) => eprintln!("Provider archive compression worker failed: {error}"),
            }
        }
        yield Ok::<Bytes, Infallible>(Bytes::from(packet));
    };
    Response::builder()
        .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| {
            Response::new(Body::from(provider_event(
                &response_request_id,
                response_attempt_id.as_deref(),
                "failed",
                json!({
                    "code": "provider_response_build_failed",
                    "message": "Cannot create provider stream response.",
                }),
            )))
        })
}

// Archive the same envelope that is delivered to Session, preserving outputIndex
// and event ordering. A failed archive write terminates this transport explicitly.
fn archived_provider_event(
    archive: &mut achbit_kernel_runtime::execution_archive::ExecutionArchive,
    request_id: &str,
    provider_attempt_id: Option<&str>,
    event_type: &str,
    mut data: Value,
) -> (String, bool) {
    if event_type == "failed" {
        if !data["diagnostics"].is_object() {
            // EOF without the provider's completion marker is an interrupted
            // transport, not an explicit upstream rejection or a completed turn.
            let interrupted = matches!(
                data["code"].as_str(),
                Some("provider_stream_incomplete" | "provider_stream_native_terminal_missing")
            );
            data["diagnostics"] = if interrupted {
                json!({"source":"providerTransport", "phase":"responseBody", "category":"network", "retryable":true,
                    "causes":[{"message":data["message"], "kind":"UnexpectedEof"}]})
            } else {
                json!({"source":"providerTransport", "phase":"response", "category":"protocol", "retryable":false, "causes":[]})
            };
        }
        if let Some(path) = archive.path() {
            data["diagnostics"]["archivePath"] = json!(path.to_string_lossy());
        }
    }
    let written = archive
        .record("session.event", json!({"type": event_type, "data": &data}))
        .and_then(|()| {
            if matches!(event_type, "completed" | "failed") {
                archive.finish(event_type, json!({}))
            } else {
                Ok(())
            }
        });
    match written {
        Ok(()) => (
            provider_event(request_id, provider_attempt_id, event_type, data),
            false,
        ),
        Err(error) => (
            provider_event(
                request_id,
                provider_attempt_id,
                "failed",
                if event_type == "failed" {
                    crate::provider_transport::secondary_failure(
                        data,
                        "execution_archive_failed",
                        error.to_string(),
                    )
                } else {
                    json!({"code":"execution_archive_failed","message":error.to_string()})
                },
            ),
            true,
        ),
    }
}

pub(super) async fn read_provider_http_failure(
    response: &mut reqwest::Response,
    status: u16,
    archive: &mut achbit_kernel_runtime::execution_archive::ExecutionArchive,
    secret: Option<&str>,
) -> std::io::Result<Value> {
    let advice = crate::provider_transport::RetryAdvice::http(response.headers());
    let mut body = Vec::new();
    let mut body_error = None;
    while body.len() < PROVIDER_ERROR_BODY_LIMIT {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                archive.bytes("response.chunk", &chunk)?;
                let remaining = PROVIDER_ERROR_BODY_LIMIT - body.len();
                body.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
            }
            Ok(None) => break,
            Err(error) => {
                body_error = Some(crate::provider_transport::network_failure(
                    error,
                    "errorBody",
                    secret,
                ));
                break;
            }
        }
    }
    archive.record(
        "response.error-body.read",
        json!({
            "retainedBytes": body.len(), "readLimitBytes": PROVIDER_ERROR_BODY_LIMIT,
            "limitReached": body.len() == PROVIDER_ERROR_BODY_LIMIT,
        }),
    )?;
    let mut failure = provider_http_failure(status, &body, Some(&advice), secret);
    if let Some(error) = body_error {
        failure["diagnostics"]["causes"] = error["diagnostics"]["causes"].clone();
        failure = crate::provider_transport::secondary_failure(
            failure,
            error["code"].as_str().expect("network failure code"),
            error["message"]
                .as_str()
                .expect("network failure message")
                .to_owned(),
        );
    }
    Ok(failure)
}

pub(super) fn provider_http_failure(
    status: u16,
    body: &[u8],
    advice: Option<&crate::provider_transport::RetryAdvice>,
    secret: Option<&str>,
) -> Value {
    let value = serde_json::from_slice::<Value>(body).ok();
    let error = value.as_ref().map(|value| {
        value
            .get("error")
            .filter(|error| !error.is_null())
            .unwrap_or(value)
    });
    let detail = error
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .filter(|message| !message.trim().is_empty())
        .map(|message| {
            message
                .chars()
                .filter(|character| !character.is_control() || character.is_whitespace())
                .take(PROVIDER_ERROR_MESSAGE_LIMIT)
                .collect::<String>()
        });
    let message = match detail {
        Some(detail) => format!("Provider returned HTTP {status}: {detail}"),
        None => format!("Provider returned HTTP {status}."),
    };
    let mut failure = crate::provider_transport::upstream_failure(
        "provider_http_failed",
        &message,
        error.unwrap_or(&Value::Null),
        None,
        secret,
    );
    failure["diagnostics"]["providerError"]["httpStatus"] = json!(status);
    advice
        .unwrap_or(&Default::default())
        .apply(&mut failure, secret);
    failure
}

pub(super) fn provider_event(
    request_id: &str,
    provider_attempt_id: Option<&str>,
    event_type: &str,
    data: Value,
) -> String {
    let mut event = json!({
        "schemaVersion": "achbit.provider-event",
        "requestId": request_id,
        "type": event_type,
        "data": data,
    });
    if let Some(attempt) = provider_attempt_id {
        event["providerAttemptId"] = json!(attempt);
    }
    sse_json_event("provider_event", event)
}
