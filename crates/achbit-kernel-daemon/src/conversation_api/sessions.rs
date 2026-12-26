use super::*;

fn check_new_session(gui: &crate::GuiState, id: &str) -> Result<(), SessionServiceError> {
    let taken = gui
        .conversation_catalog
        .session_id_taken(&gui.paths.catalog_store_path, id)
        .map_err(|e| SessionServiceError::new("conversation_catalog_unavailable", e))?;
    if taken {
        return Err(SessionServiceError::new(
            "conversation_session_exists",
            "Conversation already exists.",
        ));
    }
    Ok(())
}

pub(crate) async fn conversation_session_create(
    ReadyState(state): ReadyState,
    Json(mut body): Json<CreateConversationSessionRequest>,
) -> Json<ApiResponse> {
    if let Some(settings) = body.subagent_settings.as_ref() {
        if let Err(error) = crate::local_agent_store::validate_subagent_settings(settings) {
            return ApiResponse::error(error.code, error.message);
        }
    }
    let recipe = match body
        .recipe
        .as_ref()
        .map(crate::local_agent_recipe::AgentRecipe::decode)
        .transpose()
    {
        Ok(recipe) => recipe,
        Err(error) => return ApiResponse::error("agent_recipe_invalid", error),
    };
    if let Some(recipe) = &recipe {
        if body.profile_id.is_some()
            && recipe.profile_id.is_some()
            && body.profile_id != recipe.profile_id
        {
            return ApiResponse::error(
                "agent_recipe_model_conflict",
                "Model selection conflicts with the Agent recipe.",
            );
        }
        body.profile_id = body.profile_id.or_else(|| recipe.profile_id.clone());
    }
    let session_id = match body.session_id {
        Some(value) if valid_id(&value) => value,
        Some(_) => {
            return ApiResponse::error("session_identity_invalid", "Invalid local sessionId.")
        }
        None => match random_id("session") {
            Ok(value) => value,
            Err(error) => return session_service_error(error),
        },
    };
    if body.project_id.is_some() && body.workspace_paths.is_some() {
        return ApiResponse::error(
            "conversation_binding_source_conflict",
            "Project sessions use project binding templates and cannot also supply workspacePaths.",
        );
    }

    let now = crate::now_text();
    let (profile_id, bindings, recipe, subagent_settings, initial_title) = {
        // A root copies one completed preference edit; never mix A's model with B's delegation.
        let _preferences = state.local_agent.conversation_preferences.lock().await;
        let mut gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return ApiResponse::error("conversation_catalog_unavailable", error);
        }
        if let Err(error) = check_new_session(&gui, &session_id) {
            return session_service_error(error);
        }
        if let Err(error) = check_session_write(&gui, &session_id) {
            return session_service_error(error);
        }
        let profile_id = match selected_profile_id(&gui, body.profile_id.as_deref()) {
            Ok(value) => value,
            Err((code, message)) => return ApiResponse::error(code, message),
        };
        let mut workspaces = Vec::new();
        let bindings = if let Some(project_id) = body.project_id.as_deref() {
            match gui
                .conversation_catalog
                .project_binding_snapshot(project_id)
            {
                Ok(value) => value,
                Err(code) => return ApiResponse::error(code, "Project not found."),
            }
        } else {
            let roots = match canonical_roots(body.workspace_paths.as_deref().unwrap_or(&[])) {
                Ok(value) => value,
                Err(error) => return ApiResponse::error("conversation_workspace_invalid", error),
            };
            let workspace_ids =
                match prepare_roots(&gui.conversation_catalog, &mut workspaces, roots, &now) {
                    Ok(value) => value,
                    Err(error) => {
                        return session_service_error(error);
                    }
                };
            let bindings = binding_snapshot(&gui.conversation_catalog, &workspaces, &workspace_ids);
            if let Err(error) = persist_catalog_rows(&mut gui, workspaces, None, None) {
                return ApiResponse::error("conversation_catalog_write_failed", error);
            }
            bindings
        };
        let draft_effort_only = body.subagent_settings.is_some()
            && body
                .recipe
                .as_ref()
                .and_then(Value::as_object)
                .is_some_and(|fields| fields.len() == 1 && fields.contains_key("reasoningEffort"));
        let mut recipe = if gui.user_settings["agent.minimalMode"] == true
            && (recipe.is_none() || draft_effort_only)
        {
            // An explicit draft effort does not replace the Host-selected work mode.
            let mut minimal = crate::local_agent_recipe::AgentRecipe::minimal_coding();
            minimal.reasoning_effort = recipe.and_then(|value| value.reasoning_effort);
            Some(minimal)
        } else {
            recipe
        };
        if recipe
            .as_ref()
            .and_then(|value| value.reasoning_effort.as_ref())
            .is_none()
        {
            let profiles = gui
                .llm_profiles
                .usable()
                .expect("validated selected profile");
            if let Some(effort) = profiles["profiles"]
                .as_array()
                .expect("validated profiles")
                .iter()
                .find(|profile| profile["id"] == profile_id && profile["thinking"] != "disabled")
                .and_then(|profile| profile["reasoningEffort"].as_str())
            {
                recipe.get_or_insert_with(Default::default).reasoning_effort = Some(effort.into());
            }
        }
        let subagent_settings = match body.subagent_settings {
            Some(selected) => selected,
            None => match crate::local_agent_api::subagent_defaults(&gui.user_settings) {
                Ok(defaults) => defaults,
                Err(error) => return ApiResponse::error(error.code, error.message),
            },
        };
        (
            profile_id,
            bindings,
            recipe,
            subagent_settings,
            crate::host_labels::for_settings(&gui.user_settings)
                .initial
                .clone(),
        )
    };

    create_registered_session(
        &state,
        ConversationSessionRecord {
            id: session_id,
            title: initial_title,
            title_source: Some(crate::conversation_catalog::ConversationTitleSource::Initial),
            workspace_bindings: bindings,
            project_id: body.project_id,
            profile_id: Some(profile_id),
            created_at: now.clone(),
            updated_at: now,
        },
        None,
        recipe.map(|recipe| json!(recipe)),
        Some(subagent_settings),
        None,
    )
    .await
}

/// Shared Host creation path. Session retains the journal; catalog records only presentation/bindings.
pub(super) async fn create_registered_session(
    state: &AppState,
    session: ConversationSessionRecord,
    agent_context: Option<Value>,
    recipe: Option<Value>,
    subagent_settings: Option<Value>,
    branch: Option<&branch::PreparedBranch>,
) -> Json<ApiResponse> {
    let session_id = session.id.clone();
    let mut creation = json!({
        "sessionId": session.id,
        "displayTitle": session.title,
        "workspaceBindings": session.workspace_bindings,
        "profileId": session.profile_id,
    });
    if let Some(branch) = branch {
        creation["branch"] = json!(branch.origin);
    }
    if let Some(recipe) = recipe {
        creation["recipe"] = recipe;
    }
    if let Some(context) = agent_context {
        creation["agentContext"] = context;
    }
    if let Some(settings) = subagent_settings {
        creation["subagentSettings"] = settings;
    }
    let projection =
        match request_service(state.session_service.clone(), "createSession", creation).await {
            Ok(value) => value,
            Err(error) => return session_service_error(error),
        };
    let persist_result: Result<(), (&'static str, String)> = {
        let mut gui = state.gui.lock().expect("gui state lock");
        if gui.conversation_catalog.session(&session_id).is_some() {
            Err((
                "conversation_session_exists",
                "The sessionId was taken during creation.".to_string(),
            ))
        } else if session
            .project_id
            .as_deref()
            .is_some_and(|project_id| gui.conversation_catalog.project(project_id).is_none())
        {
            Err((
                "conversation_project_changed_during_creation",
                "The project was deleted during session creation.".to_string(),
            ))
        } else {
            if let Some(branch) = branch {
                branch.publish(&mut gui, session)
            } else {
                persist_catalog_rows(&mut gui, Vec::new(), None, Some(session))
            }
            .map_err(|error| ("conversation_catalog_write_failed", error))
        }
    };
    if let Err((code, error)) = persist_result {
        let rollback = request_service(
            state.session_service.clone(),
            "deleteSession",
            json!({ "sessionId": session_id, "unstartedOnly": true }),
        )
        .await;
        return session_creation_failure(code, error, rollback);
    }
    ApiResponse::ok(projection)
}

pub(super) fn session_creation_failure(
    code: &'static str,
    mut message: String,
    rollback: Result<Value, SessionServiceError>,
) -> Json<ApiResponse> {
    if let Err(error) = rollback {
        message.push_str(&format!(
            " [deleteSession] {}: {}",
            error.code, error.message
        ));
    }
    ApiResponse::error(code, message)
}

pub(crate) async fn create_agent_session(
    state: AppState,
    body: CreateAgentSessionRequest,
) -> Json<ApiResponse> {
    if !valid_id(&body.session_id) {
        return ApiResponse::error("session_identity_invalid", "Invalid local sessionId.");
    }
    if let Err(error) =
        crate::local_agent_store::validate_agent_context(&body.agent_context, &body.session_id)
    {
        return ApiResponse::error(error.code, error.message);
    }
    if let Some(settings) = body.subagent_settings.as_ref() {
        if let Err(error) = crate::local_agent_store::validate_subagent_settings(settings) {
            return ApiResponse::error(error.code, error.message);
        }
    }
    let title = match clean_title(&body.display_title) {
        Ok(title) => title,
        Err(error) => return ApiResponse::error("conversation_session_title_invalid", error),
    };
    let parent_id = body.agent_context["parentSessionId"]
        .as_str()
        .expect("validated parent");
    let parent_run = body.agent_context["parentRunId"]
        .as_str()
        .expect("validated run");
    let parent_context = match state.local_agent.journal.agent_context(parent_id) {
        Ok(context) => context,
        Err(error) => return ApiResponse::error(error.code, error.message),
    };
    let owner_id = parent_context
        .as_ref()
        .map(|context| context["ownerSessionId"].as_str().expect("validated owner"))
        .unwrap_or(parent_id);
    if body.agent_context["ownerSessionId"] != owner_id {
        return ApiResponse::error(
            "agent_owner_mismatch",
            "Subagent ownership must follow recorded parent session lineage.",
        );
    }
    let parent_bindings = match state
        .local_agent
        .journal
        .run_workspace_binding_ids(parent_id, parent_run)
    {
        Ok(bindings) => bindings,
        Err(error) => return ApiResponse::error(error.code, error.message),
    };
    let now = crate::now_text();
    let session = {
        let gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return ApiResponse::error("conversation_catalog_unavailable", error);
        }
        for id in [parent_id, owner_id, &body.session_id] {
            if let Err(error) = check_session_write(&gui, id) {
                return session_service_error(error);
            }
        }
        if let Err(error) = check_new_session(&gui, &body.session_id) {
            return session_service_error(error);
        }
        if gui.conversation_catalog.session(parent_id).is_none() {
            return ApiResponse::error(
                "conversation_session_not_found",
                "Parent session not found.",
            );
        }
        let profile_id = match selected_profile_id(&gui, Some(&body.profile_id)) {
            Ok(profile) => profile,
            Err((code, message)) => return ApiResponse::error(code, message),
        };
        let mut seen = HashSet::new();
        let mut bindings = Vec::new();
        for binding in &body.workspace_bindings {
            let Some(workspace) = gui.conversation_catalog.workspace(&binding.workspace_id) else {
                return ApiResponse::error(
                    "agent_workspace_unavailable",
                    "Parent working directory missing from Host catalog.",
                );
            };
            if !parent_bindings.contains(&binding.workspace_id)
                || workspace.display_name != binding.display_name
                || !seen.insert(&binding.workspace_id)
            {
                return ApiResponse::error(
                    "agent_workspace_mismatch",
                    "A subagent may inherit only directories bound to the parent run with matching identities and names.",
                );
            }
            // Private file snapshots and scratch directories stay with their owning Session.
            if workspace.owner_session_id.is_none() {
                bindings.push(binding.clone());
            }
        }
        ConversationSessionRecord {
            id: body.session_id.clone(),
            title,
            title_source: Some(crate::conversation_catalog::ConversationTitleSource::Manual),
            workspace_bindings: bindings,
            project_id: None,
            profile_id: Some(profile_id),
            created_at: now.clone(),
            updated_at: now,
        }
    };
    let parent_recipe = match state.local_agent.journal.agent_recipe(parent_id) {
        Ok(recipe) => recipe,
        Err(error) => return ApiResponse::error(error.code, error.message),
    };
    let mut recipe = match body
        .recipe
        .as_ref()
        .map(crate::local_agent_recipe::AgentRecipe::decode)
        .transpose()
    {
        Ok(Some(recipe)) => recipe,
        Ok(None) => crate::local_agent_recipe::AgentRecipe {
            tools: parent_recipe.tools.clone(),
            permission_policy: parent_recipe.permission_policy.clone(),
            workspace_sandbox: parent_recipe.workspace_sandbox.clone(),
            ..Default::default()
        },
        Err(error) => return ApiResponse::error("agent_recipe_invalid", error),
    };
    if recipe.product_components.is_none() {
        recipe.product_components = parent_recipe.product_components.clone();
    }
    recipe.tools.inherit_missing(
        &parent_recipe.tools,
        body.recipe.as_ref().and_then(|value| value.get("tools")),
    );
    if recipe.file_scope.is_none() {
        recipe.file_scope = parent_recipe.file_scope.clone();
    }
    recipe.restrict_file_tools();
    if recipe.file_scope.as_ref().is_some_and(|scope| {
        !session
            .workspace_bindings
            .iter()
            .any(|b| b.workspace_id == scope.workspace_id)
    }) {
        return ApiResponse::error(
            "agent_file_scope_workspace_unavailable",
            "The file ceiling requires an inherited project workspace.",
        );
    }
    if let Err(error) = parent_recipe.validate_child(&recipe) {
        return ApiResponse::error("agent_policy_not_grantable", error);
    }
    let parent_permissions = match state
        .local_agent
        .journal
        .run_permission_settings(parent_id, parent_run)
    {
        Ok(permissions) => permissions,
        Err(error) => return ApiResponse::error(error.code, error.message),
    };
    recipe.permissions = match crate::local_agent_recipe::inherit_permissions(
        &parent_permissions,
        recipe.permissions.as_ref(),
    ) {
        Ok(permissions) => Some(permissions),
        Err(error) => return ApiResponse::error("agent_permission_not_grantable", error),
    };
    let created = create_registered_session(
        &state,
        session,
        Some(body.agent_context),
        Some(json!(recipe)),
        body.subagent_settings,
        None,
    )
    .await;
    if !created.0.ok {
        return created;
    }
    let initialized = async {
        ensure_session_workdir(&state, &body.session_id).await?;
        request_service(
            state.session_service.clone(),
            "snapshot",
            json!({"sessionId":body.session_id}),
        )
        .await
    }
    .await;
    match initialized {
        Ok(projection) => ApiResponse::ok(projection),
        Err(mut error) => {
            let cleanup = delete_conversation_session(state, body.session_id, true, None).await;
            if !cleanup.0.ok {
                error.message.push_str(&format!(
                    " [deleteSession] {}: {}",
                    cleanup.0.error.expect("error response code"),
                    cleanup.0.message.expect("error response message")
                ));
            }
            session_service_error(error)
        }
    }
}

pub(crate) async fn conversation_session_update(
    ReadyState(state): ReadyState,
    Path(session_id): Path<String>,
    Json(body): Json<UpdateConversationSessionRequest>,
) -> Json<ApiResponse> {
    if body.title.is_none() && body.project_id.is_none() {
        return ApiResponse::error(
            "conversation_session_update_empty",
            "Session updates require title or projectId.",
        );
    }
    let title = match body.title.as_deref() {
        Some(value) => match clean_title(value) {
            Ok(value) => Some(value),
            Err(error) => return ApiResponse::error("conversation_session_title_invalid", error),
        },
        None => None,
    };
    let now = crate::now_text();
    {
        let mut gui = state.gui.lock().expect("gui state lock");
        if let Some(error) = gui.conversation_catalog_error.as_deref() {
            return ApiResponse::error("conversation_catalog_unavailable", error);
        }
        if let Err(error) = check_session_write(&gui, &session_id) {
            return session_service_error(error);
        }
        let Some(mut session) = gui.conversation_catalog.session(&session_id).cloned() else {
            return ApiResponse::error("conversation_session_not_found", "Conversation not found.");
        };
        let renamed = title.is_some();
        if let Some(title) = title {
            session.title = title;
            session.title_source = Some(ConversationTitleSource::Manual);
        }
        if let Some(project_id) = body.project_id.as_ref() {
            if project_id
                .as_deref()
                .is_some_and(|id| gui.conversation_catalog.project(id).is_none())
            {
                return ApiResponse::error("conversation_project_not_found", "Project not found.");
            }
            session.project_id = project_id.clone();
        }
        session.updated_at = now;
        if let Err(error) = persist_catalog_rows(&mut gui, Vec::new(), None, Some(session)) {
            return ApiResponse::error("conversation_catalog_write_failed", error);
        }
        if renamed {
            if let Some(task) = gui.conversation_title_tasks.remove(&session_id) {
                task.abort();
            }
        }
    }
    visible_catalog_response(&state.gui, &state.catalog_reader, false).await
}
