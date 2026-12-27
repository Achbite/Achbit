use super::*;

pub(super) fn validate_agent_capabilities(value: &Value) -> Result<(), LocalAgentStoreError> {
    let fields = ["messaging", "continuation", "delegation"];
    exact_object(value, &fields, &[])?;
    if fields.iter().any(|field| {
        !value[*field].is_boolean() && !(*field == "messaging" && value[*field] == "parent")
    }) {
        return Err(LocalAgentStoreError::new(
            "agent_capabilities_invalid",
            "continuation and delegation must be booleans. messaging accepts a boolean or parent.",
        ));
    }
    Ok(())
}

pub(super) fn validate_team_key(value: &Value) -> Result<(), LocalAgentStoreError> {
    if value.as_str().is_some_and(|s| {
        !s.is_empty()
            && s.len() <= 64
            && s.as_bytes()[0].is_ascii_alphanumeric()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
    }) {
        Ok(())
    } else {
        Err(LocalAgentStoreError::new(
            "agent_team_key_invalid",
            "Invalid team identifier.",
        ))
    }
}

fn validate_helpers(value: &Value, depth: usize) -> Result<(), LocalAgentStoreError> {
    let invalid = || LocalAgentStoreError::new("agent_helpers_invalid", "Invalid assistant menu.");
    let entries = value
        .as_array()
        .filter(|v| v.len() <= 16 && depth <= 4)
        .ok_or_else(invalid)?;
    let mut ids = std::collections::BTreeSet::new();
    for entry in entries {
        exact_object(entry, &["id", "preset", "maxCalls"], &["recipe", "helpers"])?;
        validate_team_key(&entry["id"])?;
        let preset = required_string(entry, "preset")?;
        if preset.trim().is_empty()
            || preset.trim() != preset
            || !ids.insert(required_string(entry, "id")?)
            || !entry["maxCalls"]
                .as_u64()
                .is_some_and(|n| (1..=9_007_199_254_740_991).contains(&n))
        {
            return Err(invalid());
        }
        if let Some(recipe) = entry.get("recipe") {
            crate::local_agent_recipe::AgentRecipe::decode(recipe)
                .map_err(|e| LocalAgentStoreError::new("agent_recipe_invalid", e))?;
        }
        if let Some(next) = entry.get("helpers") {
            validate_helpers(next, depth + 1)?;
        }
    }
    Ok(())
}

pub(crate) fn validate_agent_context(
    value: &Value,
    session_id: &str,
) -> Result<(), LocalAgentStoreError> {
    exact_object(
        value,
        &[
            "capabilities",
            "ownerSessionId",
            "parentSessionId",
            "parentRunId",
            "parentCallId",
        ],
        &["configuration", "model", "peerGroup", "helpers"],
    )?;
    if let Some(group) = value.get("peerGroup") {
        validate_team_key(group)?;
    }
    if let Some(helpers) = value.get("helpers") {
        validate_helpers(helpers, 1)?;
    }
    if let Some(model) = value.get("model") {
        exact_object(
            model,
            &[
                "profileId",
                "model",
                "reasoningEffort",
                "thinking",
                "parameters",
            ],
            &[],
        )?;
        validate_id("profileId", required_string(model, "profileId")?)?;
        required_string(model, "model")?;
        crate::local_agent_provider_runtime::validate_instance_parameters(&model["parameters"])
            .map_err(|cause| {
                LocalAgentStoreError::new("agent_model_configuration_invalid", cause)
            })?;
        if !model["reasoningEffort"].is_null()
            && !matches!(
                model["reasoningEffort"].as_str(),
                Some("low" | "medium" | "high" | "xhigh" | "max")
            )
            || !model["thinking"].is_null()
                && !matches!(model["thinking"].as_str(), Some("enabled" | "disabled"))
        {
            return Err(LocalAgentStoreError::new(
                "agent_model_configuration_invalid",
                "Invalid subagent model settings.",
            ));
        }
    }
    if let Some(configuration) = value.get("configuration") {
        exact_object(configuration, &["context", "compaction", "controls"], &[])?;
        for kind in ["context", "compaction", "controls"] {
            let selection = &configuration[kind];
            exact_object(selection, &["id"], &["parameters"])?;
            validate_id("contributionId", required_string(selection, "id")?)?;
            if selection
                .get("parameters")
                .is_some_and(|parameters| !parameters.is_object())
            {
                return Err(LocalAgentStoreError::new(
                    "agent_configuration_invalid",
                    "Contribution parameters must be an object.",
                ));
            }
        }
    }
    validate_agent_capabilities(&value["capabilities"])?;
    for field in [
        "ownerSessionId",
        "parentSessionId",
        "parentRunId",
        "parentCallId",
    ] {
        validate_id(field, required_string(value, field)?)?;
    }
    if value["ownerSessionId"] == session_id || value["parentSessionId"] == session_id {
        return Err(LocalAgentStoreError::new(
            "agent_context_invalid",
            "A child session cannot be its own owner or parent.",
        ));
    }
    Ok(())
}

pub(super) fn validate_workspace_bindings(
    value: &Value,
) -> Result<Vec<Value>, LocalAgentStoreError> {
    let values = value.as_array().ok_or_else(|| {
        LocalAgentStoreError::new(
            "session_binding_invalid",
            "workspaceBindings must be an array.",
        )
    })?;
    let mut seen = std::collections::HashSet::new();
    let mut bindings = Vec::with_capacity(values.len());
    for value in values {
        let object = exact_object(value, &["workspaceId", "displayName"], &[])?;
        let workspace_id = required_string(value, "workspaceId")?;
        validate_id("workspaceId", workspace_id)?;
        validate_display_title(required_string(value, "displayName")?)?;
        if !seen.insert(workspace_id) {
            return Err(LocalAgentStoreError::new(
                "session_binding_duplicate",
                "Duplicate workspaceBindings.",
            ));
        }
        bindings.push(Value::Object(object.clone()));
    }
    Ok(bindings)
}

pub(super) fn validate_filesystem_references(
    value: &Value,
    error_code: &'static str,
) -> Result<(), LocalAgentStoreError> {
    let references = value.as_array().ok_or_else(|| {
        LocalAgentStoreError::new(error_code, "filesystemReferences must be an array.")
    })?;
    if references.len() > achbit_kernel_abi::MAX_MESSAGE_FILESYSTEM_REFERENCES {
        return Err(LocalAgentStoreError::new(
            error_code,
            "A message can include at most eight filesystem references.",
        ));
    }
    let mut reference_ids = std::collections::HashSet::new();
    let mut targets = std::collections::HashSet::new();
    for reference in references {
        let kind = required_string(reference, "kind")?;
        let required = [
            "referenceId",
            "workspaceId",
            "logicalPath",
            "displayName",
            "kind",
        ];
        match kind {
            "file" => {
                exact_object(reference, &required, &["mediaType", "byteLength", "source"])?;
                if reference
                    .get("source")
                    .is_some_and(|source| source != "pastedText")
                {
                    return Err(LocalAgentStoreError::new(
                        error_code,
                        "Invalid file reference source.",
                    ));
                }
                let media_type = required_string(reference, "mediaType")?;
                if !valid_media_type(media_type) {
                    return Err(LocalAgentStoreError::new(
                        error_code,
                        "Invalid file reference mediaType.",
                    ));
                }
                required_u64(reference, "byteLength")?;
            }
            "directory" => {
                exact_object(reference, &required, &[])?;
            }
            _ => {
                return Err(LocalAgentStoreError::new(
                    error_code,
                    "Invalid filesystem reference kind.",
                ))
            }
        }
        let reference_id = required_string(reference, "referenceId")?;
        let workspace_id = required_string(reference, "workspaceId")?;
        let logical_path = required_string(reference, "logicalPath")?;
        validate_id("referenceId", reference_id)?;
        validate_id("workspaceId", workspace_id)?;
        validate_display_title(required_string(reference, "displayName")?)?;
        if !valid_logical_path(logical_path)
            || (kind == "directory" && logical_path != ".")
            || (kind == "file" && logical_path == ".")
        {
            return Err(LocalAgentStoreError::new(
                error_code,
                "Invalid filesystem reference logicalPath.",
            ));
        }
        if !reference_ids.insert(reference_id) || !targets.insert((workspace_id, logical_path)) {
            return Err(LocalAgentStoreError::new(
                error_code,
                "Duplicate filesystem reference identity or target.",
            ));
        }
    }
    Ok(())
}

pub(super) fn validate_plugin_selection_list(
    selections: &Value,
) -> Result<(), LocalAgentStoreError> {
    let selections = selections.as_array().ok_or_else(|| {
        LocalAgentStoreError::new(
            "plugin_selection_invalid",
            "pluginSelections must be an array.",
        )
    })?;
    let mut selection_ids = std::collections::HashSet::new();
    let mut uris = std::collections::HashSet::new();
    for selection in selections {
        exact_object(selection, &["selectionId", "uri", "label"], &[])?;
        let selection_id = required_string(selection, "selectionId")?;
        validate_id("selectionId", selection_id)?;
        let uri = required_string(selection, "uri")?;
        if !valid_plugin_uri(uri) {
            return Err(LocalAgentStoreError::new(
                "plugin_selection_invalid",
                "Plugin URI must be source-qualified as plugin://name@source.",
            ));
        }
        let label = required_string(selection, "label")?;
        if !crate::local_agent_plugins::valid_selection_label(label) {
            return Err(LocalAgentStoreError::new(
                "plugin_selection_invalid",
                "Plugin label must contain 1 to 160 printable characters and cannot be blank.",
            ));
        }
        if !selection_ids.insert(selection_id) || !uris.insert(uri) {
            return Err(LocalAgentStoreError::new(
                "plugin_selection_invalid",
                "Duplicate selectionId or uri in pluginSelections.",
            ));
        }
    }
    Ok(())
}

pub(super) fn validate_skill_references(value: &Value) -> Result<(), LocalAgentStoreError> {
    let Some(refs) = value.get("skillReferences") else {
        return Ok(());
    };
    let invalid =
        || LocalAgentStoreError::new("skill_references_invalid", "Invalid Skill reference.");
    let mut seen = std::collections::HashSet::new();
    for item in refs.as_array().ok_or_else(invalid)? {
        exact_object(
            item,
            &["uri", "displayName", "shortDescription"],
            &["workspaceId", "path"],
        )?;
        let uri = required_string(item, "uri")?;
        if !valid_plugin_uri(uri)
            || !seen.insert(uri)
            || required_string(item, "displayName")?.trim().is_empty()
            || required_string(item, "shortDescription")?.trim().is_empty()
            || item.get("path").is_some() != item.get("workspaceId").is_some()
        {
            return Err(invalid());
        }
        if item.get("path").is_some() {
            required_string(item, "path")?;
            required_string(item, "workspaceId")?;
        }
    }
    Ok(())
}
