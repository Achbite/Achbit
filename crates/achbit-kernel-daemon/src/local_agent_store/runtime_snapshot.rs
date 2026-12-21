use super::*;

pub(super) fn validate_run_runtime_snapshot(
    value: &Value,
) -> Result<RunProviderRuntime, LocalAgentStoreError> {
    exact_object(
        value,
        &[
            "runRuntimeSnapshotRef",
            "extensionGenerationRef",
            "kernelCatalogSnapshotRef",
            "provider",
            "webSearch",
            "instructions",
            "tools",
            "toolPromptContributions",
            "providerToolAliases",
            "selectedPlugins",
            "environment",
            "permissions",
            "agentCapabilities",
            "contextManagement",
        ],
        &[
            "approvalReviewer",
            "approvalReviewerError",
            "agentToolsEnabled",
            "planMode",
            "toolSelection",
            "coreToolInterface",
            "codingTools",
            "mode",
            "collaborationRole",
            "projectAssignment",
            "classicWorker",
            "dutyReadOnly",
            "projectOpinion",
            "subagentSettings",
            "skillReferences",
        ],
    )?;
    validate_skill_references(value)?;
    if value
        .get("projectAssignment")
        .is_some_and(|assigned| assigned.as_bool() != Some(true))
    {
        return Err(LocalAgentStoreError::new(
            "project_assignment_invalid",
            "Invalid project assignment.",
        ));
    }
    if value.get("classicWorker").is_some_and(|flag| {
        flag.as_bool() != Some(true)
            || value["projectAssignment"] != true
            || value["dutyReadOnly"] == true
    }) {
        return Err(LocalAgentStoreError::new(
            "classic_worker_invalid",
            "Classic worker settings require an active execution assignment.",
        ));
    }
    if value
        .get("projectOpinion")
        .is_some_and(|flag| flag.as_bool() != Some(true) || value["dutyReadOnly"] != true)
    {
        return Err(LocalAgentStoreError::new(
            "project_opinion_authority_invalid",
            "Independent opinions require read-only project scope.",
        ));
    }
    if value.get("dutyReadOnly").is_some_and(|flag| {
        flag.as_bool() != Some(true) || value["projectAssignment"].as_bool() != Some(true)
    }) {
        return Err(LocalAgentStoreError::new(
            "duty_authority_invalid",
            "Invalid duty assignment.",
        ));
    }
    if let Some(role) = value.get("collaborationRole") {
        validate_collaboration_role(role)?;
    }
    if let Some(mode) = value.get("mode") {
        validate_session_mode(mode)?;
    }
    if let Some(settings) = value.get("subagentSettings") {
        validate_subagent_settings(settings)?;
    }
    if value
        .get("coreToolInterface")
        .is_some_and(|interface| interface != "shared")
    {
        return Err(LocalAgentStoreError::new(
            "core_tool_interface_invalid",
            "Invalid captured core tool interface.",
        ));
    }
    if value
        .get("codingTools")
        .is_some_and(|selected| selected != true)
    {
        return Err(LocalAgentStoreError::new(
            "coding_tools_invalid",
            "Invalid coding tool interface selection.",
        ));
    }
    if value.get("planMode").is_some_and(|mode| mode != "manual") {
        return Err(LocalAgentStoreError::new(
            "run_plan_mode_invalid",
            "Invalid one-time plan mode.",
        ));
    }
    if let Some(selection) = value.get("toolSelection") {
        crate::local_agent_recipe::AgentRecipe::decode(&json!({"tools":selection}))
            .map_err(|message| LocalAgentStoreError::new("agent_tools_invalid", message))?;
    }
    validate_agent_capabilities(&value["agentCapabilities"])?;
    let context = &value["contextManagement"];
    exact_object(context, &["enabled", "thresholdTokens"], &[])?;
    if !context["enabled"].is_boolean()
        || context["thresholdTokens"]
            .as_u64()
            .is_none_or(|n| n == 0 || n > 9_007_199_254_740_991)
    {
        return Err(LocalAgentStoreError::new(
            "context_management_settings_invalid",
            "Context management requires a boolean switch and a positive integer threshold.",
        ));
    }
    if value
        .get("agentToolsEnabled")
        .is_some_and(|enabled| !enabled.is_boolean())
    {
        return Err(LocalAgentStoreError::new(
            "run_agent_tools_invalid",
            "Agent runtime tool flags must be booleans.",
        ));
    }
    validate_permission_patches(&value["permissions"])?;
    let run_runtime_snapshot_ref = required_string(value, "runRuntimeSnapshotRef")?;
    let extension_generation_ref = required_string(value, "extensionGenerationRef")?;
    let kernel_catalog_snapshot_ref = required_string(value, "kernelCatalogSnapshotRef")?;
    for (field, identity) in [
        ("runRuntimeSnapshotRef", run_runtime_snapshot_ref),
        ("extensionGenerationRef", extension_generation_ref),
        ("kernelCatalogSnapshotRef", kernel_catalog_snapshot_ref),
    ] {
        validate_runtime_identity(field, identity)?;
    }
    if run_runtime_snapshot_ref == extension_generation_ref
        || run_runtime_snapshot_ref == kernel_catalog_snapshot_ref
        || extension_generation_ref == kernel_catalog_snapshot_ref
    {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "Run runtime, extension generation and kernel catalog snapshot require distinct IDs.",
        ));
    }

    let mut runtime = validate_provider_runtime_snapshot(&value["provider"])?;
    if let Some(error) = value.get("approvalReviewerError") {
        validate_local_agent_error(error)?;
        if value.get("approvalReviewer").is_some() {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "An approval model binding cannot coexist with a preparation failure.",
            ));
        }
    }
    if let Some(reviewer) = value.get("approvalReviewer") {
        let reviewer = validate_provider_runtime_snapshot(reviewer)?;
        if reviewer.provider_runtime_ref == runtime.provider_runtime_ref
            || reviewer.hosted_web_search != "none"
        {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Approval models require a separate provider runtime without hosted tools.",
            ));
        }
    }

    let instructions = value
        .get("instructions")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            LocalAgentStoreError::new(
                "session_event_invalid",
                "runtimeSnapshot instructions must be an array.",
            )
        })?;
    let mut instruction_ids = std::collections::HashSet::with_capacity(instructions.len());
    for instruction in instructions {
        exact_object(instruction, &["id", "text"], &[])?;
        let instruction_id = required_string(instruction, "id")?;
        validate_runtime_identity("instructionId", instruction_id)?;
        if !instruction_ids.insert(instruction_id) {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Duplicate runtimeSnapshot instruction ID.",
            ));
        }
        let text = required_string(instruction, "text")?;
        if text.contains('\0') {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Invalid characters in runtimeSnapshot instruction text.",
            ));
        }
    }

    let tools = value
        .get("tools")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            LocalAgentStoreError::new(
                "session_event_invalid",
                "runtimeSnapshot tools must be an array.",
            )
        })?;
    let mut tool_names = std::collections::HashSet::with_capacity(tools.len());
    let mut binding_refs = std::collections::HashSet::with_capacity(tools.len());
    let mut callable_tool_names = std::collections::HashSet::with_capacity(tools.len());
    let mut tool_prompt_targets = std::collections::HashMap::with_capacity(tools.len());
    for tool in tools {
        let has_plugin_uri = tool.get("pluginUri").is_some();
        exact_object(
            tool,
            &[
                "name",
                "description",
                "inputSchema",
                "possibleEffects",
                "availability",
                "toolBindingRef",
                "origin",
            ],
            &["pluginUri", "availabilityReason", "runtimeStatus"],
        )?;
        let name = required_string(tool, "name")?;
        let binding_ref = required_string(tool, "toolBindingRef")?;
        validate_runtime_identity("toolName", name)?;
        validate_runtime_identity("toolBindingRef", binding_ref)?;
        if !tool_names.insert(name) || !binding_refs.insert(binding_ref) {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "runtimeSnapshot tool names and toolBindingRefs must each be unique.",
            ));
        }
        let description = required_string(tool, "description")?;
        if description.trim().is_empty() || description.contains('\0') {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Invalid runtimeSnapshot tool description.",
            ));
        }
        if !tool.get("inputSchema").is_some_and(Value::is_object) {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "runtimeSnapshot tool inputSchema must be an object.",
            ));
        }
        let effects = tool
            .get("possibleEffects")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                LocalAgentStoreError::new(
                    "session_event_invalid",
                    "runtimeSnapshot tool possibleEffects must be an array.",
                )
            })?;
        let mut seen_effects = std::collections::HashSet::with_capacity(effects.len());
        for effect in effects {
            let effect = effect.as_str().ok_or_else(|| {
                LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Invalid value in runtimeSnapshot tool possibleEffects.",
                )
            })?;
            if !matches!(
                effect,
                "localRead"
                    | "workspaceRead"
                    | "workspaceMutation"
                    | "process"
                    | "network"
                    | "external"
            ) || !seen_effects.insert(effect)
            {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Invalid or duplicate runtimeSnapshot tool possibleEffects.",
                ));
            }
        }
        let availability = required_string(tool, "availability")?;
        if let Some(reason) = tool.get("availabilityReason") {
            exact_object(reason, &["code", "message"], &[])?;
            required_string(reason, "code")?;
            required_string(reason, "message")?;
            if availability != "blocked" {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Only blocked tools carry an unavailability reason.",
                ));
            }
        }
        if tool
            .get("runtimeStatus")
            .is_some_and(|status| !status.is_object())
        {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Tool runtimeStatus must be an object.",
            ));
        }

        if !matches!(availability, "callable" | "blocked") {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Invalid runtimeSnapshot tool availability.",
            ));
        }
        if availability == "callable" {
            callable_tool_names.insert(name);
        }
        let origin = required_string(tool, "origin")?;
        if !matches!(origin, "coreBuiltin" | "extension") {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Invalid runtimeSnapshot tool origin.",
            ));
        }
        let plugin_uri = if origin == "extension" {
            let plugin_uri = required_string(tool, "pluginUri")?;
            if !plugin_uri.starts_with("plugin://")
                || plugin_uri.split('@').count() != 2
                || plugin_uri.chars().any(char::is_whitespace)
            {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Extension runtimeSnapshot tool requires a valid pluginUri.",
                ));
            }
            Some(plugin_uri.to_string())
        } else if has_plugin_uri {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Core runtimeSnapshot tool cannot include pluginUri.",
            ));
        } else {
            None
        };
        tool_prompt_targets.insert(
            name.to_string(),
            (
                binding_ref.to_string(),
                availability.to_string(),
                origin.to_string(),
                plugin_uri,
            ),
        );
    }

    let tool_prompt_contributions = value
        .get("toolPromptContributions")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            LocalAgentStoreError::new(
                "session_event_invalid",
                "runtimeSnapshot toolPromptContributions must be an array.",
            )
        })?;
    let mut prompt_contribution_refs =
        std::collections::HashSet::with_capacity(tool_prompt_contributions.len());
    let mut prompt_tool_names =
        std::collections::HashSet::with_capacity(tool_prompt_contributions.len());
    let mut prompt_binding_refs =
        std::collections::HashSet::with_capacity(tool_prompt_contributions.len());
    let mut prompt_plugin_uris = std::collections::HashSet::new();
    for contribution in tool_prompt_contributions {
        let has_plugin_uri = contribution.get("pluginUri").is_some();
        let has_prompt_snippet = contribution.get("promptSnippet").is_some();
        let mut optional = Vec::new();
        if has_plugin_uri {
            optional.push("pluginUri");
        }
        if has_prompt_snippet {
            optional.push("promptSnippet");
        }
        exact_object(
            contribution,
            &[
                "contributionRef",
                "preparedToolBindingRef",
                "canonicalToolName",
                "origin",
                "usageGuidelines",
            ],
            &optional,
        )?;
        let contribution_ref = required_string(contribution, "contributionRef")?;
        let prepared_binding_ref = required_string(contribution, "preparedToolBindingRef")?;
        let canonical_tool_name = required_string(contribution, "canonicalToolName")?;
        validate_runtime_identity("toolPromptContributionRef", contribution_ref)?;
        validate_runtime_identity("preparedToolBindingRef", prepared_binding_ref)?;
        validate_runtime_identity("toolPromptCanonicalName", canonical_tool_name)?;
        if !prompt_contribution_refs.insert(contribution_ref)
            || !prompt_tool_names.insert(canonical_tool_name)
            || !prompt_binding_refs.insert(prepared_binding_ref)
        {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "runtimeSnapshot tool prompt contributions, tools and bindings must each be unique.",
            ));
        }
        let (tool_binding_ref, availability, tool_origin, tool_plugin_uri) = tool_prompt_targets
            .get(canonical_tool_name)
            .ok_or_else(|| {
                LocalAgentStoreError::new(
                    "session_event_invalid",
                    "runtimeSnapshot tool prompt contribution references a missing tool.",
                )
            })?;
        if availability != "callable" || tool_binding_ref != prepared_binding_ref {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "runtimeSnapshot tool prompt contribution lacks a callable prepared tool binding.",
            ));
        }
        let origin = required_string(contribution, "origin")?;
        if origin != tool_origin {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "runtimeSnapshot prompt contribution origin differs from tool origin.",
            ));
        }
        match origin {
            "coreBuiltin" if !has_plugin_uri && tool_plugin_uri.is_none() => {}
            "extension" => {
                let plugin_uri = required_string(contribution, "pluginUri")?;
                if tool_plugin_uri.as_deref() != Some(plugin_uri) {
                    return Err(LocalAgentStoreError::new(
                        "session_event_invalid",
                        "runtimeSnapshot prompt contribution pluginUri differs from tool pluginUri.",
                    ));
                }
                prompt_plugin_uris.insert(plugin_uri.to_string());
            }
            _ => {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Invalid runtimeSnapshot tool prompt contribution origin or pluginUri.",
                ))
            }
        }
        let prompt_snippet = contribution.get("promptSnippet").and_then(Value::as_str);
        if has_prompt_snippet
            && prompt_snippet.is_none_or(|text| !valid_tool_prompt_line(text, 512))
        {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Invalid runtimeSnapshot tool prompt snippet.",
            ));
        }
        let usage_guidelines = contribution
            .get("usageGuidelines")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                LocalAgentStoreError::new(
                    "session_event_invalid",
                    "runtimeSnapshot tool prompt usageGuidelines must be an array.",
                )
            })?;
        if usage_guidelines.len() > 8
            || usage_guidelines.iter().any(|guideline| {
                guideline
                    .as_str()
                    .is_none_or(|text| !valid_tool_prompt_line(text, 1_024))
            })
            || prompt_snippet.is_none() && usage_guidelines.is_empty()
        {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Invalid runtimeSnapshot tool prompt guidelines.",
            ));
        }
    }

    let aliases = value
        .get("providerToolAliases")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            LocalAgentStoreError::new(
                "session_event_invalid",
                "runtimeSnapshot providerToolAliases must be an array.",
            )
        })?;
    let mut alias_canonical_names = std::collections::HashSet::with_capacity(aliases.len());
    let mut alias_wire_names = std::collections::HashSet::with_capacity(aliases.len());
    for alias in aliases {
        exact_object(alias, &["canonicalName", "wireName"], &[])?;
        let canonical_name = required_string(alias, "canonicalName")?;
        let wire_name = required_string(alias, "wireName")?;
        if canonical_name.len() > 128
            || !canonical_name
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || ".-_".contains(character))
            || wire_name.len() > 64
            || !wire_name
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || "-_".contains(character))
            || !alias_canonical_names.insert(canonical_name)
            || !alias_wire_names.insert(wire_name)
        {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Invalid or duplicate runtimeSnapshot providerToolAliases mapping.",
            ));
        }
    }
    if callable_tool_names
        .iter()
        .any(|name| !alias_canonical_names.contains(*name))
    {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "runtimeSnapshot providerToolAliases lacks a callable tool.",
        ));
    }

    let web_search = value.get("webSearch").ok_or_else(|| {
        LocalAgentStoreError::new(
            "session_event_invalid",
            "Missing runtimeSnapshot webSearch binding.",
        )
    })?;
    let web_search_owner = required_string(web_search, "owner")?;
    let kernel_search_callable = callable_tool_names.contains("web.search");
    match web_search_owner {
        "providerHosted" => {
            exact_object(web_search, &["owner", "providerToolType"], &[])?;
            if required_string(web_search, "providerToolType")? != "web_search"
                || runtime.api_surface != "responses"
                || runtime.hosted_web_search != "web_search"
                || kernel_search_callable
            {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Provider-hosted search binding differs from runtime capability.",
                ));
            }
        }
        "kernelAdapter" => {
            exact_object(web_search, &["owner", "toolName"], &[])?;
            if required_string(web_search, "toolName")? != "web.search" || !kernel_search_callable {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Kernel search adapter binding requires callable web.search.",
                ));
            }
        }
        "unavailable" => {
            exact_object(web_search, &["owner"], &[])?;
            if kernel_search_callable {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Unavailable search binding cannot expose callable web.search.",
                ));
            }
        }
        _ => {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Invalid runtimeSnapshot webSearch owner.",
            ));
        }
    }

    let selected_plugins = value.get("selectedPlugins").ok_or_else(|| {
        LocalAgentStoreError::new(
            "session_event_invalid",
            "runtimeSnapshot lacks selectedPlugins.",
        )
    })?;
    exact_object(selected_plugins, &["catalogRevision", "plugins"], &[])?;
    validate_runtime_identity(
        "pluginCatalogRevision",
        required_string(selected_plugins, "catalogRevision")?,
    )?;
    let plugins = selected_plugins
        .get("plugins")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            LocalAgentStoreError::new(
                "session_event_invalid",
                "runtimeSnapshot selectedPlugins.plugins must be an array.",
            )
        })?;
    let mut plugin_uris = std::collections::HashSet::with_capacity(plugins.len());
    let mut plugin_instance_refs = std::collections::HashSet::with_capacity(plugins.len());
    for plugin in plugins {
        exact_object(
            plugin,
            &[
                "uri",
                "pluginArtifactRef",
                "pluginInstanceRef",
                "extensionGenerationRef",
                "capabilityRefs",
            ],
            &["skillEntryPath"],
        )?;
        if plugin.get("skillEntryPath").is_some() {
            required_string(plugin, "skillEntryPath")?;
        }
        let uri = required_string(plugin, "uri")?;
        if !uri.starts_with("plugin://")
            || uri.trim() != uri
            || uri.chars().any(char::is_whitespace)
            || !plugin_uris.insert(uri)
        {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Invalid or duplicate runtimeSnapshot selected plugin URI.",
            ));
        }
        for field in ["pluginArtifactRef", "pluginInstanceRef"] {
            validate_runtime_identity(field, required_string(plugin, field)?)?;
        }
        if !plugin_instance_refs.insert(required_string(plugin, "pluginInstanceRef")?) {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Duplicate runtimeSnapshot pluginInstanceRef.",
            ));
        }
        if required_string(plugin, "extensionGenerationRef")? != extension_generation_ref {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Selected plugin generation differs from the run generation.",
            ));
        }
        validate_unique_ids(plugin, "capabilityRefs")?;
    }
    if prompt_plugin_uris
        .iter()
        .any(|plugin_uri| !plugin_uris.contains(plugin_uri.as_str()))
    {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "runtimeSnapshot extension tool prompt contribution is not bound to a selected plugin.",
        ));
    }

    runtime.web_search_owner = web_search_owner.to_string();
    Ok(runtime)
}

pub(super) fn validate_provider_runtime_snapshot(
    provider: &Value,
) -> Result<RunProviderRuntime, LocalAgentStoreError> {
    exact_object(
        provider,
        &[
            "providerRuntimeRef",
            "profileId",
            "contextWindowTokens",
            "maxOutputTokens",
            "apiSurface",
            "hostedWebSearch",
        ],
        &[
            "reasoningEffort",
            "reasoningEffortOverride",
            "thinking",
            "fileInputMediaTypes",
            "model",
            "inputTokenCalibrationKey",
            "continuationKey",
            "contextTargetTokens",
            "maxInputTokens",
            "minimumOutputTokens",
        ],
    )?;
    if provider.get("model").is_some() {
        required_string(provider, "model")?;
    }
    for field in ["inputTokenCalibrationKey", "continuationKey"] {
        if provider.get(field).is_some() {
            let key = required_string(provider, field)?;
            if key.len() > 128 || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Provider identity requires 1 to 128 non-whitespace ASCII characters.",
                ));
            }
        }
    }
    let provider_runtime_ref = required_string(provider, "providerRuntimeRef")?;
    let profile_id = required_string(provider, "profileId")?;
    validate_runtime_identity("providerRuntimeRef", provider_runtime_ref)?;
    validate_runtime_identity("profileId", profile_id)?;
    let context_window_tokens = required_u64(provider, "contextWindowTokens")?;
    let max_output_tokens = required_u64(provider, "maxOutputTokens")?;
    if provider.get("maxInputTokens").is_some() {
        let limit = required_u64(provider, "maxInputTokens")?;
        if limit == 0 || limit > context_window_tokens {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "maxInputTokens must be positive and within the model window.",
            ));
        }
    }
    if provider.get("minimumOutputTokens").is_some() {
        let minimum = required_u64(provider, "minimumOutputTokens")?;
        if minimum == 0 || minimum > max_output_tokens {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "minimumOutputTokens must be positive and within the output limit.",
            ));
        }
    }
    if provider.get("contextTargetTokens").is_some() {
        let target = required_u64(provider, "contextTargetTokens")?;
        if target <= max_output_tokens || target >= context_window_tokens {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "contextTargetTokens must exceed the output limit and be below the model window.",
            ));
        }
    }
    let api_surface = required_string(provider, "apiSurface")?;
    let hosted_web_search = required_string(provider, "hostedWebSearch")?;
    let file_input_media_types = crate::llm_profiles::resolve_file_input_media_types(
        if api_surface == "chatCompletions" {
            "openaiCompatible"
        } else {
            api_surface
        },
        provider.get("fileInputMediaTypes"),
    )
    .map_err(|message| LocalAgentStoreError::new("session_event_invalid", message))?;
    for field in ["reasoningEffort", "reasoningEffortOverride"] {
        if let Some(effort) = provider.get(field) {
            if effort.is_null() {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Pinned reasoning effort cannot be null.",
                ));
            }
            validate_reasoning_override(effort)?;
        }
    }
    if let Some(thinking) = provider.get("thinking") {
        if !matches!(thinking.as_str(), Some("enabled" | "disabled")) {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Invalid pinned reasoning mode.",
            ));
        }
    }
    if provider.get("reasoningEffortOverride").is_some()
        && (provider["reasoningEffortOverride"] != provider["reasoningEffort"]
            || provider["thinking"] == "disabled")
    {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "Reasoning effort override differs from pinned provider settings.",
        ));
    }
    if !matches!(
        api_surface,
        "chatCompletions" | "responses" | "anthropicMessages" | "ollamaChat"
    ) || !matches!(hosted_web_search, "none" | "web_search")
        || hosted_web_search == "web_search" && api_surface != "responses"
    {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "Invalid runtimeSnapshot provider API surface or hosted search capability.",
        ));
    }
    let max_output_tokens = u32::try_from(max_output_tokens).map_err(|_| {
        LocalAgentStoreError::new(
            "session_event_invalid",
            "runtimeSnapshot maxOutputTokens outside provider budget.",
        )
    })?;
    if context_window_tokens == 0
        || max_output_tokens == 0
        || u64::from(max_output_tokens) >= context_window_tokens
    {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "runtimeSnapshot requires positive budgets with maxOutputTokens below contextWindowTokens.",
        ));
    }

    Ok(RunProviderRuntime {
        reasoning_effort_override: provider
            .get("reasoningEffortOverride")
            .and_then(Value::as_str)
            .map(str::to_string),
        provider_runtime_ref: provider_runtime_ref.to_string(),
        profile_id: profile_id.to_string(),
        context_window_tokens,
        max_output_tokens,
        api_surface: api_surface.to_string(),
        hosted_web_search: hosted_web_search.to_string(),
        web_search_owner: "unavailable".to_string(),
        file_input_media_types,
    })
}

pub(super) fn validate_runtime_identity(
    field: &str,
    value: &str,
) -> Result<(), LocalAgentStoreError> {
    validate_id(field, value)?;
    if value.trim() != value {
        return Err(LocalAgentStoreError::new(
            "local_agent_identity_invalid",
            format!("{field} is not a canonical ID."),
        ));
    }
    Ok(())
}

fn valid_tool_prompt_line(value: &str, max_length: usize) -> bool {
    !value.is_empty()
        && value.chars().count() <= max_length
        && value.trim() == value
        && !value.chars().any(char::is_control)
}
