mod bindings;
use super::*;
use bindings::*;

fn validate_identity(field: &str, value: &str) -> Result<(), RunPreparationError> {
    if !achbit_kernel_abi::valid_session_identity(value) {
        return Err(RunPreparationError::new(
            "run_runtime_identity_invalid",
            format!("Invalid identifier in {field}."),
        ));
    }
    Ok(())
}

impl LocalAgentRuntime {
    pub(super) fn approval_state(
        &self,
        request: ApprovalStateRequest,
    ) -> Result<&'static str, RunPreparationError> {
        validate_identity("sessionId", &request.session_id)?;
        validate_identity("runId", &request.run_id)?;
        let catalog = request.kernel_catalog_snapshot_ref;
        validate_identity("kernelCatalogSnapshotRef", &catalog)?;
        let key = PreparedRunKey {
            session_id: request.session_id,
            run_id: request.run_id,
        };
        // The initial view identifies the prepared run even after its tool
        // catalog retires. Restoration separately checks the active view.
        let prepared = self.lock_prepared_runs()?.get(&key).map(|views| {
            views
                .first()
                .is_some_and(|view| view.kernel_catalog_snapshot_ref == catalog)
        });
        match prepared {
            Some(true) => {
                let stopped = self
                    .journal
                    .has_stop_or_finish(&key.session_id, &key.run_id)
                    .map_err(|error| RunPreparationError::new(error.code, error.message))?;
                Ok(if stopped { "blocked" } else { "live" })
            }
            Some(false) => Ok("missing"),
            None => self
                .kernel
                .previous_approval_state(
                    key.session_id,
                    key.run_id,
                    catalog,
                    request.check_evidence,
                )
                .map_err(RunPreparationError::from),
        }
    }

    #[cfg(test)]
    pub(super) fn prepare_run_runtime(
        &self,
        gui: &Arc<Mutex<GuiState>>,
        service: Arc<dyn crate::local_agent_product_tools::SessionReadPort>,
        request: PrepareRunRuntimeRequest,
    ) -> Result<Value, RunPreparationError> {
        self.prepare_with_host(gui, service, request, None)
    }

    pub(super) fn prepare_with_host(
        &self,
        gui: &Arc<Mutex<GuiState>>,
        session_service: Arc<dyn crate::local_agent_product_tools::SessionReadPort>,
        mut request: PrepareRunRuntimeRequest,
        host: Option<crate::host_runtime::PluginHost>,
    ) -> Result<Value, RunPreparationError> {
        validate_identity("sessionId", &request.session_id)?;
        validate_identity("runId", &request.run_id)?;
        // Admission precedes the first journal read: after a committed deletion, even
        // a racing preparation must read the missing creation fact, not a stale recipe.
        let key = PreparedRunKey {
            session_id: request.session_id.clone(),
            run_id: request.run_id.clone(),
        };
        let run_transition = self.run_transition(&key)?;
        let _run_transition = run_transition.lock().map_err(|_| {
            RunPreparationError::new(
                "run_transition_lock_failed",
                "Run transition lock poisoned.",
            )
        })?;
        // Recovery is an identity lookup, never registration discovery or instance creation.
        if request.restore_environment {
            let runs = self.lock_prepared_runs()?;
            return runs
                .get(&key)
                .and_then(|views| match &request.restore_tool_view_ref {
                    None => views.first(),
                    Some(id) => views
                        .iter()
                        .find(|view| view.mcp.is_some() && &view.kernel_catalog_snapshot_ref == id),
                })
                .map(|view| view.response.clone())
                .ok_or_else(|| {
                    RunPreparationError::new(
                        "provider_runtime_unavailable",
                        "Runtime binding lost. History remains readable. Start a new session.",
                    )
                });
        }
        if request.restore_tool_view_ref.is_some() {
            return Err(RunPreparationError::new(
                "run_runtime_identity_invalid",
                "restoreToolViewRef requires restoreEnvironment",
            ));
        }
        let agent_context = self
            .journal
            .agent_context(&request.session_id)
            .map_err(|error| RunPreparationError::new(error.code, error.message))?;
        let mode = self
            .journal
            .mode_for_run(&request.session_id, &request.run_id)
            .map_err(|error| RunPreparationError::new(error.code, error.message))?;
        let recipe = self
            .journal
            .agent_recipe(&request.session_id)
            .map_err(|error| RunPreparationError::new(error.code, error.message))?
            .with_mode(&mode);
        let policy_constraints = recipe
            .constraints()
            .map_err(|error| RunPreparationError::new("permission_policy_invalid", error))?;
        let agent_capabilities = agent_context
            .as_ref()
            .map(|context| context["capabilities"].clone())
            .unwrap_or_else(
                || json!({"messaging": true, "continuation": true, "delegation": true}),
            );
        if agent_context.is_some() {
            validate_child_scope(&request)?;
        }
        let _transition = self.runtime_transition().map_err(|message| {
            RunPreparationError::new("runtime_transition_lock_failed", message)
        })?;
        let resource_catalog = gui.clone();
        let gui = gui.lock().map_err(|_| {
            RunPreparationError::new("gui_state_lock_failed", "GUI state lock poisoned.")
        })?;
        let prepared_runs = self.lock_prepared_runs()?;
        let previous = prepared_runs
            .get(&key)
            .and_then(|views| views.iter().rev().find(|view| view.mcp.is_some()))
            .cloned();
        let mut runtime_settings = previous
            .as_ref()
            .map(|prepared| &prepared.runtime_settings)
            .unwrap_or(&gui.user_settings)
            .clone();
        // Only extension registrations are live at a request boundary. Provider,
        // environment and all other run settings retain their original snapshot.
        if previous.is_some() {
            crate::local_agent_plugins::refresh_registration_settings(
                &mut runtime_settings,
                &gui.user_settings,
            );
        }
        let permissions = self
            .journal
            .permissions_for_run(&request.session_id, &runtime_settings)
            .map_err(|error| RunPreparationError::new(error.code, error.message))?;
        merge_object(&mut runtime_settings, &permissions);
        let settings = &runtime_settings;
        if !recipe.tools.plugins
            && (!request.plugin_selections.is_empty()
                || !request.inherited_plugin_selections.is_empty())
        {
            return Err(RunPreparationError::new(
                "agent_tools_not_grantable",
                "This task does not admit plugin activation.",
            ));
        }
        if let Some(prepared) = &previous {
            check_model_binding(&request, prepared)?;
        }
        // Catalog changes cannot recapture an active run's delegation settings.
        let subagent_settings = if let Some(prepared) = &previous {
            prepared
                .response
                .get("subagentSettings")
                .cloned()
                .ok_or_else(|| {
                    RunPreparationError::new(
                        "prepared_run_registry_corrupt",
                        "Missing prepared subagent settings",
                    )
                })?
        } else {
            match self
                .journal
                .subagent_settings_for_run(&request.session_id, &request.run_id)
                .map_err(|error| RunPreparationError::new(error.code, error.message))?
            {
                Some(selected) => selected,
                // No saved selection or prior run in this old/standalone Session. Never
                // borrow an unrelated conversation's mutable new-session defaults.
                None => subagent_defaults(&crate::settings_api::default_user_settings())
                    .map_err(|error| RunPreparationError::new(error.code, error.message))?,
            }
        };
        // A top-level assistant uses its captured run settings, never a live plugin setting
        // or an instruction implicitly delegated to a child Session.
        let user_system_prompt = if agent_context.is_none() {
            crate::settings_api::user_system_prompt(settings).map_err(|message| {
                RunPreparationError::new("user_system_prompt_invalid", message)
            })?
        } else {
            None
        };
        let response_style = if agent_context.is_none() && mode == "full" {
            crate::settings_api::response_style(settings)
                .map_err(|message| RunPreparationError::new("response_style_invalid", message))?
        } else {
            None
        };
        let session = gui.conversation_catalog.session(&request.session_id);
        let mut environment = prepare_environment(
            settings,
            session.and_then(|session| session.project_id.as_deref()),
            previous.as_ref(),
            &request,
        )
        .map_err(|message| RunPreparationError::new("session_environment_invalid", message))?;
        recipe
            .bind_environment(&mut environment)
            .map_err(|error| RunPreparationError::new("agent_composition_unavailable", error))?;
        bind_window(&request, &mut environment, previous.is_none())?;
        // Validate and freeze the requested Provider before starting any new
        // out-of-process plugin generation. A bad Profile must not replace the
        // currently usable tool generation or leave an unused MCP process set.
        let provider_binding = if let Some(previous) = &previous {
            previous.provider_binding.clone()
        } else {
            ProviderRuntimeRegistry::prepare_agent(
                &gui,
                request.profile_id.as_deref(),
                request.reasoning_effort_override.as_deref(),
                agent_context
                    .as_ref()
                    .and_then(|context| context.get("model")),
            )
            .map_err(|message| {
                RunPreparationError::new("provider_runtime_prepare_failed", message)
            })?
        };
        let provider_runtime = provider_binding.snapshot().clone();
        // Freeze reviewer failures too: ordinary turns remain usable, while a
        // later approval request must report this error rather than switch models.
        let approval_reviewer_binding = if let Some(previous) = &previous {
            previous.approval_reviewer_binding.clone()
        } else {
            let selected = settings["agent.approvalReview.profileId"]
                .as_str()
                .filter(|id| !id.is_empty());
            match selected {
                Some(profile_id) => ProviderRuntimeRegistry::prepare(&gui, Some(profile_id), None),
                None => Ok(provider_binding.clone()),
            }
            .and_then(|binding| {
                binding.approval_reviewer(
                    settings["agent.approvalReview.reasoningEffort"]
                        .as_str()
                        .filter(|effort| !effort.is_empty()),
                )
            })
        };
        // Only a first preparation needs GUI-owned executor settings and secrets.
        let initial_executor = previous
            .is_none()
            .then(|| crate::runtime_tool_configuration(&gui))
            .transpose()
            .map_err(|message| {
                RunPreparationError::new("kernel_runtime_config_prepare_failed", message)
            })?;
        if previous.is_none() && session.is_some() {
            crate::storage_management::prepare_root(
                &gui.paths.catalog_store_path,
                &request.session_id,
                "outputs",
                &self.kernel.session_output_directory(&request.session_id),
                true,
            )
            .map_err(|e| RunPreparationError::new("run_output_directory_unavailable", e))?;
        }
        if previous.is_none() {
            bind_workspace(&request, &mut environment, &gui.conversation_catalog);
        }
        let mut permissions = LocalAgentPermissionPolicy::from_settings(settings)
            .map_err(RunPreparationError::from)?;
        permissions.constraints = policy_constraints;
        permissions.file_scope = recipe.file_scope.clone();
        let session_workdir = if previous.is_none() {
            crate::local_agent_mcp::session_workdir_for_run(
                &gui.conversation_catalog,
                &request.session_id,
            )
            .map_err(|error| RunPreparationError::new(error.code, error.message))?
        } else {
            None
        };
        let captured_active_settings = self.active_runtime_settings().map_err(|message| {
            RunPreparationError::new("active_runtime_settings_lock_failed", message)
        })?;
        // Provider, permissions, environment and registrations are now captured.
        // Keep only this run's lifecycle gate across out-of-process preparation.
        let history = crate::history::History::new(&gui.paths);
        let user_skills = gui.paths.directories.config_dir.join("user/local/skills");
        drop(prepared_runs);
        drop(gui);
        drop(_transition);
        // Capture once before acquiring any execution bindings. A refreshed tool
        // view cannot pick up a role change intended for the next run.
        let collaboration_role = if mode == "minimal" {
            "standard".to_owned()
        } else if let Some(view) = &previous {
            view.response["collaborationRole"]
                .as_str()
                .ok_or_else(|| {
                    RunPreparationError::new(
                        "prepared_run_registry_corrupt",
                        "Missing prepared collaboration role",
                    )
                })?
                .to_owned()
        } else {
            self.journal
                .collaboration_role_for_run(&request.session_id, &request.run_id)
                .map_err(|error| RunPreparationError::new(error.code, error.message))?
        };
        // A supplied empty binding list withdraws every project. An omitted list keeps the
        // last captured directories (e.g. a prepare retry without a changed workspace view).
        let mut instruction_roots = Vec::new();
        let mut skill_bindings = Vec::new();
        let bound_project_roots = match &request.workspace_binding_ids {
            Some(ids) => {
                let mut roots = Vec::new();
                for (id, path) in self
                    .kernel
                    .bound_project_roots(ids)
                    .map_err(RunPreparationError::from)?
                {
                    if previous.is_none()
                        && request
                            .project_instruction_binding_ids
                            .iter()
                            .any(|source| source == id)
                    {
                        instruction_roots.push(path.clone());
                    }
                    if request.skill_source_binding_ids.as_ref().map_or_else(
                        || {
                            previous
                                .as_ref()
                                .is_none_or(|p| p.skill_bindings.iter().any(|(old, _)| old == id))
                        },
                        |ids| ids.iter().any(|allowed| allowed == id),
                    ) {
                        skill_bindings.push((id.to_owned(), path.clone()));
                    }
                    roots.push(path);
                }
                roots
            }
            None => previous
                .as_ref()
                .map(|view| view.bound_project_roots.clone())
                .unwrap_or_default(),
        };
        if request.workspace_binding_ids.is_none() {
            skill_bindings = previous
                .as_ref()
                .map(|p| p.skill_bindings.clone())
                .unwrap_or_default();
        }
        let mut skill_scope = crate::local_agent_plugins::SkillScope::roots(
            &skill_bindings
                .iter()
                .map(|(_, p)| p.clone())
                .collect::<Vec<_>>(),
        );
        skill_scope.user = Some(user_skills);
        let mut focus = if let Some(calls) = &request.skill_read_call_ids {
            self.kernel
                .skill_read_focus(&request.session_id, calls, &skill_bindings)
                .map_err(RunPreparationError::from)?
        } else {
            previous
                .as_ref()
                .map(|p| p.skill_scope.focus.clone())
                .unwrap_or_default()
        };
        focus.retain(|p| skill_scope.roots.iter().any(|r| p.starts_with(r)));
        skill_scope.focus = focus;
        // A confined agent or a foreign file environment cannot advertise native project addresses.
        let native_skills =
            recipe.file_scope.is_none() && environment["executionTarget"]["kind"] == "native";
        if !native_skills {
            skill_scope = Default::default();
        }
        let encountered = request
            .encountered_skill_uris
            .clone()
            .or_else(|| previous.as_ref().map(|v| v.encountered_skill_uris.clone()))
            .unwrap_or_default();
        let skill_refs = if native_skills && settings["skills.autoLoad"].as_bool().unwrap_or(true) {
            crate::local_agent_plugins::skill_references(
                settings,
                &skill_scope,
                &skill_bindings,
                &encountered,
            )
            .map_err(|e| RunPreparationError::new("skill_discovery_failed", e))?
        } else {
            Vec::new()
        };
        let model_requests = request
            .model_activation
            .then(|| request.plugin_selections.clone());
        let mut plugin_selection = crate::local_agent_plugins::resolve_with_history(
            settings,
            &skill_scope,
            &mut request.plugin_selections,
            request.refresh_plugins,
            &request.inherited_plugin_selections,
            &request.legacy_skill_entry_paths,
        )
        .map_err(|message| {
            RunPreparationError::new("extension_snapshot_prepare_failed", message)
        })?;
        if let Some(model_requests) = model_requests {
            plugin_selection
                .check_model_activation(&model_requests)
                .map_err(|message| {
                    RunPreparationError::new("plugin_user_selection_required", message)
                })?;
        }
        if (!permissions.constraints.allow_external_tools
            || !permissions.constraints.allow_host_execution)
            && (!plugin_selection.mcp_plugin_instances().is_empty()
                || plugin_selection.computer_use_instance().is_some())
        {
            return Err(RunPreparationError::new("agent_plugin_isolation_required", "The selected policy prohibits Host CLI/MCP processes. No plugin process was started."));
        }
        if !permissions.constraints.allow_host_execution
            && plugin_selection.container_instance().is_some()
        {
            return Err(RunPreparationError::new(
                "permission_policy_denied",
                "Container tools require a Host execution route.",
            ));
        }
        if let Some(view) = &previous {
            if view
                .mcp
                .as_ref()
                .is_some_and(|mcp| !mcp.has_catalog_changes())
                && crate::local_agent_plugins::same_registration_settings(
                    &view.runtime_settings,
                    settings,
                )
                && view.bound_project_roots == bound_project_roots
                && view.skill_scope == skill_scope
                && view.response.get("skillReferences") == Some(&json!(skill_refs))
                && view.plugin_selection.same_inputs(&plugin_selection)
                && view.response.pointer("/environment/hostBinding")
                    == environment.get("hostBinding")
            {
                return Ok(view.response.clone());
            }
            plugin_selection.retain_prepared(&view.plugin_selection);
        }
        // A cache hit reuses an admitted, already configured executor. Only a new
        // generation needs to assemble its environment and resolve system paths again.
        let (mut executor_config, mut secrets) = initial_executor.unwrap_or_else(|| {
            let view = previous.as_ref().expect("captured executor inputs");
            (view.executor_config.clone(), view.secrets.clone())
        });
        // File-read admission still owns the exact target. The prepared model, not
        // the prompt recipe, determines whether its reader can return pixels.
        executor_config.read_images = provider_binding.profile().image_input;
        configure_shell(
            &mut executor_config,
            &environment,
            &recipe.workspace_sandbox.backend_id,
        )?;
        crate::local_agent_search::bind_cloud_search(
            &mut executor_config,
            &mut secrets,
            &provider_binding.profile(),
            &provider_runtime.profile_id,
        );
        let web_search = if recipe.tools.allows_kernel("web.search") {
            prepare_web_search_binding(
                &provider_runtime,
                permissions.clone(),
                web_search_availability(&executor_config) == ToolAvailability::Callable,
            )
        } else {
            json!({"owner":"unavailable"})
        };
        let enable_kernel_web_search =
            web_search.get("owner").and_then(Value::as_str) == Some("kernelAdapter");
        executor_config.file_read_roots.clear();
        if let Some(path) = environment["productDocsPath"].as_str() {
            executor_config.file_read_roots.push(path.into());
        }
        #[cfg(windows)]
        if environment["executionTarget"]["kind"] == "native" {
            let command_paths = environment["commandPaths"]
                .as_object()
                .into_iter()
                .flat_map(|commands| commands.values());
            for path in command_paths.chain(std::iter::once(&environment["shell"]["executable"])) {
                if let Some(path) = path.as_str() {
                    executor_config.file_read_roots.extend(
                        achbit_kernel_runtime::shell_environment::windows_runtime_read_roots(
                            std::path::Path::new(path),
                        ),
                    );
                }
            }
        }
        #[cfg(unix)]
        if let (Some(resolve), Some(commands)) = (
            self.command_read_roots,
            environment["commandPaths"].as_object(),
        ) {
            for (name, path) in commands {
                let roots = resolve(std::path::Path::new(path.as_str().ok_or_else(|| {
                    RunPreparationError::new(
                        "host_command_path_invalid",
                        format!("Invalid path for {name}"),
                    )
                })?))
                .map_err(|error| {
                    RunPreparationError::new(
                        "host_command_path_failed",
                        format!("Resolve {name}: {error}"),
                    )
                })?;
                executor_config.file_read_roots.extend(roots);
            }
        }
        let mut plugin_config =
            crate::local_agent_plugins::local_agent_plugin_config(settings, &plugin_selection)
                .map_err(|message| {
                    RunPreparationError::new("extension_snapshot_prepare_failed", message)
                })?;
        let extension_generation_ref =
            crate::new_runtime_ref("extension-generation").map_err(|message| {
                RunPreparationError::new("extension_identity_prepare_failed", message)
            })?;
        executor_config
            .file_read_roots
            .extend(plugin_selection.file_read_roots());
        executor_config.project_skill_reads = plugin_selection.project_reads();
        // Only the first preparation reads project instructions.
        let project_instructions = if let Some(previous) = &previous {
            previous.response.get("projectInstructions").cloned()
        } else {
            Some(json!(crate::project_instructions::read_projects(
                &instruction_roots
            )
            .map_err(|message| RunPreparationError::new(
                "project_instructions_read_failed",
                message
            ),)?))
        };
        let mut mcp = if let Some(previous) = &previous {
            previous
                .mcp
                .as_ref()
                .expect("live prepared view")
                .extend_selected_sources(
                    &plugin_selection.mcp_sources,
                    plugin_selection.mcp_plugin_instances(),
                )
        } else {
            crate::local_agent_mcp::McpRuntime::from_selected_sources(
                &plugin_selection.mcp_sources,
                plugin_selection.mcp_plugin_instances(),
                session_workdir,
            )
        }
        .map_err(|error| RunPreparationError::new(error.code, error.message))?;
        mcp.bind_reader_resources(
            &self.reader_resources,
            &request.session_id,
            &environment["executionTarget"],
            permissions.network_mode(),
        );
        // Selected clients now own their bindings. Do not pin every other
        // installed reader through a copy of the discovery catalog.
        plugin_selection.mcp_sources.clear();
        let container_runtime = plugin_selection
            .container_instance()
            .map(|_| {
                self.kernel.prepare_run_containers(
                    &request.session_id,
                    &request.run_id,
                    executor_config.execution_path.as_deref().unwrap_or(""),
                )
            })
            .transpose()
            .map_err(RunPreparationError::from)?;
        let prepared = LocalAgentKernel::prepare_generation(
            &extension_generation_ref,
            executor_config.clone(),
            Arc::new(secrets.clone()),
            mcp.clone(),
            permissions,
            &recipe.tools,
            enable_kernel_web_search,
            Arc::new(
                crate::local_agent_product_tools::ProductTools::new(session_service)
                    .with_history(&request.session_id, history)
                    .with_resources(crate::local_agent_resources::SessionResources::new(
                        request.session_id.clone(),
                        self.journal.clone(),
                        resource_catalog,
                    ))
                    .with_plugin_settings(settings.clone(), agent_context.is_some())
                    .with_skill_scope(skill_scope.clone())
                    .with_plugin_host(host, &recipe.tools)
                    .with_computer_use(plugin_selection.computer_use_instance())
                    .with_desktop(
                        self.kernel
                            .desktop
                            .run(&request.session_id, &request.run_id),
                    )
                    .with_session_diagnostics(
                        &request.session_id,
                        plugin_selection.diagnostics_instance(),
                    )
                    .with_containers(plugin_selection.container_instance())
                    .with_container_runtime(container_runtime)
                    .with_documents(plugin_selection.document_instance())
                    .with_browser_binding(environment.get("hostBinding").cloned().map(
                        |mut binding| {
                            binding["sessionId"] = json!(request.session_id);
                            binding["runId"] = json!(request.run_id);
                            binding
                        },
                    )),
            ),
        )
        .map_err(RunPreparationError::from)?;
        mcp.remember_catalog_names(prepared.catalog().mcp_tool_names());
        // The run gate keeps the captured view current through publication. Settings
        // changed during preparation belong to a subsequent request, never this view.
        let _transition = self.runtime_transition().map_err(|message| {
            RunPreparationError::new("runtime_transition_lock_failed", message)
        })?;
        let mut prepared_runs = self.lock_prepared_runs()?;
        if previous.is_none() {
            let mut active_settings = self.active_runtime_settings.lock().map_err(|_| {
                RunPreparationError::new(
                    "active_runtime_settings_lock_failed",
                    "Active agent runtime settings lock poisoned.",
                )
            })?;
            let next = merge_active_settings(settings, &captured_active_settings, &active_settings);
            *active_settings = next;
        }

        let catalog = self
            .kernel
            .bind_run_catalog(
                PrepareToolCatalogRequest::new(
                    &request.session_id,
                    &request.run_id,
                    &extension_generation_ref,
                ),
                prepared,
            )
            .map_err(RunPreparationError::from)?;
        let kernel_catalog_snapshot_ref = catalog["kernelCatalogSnapshotRef"]
            .as_str()
            .ok_or_else(|| {
                RunPreparationError::new(
                    "tool_catalog_reply_invalid",
                    "Kernel catalog reply lacks KernelCatalogSnapshotRef.",
                )
            })?
            .to_string();
        if let Err(message) = self.provider_runtimes.bind(
            &request.session_id,
            &request.run_id,
            provider_binding.clone(),
        ) {
            return Err(self.rollback_run_preparation(
                RunPreparationError::new("provider_runtime_bind_failed", message),
                &request.session_id,
                &request.run_id,
                &kernel_catalog_snapshot_ref,
                false,
            ));
        }
        if let Err(message) = approval_reviewer_binding
            .as_ref()
            .map_or(Ok(()), |binding| {
                self.provider_runtimes
                    .bind(&request.session_id, &request.run_id, binding.clone())
            })
        {
            return Err(self.rollback_run_preparation(
                RunPreparationError::new("approval_reviewer_bind_failed", message),
                &request.session_id,
                &request.run_id,
                &kernel_catalog_snapshot_ref,
                previous.is_none(),
            ));
        }
        plugin_config["extensionGenerationRef"] = json!(extension_generation_ref.clone());
        let selected_plugins = crate::local_agent_plugins::selected_plugin_snapshot(
            &plugin_selection,
            extension_generation_ref.as_str(),
        );
        let mut response = json!({
            "schemaVersion": "achbit.local-agent",
            "type": "run.runtime.prepared",
            "sessionId": request.session_id,
            "runId": request.run_id,
            "provider": provider_runtime,
            "webSearch": web_search,
            "extensionGenerationRef": plugin_config["extensionGenerationRef"],
            "kernelCatalogSnapshotRef": catalog["kernelCatalogSnapshotRef"],
            "tools": catalog["tools"],
            "toolPromptProviders": crate::local_agent_tool_prompts::run_tool_prompt_providers(
                &plugin_selection, &catalog["tools"],
            ),
            "toolSelection": recipe.tools,
            "mode": mode,
            "collaborationRole": collaboration_role,
            "pluginConfig": plugin_config,
            "selectedPlugins": selected_plugins,
            "skillReferences": skill_refs,
            "environment": environment,
            "agentCapabilities": agent_capabilities,
            "subagentSettings": subagent_settings,
            "contextManagement": {
                "enabled": settings.get("agent.contextManagement.enabled").and_then(Value::as_bool).unwrap_or(false),
                "thresholdTokens": settings.get("agent.contextManagement.thresholdTokens").and_then(Value::as_u64).unwrap_or(500_000),
            },
        });
        if let Some(prompt) = user_system_prompt {
            response["userSystemPrompt"] = json!(prompt);
        }
        if let Some(style) = response_style {
            response["responseStyle"] = style;
        }
        if let Some(instructions) = project_instructions {
            response["projectInstructions"] = instructions;
        }
        // Session consumes the captured configuration; tool refresh keeps this run's settings.
        response["agentToolsEnabled"] = json!(true);
        match &approval_reviewer_binding {
            Ok(binding) => response["approvalReviewer"] = json!(binding.snapshot()),
            Err(message) => {
                response["approvalReviewerError"] = json!({
                    "code": "approval_reviewer_prepare_failed", "message": message,
                })
            }
        }
        let legacy_key = request
            .legacy_model_context
            .map(|legacy| legacy.key_for(&provider_binding));
        prepared_runs
            .entry(key)
            .or_default()
            .push(PreparedRunRecord {
                runtime_settings,
                executor_config,
                secrets,
                kernel_catalog_snapshot_ref,
                response: response.clone(),
                provider_binding,
                approval_reviewer_binding,
                plugin_selection,
                bound_project_roots,
                skill_scope,
                skill_bindings,
                encountered_skill_uris: encountered,
                mcp: Some(mcp),
            });
        if let Some(key) = legacy_key {
            response["legacyContinuationKey"] = json!(key);
        }
        Ok(response)
    }
}
