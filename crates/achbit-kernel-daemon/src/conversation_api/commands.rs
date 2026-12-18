use super::*;

pub(crate) async fn conversation_command_submit(
    ReadyState(state): ReadyState,
    Path(session_id): Path<String>,
    Json(mut command): Json<Value>,
) -> Json<ApiResponse> {
    if command.get("sessionId").and_then(Value::as_str) != Some(&session_id) {
        return ApiResponse::error(
            "session_identity_mismatch",
            "Command sessionId differs from the request path.",
        );
    }
    if let Err(error) = check_session_write(&state.gui.lock().expect("gui state lock"), &session_id)
    {
        return session_service_error(error);
    }
    let input_field = match command["type"].as_str() {
        Some("message.submit") => Some("text"),
        Some("context.focus") => Some("task"),
        _ => None,
    };
    let title_input = input_field.map(|field| {
        command[field]
            .as_str()
            .unwrap_or_default()
            .chars()
            .take(8_000)
            .collect::<String>()
    });
    if let Some(field) = input_field {
        if command
            .get("filesystemReferences")
            .is_some_and(|value| !value.is_array())
        {
            return ApiResponse::error(
                "filesystem_reference_invalid",
                "filesystemReferences must be an array.",
            );
        }
        if let Some(content) = command[field]
            .as_str()
            .filter(|content| content.len() > INPUT_FILE_THRESHOLD)
        {
            let input_id = match command["commandId"].as_str() {
                Some(id) => id,
                None => {
                    return ApiResponse::error("command_identity_missing", "Missing commandId.")
                }
            };
            let saved = match save_input_resource(&state, &session_id, input_id, content) {
                Ok(value) => value,
                Err(error) => return ApiResponse::error("input_resource_save_failed", &error),
            };
            command[field] = if field == "task" {
                json!(
                    include_str!("../../../../contracts/agent-runtime/focus-attachment.txt")
                        .trim_end()
                )
            } else {
                json!("")
            };
            let mut references = command["filesystemReferences"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            references.push(saved["reference"].clone());
            command["filesystemReferences"] = json!(references);
        }
    }
    if command.get("type").and_then(Value::as_str) == Some("session.directory-index.attach") {
        let gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return ApiResponse::error("conversation_catalog_unavailable", error);
        }
        if let Err((code, message)) = validate_directory_index_attach_command(
            &gui.conversation_catalog,
            &session_id,
            &command,
        ) {
            return ApiResponse::error(code, message);
        }
    }
    if matches!(
        command.get("type").and_then(Value::as_str),
        Some("message.submit" | "context.focus")
    ) {
        let file_input_media_types =
            if command["filesystemReferences"]
                .as_array()
                .is_some_and(|references| {
                    references.iter().any(|reference| {
                        reference["kind"] == "file" && reference["mediaType"] == "application/pdf"
                    })
                })
            {
                let projection = match request_service(
                    state.session_service.clone(),
                    "snapshot",
                    json!({"sessionId":session_id}),
                )
                .await
                {
                    Ok(projection) => projection,
                    Err(error) => return session_service_error(error),
                };
                match command_file_input_media_types(&state, &session_id, &command, &projection) {
                    Ok(media_types) => media_types,
                    Err(message) => {
                        return ApiResponse::error("provider_file_capability_unavailable", message)
                    }
                }
            } else {
                Vec::new()
            };
        let gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return ApiResponse::error("conversation_catalog_unavailable", error);
        }
        if let Err((code, message)) =
            validate_message_filesystem_references(&gui.conversation_catalog, &session_id, &command)
        {
            return ApiResponse::error(code, message);
        }
        if let Err((code, message)) = validate_required_filesystem_plugins(
            &gui.user_settings,
            &command,
            &file_input_media_types,
        ) {
            return ApiResponse::error(code, message);
        }
    }
    if input_field.is_some() {
        if let Err(error) = ensure_session_workdir(&state, &session_id).await {
            return session_service_error(error);
        }
    }
    if command["type"] == "session.workspaces.set" {
        return ApiResponse::error(
            "project_workspace_management_required",
            "Use project workspace management to change base directories.",
        );
    }
    if command["type"] == "plan.respond" && command["response"]["kind"] == "confirm" {
        if let Err(error) = confirm_plan_workspaces(&state, &session_id, &command).await {
            return session_service_error(error);
        }
    }
    let settings_edit = command["type"] == "session.subagent-settings.set"
        || (command["type"] == "session.model-settings.set"
            && command["rememberAsDefault"] != false);
    let _preferences = if settings_edit {
        Some(state.local_agent.conversation_preferences.lock().await)
    } else {
        None
    };
    let reply = match request_service(
        state.session_service.clone(),
        "submit",
        json!({ "command": command.clone() }),
    )
    .await
    {
        Ok(value) => value,
        Err(error) => return session_service_error(error),
    };
    if reply.get("status").and_then(Value::as_str) == Some("accepted") {
        // Session returns `replayed`, not `accepted`, for a repeated commandId.
        if settings_edit {
            let saved = match request_service(
                state.session_service.clone(),
                "snapshot",
                json!({"sessionId":session_id}),
            )
            .await
            {
                Ok(projection)
                    if projection["sessionId"] == session_id
                        && projection["agentContext"].is_null() =>
                {
                    let state = state.clone();
                    tokio::task::spawn_blocking(move || {
                        crate::settings_api::save_conversation_defaults(&state, &projection)
                    })
                    .await
                    .map_err(|error| error.to_string())
                    .and_then(|result| result)
                }
                Ok(projection) if projection["sessionId"] == session_id => Ok(()), // child never owns user defaults
                Ok(_) => Err("session_projection_identity_mismatch".into()),
                Err(error) => Err(format!("{}: {}", error.code, error.message)),
            };
            if let Err(error) = saved {
                return ApiResponse::error_with_data(
                    "conversation_defaults_save_failed",
                    format!("Session settings saved. Could not confirm the defaults for new sessions: {error}"),
                    json!({"sessionCommitted":true,"defaultsSaved":false,"commandReply":reply}),
                );
            }
        }
        if let (Some(text), Some(command_id)) =
            (title_input.as_deref(), command["commandId"].as_str())
        {
            if let Err(error) = schedule_conversation_title(
                &state,
                &session_id,
                command_id,
                text,
                &command["filesystemReferences"],
            )
            .await
            {
                eprintln!("[conversation-title] session={session_id} command={command_id} {error}");
            }
        }
    }
    if reply.get("status").and_then(Value::as_str) != Some("rejected") {
        let automatic_title = command
            .get("type")
            .and_then(Value::as_str)
            .filter(|kind| matches!(*kind, "message.submit" | "context.focus"))
            .and_then(|kind| {
                command
                    .get(if kind == "message.submit" {
                        "text"
                    } else {
                        "task"
                    })
                    .and_then(Value::as_str)
                    .filter(|text| !text.trim().is_empty())
                    .or_else(|| command["filesystemReferences"][0]["displayName"].as_str())
            })
            .map(automatic_conversation_title);
        let active_profile_id = command
            .get("type")
            .and_then(Value::as_str)
            .filter(|kind| matches!(*kind, "message.submit" | "context.focus"))
            .and_then(|_| command.get("profileId"))
            .and_then(Value::as_str);
        let mut gui = state.gui.lock().expect("gui state lock");
        if gui.conversation_catalog_error.is_none() {
            if let Some(mut session) = gui.conversation_catalog.session(&session_id).cloned() {
                if crate::host_labels::is_initial_title(&session.title)
                    && session.title_source == Some(ConversationTitleSource::Initial)
                {
                    if let Some(title) = automatic_title.filter(|title| !title.is_empty()) {
                        session.title = title;
                    }
                }
                if let Some(profile_id) = active_profile_id {
                    session.profile_id = Some(profile_id.into());
                }
                session.updated_at = crate::now_text();
                if let Err(error) = persist_catalog_rows(&mut gui, Vec::new(), None, Some(session))
                {
                    eprintln!("[conversation-catalog] {error}");
                }
            }
        }
    }
    ApiResponse::ok(reply)
}

/// Joining a directory is a user decision attached to this exact pending Plan.
async fn confirm_plan_workspaces(
    state: &AppState,
    session_id: &str,
    command: &Value,
) -> Result<(), SessionServiceError> {
    let projection = request_service(
        state.session_service.clone(),
        "snapshot",
        json!({"sessionId":session_id}),
    )
    .await?;
    let plan = &projection["pendingPlan"];
    // Ordinary confirmations and replay remain owned by Session's command admission.
    let Some(requests) = plan["workspaceRequests"]
        .as_array()
        .filter(|requests| !requests.is_empty())
    else {
        return Ok(());
    };
    if command["schemaVersion"] != "achbit.command.v3"
        || !command["commandId"].as_str().is_some_and(valid_id)
    {
        return Err(SessionServiceError::new(
            "conversation_command_invalid",
            "Invalid plan confirmation command.",
        ));
    }
    if plan["planId"] != command["planId"]
        || plan["revision"] != command["revision"]
        || plan["runId"] != command["runId"]
    {
        return Err(SessionServiceError::new(
            "plan_response_stale",
            "The plan was closed or changed.",
        ));
    }
    let (project_id, mut roots, bindings) = {
        let gui = state.gui.lock().expect("gui state lock");
        let session = gui
            .conversation_catalog
            .session(session_id)
            .ok_or_else(|| {
                SessionServiceError::new("conversation_session_not_found", "Session not found.")
            })?;
        let mut bindings = Vec::new();
        for request in requests {
            let workspace = request["workspaceId"]
                .as_str()
                .and_then(|id| gui.conversation_catalog.workspace(id))
                .filter(|workspace| {
                    workspace.owner_session_id.is_none()
                        && request["rootPath"] == workspace.canonical_root
                })
                .ok_or_else(|| {
                    SessionServiceError::new(
                        "plan_workspace_request_changed",
                        "The proposed directories changed. Resubmit the plan.",
                    )
                })?;
            bindings.push((
                WorkspaceBindingDisplayRecord {
                    workspace_id: workspace.workspace_id.clone(),
                    display_name: workspace.display_name.clone(),
                },
                workspace.canonical_root.clone(),
            ));
        }
        let roots = if let Some(project_id) = &session.project_id {
            let project = gui
                .conversation_catalog
                .project(project_id)
                .ok_or_else(|| {
                    SessionServiceError::new("conversation_project_not_found", "Project not found.")
                })?;
            project
                .workspace_ids
                .iter()
                .map(|id| {
                    gui.conversation_catalog
                        .workspace(id)
                        .map(|workspace| workspace.canonical_root.clone())
                        .ok_or_else(|| {
                            SessionServiceError::new(
                                "conversation_workspace_not_found",
                                "Workspace directory not found.",
                            )
                        })
                })
                .collect::<Result<Vec<_>, _>>()?
        } else {
            Vec::new()
        };
        (session.project_id.clone(), roots, bindings)
    };
    if let Some(project_id) = project_id {
        for (_, root) in &bindings {
            if !roots.contains(root) {
                roots.push(root.clone());
            }
        }
        let response = conversation_project_update(
            ReadyState(state.clone()),
            Path(project_id),
            Json(UpdateConversationProjectRequest {
                title: None,
                workspace_paths: Some(roots),
            }),
        )
        .await
        .0;
        if !response.ok {
            return Err(SessionServiceError::new(
                response
                    .error
                    .unwrap_or_else(|| "project_workspace_update_failed".into()),
                response.message.unwrap_or_default(),
            ));
        }
    } else {
        for (binding, _) in bindings {
            if projection["workspaceBindings"]
                .as_array()
                .is_some_and(|items| {
                    items
                        .iter()
                        .any(|item| item["workspaceId"] == binding.workspace_id)
                })
            {
                continue;
            }
            let reply = request_service(state.session_service.clone(), "submit", json!({"command":{
                "schemaVersion":"achbit.command.v3", "type":"session.directory-index.attach", "sessionId":session_id,
                "commandId":random_id("workspace-confirm")?, "workspaceBinding":binding,
            }})).await?;
            require_workspace_command(&reply)?;
        }
    }
    Ok(())
}
