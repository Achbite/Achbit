use super::*;

pub(crate) async fn conversation_session_delete(
    ReadyState(state): ReadyState,
    Path(session_id): Path<String>,
    Query(options): Query<DeleteConversationOptions>,
) -> Json<ApiResponse> {
    if options.inactive_preview.is_some() {
        return inactive_preview_changed();
    }
    if options.retry_cleanup && !options.background {
        return ApiResponse::error(
            "session_delete_options_invalid",
            "Retry requires background cleanup.",
        );
    }
    if options.background {
        return start_deletion(
            state,
            session_id,
            Deletion::Sidebar {
                retry: options.retry_cleanup,
            },
        )
        .await;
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
    if options.background || options.retry_cleanup {
        return inactive_preview_changed();
    }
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
    start_deletion(
        state,
        session_id,
        Deletion::Foreground {
            unstarted_only,
            inactive_preview,
        },
    )
    .await
}

enum Deletion {
    Foreground {
        unstarted_only: bool,
        inactive_preview: Option<String>,
    },
    Sidebar {
        retry: bool,
    },
}

async fn start_deletion(state: AppState, session_id: String, mode: Deletion) -> Json<ApiResponse> {
    let (catalog_path, pending, claim) = {
        let gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = &gui.conversation_catalog_error {
            return ApiResponse::error("conversation_catalog_unavailable", error);
        }
        let path = gui.paths.catalog_store_path.clone();
        let Some(claim) = crate::session_deletion::ActiveDeletion::claim(&path, &session_id) else {
            return ApiResponse::error(
                "session_delete_in_progress",
                "This session is being deleted.",
            );
        };
        let pending = match crate::session_deletion::pending_root(&path, &session_id) {
            Ok(root) => root,
            Err(error) => return ApiResponse::error("conversation_delete_cleanup_failed", error),
        };
        if pending.is_none() && gui.conversation_catalog.session(&session_id).is_none() {
            return ApiResponse::error("conversation_session_not_found", "Conversation not found.");
        }
        (path, pending, claim)
    };
    if matches!(
        &mode,
        Deletion::Foreground {
            inactive_preview: Some(_),
            ..
        }
    ) && pending.is_some()
    {
        return inactive_preview_changed();
    }
    // A request for a member cannot widen into deletion of the enclosing family.
    if pending.as_ref().is_some_and(|root| root != &session_id) {
        return ApiResponse::error(
            "session_delete_in_progress",
            "This session family is being deleted.",
        );
    }
    let resuming = pending.is_some();
    let (unstarted_only, inactive_preview, accepted) = match mode {
        Deletion::Foreground {
            unstarted_only,
            inactive_preview,
        } => (unstarted_only, inactive_preview, None),
        Deletion::Sidebar { retry } => {
            // A stale retry must never start deletion of a newly created conversation.
            if retry {
                if let Err(error) =
                    crate::session_deletion::retry_background(&catalog_path, &session_id)
                {
                    return ApiResponse::error("session_delete_retry_unavailable", error);
                }
                state
                    .gui
                    .lock()
                    .expect("gui state lock")
                    .conversation_catalog
                    .changes
                    .send_replace(());
            } else if resuming {
                return ApiResponse::error(
                    "session_delete_in_progress",
                    "This session is being deleted.",
                );
            }
            (false, None, Some(claim.wait_for_commit()))
        }
    };
    let worker = state.clone();
    let work = async move {
        let result = complete_deletion(
            &worker,
            &catalog_path,
            &session_id,
            resuming,
            unstarted_only,
            inactive_preview,
        )
        .await;
        if !result.0.ok {
            let failure = format!(
                "{}: {}",
                result.0.error.as_deref().expect("deletion error code"),
                result.0.message.as_deref().expect("deletion error message")
            );
            match crate::session_deletion::record_failure(&catalog_path, &session_id, &failure) {
                Ok(true) => {
                    worker
                        .gui
                        .lock()
                        .expect("gui state lock")
                        .conversation_catalog
                        .changes
                        .send_replace(());
                }
                Ok(false) => {}
                Err(error) => eprintln!(
                    "Session {session_id} cleanup failed: {failure}. Recording failure: {error}"
                ),
            }
        }
        drop(claim);
        result
    };
    if let Some(accepted) = accepted {
        // Keep one owner even if the requesting window disconnects. A closed
        // channel before commit means the original preflight error is required.
        let task = tokio::spawn(work);
        if !resuming && accepted.await.is_err() {
            return match task.await {
                Ok(result) if !result.0.ok => result,
                Ok(_) => ApiResponse::error(
                    "conversation_delete_receipt_invalid",
                    "Missing deletion acceptance.",
                ),
                Err(error) => {
                    ApiResponse::error("conversation_delete_cleanup_failed", error.to_string())
                }
            };
        }
    } else {
        let result = work.await;
        if !result.0.ok {
            return result;
        }
    }
    visible_catalog_response(&state.gui, &state.catalog_reader, false).await
}

async fn complete_deletion(
    state: &AppState,
    catalog_path: &StdPath,
    session_id: &str,
    resuming: bool,
    unstarted_only: bool,
    inactive_preview: Option<String>,
) -> Json<ApiResponse> {
    if !resuming {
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
                if let Err(error) = deletion_cleanup_ids(&receipt, session_id, false) {
                    return ApiResponse::error("conversation_delete_receipt_invalid", error);
                }
            }
            Err(error) if error.code == "session_delete_partial" => {
                if let Some(details) = error.details.as_ref() {
                    if deletion_cleanup_ids(details, session_id, true).is_ok() {
                        return partial_deletion_response(error, &[], &[]);
                    }
                }
                return session_service_error(error);
            }
            Err(error) => return deletion_error(error),
        };
    }
    let members = match crate::session_deletion::members(catalog_path, session_id) {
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
            crate::external_agent::release_member_accounts_in_scope(catalog_path, &member.id).await
        {
            return ApiResponse::error("conversation_delete_cleanup_failed", error);
        }
        if let Err(error) =
            crate::session_deletion::release_vendor_threads(catalog_path, &member.id).await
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
            match crate::session_deletion::member(state, &gui, &member.id) {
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
        let path = catalog_path.to_owned();
        let owned = member.clone();
        let removal = tokio::task::spawn_blocking(move || {
            crate::session_deletion::remove_roots(&path, &owned)
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|result| result);
        if let Err(error) = removal {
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
                .finish_session_deletion(catalog_path, &ids, Some(session_id))
        {
            return ApiResponse::error("conversation_delete_cleanup_failed", error);
        }
    }
    ApiResponse::ok(Value::Null)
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
