use super::*;

// session_catalog and the cleanup manifest are removed in one transaction.
// Read both after the journal snapshot, only for candidates missing a fact.
// Never retry the mutation or turn an orphaned live row into a successful read.
pub(super) fn catalog_session_ids(
    reader: &crate::local_agent_store::SessionCatalogReader,
    catalog: &StdPath,
    candidates: &[&str],
    show_pending_roots: bool,
) -> Result<Vec<String>, crate::local_agent_store::LocalAgentStoreError> {
    use crate::local_agent_store::{missing_creation_fact, LocalAgentStoreError};
    let (mut visible, missing) = reader.catalog_candidates(candidates)?;
    if missing.is_empty() {
        return Ok(visible);
    }
    let unavailable =
        |message| LocalAgentStoreError::new("conversation_catalog_unavailable", message);
    let db = crate::conversation_catalog::catalog_connection(catalog).map_err(unavailable)?;
    let sql_error = |error: rusqlite::Error| unavailable(error.to_string());
    let mut query = db
        .prepare(
            "SELECT c.session_id, d.root_session_id, b.root_session_id IS NOT NULL FROM json_each(?1) requested
         JOIN session_catalog c ON c.session_id=requested.value
         LEFT JOIN session_family_cleanup d ON d.session_id=c.session_id
         LEFT JOIN session_background_cleanup b ON b.root_session_id=d.root_session_id",
        )
        .map_err(sql_error)?;
    let rows = query
        .query_map([json!(missing).to_string()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, bool>(2)?,
            ))
        })
        .map_err(sql_error)?;
    for row in rows {
        let (id, pending_root, background) = row.map_err(sql_error)?;
        if pending_root.ok_or_else(missing_creation_fact)? == id
            && show_pending_roots
            && !background
        {
            visible.push(id);
        }
    }
    Ok(visible)
}

pub(super) async fn visible_session_ids(
    reader: crate::local_agent_store::SessionCatalogReader,
    catalog: std::path::PathBuf,
    ids: Vec<String>,
) -> Result<Vec<String>, crate::local_agent_store::LocalAgentStoreError> {
    tokio::task::spawn_blocking(move || {
        catalog_session_ids(
            &reader,
            &catalog,
            &ids.iter().map(String::as_str).collect::<Vec<_>>(),
            false,
        )
    })
    .await
    .map_err(|error| {
        crate::local_agent_store::LocalAgentStoreError::new(
            "session_creation_read_failed",
            error.to_string(),
        )
    })?
}

// Only the Host's provisioning receipt makes a native collaboration Session private to
// its team. Reusing an existing user Session in an attempt keeps its sidebar entry.
pub(crate) fn sidebar_member_sessions(catalog: &StdPath) -> Result<HashSet<String>, String> {
    let db = crate::conversation_catalog::catalog_connection(catalog)?;
    let initialized: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='collab_attempts' AND type='table')",
        [], |row| row.get(0),
    ).map_err(|error| error.to_string())?;
    if !initialized {
        return Ok(HashSet::new());
    }
    let mut query = db
        .prepare(
            "SELECT DISTINCT a.data->>'$.provisionedSessionId' FROM collab_attempts a
         JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
         WHERE json_type(a.data,'$.provisionedSessionId')='text'
           AND json_type(t.data,'$.ownerSessionId')='text'
           AND a.data->>'$.provisionedSessionId' != t.data->>'$.ownerSessionId'",
        )
        .map_err(|error| error.to_string())?;
    let rows = query
        .query_map([], |row| row.get(0))
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<_, _>>()
        .map_err(|error| error.to_string())
}

pub(super) async fn visible_catalog_response(
    gui: &Mutex<crate::GuiState>,
    reader: &crate::local_agent_store::SessionCatalogReader,
    management: bool,
) -> Json<ApiResponse> {
    let (mut value, ids, catalog_path) = {
        let gui = gui.lock().expect("gui state lock");
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return ApiResponse::error("conversation_catalog_unavailable", error);
        }
        let catalog = &gui.conversation_catalog;
        let value = if management {
            catalog.management_value()
        } else {
            catalog.public_value()
        };
        (
            value,
            catalog
                .sessions
                .iter()
                .map(|session| session.id.clone())
                .collect::<Vec<_>>(),
            gui.paths.catalog_store_path.clone(),
        )
    };
    let reader = reader.clone();
    let visible = tokio::task::spawn_blocking(move || -> Result<_, (&'static str, String)> {
        let pending = crate::session_deletion::pending_sidebar(&catalog_path)
            .map_err(|error| ("conversation_delete_cleanup_failed", error))?;
        let private = sidebar_member_sessions(&catalog_path)
            .map_err(|error| ("conversation_catalog_unavailable", error))?;
        let archived = crate::storage_management::archived_ids(&catalog_path)
            .map_err(|error| ("conversation_catalog_unavailable", error))?;
        let candidates: Vec<_> = ids
            .iter()
            .filter(|id| {
                !private.contains(*id) && !pending.members.contains(*id) && !archived.contains(*id)
            })
            .map(String::as_str)
            .collect();
        let mut visible: HashSet<_> =
            catalog_session_ids(&reader, &catalog_path, &candidates, true)
                .map_err(|error| (error.code, error.message))?
                .into_iter()
                .collect();
        visible.extend(
            pending
                .foreground_roots
                .into_iter()
                .filter(|id| !private.contains(id)),
        );
        Ok((visible, pending.failures))
    })
    .await;
    let (visible, failures) = match visible {
        Ok(Ok(ids)) => ids,
        Ok(Err((code, message))) => return ApiResponse::error(code, message),
        Err(error) => {
            return ApiResponse::error("conversation_catalog_unavailable", error.to_string())
        }
    };
    value["sessions"]
        .as_array_mut()
        .expect("catalog sessions")
        .retain(|session| visible.contains(session["id"].as_str().expect("catalog session id")));
    if !failures.is_empty() {
        value["deletionFailures"] = Value::Array(failures.into_iter().map(|(session_id,title,message)|
            json!({"sessionId":session_id,"title":title,"message":message})).collect());
    }
    ApiResponse::ok(value)
}

pub(crate) async fn conversation_catalog_get(State(state): State<HostState>) -> Json<ApiResponse> {
    visible_catalog_response(&state.gui, &state.catalog_reader, false).await
}

pub(crate) async fn conversation_catalog_events(State(state): State<HostState>) -> Response {
    let mut changes = {
        let gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return ApiResponse::error("conversation_catalog_unavailable", error).into_response();
        }
        gui.conversation_catalog.changes.subscribe()
    };
    let stream = async_stream::stream! {
        let shutdown = crate::wait_for_host_shutdown();
        tokio::pin!(shutdown);
        // Subscribe before ready so the client can read a baseline without a gap.
        yield Ok::<_, Infallible>(Event::default().event("ready").data("{}"));
        loop {
            let changed = tokio::select! {
                biased;
                _ = &mut shutdown => break,
                changed = changes.changed() => changed,
            };
            if changed.is_err() { break; }
            yield Ok(Event::default().event("change").data("{}"));
        }
    };
    Sse::new(stream)
        .keep_alive(axum::response::sse::KeepAlive::default())
        .into_response()
}

fn status_batch_len(ids: &[String]) -> usize {
    // Reserve the envelope including a u64 request ID. Session IDs exclude controls,
    // so JSON escaping at most doubles each byte, plus two quotes and a comma.
    let mut bytes = 256;
    for (index, id) in ids.iter().enumerate() {
        bytes += 2 * id.len() + 3;
        if bytes > crate::session_service::MAX_FRAME_BYTES {
            // A single oversized ID still goes through the transport's exact check.
            return index.max(1);
        }
    }
    ids.len()
}

fn matching_status_ids(ids: &[String], statuses: &[Value]) -> bool {
    if ids.len() != statuses.len() {
        return false;
    }
    let expected = ids.iter().map(|id| Some(id.as_str()));
    let actual = statuses.iter().map(|status| status["sessionId"].as_str());
    // The built-in bridge replies in order. Also accept reordered rows from
    // other services, preserving the multiplicity of each requested ID.
    if expected.clone().eq(actual.clone()) {
        return true;
    }
    let mut expected: Vec<_> = expected.collect();
    let mut actual: Vec<_> = actual.collect();
    expected.sort_unstable();
    actual.sort_unstable();
    expected == actual
}

pub(super) async fn request_statuses<
    F: std::future::Future<Output = Result<Value, SessionServiceError>>,
>(
    mut ids: &[String],
    mut request: impl FnMut(Value) -> F,
) -> Result<(Vec<Value>, bool), SessionServiceError> {
    let mut statuses = Vec::with_capacity(ids.len());
    let mut supports_window = true;
    // Empty catalogs still negotiate the capability. A failed batch discards the
    // entire read so a deletion retry starts with a fresh, smaller candidate set.
    loop {
        let (batch, remaining) = ids.split_at(status_batch_len(ids));
        let mut reply =
            request(json!({ "sessionIds": batch, "includeReadingWindowCapability": true })).await?;
        if reply["readingWindowVersion"] == 1 {
            reply = reply["statuses"].take();
        } else {
            supports_window = false;
        }
        match reply {
            Value::Array(items) if matching_status_ids(batch, &items) => statuses.extend(items),
            _ => {
                return Err(SessionServiceError::new(
                    "session_service_response_invalid",
                    "Expected one status per requested Session ID.",
                ))
            }
        }
        if remaining.is_empty() {
            return Ok((statuses, supports_window));
        }
        ids = remaining;
    }
}

pub(crate) async fn conversation_statuses_get(ReadyState(state): ReadyState) -> Response {
    let (catalog, session_ids) = {
        let gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return ApiResponse::error("conversation_catalog_unavailable", error).into_response();
        }
        (
            gui.paths.catalog_store_path.clone(),
            gui.conversation_catalog
                .sessions
                .iter()
                .map(|session| session.id.clone())
                .collect(),
        )
    };
    let mut candidates: Vec<String> = session_ids;
    let mut previous_failure = None;
    let result = loop {
        let count = candidates.len();
        let visible =
            match visible_session_ids(state.catalog_reader.clone(), catalog.clone(), candidates)
                .await
            {
                Ok(ids) => ids,
                Err(error) => return ApiResponse::error(error.code, error.message).into_response(),
            };
        // A deletion can commit between the catalog and lifecycle reads. Only
        // retry this read if the candidate set actually shrank. Each retry
        // removes at least one id and never admits newly created sessions.
        if let Some(error) = previous_failure.take() {
            if visible.len() >= count {
                break Err(error);
            }
        }
        let reply = request_statuses(&visible, |data| {
            request_service(state.session_service.clone(), "statuses", data)
        })
        .await;
        match reply {
            Err(error) if error.code == "session_not_found" && !visible.is_empty() => {
                previous_failure = Some(error);
                candidates = visible;
            }
            result => break result,
        }
    };
    match result {
        Ok((statuses, true)) => (
            [("x-achbit-reading-window", "1")],
            ApiResponse::ok(Value::Array(statuses)),
        )
            .into_response(),
        // An older bridge or alternative service returns the original array and no capability.
        Ok((statuses, false)) => ApiResponse::ok(Value::Array(statuses)).into_response(),
        Err(error) => session_service_error(error).into_response(),
    }
}

/// This is the only catalog surface allowed to reveal canonical roots. It is
/// consumed by an explicit folder picker/project-management dialog, never by
/// an ordinary conversation projection.
pub(crate) async fn conversation_catalog_management_get(
    ReadyState(state): ReadyState,
) -> Json<ApiResponse> {
    visible_catalog_response(&state.gui, &state.catalog_reader, true).await
}

pub(crate) async fn conversation_project_create(
    ReadyState(state): ReadyState,
    Json(body): Json<CreateConversationProjectRequest>,
) -> Json<ApiResponse> {
    let title = match clean_title(&body.title) {
        Ok(value) => value,
        Err(error) => return ApiResponse::error("conversation_project_title_invalid", error),
    };
    let roots = match canonical_roots(&body.workspace_paths) {
        Ok(value) => value,
        Err(error) => return ApiResponse::error("conversation_project_workspace_invalid", error),
    };
    let id = match random_id("project") {
        Ok(value) => value,
        Err(error) => return session_service_error(error),
    };
    let now = crate::now_text();
    {
        let mut gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return ApiResponse::error("conversation_catalog_unavailable", error);
        }
        let mut workspaces = Vec::new();
        let workspace_ids =
            match prepare_roots(&gui.conversation_catalog, &mut workspaces, roots, &now) {
                Ok(value) => value,
                Err(error) => {
                    return session_service_error(error);
                }
            };
        let project = ConversationProjectRecord {
            id,
            title,
            workspace_ids,
            created_at: now.clone(),
            updated_at: now,
        };
        if let Err(error) = persist_catalog_rows(&mut gui, workspaces, Some(project), None) {
            return ApiResponse::error("conversation_catalog_write_failed", error);
        }
    }
    visible_catalog_response(&state.gui, &state.catalog_reader, false).await
}

pub(crate) async fn conversation_project_update(
    ReadyState(state): ReadyState,
    Path(project_id): Path<String>,
    Json(body): Json<UpdateConversationProjectRequest>,
) -> Json<ApiResponse> {
    if body.title.is_none() && body.workspace_paths.is_none() {
        return ApiResponse::error(
            "conversation_project_update_empty",
            "Project updates require title or workspacePaths.",
        );
    }
    let title = match body.title.as_deref() {
        Some(value) => match clean_title(value) {
            Ok(value) => Some(value),
            Err(error) => return ApiResponse::error("conversation_project_title_invalid", error),
        },
        None => None,
    };
    let roots = match body.workspace_paths.as_deref() {
        Some(paths) => match canonical_roots(paths) {
            Ok(value) => Some(value),
            Err(error) => {
                return ApiResponse::error("conversation_project_workspace_invalid", error)
            }
        },
        None => None,
    };
    let sync_workspaces = roots.is_some();
    let now = crate::now_text();
    {
        let mut gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return ApiResponse::error("conversation_catalog_unavailable", error);
        }
        let Some(mut project) = gui.conversation_catalog.project(&project_id).cloned() else {
            return ApiResponse::error("conversation_project_not_found", "Project not found.");
        };
        let mut workspaces = Vec::new();
        if let Some(title) = title {
            project.title = title;
        }
        if let Some(roots) = roots {
            project.workspace_ids =
                match prepare_roots(&gui.conversation_catalog, &mut workspaces, roots, &now) {
                    Ok(value) => value,
                    Err(error) => {
                        return session_service_error(error);
                    }
                };
        }
        project.updated_at = now;
        if let Err(error) = persist_catalog_rows(&mut gui, workspaces, Some(project), None) {
            return ApiResponse::error("conversation_catalog_write_failed", error);
        }
    }
    if sync_workspaces {
        if let Err(error) = sync_project_workspaces(&state, &project_id, None).await {
            return session_service_error(error);
        }
    }
    visible_catalog_response(&state.gui, &state.catalog_reader, false).await
}

/// Project metadata selects roots; each Session commits its own effective bindings.
pub(super) async fn sync_project_workspaces(
    state: &AppState,
    project_id: &str,
    only_session: Option<&str>,
) -> Result<(), SessionServiceError> {
    let sessions = {
        let gui = state.gui.lock().expect("gui state lock");
        let db = crate::conversation_catalog::catalog_connection(&gui.paths.catalog_store_path)
            .map_err(|e| SessionServiceError::new("conversation_catalog_unavailable", e))?;
        gui.conversation_catalog
            .sessions
            .iter()
            .filter(|session| {
                session.project_id.as_deref() == Some(project_id)
                    && only_session.is_none_or(|id| session.id == id)
            })
            .map(|session| {
                crate::collaboration::scope_domain::base_bindings(
                    &db,
                    &session.id,
                    Some(project_id),
                )
                .map(|bindings| (session.id.clone(), bindings))
                .map_err(|e| SessionServiceError::new("conversation_catalog_unavailable", e))
            })
            .collect::<Result<Vec<_>, _>>()?
    };
    for (session_id, bindings) in sessions {
        let reply = request_service(state.session_service.clone(), "submit", json!({"command":{
            "schemaVersion":"achbit.command.v3", "type":"session.workspaces.set",
            "sessionId":session_id, "commandId":random_id("workspace-sync")?, "workspaceBindings":bindings,
        }})).await?;
        require_workspace_command(&reply)?;
        let mut gui = state.gui.lock().expect("gui state lock");
        let mut session = gui
            .conversation_catalog
            .session(&session_id)
            .cloned()
            .ok_or_else(|| {
                SessionServiceError::new(
                    "conversation_session_not_found",
                    "The session was removed during synchronization.",
                )
            })?;
        if session.project_id.as_deref() != Some(project_id) {
            return Err(SessionServiceError::new(
                "project_workspace_sync_conflict",
                "The session changed projects during synchronization.",
            ));
        }
        session.workspace_bindings = bindings.clone();
        session.updated_at = crate::now_text();
        persist_catalog_rows(&mut gui, Vec::new(), None, Some(session)).map_err(|error| {
            SessionServiceError::new("conversation_catalog_write_failed", error)
        })?;
    }
    Ok(())
}

pub(super) fn require_workspace_command(reply: &Value) -> Result<(), SessionServiceError> {
    if reply["status"] == "accepted" {
        return Ok(());
    }
    Err(SessionServiceError::new(
        reply["error"]["code"]
            .as_str()
            .unwrap_or("workspace_update_rejected"),
        reply["error"]["message"]
            .as_str()
            .unwrap_or("Workspace changes were not accepted."),
    ))
}

pub(crate) async fn conversation_project_delete(
    ReadyState(state): ReadyState,
    Path(project_id): Path<String>,
    axum::extract::Query(options): axum::extract::Query<RemoveProjectOptions>,
) -> Json<ApiResponse> {
    let now = crate::now_text();
    {
        let mut gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return ApiResponse::error("conversation_catalog_unavailable", error);
        }
        if gui.conversation_catalog.project(&project_id).is_none() {
            return ApiResponse::error("conversation_project_not_found", "Project not found.");
        }
        let path = gui.paths.catalog_store_path.clone();
        if let Err(error) = gui.conversation_catalog.remove_project(
            &path,
            &project_id,
            &now,
            options.allow_history_sharing,
        ) {
            return ApiResponse::error("conversation_catalog_write_failed", error);
        }
    }
    visible_catalog_response(&state.gui, &state.catalog_reader, false).await
}
