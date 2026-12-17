use super::*;

pub(super) fn session_created(
    payload: &Value,
    session_id: &str,
) -> Result<(), LocalAgentStoreError> {
    exact_object(
        payload,
        &["displayTitle", "workspaceBindings"],
        &["profileId", "agentContext", "recipe", "subagentSettings"],
    )?;
    if let Some(settings) = payload.get("subagentSettings") {
        validate_subagent_settings(settings)?;
    }
    if let Some(recipe) = payload.get("recipe") {
        crate::local_agent_recipe::AgentRecipe::decode(recipe)
            .map_err(|error| LocalAgentStoreError::new("agent_recipe_invalid", error))?;
    }
    validate_display_title(required_string(payload, "displayTitle")?)?;
    validate_workspace_bindings(&payload["workspaceBindings"])?;
    if let Some(profile_id) = payload.get("profileId") {
        validate_id(
            "profileId",
            profile_id.as_str().ok_or_else(|| {
                LocalAgentStoreError::new("session_event_invalid", "Invalid profileId.")
            })?,
        )?;
    }
    if let Some(context) = payload.get("agentContext") {
        validate_agent_context(context, session_id)?;
    }

    Ok(())
}

pub(super) fn session_workspaces_updated(payload: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(
        payload,
        &["commandId", "baseBindings", "workspaceBindings"],
        &[],
    )?;
    validate_id("commandId", required_string(payload, "commandId")?)?;
    validate_workspace_bindings(&payload["baseBindings"])?;
    validate_workspace_bindings(&payload["workspaceBindings"])?;

    Ok(())
}

pub(super) fn session_directory_index_attached(
    payload: &Value,
) -> Result<(), LocalAgentStoreError> {
    validate_id("commandId", required_string(payload, "commandId")?)?;
    validate_workspace_bindings(&Value::Array(vec![payload
        .get("workspaceBinding")
        .cloned()
        .ok_or_else(|| {
            LocalAgentStoreError::new(
                "session_event_invalid",
                "Missing workspaceBinding for attached directory index.",
            )
        })?]))?;

    Ok(())
}

pub(super) fn plugin_change(payload: &Value, event_type: &str) -> Result<(), LocalAgentStoreError> {
    if event_type == "session.plugins.requested" {
        exact_object(
            payload,
            &[
                "providerCallId",
                "providerRequestId",
                "pluginUris",
                "workspaceBindingIds",
            ],
            &[],
        )?;
        validate_runtime_identity(
            "providerRequestId",
            required_string(payload, "providerRequestId")?,
        )?;
        validate_unique_ids(payload, "workspaceBindingIds")?;
    } else {
        exact_object(
            payload,
            &["providerCallId", "pluginUris", "kernelCatalogSnapshotRef"],
            &[],
        )?;
        required_string(payload, "kernelCatalogSnapshotRef")?;
    }
    let uris = payload["pluginUris"].as_array().ok_or_else(|| {
        LocalAgentStoreError::new("session_event_invalid", "pluginUris must be an array.")
    })?;
    let mut seen = std::collections::HashSet::new();
    if uris.is_empty()
        || uris.iter().any(|uri| {
            uri.as_str().is_none_or(|uri| {
                !valid_plugin_uri(uri)
                    || !uri
                        .trim_start_matches("plugin://")
                        .split('@')
                        .all(|part| part.starts_with(|c: char| c.is_ascii_alphanumeric()))
                    || !seen.insert(uri)
            })
        })
    {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "pluginUris requires at least one source-qualified plugin URI without duplicates.",
        ));
    }

    Ok(())
}

pub(super) fn session_plugins_failed(payload: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(payload, &["outcome", "error"], &[])?;
    if !matches!(
        required_string(payload, "outcome")?,
        "failed" | "notExecuted" | "indeterminate"
    ) {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "Invalid plugin activation result.",
        ));
    }
    validate_local_agent_error(&payload["error"])?;

    Ok(())
}

pub(super) fn session_control_rejected(payload: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(
        payload,
        &["providerCallId", "toolName", "input", "error"],
        &[],
    )?;
    if !matches!(
        required_string(payload, "toolName")?,
        "interaction.request"
            | "plan.publish"
            | "todo.update"
            | "plugin.activate"
            | "artifact.present"
            | "agent"
            | "session"
    ) {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "session.control.rejected toolName is not a session control.",
        ));
    }
    if !payload.get("input").is_some_and(Value::is_object) {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "session.control.rejected input must be an object.",
        ));
    }
    let error = payload.get("error").expect("validated error");
    validate_local_agent_error(error)?;
    required_string(error, "code")?;
    required_string(error, "message")?;

    Ok(())
}
