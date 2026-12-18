use super::*;

pub(crate) async fn conversation_filesystem_references_resolve(
    ReadyState(state): ReadyState,
    Path(session_id): Path<String>,
    Json(body): Json<ResolveConversationFilesystemReferencesRequest>,
) -> Json<ApiResponse> {
    if !valid_id(&session_id) {
        return ApiResponse::error(
            "conversation_session_identity_invalid",
            "Invalid conversation ID.",
        );
    }
    if body.references.is_empty() || body.references.len() > MAX_MESSAGE_FILESYSTEM_REFERENCES {
        return ApiResponse::error(
            "conversation_filesystem_references_invalid",
            "A message requires one to eight filesystem references.",
        );
    }
    let references = {
        let mut gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return ApiResponse::error("conversation_catalog_unavailable", error);
        }
        if gui.conversation_catalog.session(&session_id).is_none() {
            return ApiResponse::error("conversation_session_not_found", "Conversation not found.");
        }
        let mut workspaces = Vec::new();
        if let Err(error) = check_session_write(&gui, &session_id) {
            return session_service_error(error);
        }
        let references = match resolve_filesystem_references(
            &gui.conversation_catalog,
            &mut workspaces,
            &body.references,
            &crate::now_text(),
        ) {
            Ok(value) => value,
            Err((code, message)) => {
                return ApiResponse::error(code, message);
            }
        };
        if let Err(error) = persist_catalog_rows(&mut gui, workspaces, None, None) {
            return ApiResponse::error("conversation_catalog_write_failed", error);
        }
        references
    };
    ApiResponse::ok(json!(references))
}

pub(crate) async fn conversation_directory_index_attach(
    ReadyState(state): ReadyState,
    Path(session_id): Path<String>,
    Json(body): Json<AttachConversationDirectoryIndexRequest>,
) -> Json<ApiResponse> {
    if !valid_id(&session_id) {
        return ApiResponse::error(
            "conversation_session_identity_invalid",
            "Invalid conversation ID.",
        );
    }
    let canonical_root = match canonical_folder_path(&body.path) {
        Ok(value) => value,
        Err(error) => return ApiResponse::error("conversation_directory_index_invalid", error),
    };
    let binding = {
        let mut gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return ApiResponse::error("conversation_catalog_unavailable", error);
        }
        if gui.conversation_catalog.session(&session_id).is_none() {
            return ApiResponse::error("conversation_session_not_found", "Conversation not found.");
        }
        let mut workspaces = Vec::new();
        if let Err(error) = check_session_write(&gui, &session_id) {
            return session_service_error(error);
        }
        let workspace_ids = match prepare_roots(
            &gui.conversation_catalog,
            &mut workspaces,
            vec![canonical_root],
            &crate::now_text(),
        ) {
            Ok(value) => value,
            Err(error) => return session_service_error(error),
        };
        let binding = binding_snapshot(&gui.conversation_catalog, &workspaces, &workspace_ids)
            .into_iter()
            .next()
            .expect("registered workspace has display binding");
        if let Err(error) = persist_catalog_rows(&mut gui, workspaces, None, None) {
            return ApiResponse::error("conversation_catalog_write_failed", error);
        }
        binding
    };
    let before = match request_service(
        state.session_service.clone(),
        "snapshot",
        json!({ "sessionId": session_id }),
    )
    .await
    {
        Ok(value) => value,
        Err(error) => return session_service_error(error),
    };
    if before
        .get("workspaceBindings")
        .and_then(Value::as_array)
        .is_some_and(|bindings| {
            bindings.iter().any(|candidate| {
                candidate.get("workspaceId").and_then(Value::as_str)
                    == Some(binding.workspace_id.as_str())
            })
        })
    {
        return ApiResponse::ok(before);
    }
    let command_id = match random_id("command") {
        Ok(value) => value,
        Err(error) => return session_service_error(error),
    };
    let reply = match request_service(
        state.session_service.clone(),
        "submit",
        json!({
            "command": {
                "schemaVersion": "achbit.command.v3",
                "type": "session.directory-index.attach",
                "commandId": command_id,
                "sessionId": session_id,
                "workspaceBinding": {
                    "workspaceId": binding.workspace_id,
                    "displayName": binding.display_name,
                },
            }
        }),
    )
    .await
    {
        Ok(value) => value,
        Err(error) => return session_service_error(error),
    };
    if reply.get("status").and_then(Value::as_str) == Some("rejected") {
        return ApiResponse::error(
            reply
                .pointer("/error/code")
                .and_then(Value::as_str)
                .unwrap_or("session_directory_index_rejected"),
            reply
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("The session rejected the directory index."),
        );
    }
    match request_service(
        state.session_service,
        "snapshot",
        json!({ "sessionId": session_id }),
    )
    .await
    {
        Ok(value) => ApiResponse::ok(value),
        Err(error) => session_service_error(error),
    }
}

pub(crate) async fn conversation_directory_index_detach(
    ReadyState(state): ReadyState,
    Path((session_id, workspace_id)): Path<(String, String)>,
) -> Json<ApiResponse> {
    if !valid_id(&session_id) || !valid_id(&workspace_id) {
        return ApiResponse::error(
            "conversation_directory_index_identity_invalid",
            "Invalid directory index ID.",
        );
    }
    let before = match request_service(
        state.session_service.clone(),
        "snapshot",
        json!({ "sessionId": session_id }),
    )
    .await
    {
        Ok(value) => value,
        Err(error) => return session_service_error(error),
    };
    if !before
        .get("sessionDirectoryIndexes")
        .and_then(Value::as_array)
        .is_some_and(|bindings| {
            bindings.iter().any(|binding| {
                binding.get("workspaceId").and_then(Value::as_str) == Some(&workspace_id)
            })
        })
    {
        return ApiResponse::error(
            "session_directory_index_not_attached",
            "This directory is not a removable index for the current session.",
        );
    }
    let command_id = match random_id("command") {
        Ok(value) => value,
        Err(error) => return session_service_error(error),
    };
    let reply = match request_service(
        state.session_service.clone(),
        "submit",
        json!({
            "command": {
                "schemaVersion": "achbit.command.v3",
                "type": "session.directory-index.detach",
                "commandId": command_id,
                "sessionId": session_id,
                "workspaceId": workspace_id,
            }
        }),
    )
    .await
    {
        Ok(value) => value,
        Err(error) => return session_service_error(error),
    };
    if reply.get("status").and_then(Value::as_str) == Some("rejected") {
        return ApiResponse::error(
            reply
                .pointer("/error/code")
                .and_then(Value::as_str)
                .unwrap_or("session_directory_index_rejected"),
            reply
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("The session rejected the directory index."),
        );
    }
    match request_service(
        state.session_service,
        "snapshot",
        json!({ "sessionId": session_id }),
    )
    .await
    {
        Ok(value) => ApiResponse::ok(value),
        Err(error) => session_service_error(error),
    }
}

pub(super) fn validate_directory_index_attach_command(
    catalog: &ConversationCatalog,
    session_id: &str,
    command: &Value,
) -> Result<(), (&'static str, String)> {
    catalog.session(session_id).ok_or((
        "conversation_session_not_found",
        "Conversation not found.".to_string(),
    ))?;
    let binding = command
        .get("workspaceBinding")
        .and_then(Value::as_object)
        .ok_or((
            "conversation_directory_index_binding_invalid",
            "Directory index command lacks a Host-registered workspaceBinding.".to_string(),
        ))?;
    let workspace_id = binding
        .get("workspaceId")
        .and_then(Value::as_str)
        .filter(|value| valid_id(value))
        .ok_or((
            "conversation_directory_index_binding_invalid",
            "Invalid directory index command workspaceId.".to_string(),
        ))?;
    let display_name = binding
        .get("displayName")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or((
            "conversation_directory_index_binding_invalid",
            "Invalid directory index command displayName.".to_string(),
        ))?;
    let workspace = catalog.workspace(workspace_id).ok_or((
        "conversation_workspace_not_found",
        "Host has not registered the directory index.".to_string(),
    ))?;
    if workspace.display_name != display_name {
        return Err((
            "conversation_directory_index_binding_mismatch",
            "Directory index display identity differs from the Host catalog.".to_string(),
        ));
    }
    Ok(())
}
