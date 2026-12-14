use super::*;

pub(crate) async fn local_agent_event_append(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    match crate::conversation_catalog::directory_references::with_reference_admission(
        &state,
        std::slice::from_ref(&body),
        || state.local_agent.journal.append(&body),
    )
    .and_then(|event| {
        state
            .local_agent
            .journal
            .event_publication(event, std::slice::from_ref(&body))
    }) {
        Ok(event) => ApiResponse::ok(event),
        Err(error) => store_error(error),
    }
}

pub(crate) async fn local_agent_events_append_batch(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
    Json(body): Json<AppendLocalEventsRequest>,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    match crate::conversation_catalog::directory_references::with_reference_admission(
        &state,
        &body.events,
        || state.local_agent.journal.append_batch(&body.events),
    )
    .and_then(|events| {
        state
            .local_agent
            .journal
            .event_publication(json!(events), &body.events)
    }) {
        Ok(events) => ApiResponse::ok(events),
        Err(error) => store_error(error),
    }
}

pub(crate) async fn local_agent_history_version(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    match state.local_agent.journal.history_version() {
        Ok(version) => ApiResponse::ok(json!(version)),
        Err(error) => store_error(error),
    }
}

pub(crate) async fn local_agent_events_read(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Query(query): Query<LocalSessionEventsQuery>,
) -> Response {
    if let Err(response) = require_session_service(&state, &headers) {
        return response.into_response();
    }
    let after = query.after.unwrap_or(0);
    let publication = state
        .local_agent
        .journal
        .read_events_publication(&session_id, after);
    // Negotiate only on this already authenticated route and only for complete, from-zero reads.
    if after == 0 && accepts(&headers, READING_FACTS_V1) {
        return match publication {
            Ok(events) => journal_stream_response(events, true),
            Err(error) => store_error(error).into_response(),
        };
    }
    journal_read_response(&headers, publication)
}

pub(crate) async fn local_agent_transcript_facts(
    State(host): State<HostState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<TranscriptQuery>,
) -> Response {
    if let Err(response) = require_session_service(&host, &headers) {
        return response.into_response();
    }
    match tokio::task::spawn_blocking(move || {
        host.catalog_reader
            .transcript_facts(&id, query.around, query.known_tip.as_deref())
    })
    .await
    {
        Ok(Ok(None)) => axum::http::StatusCode::NO_CONTENT.into_response(),
        Ok(Ok(Some(data))) => Json(ApiResponse {
            ok: true,
            data: Some(data),
            error: None,
            message: None,
        })
        .into_response(),
        Ok(Err(error)) => store_error(error).into_response(),
        Err(error) => {
            ApiResponse::error("session_transcript_read_failed", error.to_string()).into_response()
        }
    }
}

pub(crate) async fn local_agent_message_history(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Response {
    if let Err(response) = require_session_service(&state, &headers) {
        return response.into_response();
    }
    message_history_response(
        &headers,
        state.local_agent.journal.read_message_history(&session_id),
    )
}

pub(super) fn message_history_response(
    headers: &HeaderMap,
    publication: Result<JournalEventPublication, LocalAgentStoreError>,
) -> Response {
    (
        [("x-achbit-message-audience", "1")],
        journal_read_response(headers, publication),
    )
        .into_response()
}

pub(super) fn accepts(headers: &HeaderMap, media_type: &str) -> bool {
    headers
        .get(axum::http::header::ACCEPT)
        .and_then(|h| h.to_str().ok())
        .is_some_and(|accept| {
            accept
                .split(',')
                .any(|item| item.trim().eq_ignore_ascii_case(media_type))
        })
}

fn journal_read_response(
    headers: &HeaderMap,
    publication: Result<JournalEventPublication, LocalAgentStoreError>,
) -> Response {
    match publication {
        Ok(events) if accepts(headers, "application/json-seq") => {
            journal_stream_response(events, false)
        }
        Ok(events) => Json(ApiResponse {
            ok: true,
            data: Some(events),
            error: None,
            message: None,
        })
        .into_response(),
        Err(error) => store_error(error).into_response(),
    }
}

pub(super) fn journal_stream_response(
    publication: JournalEventPublication,
    reading_facts: bool,
) -> Response {
    // All rows and permissions have been read successfully and the SQLite
    // statement is closed before a slow client can apply backpressure.
    let stream = async_stream::stream! {
        let count = publication.value.len();
        let mut chunk = Vec::new();
        let mut encoder = ReadingFactsEncoder::default();
        for event in publication.value {
            let encoded = if reading_facts {
                chunk.push(0x1e);
                encoder.write(&mut chunk, event).map(|()| chunk.push(b'\n'))
            } else { append_json_record(&mut chunk, &event) };
            if let Err(error) = encoded {
                yield Err(error);
                return;
            }
            if chunk.len() >= 64 * 1024 {
                yield Ok(bytes::Bytes::from(std::mem::take(&mut chunk)));
            }
        }
        let mut receipt = json!({"count":count,"permissions":publication.permissions});
        if let Some(revision) = publication.revision { receipt["revision"] = json!(revision); }
        yield append_json_record(&mut chunk, &receipt).map(|()| bytes::Bytes::from(chunk));
    };
    (
        [(
            axum::http::header::CONTENT_TYPE,
            if reading_facts {
                READING_FACTS_V1
            } else {
                "application/json-seq"
            },
        )],
        axum::body::Body::from_stream(stream),
    )
        .into_response()
}

fn append_json_record(
    chunk: &mut Vec<u8>,
    value: &impl serde::Serialize,
) -> serde_json::Result<()> {
    chunk.push(0x1e);
    serde_json::to_writer(&mut *chunk, value)?;
    chunk.push(b'\n');
    Ok(())
}

pub(crate) async fn local_agent_resources_read(
    State(state): State<HostState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Json(body): Json<ReadResourceJournalRequest>,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    match tokio::task::spawn_blocking(move || {
        state
            .catalog_reader
            .read_resources(&session_id, &body.record_ids)
    })
    .await
    {
        Ok(Ok(read)) => ApiResponse::ok(read),
        Ok(Err(error)) => store_error(error),
        Err(error) => ApiResponse::error("session_resource_read_failed", error.to_string()),
    }
}

pub(crate) async fn local_agent_run_lifecycles_read(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
    Json(body): Json<RunLifecyclesRequest>,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    match state.local_agent.journal.read_run_lifecycles(&body.cursors) {
        Ok(reads) => ApiResponse::ok(json!(reads)),
        Err(error) => store_error(error),
    }
}

pub(crate) async fn local_agent_run_lifecycle_read(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Query(query): Query<LocalSessionEventsQuery>,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    match state
        .local_agent
        .journal
        .read_run_lifecycle(&session_id, query.after.unwrap_or(0))
    {
        Ok(read) => ApiResponse::ok(read),
        Err(error) => store_error(error),
    }
}

pub(crate) async fn local_agent_agent_lifecycle_read(
    State(state): State<HostState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    match tokio::task::spawn_blocking(move || {
        state.catalog_reader.read_agent_lifecycle(&session_id)
    })
    .await
    {
        Ok(Ok(read)) => ApiResponse::ok(read),
        Ok(Err(error)) => store_error(error),
        Err(error) => ApiResponse::error("agent_lifecycle_read_failed", error.to_string()),
    }
}

pub(crate) async fn local_agent_overview_facts(
    State(state): State<HostState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<OverviewQuery>,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    match tokio::task::spawn_blocking(move || {
        state
            .catalog_reader
            .overview_facts(&id, query.measurement, query.run_input)
    })
    .await
    {
        Ok(Ok(read)) => ApiResponse::ok(read),
        Ok(Err(error)) => store_error(error),
        Err(error) => ApiResponse::error("session_overview_read_failed", error.to_string()),
    }
}

pub(crate) async fn local_agent_provider_usage_read(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    match state.local_agent.journal.read_provider_usage(&session_id) {
        Ok(read) => ApiResponse::ok(read),
        Err(error) => store_error(error),
    }
}

pub(crate) async fn local_agent_command_read(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
    Path((session_id, command_id)): Path<(String, String)>,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    match state
        .local_agent
        .journal
        .read_command(&session_id, &command_id)
    {
        Ok(command) => ApiResponse::ok(command.unwrap_or(Value::Null)),
        Err(error) => store_error(error),
    }
}

pub(crate) async fn local_agent_command_commit(
    ReadyState(state): ReadyState,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Json<ApiResponse> {
    if let Err(response) = require_session_service(&state, &headers) {
        return response;
    }
    match crate::conversation_catalog::directory_references::with_reference_admission(
        &state,
        body["events"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default(),
        || state.local_agent.journal.commit_command_with_events(&body),
    )
    .and_then(|commit| {
        state
            .local_agent
            .journal
            .event_publication(commit, body["events"].as_array().expect("validated events"))
    }) {
        Ok(reply) => ApiResponse::ok(reply),
        Err(error) => store_error(error),
    }
}
