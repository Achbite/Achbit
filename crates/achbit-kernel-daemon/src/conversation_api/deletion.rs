use super::*;

pub(crate) async fn conversation_session_delete(
    ReadyState(state): ReadyState,
    Path(session_id): Path<String>,
    Query(options): Query<DeleteConversationOptions>,
) -> Json<ApiResponse> {
    if options.inactive_preview.is_some() {
        return inactive_preview_changed();
    }
    delete_conversation_session(state, session_id, false, None).await
}

// Older Hosts ignore query parameters on ordinary DELETE. Keep this operation
// on a distinct path so a missing route or stripped query cannot delete a chat.
pub(crate) async fn conversation_inactive_delete(
    ReadyState(state): ReadyState,
    Path(session_id): Path<String>,
    Query(options): Query<DeleteConversationOptions>,
) -> Json<ApiResponse> {
    let Some(preview) = options
        .inactive_preview
        .filter(|token| crate::storage_management::valid_inactive_preview(token))
    else {
        return inactive_preview_changed();
    };
    delete_conversation_session(state, session_id, false, Some(preview)).await
}

fn inactive_preview_changed() -> Json<ApiResponse> {
    ApiResponse::error(
        "storage_inactive_preview_changed",
        "Refresh and confirm inactive conversations again.",
    )
}

pub(super) async fn delete_conversation_session(
    state: AppState,
    session_id: String,
    unstarted_only: bool,
    inactive_preview: Option<String>,
) -> Json<ApiResponse> {
    let (catalog_path, pending) = {
        let gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = &gui.conversation_catalog_error {
            return ApiResponse::error("conversation_catalog_unavailable", error);
        }
        let path = gui.paths.catalog_store_path.clone();
        let pending = match crate::session_deletion::pending_root(&path, &session_id) {
            Ok(root) => root,
            Err(error) => return ApiResponse::error("conversation_delete_cleanup_failed", error),
        };
        if pending.is_none() && gui.conversation_catalog.session(&session_id).is_none() {
            return ApiResponse::error("conversation_session_not_found", "Conversation not found.");
        }
        (path, pending)
    };
    if inactive_preview.is_some() && pending.is_some() {
        return inactive_preview_changed();
    }
    // A request for a member cannot widen into deletion of the enclosing family.
    if pending.as_ref().is_some_and(|root| root != &session_id) {
        return ApiResponse::error(
            "session_delete_in_progress",
            "This session family is being deleted.",
        );
    }
    let Some(_claim) = crate::session_deletion::ActiveDeletion::claim(&catalog_path, &session_id)
    else {
        return ApiResponse::error(
            "session_delete_in_progress",
            "This session is being deleted.",
        );
    };
    if pending.is_none() {
        // The older bridge rejects non-boolean trackCleanup. A guarded deletion
        // must never degrade to an ordinary deletion under an older Session.
        let tracking = inactive_preview
            .map(|token| json!({"inactivePreview":token}))
            .unwrap_or(json!(true));
        let result = request_service(
            state.session_service.clone(),
            "deleteSession",
            json!({
                "sessionId":session_id, "unstartedOnly":unstarted_only, "trackCleanup":tracking
            }),
        )
        .await;
        match result {
            Ok(receipt) => {
                if let Err(error) = deletion_cleanup_ids(&receipt, &session_id, false) {
                    return ApiResponse::error("conversation_delete_receipt_invalid", error);
                }
            }
            Err(error) if error.code == "session_delete_partial" => {
                if let Some(details) = error.details.as_ref() {
                    if deletion_cleanup_ids(details, &session_id, true).is_ok() {
                        return partial_deletion_response(error, &[], &[]);
                    }
                }
                return session_service_error(error);
            }
            Err(error) => return deletion_error(error),
        };
    }
    let members = match crate::session_deletion::members(&catalog_path, &session_id) {
        Ok(members) if !members.is_empty() => members,
        Ok(_) => {
            return ApiResponse::error(
                "conversation_delete_receipt_invalid",
                "Host deletion manifest not found.",
            )
        }
        Err(error) => return ApiResponse::error("conversation_delete_cleanup_failed", error),
    };
    let family: HashSet<&str> = members.iter().map(|member| member.id.as_str()).collect();
    // A native CLI must still see its own private history to acknowledge release.
    for member in &members {
        if let Err(error) =
            crate::external_agent::release_member_accounts_in_scope(&catalog_path, &member.id).await
        {
            return ApiResponse::error("conversation_delete_cleanup_failed", error);
        }
        if let Err(error) =
            crate::session_deletion::release_vendor_threads(&catalog_path, &member.id).await
        {
            return ApiResponse::error("conversation_delete_cleanup_failed", error);
        }
    }
    // An interrupted deletion may have committed only a prefix of the archives.
    // Re-enter Session ownership checks for every archive that still exists.
    for member in &members {
        match state.local_agent.journal.has_archive(&member.id) {
            Ok(false) => continue,
            Ok(true) => {}
            Err(error) => return ApiResponse::error(error.code, error.message),
        }
        let receipt = match request_service(
            state.session_service.clone(),
            "deleteSession",
            json!({"sessionId":member.id}),
        )
        .await
        {
            Ok(receipt) => receipt,
            Err(error) => return deletion_error(error),
        };
        match deletion_cleanup_ids(&receipt, &member.id, false) {
            Ok(ids) if ids.iter().all(|id| family.contains(id.as_str())) => {}
            Ok(_) => {
                return ApiResponse::error(
                    "conversation_delete_receipt_invalid",
                    "Session deletion receipt extends beyond the registered family.",
                )
            }
            Err(error) => return ApiResponse::error("conversation_delete_receipt_invalid", error),
        }
    }
    // The durable fence remains until the directories and catalog are both gone.
    for member in &members {
        {
            let mut gui = state.gui.lock().expect("gui state lock");
            if let Some(task) = gui.conversation_title_tasks.remove(&member.id) {
                task.abort();
            }
            match crate::session_deletion::member(&state, &gui, &member.id) {
                Ok(current) if current == *member => {}
                Ok(_) => {
                    return ApiResponse::error(
                        "conversation_delete_cleanup_failed",
                        "Private directory ownership differs from the deletion manifest.",
                    )
                }
                Err(error) => return ApiResponse::error(error.code, error.message),
            }
        }
        if let Err(error) = crate::session_deletion::remove_roots(&catalog_path, member) {
            return ApiResponse::error("conversation_delete_cleanup_failed", error);
        }
    }
    {
        let mut gui = state.gui.lock().expect("gui state lock");
        let ids = members
            .into_iter()
            .map(|member| member.id)
            .collect::<Vec<_>>();
        if let Err(error) =
            gui.conversation_catalog
                .finish_session_deletion(&catalog_path, &ids, Some(&session_id))
        {
            return ApiResponse::error("conversation_delete_cleanup_failed", error);
        }
    }
    visible_catalog_response(&state.gui, &state.catalog_reader, false).await
}

fn deletion_error(error: SessionServiceError) -> Json<ApiResponse> {
    match error.code.as_str() {
        "session_delete_active_run" => {
            ApiResponse::error("conversation_session_active", error.message)
        }
        "session_not_found" => ApiResponse::error("conversation_session_not_found", error.message),
        _ => session_service_error(error),
    }
}

pub(super) async fn pending_deletion_roots(
    gui: &Mutex<crate::GuiState>,
) -> Result<Vec<String>, String> {
    // First-run catalog writers can keep SQLite busy while the GUI is still
    // discovering this Host. Leave both the GUI lock and the async worker free.
    let catalog = gui
        .lock()
        .expect("gui state lock")
        .paths
        .catalog_store_path
        .clone();
    tokio::task::spawn_blocking(move || crate::session_deletion::pending_roots(&catalog))
        .await
        .map_err(|error| error.to_string())?
}

pub(crate) async fn recover_session_deletions(state: AppState) {
    match pending_deletion_roots(&state.gui).await {
        Ok(roots) => {
            for root in roots {
                let reply =
                    delete_conversation_session(state.clone(), root.clone(), false, None).await;
                if !reply.0.ok {
                    eprintln!(
                        "Resume session deletion {root}: {:?} {:?}",
                        reply.0.error, reply.0.message
                    );
                }
            }
        }
        Err(error) => eprintln!("Read pending session deletions: {error}"),
    }
}

pub(super) fn deletion_cleanup_ids(
    receipt: &Value,
    session_id: &str,
    partial: bool,
) -> Result<Vec<String>, String> {
    let read_ids = |field: &str| -> Result<Vec<String>, String> {
        let values = receipt
            .get(field)
            .and_then(Value::as_array)
            .ok_or_else(|| format!("Session deletion receipt lacks {field}."))?;
        let mut unique = HashSet::new();
        values
            .iter()
            .map(|value| {
                let id = value.as_str().filter(|id| valid_id(id)).ok_or_else(|| {
                    format!("Invalid ID in session deletion receipt field {field}.")
                })?;
                if !unique.insert(id) {
                    return Err(format!(
                        "Duplicate ID in session deletion receipt field {field}."
                    ));
                }
                Ok(id.to_string())
            })
            .collect()
    };
    let deleted = read_ids("deletedSessionIds")?;
    if partial {
        let remaining = read_ids("remainingSessionIds")?;
        if deleted.is_empty()
            || !remaining.iter().any(|id| id == session_id)
            || deleted.iter().any(|id| remaining.contains(id))
        {
            return Err(
                "Partial deletion receipt does not distinguish deleted and remaining sessions."
                    .into(),
            );
        }
    } else if receipt["deleted"] != true || !deleted.iter().any(|id| id == session_id) {
        return Err("The receipt does not confirm deletion of the requested session.".into());
    }
    Ok(deleted)
}

pub(super) fn partial_deletion_response(
    mut error: SessionServiceError,
    cleaned_ids: &[String],
    cleanup_errors: &[String],
) -> Json<ApiResponse> {
    // Only called after validating the structured Session deletion receipt.
    let details = error.details.as_mut().expect("validated deletion details");
    details["hostCleanedSessionIds"] = json!(cleaned_ids);
    if !cleanup_errors.is_empty() {
        details["hostCleanupErrors"] = json!(cleanup_errors);
        error
            .message
            .push_str(&format!(" [Host cleanup] {}", cleanup_errors.join("; ")));
    }
    session_service_error(error)
}
