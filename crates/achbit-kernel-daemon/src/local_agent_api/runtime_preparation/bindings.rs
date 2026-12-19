use super::*;

pub(super) fn validate_child_scope(
    request: &PrepareRunRuntimeRequest,
) -> Result<(), RunPreparationError> {
    if request.host_binding.is_some()
        || request.rebind_host.is_some()
        || request
            .environment
            .as_ref()
            .is_some_and(|environment| environment.get("hostBinding").is_some())
    {
        return Err(RunPreparationError::new(
            "agent_host_binding_forbidden",
            "Subagents do not bind to the GUI Host or parent session desktop.",
        ));
    }
    if request
        .plugin_selections
        .iter()
        .chain(&request.inherited_plugin_selections)
        .any(|selection| {
            !crate::local_agent_plugins::plugin_allowed_for_session(&selection.uri, true)
        })
    {
        return Err(RunPreparationError::new(
            "agent_computer_use_forbidden",
            "Computer Use is unavailable to subagents.",
        ));
    }
    Ok(())
}

pub(super) fn check_model_binding(
    request: &PrepareRunRuntimeRequest,
    prepared: &PreparedRunRecord,
) -> Result<(), RunPreparationError> {
    let effective_profile_id = prepared
        .response
        .pointer("/provider/profileId")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            RunPreparationError::new(
                "prepared_run_registry_corrupt",
                "Prepared run lacks a valid provider profile ID.",
            )
        })?;
    if request
        .profile_id
        .as_deref()
        .is_some_and(|requested| requested != effective_profile_id)
    {
        return Err(RunPreparationError::new(
            "run_runtime_identity_conflict",
            "Run already prepared with a different effective profile.",
        ));
    }
    if prepared
        .response
        .pointer("/provider/reasoningEffortOverride")
        .and_then(Value::as_str)
        != request.reasoning_effort_override.as_deref()
    {
        return Err(RunPreparationError::new(
            "run_runtime_identity_conflict",
            "Run already prepared with a different reasoning effort.",
        ));
    }
    Ok(())
}

pub(super) fn prepare_environment(
    settings: &Value,
    project_id: Option<&str>,
    previous: Option<&PreparedRunRecord>,
    request: &PrepareRunRuntimeRequest,
) -> Result<Value, String> {
    let mut environment_settings = std::borrow::Cow::Borrowed(settings);
    if let Some(project_id) = project_id {
        let projects = crate::session_environment::project_environments(settings)?;
        if let (None, Some(target)) = (previous, projects.get(project_id)) {
            crate::session_environment::apply_project_environment(
                environment_settings.to_mut(),
                target,
            );
        }
    }
    // A refreshed tool view keeps the environment captured for this run.
    if let Some(view) = previous {
        return Ok(view.response["environment"].clone());
    }
    crate::session_environment::prepare(&environment_settings, request.environment.as_ref(), false)
}

pub(super) fn bind_window(
    request: &PrepareRunRuntimeRequest,
    environment: &mut Value,
    initial: bool,
) -> Result<(), RunPreparationError> {
    // A new task binds its own originating window; it never inherits the
    // preceding task's GUI capability from the saved execution environment.
    if initial {
        environment
            .as_object_mut()
            .expect("prepared environment")
            .remove("hostBinding");
        if let Some(binding) = request.host_binding.as_ref() {
            if binding["hostInstanceId"].as_str().is_none_or(str::is_empty)
                || binding["windowLabel"].as_str().is_none_or(str::is_empty)
            {
                return Err(RunPreparationError::new(
                    "session_host_binding_invalid",
                    "Host and window identity are required.",
                ));
            }
            environment["hostBinding"] = binding.clone();
        }
    }
    if let Some(change) = &request.rebind_host {
        if initial || environment.get("hostBinding") != Some(&change.expected_binding) {
            return Err(RunPreparationError::new(
                "host_rebind_target_changed",
                "The prepared run no longer has the expected GUI binding.",
            ));
        }
        if change.command_id.is_empty() || change.host_binding == change.expected_binding {
            return Err(RunPreparationError::new(
                "host_rebind_invalid",
                "An explicit command and a different GUI binding are required.",
            ));
        }
        crate::browser_tools::host_status(&change.host_binding)
            .and_then(|status| status.check_tool("browser.open").map_err(str::to_owned))
            .map_err(|error| RunPreparationError::new("host_rebind_unavailable", error))?;
        environment["hostBinding"] = change.host_binding.clone();
    }
    Ok(())
}

pub(super) fn bind_workspace(
    request: &PrepareRunRuntimeRequest,
    environment: &mut Value,
    catalog: &crate::conversation_catalog::ConversationCatalog,
) {
    let facts = environment.as_object_mut().expect("prepared environment");
    facts.remove("primaryWorkspaceDirectory");
    facts.remove("sessionWorkdirId");
    // The tool codec defaults to the first captured directory. Neither the
    // presentation mode nor an attachment display name chooses the cwd.
    let ids = request.workspace_binding_ids.as_deref().unwrap_or_default();
    if let Some(workdir) = catalog.session_workdir(&request.session_id).filter(|dir| {
        ids.contains(&dir.workspace_id)
            && !request
                .project_instruction_binding_ids
                .contains(&dir.workspace_id)
    }) {
        environment["sessionWorkdirId"] = json!(workdir.workspace_id);
    }
    if let Some(workspace) = ids
        .first()
        .and_then(|id| catalog.workspace(id))
        .filter(|w| {
            environment["executionTarget"]["kind"] == "native"
                && (w.owner_session_id.is_none()
                    || (w.session_workdir
                        && w.owner_session_id.as_deref() == Some(&request.session_id)))
        })
    {
        let path = achbit_kernel_runtime::file_access::process_visible_path(std::path::Path::new(
            &workspace.canonical_root,
        ));
        environment["primaryWorkspaceDirectory"] = json!({
            "workspaceId": workspace.workspace_id, "path": path,
        });
    }
}

pub(super) fn configure_shell(
    executor_config: &mut achbit_kernel_runtime::executors::KernelExecutorConfig,
    environment: &Value,
    sandbox_backend: &str,
) -> Result<(), RunPreparationError> {
    executor_config.sandbox_backend = if sandbox_backend == "platform-default" {
        None
    } else {
        environment["workspaceSandbox"]["backend"]
            .as_str()
            .map(str::to_owned)
    };
    executor_config.environment_revision = environment["configuration"]["revision"]
        .as_u64()
        .unwrap_or(0);
    executor_config.shell_program =
        serde_json::from_value(environment["shell"].clone()).map_err(|error| {
            RunPreparationError::new("session_environment_invalid", error.to_string())
        })?;
    executor_config.execution_path = Some(
        environment["executionPath"]
            .as_str()
            .ok_or_else(|| {
                RunPreparationError::new(
                    "session_environment_invalid",
                    "Prepared execution PATH is missing.",
                )
            })?
            .into(),
    );
    if environment["executionTarget"]["kind"] == "wsl" {
        executor_config.wsl = Some(achbit_kernel_runtime::wsl_execution::WslExecution {
            distribution: environment["executionTarget"]["distribution"]
                .as_str()
                .ok_or_else(|| {
                    RunPreparationError::new(
                        "session_environment_invalid",
                        "Missing WSL distribution",
                    )
                })?
                .into(),
            worker: environment["executionTarget"]["worker"]
                .as_str()
                .ok_or_else(|| {
                    RunPreparationError::new("session_environment_invalid", "Missing WSL worker")
                })?
                .into(),
        });
    }
    Ok(())
}

pub(super) fn merge_active_settings(settings: &Value, captured: &Value, active: &Value) -> Value {
    // Preserve settings published while this preparation was outside shared
    // locks. This aggregate is for settings display, not a request input.
    let mut next = settings.clone();
    for (key, value) in active.as_object().expect("runtime settings object") {
        if captured.get(key) != Some(value) {
            next[key] = value.clone();
        }
    }
    for key in captured
        .as_object()
        .expect("runtime settings object")
        .keys()
    {
        if active.get(key).is_none() {
            next.as_object_mut()
                .expect("runtime settings object")
                .remove(key);
        }
    }
    next
}
