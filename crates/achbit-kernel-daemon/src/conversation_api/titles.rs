use super::*;

pub(super) fn title_request_excerpt(
    text: &str,
    pasted_paths: &[PathBuf],
) -> Result<String, String> {
    let mut excerpt: String = text.chars().take(8_000).collect();
    for path in pasted_paths {
        let remaining = 8_000usize.saturating_sub(excerpt.chars().count());
        if remaining <= 1 {
            break;
        }
        let mut bytes = Vec::new();
        fs::File::open(path)
            .and_then(|file| file.take((remaining * 4) as u64).read_to_end(&mut bytes))
            .map_err(|error| format!("conversation_title_input_read_failed: {error}"))?;
        let text = match std::str::from_utf8(&bytes) {
            Ok(text) => text,
            // The bounded byte read can end between UTF-8 code points.
            Err(error) if error.error_len().is_none() => {
                std::str::from_utf8(&bytes[..error.valid_up_to()]).expect("validated UTF-8 prefix")
            }
            Err(error) => return Err(format!("conversation_title_input_invalid: {error}")),
        };
        excerpt.push('\n');
        excerpt.extend(text.chars().take(remaining - 1));
    }
    if excerpt.trim().is_empty() {
        return Err("conversation_title_input_empty".into());
    }
    Ok(format!(
        "First user message (excerpt, at most 8,000 characters):\n{excerpt}"
    ))
}

/// Title generation is Host metadata work; it never joins or advances the Session loop.
pub(super) async fn schedule_conversation_title(
    state: &AppState,
    session_id: &str,
    command_id: &str,
    text: &str,
    filesystem_references: &Value,
) -> Result<(), String> {
    if state
        .local_agent
        .journal
        .first_input_command_id(session_id)
        .map_err(|error| format!("{}: {}", error.code, error.message))?
        .as_deref()
        != Some(command_id)
    {
        return Ok(());
    }
    let recipe = state
        .local_agent
        .journal
        .agent_recipe(session_id)
        .map_err(|error| format!("{}: {}", error.code, error.message))?;
    if !recipe.product_component_enabled("achbit.conversation-title", true) {
        return Ok(());
    }
    // Only the first accepted input needs the effective Session profile for its title.
    // Never reconstruct a conversation solely to discard the answer on a later send.
    let projection = request_service(
        state.session_service.clone(),
        "snapshot",
        json!({"sessionId":session_id}),
    )
    .await
    .map_err(|e| format!("{}: {}", e.code, e.message))?;
    let Some(profile_id) = projection["modelSettings"]["profileId"].as_str() else {
        return Ok(());
    };
    let mut gui = state.gui.lock().expect("gui state lock");
    if gui
        .conversation_catalog
        .session(session_id)
        .is_none_or(|session| session.title_source != Some(ConversationTitleSource::Initial))
        || gui.conversation_title_tasks.contains_key(session_id)
    {
        return Ok(());
    }
    // Only Host-owned pasted text is part of the submitted message. Other attachments
    // remain addresses, and are never silently opened by this auxiliary request.
    let pasted_paths = filesystem_references
        .as_array()
        .into_iter()
        .flatten()
        .filter(|reference| reference["source"] == "pastedText")
        .map(|reference| {
            let workspace = reference["workspaceId"]
                .as_str()
                .and_then(|id| gui.conversation_catalog.workspace(id))
                .filter(|workspace| workspace.owner_session_id.as_deref() == Some(session_id))
                .ok_or_else(|| "conversation_title_pasted_input_unavailable".to_string())?;
            Ok(PathBuf::from(&workspace.canonical_root).join("user-input.txt"))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let text = if text.trim().is_empty() && pasted_paths.is_empty() {
        filesystem_references[0]["displayName"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    } else {
        text.to_string()
    };
    let mut profile = crate::resolve_llm_profile(&gui, Some(profile_id))?;
    let request_id = crate::new_runtime_ref("conversation-title")?;
    let state = state.clone();
    let session_id = session_id.to_string();
    let key = session_id.clone();
    let profile_id = profile_id.to_string();
    let task = tokio::spawn(async move {
        let result = async {
            let text =
                tokio::task::spawn_blocking(move || title_request_excerpt(&text, &pasted_paths))
                    .await
                    .map_err(|error| format!("conversation_title_input_failed: {error}"))??;
            crate::model_auth::authorize(&state, &mut profile)
                .await
                .map_err(|error| format!("provider_authentication_failed: {error}"))?;
            let mut usage = state
                .model_usage
                .begin(
                    &profile,
                    &json!({
                        "profileId": profile_id, "sessionId": session_id,
                        "requestId": request_id, "purpose": "conversationTitle",
                    }),
                )
                .map_err(|error| format!("usage_record_failed: {error}"))?;
            crate::llm_transport::generate_conversation_title(
                &state.local_agent.provider_transport.client,
                &profile,
                &session_id,
                &request_id,
                &text,
                &mut usage,
            )
            .await
            .map_err(|error| format!("{}: {}", error.code, error.safe_message()))
        }
        .await;
        let mut gui = state.gui.lock().expect("gui state lock");
        match result {
            Ok(title) => {
                let path = gui.paths.catalog_store_path.clone();
                if let Err(error) =
                    gui.conversation_catalog
                        .set_generated_title(&path, &session_id, title)
                {
                    eprintln!("[conversation-title] session={session_id} request={request_id} conversation_catalog_write_failed: {error}");
                }
            }
            Err(error) => {
                eprintln!("[conversation-title] session={session_id} request={request_id} {error}")
            }
        }
        gui.conversation_title_tasks.remove(&session_id);
    });
    gui.conversation_title_tasks.insert(key, task);
    Ok(())
}

pub(crate) async fn shutdown_conversation_titles(state: &AppState) {
    let tasks: Vec<_> = state
        .gui
        .lock()
        // Service shutdown already reports a poisoned GUI lock. Still drain owned tasks.
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .conversation_title_tasks
        .drain()
        .map(|(_, task)| task)
        .collect();
    for task in &tasks {
        task.abort();
    }
    for task in tasks {
        let _ = task.await;
    }
}
