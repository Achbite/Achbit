use super::*;

pub(crate) fn validate_permission_patches(value: &Value) -> Result<(), LocalAgentStoreError> {
    let settings = value.as_object().ok_or_else(|| {
        LocalAgentStoreError::new(
            "permission_settings_invalid",
            "Permission settings must be an object.",
        )
    })?;
    let allowed = crate::settings_api::permission_settings(&json!({}));
    if settings.keys().any(|key| allowed.get(key).is_none()) {
        return Err(LocalAgentStoreError::new(
            "permission_setting_unknown",
            "Unknown permission setting.",
        ));
    }
    if let Some(value) = settings.get("agent.permissions.engineeringDecisions") {
        if !matches!(value.as_str(), Some("ask" | "delegate")) {
            return Err(LocalAgentStoreError::new(
                "permission_settings_invalid",
                "Invalid engineering delegation.",
            ));
        }
    }
    crate::local_agent_kernel::LocalAgentPermissionPolicy::from_settings(value)
        .map_err(|error| LocalAgentStoreError::new("permission_settings_invalid", error.message))?;
    Ok(())
}

pub(crate) fn validate_subagent_settings(value: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(
        value,
        &[
            "enabled",
            "profileId",
            "reasoningEffort",
            "maxConcurrent",
            "maxCallsPerRun",
            "maxMembersPerSession",
            "allowMemberAnalysis",
            "allowFullConfiguration",
            "presets",
        ],
        &[],
    )?;
    let profile_id = value["profileId"].as_str().ok_or_else(|| {
        LocalAgentStoreError::new("agent_settings_invalid", "profileId must be a string.")
    })?;
    if profile_id.trim() != profile_id
        || profile_id.chars().any(char::is_control)
        || !matches!(
            value["reasoningEffort"].as_str(),
            Some("" | "low" | "medium" | "high" | "xhigh" | "max")
        )
        || ["enabled", "allowMemberAnalysis", "allowFullConfiguration"]
            .iter()
            .any(|key| !value[key].is_boolean())
        || ["maxConcurrent", "maxCallsPerRun", "maxMembersPerSession"]
            .iter()
            .any(|key| {
                !value[key]
                    .as_u64()
                    .is_some_and(|n| (1..=9_007_199_254_740_991).contains(&n))
            })
        || !serde_json::from_str::<Value>(required_string(value, "presets")?)
            .is_ok_and(|presets| presets.is_array())
    {
        return Err(LocalAgentStoreError::new(
            "agent_settings_invalid",
            "Invalid subagent settings.",
        ));
    }
    Ok(())
}

pub(super) fn validate_collaboration_role(value: &Value) -> Result<&str, LocalAgentStoreError> {
    match value.as_str() {
        Some(role @ ("standard" | "planner")) => Ok(role),
        _ => Err(LocalAgentStoreError::new(
            "session_role_invalid",
            "Invalid collaboration role.",
        )),
    }
}

pub(super) fn validate_session_mode(value: &Value) -> Result<&str, LocalAgentStoreError> {
    match value.as_str() {
        Some(mode @ ("minimal" | "full")) => Ok(mode),
        _ => Err(LocalAgentStoreError::new(
            "session_mode_invalid",
            "Mode must be minimal or full.",
        )),
    }
}

pub(super) fn validate_command(command: &Value) -> Result<(), LocalAgentStoreError> {
    let object = command.as_object().ok_or_else(|| {
        LocalAgentStoreError::new(
            "session_command_invalid",
            "Conversation command must be an object.",
        )
    })?;
    if object.get("schemaVersion").and_then(Value::as_str) != Some(COMMAND_VERSION) {
        return Err(LocalAgentStoreError::new(
            "session_command_version_invalid",
            "Expected achbit.command.v3.",
        ));
    }
    validate_id("sessionId", required_string(command, "sessionId")?)?;
    validate_id("commandId", required_string(command, "commandId")?)?;
    let command_type = required_string(command, "type")?;
    if ![
        "session.model-settings.set",
        "session.mode.set",
        "session.collaboration.set",
        "session.subagent-settings.set",
        "session.permissions.set",
        "approval.revoke",
        "session.workspaces.set",
        "session.directory-index.attach",
        "session.directory-index.detach",
        "message.submit",
        "message.edit",
        "context.focus",
        "message.feedback.set",
        "run.cancel",
        "run.reassess",
        "provider.continue",
        "tool.cancel",
        "run.host.rebind",
        "interaction.respond",
        "approval.respond",
        "plan.respond",
    ]
    .contains(&command_type)
    {
        return Err(LocalAgentStoreError::new(
            "session_command_type_invalid",
            format!("Unsupported session command: {command_type}"),
        ));
    }
    if command_type == "session.collaboration.set" {
        exact_object(
            command,
            &["schemaVersion", "type", "commandId", "sessionId", "role"],
            &[],
        )?;
        validate_collaboration_role(&command["role"])?;
    }
    if command_type == "session.mode.set" {
        exact_object(
            command,
            &["schemaVersion", "type", "commandId", "sessionId", "mode"],
            &[],
        )?;
        validate_session_mode(&command["mode"])?;
    }
    if command_type == "session.workspaces.set" {
        exact_object(
            command,
            &[
                "schemaVersion",
                "type",
                "commandId",
                "sessionId",
                "workspaceBindings",
            ],
            &[],
        )?;
        validate_workspace_bindings(&command["workspaceBindings"])?;
    }
    if matches!(command_type, "provider.continue" | "run.reassess") {
        exact_object(
            command,
            &["schemaVersion", "type", "commandId", "sessionId", "runId"],
            &[],
        )?;
        validate_id("runId", required_string(command, "runId")?)?;
    }
    if command_type == "run.host.rebind" {
        exact_object(
            command,
            &[
                "schemaVersion",
                "type",
                "commandId",
                "sessionId",
                "runId",
                "expectedHostBinding",
                "hostBinding",
            ],
            &[],
        )?;
        validate_id("runId", required_string(command, "runId")?)?;
        for name in ["expectedHostBinding", "hostBinding"] {
            let binding = &command[name];
            exact_object(binding, &["hostInstanceId", "windowLabel"], &[])?;
            validate_id(
                "hostInstanceId",
                required_string(binding, "hostInstanceId")?,
            )?;
            validate_id("windowLabel", required_string(binding, "windowLabel")?)?;
        }
    }
    if command_type == "session.permissions.set" {
        exact_object(
            command,
            &["schemaVersion", "type", "commandId", "sessionId", "patches"],
            &[],
        )?;
        validate_permission_patches(&command["patches"])?;
    }
    if command_type == "approval.revoke" {
        exact_object(
            command,
            &[
                "schemaVersion",
                "type",
                "commandId",
                "sessionId",
                "runId",
                "authorityId",
            ],
            &[],
        )?;
        validate_id("runId", required_string(command, "runId")?)?;
        validate_id("authorityId", required_string(command, "authorityId")?)?;
    }
    if matches!(
        command_type,
        "session.model-settings.set" | "session.subagent-settings.set"
    ) {
        exact_object(
            command,
            &[
                "schemaVersion",
                "type",
                "commandId",
                "sessionId",
                "settings",
            ],
            if command_type == "session.model-settings.set" {
                &["rememberAsDefault"]
            } else {
                &[]
            },
        )?;
        if command_type == "session.subagent-settings.set" {
            validate_subagent_settings(&command["settings"])?;
        } else {
            if command
                .get("rememberAsDefault")
                .is_some_and(|v| !v.is_boolean())
            {
                return Err(LocalAgentStoreError::new(
                    "session_model_settings_invalid",
                    "Invalid model save scope.",
                ));
            }
            validate_model_settings(&command["settings"])?;
        }
    }
    if command_type == "message.edit" {
        exact_object(
            command,
            &[
                "schemaVersion",
                "type",
                "commandId",
                "sessionId",
                "messageId",
                "expectedRevision",
                "text",
            ],
            &["hostBinding"],
        )?;
        validate_id("messageId", required_string(command, "messageId")?)?;
        if !command["text"].is_string()
            || !command["expectedRevision"]
                .as_u64()
                .is_some_and(|revision| revision > 0 && revision <= 9_007_199_254_740_991)
        {
            return Err(LocalAgentStoreError::new(
                "session_command_invalid",
                "Invalid edited text or session revision.",
            ));
        }
        if let Some(binding) = command.get("hostBinding") {
            exact_object(binding, &["hostInstanceId", "windowLabel"], &[])?;
            validate_id(
                "hostInstanceId",
                required_string(binding, "hostInstanceId")?,
            )?;
            validate_id("windowLabel", required_string(binding, "windowLabel")?)?;
        }
    }
    if command_type == "message.feedback.set" {
        exact_object(
            command,
            &[
                "schemaVersion",
                "type",
                "commandId",
                "sessionId",
                "messageId",
                "feedback",
            ],
            &[],
        )?;
        validate_id("messageId", required_string(command, "messageId")?)?;
        validate_feedback(command.get("feedback").expect("validated feedback"))?;
    }
    if matches!(command_type, "message.submit" | "context.focus") {
        let text_field = if command_type == "message.submit" {
            "text"
        } else {
            "task"
        };
        exact_object(
            command,
            &[
                "schemaVersion",
                "type",
                "commandId",
                "sessionId",
                text_field,
            ],
            &[
                "runId",
                "planMode",
                "filesystemReferences",
                "profileId",
                "reasoningEffortOverride",
                "pluginSelections",
                "guidanceReferences",
                "hostBinding",
            ],
        )?;
        if let Some(mode) = command.get("planMode") {
            if command_type != "message.submit" || mode != "manual" {
                return Err(LocalAgentStoreError::new(
                    "run_plan_mode_invalid",
                    "One-time plan mode only accepts manual confirmation requests for new tasks.",
                ));
            }
        }
        if let Some(references) = command.get("guidanceReferences") {
            let references = references.as_array().ok_or_else(|| {
                LocalAgentStoreError::new(
                    "guidance_references_invalid",
                    "Guidance references must be an array.",
                )
            })?;
            for reference in references {
                exact_object(
                    reference,
                    &["referenceId", "uri", "label", "toolName", "name"],
                    &[],
                )?;
                for field in ["referenceId", "uri", "label", "name"] {
                    required_string(reference, field)?;
                }
                if !matches!(
                    reference["toolName"].as_str(),
                    Some("skill.read" | "doc.read")
                ) {
                    return Err(LocalAgentStoreError::new(
                        "guidance_reference_invalid",
                        "Unsupported guidance reader.",
                    ));
                }
            }
        }
        if let Some(binding) = command.get("hostBinding") {
            exact_object(binding, &["hostInstanceId", "windowLabel"], &[])?;
            validate_id(
                "hostInstanceId",
                required_string(binding, "hostInstanceId")?,
            )?;
            validate_id("windowLabel", required_string(binding, "windowLabel")?)?;
        }
        if let Some(run_id) = command.get("runId") {
            if command_type != "message.submit" {
                return Err(LocalAgentStoreError::new(
                    "session_command_invalid",
                    "Only ordinary messages can specify a queue target runId.",
                ));
            }
            validate_id(
                "runId",
                run_id.as_str().ok_or_else(|| {
                    LocalAgentStoreError::new("session_command_invalid", "Invalid runId.")
                })?,
            )?;
        }
        let text = command
            .get(text_field)
            .and_then(Value::as_str)
            .ok_or_else(|| {
                LocalAgentStoreError::new(
                    "session_command_invalid",
                    "Message content must be a string.",
                )
            })?;
        let has_references = command
            .get("filesystemReferences")
            .and_then(Value::as_array)
            .is_some_and(|items| !items.is_empty());
        if text.trim().is_empty() && (command_type == "context.focus" || !has_references) {
            return Err(LocalAgentStoreError::new(
                "session_command_invalid",
                format!("{command_type} {text_field} cannot be empty."),
            ));
        }
        if let Some(profile_id) = command.get("profileId") {
            validate_id(
                "profileId",
                profile_id.as_str().ok_or_else(|| {
                    LocalAgentStoreError::new(
                        "session_command_invalid",
                        "Invalid message.submit profileId.",
                    )
                })?,
            )?;
        }
        if let Some(references) = command.get("filesystemReferences") {
            validate_filesystem_references(references, "session_command_invalid")?;
        }
        if let Some(effort) = command.get("reasoningEffortOverride") {
            validate_reasoning_override(effort)?;
        }
        if let Some(selections) = command.get("pluginSelections") {
            validate_plugin_selection_list(selections)?;
        }
    }
    if command_type == "plan.respond" {
        exact_object(
            command,
            &[
                "schemaVersion",
                "type",
                "commandId",
                "sessionId",
                "runId",
                "planId",
                "revision",
                "response",
            ],
            &[],
        )?;
        validate_id("runId", required_string(command, "runId")?)?;
        validate_id("planId", required_string(command, "planId")?)?;
        required_positive_revision(command, "revision")?;
        let response = command.get("response").ok_or_else(|| {
            LocalAgentStoreError::new("session_command_invalid", "Missing plan.respond response.")
        })?;
        match required_string(response, "kind")? {
            "confirm" | "cancel" => {
                exact_object(response, &["kind"], &[])?;
            }
            "requestRevision" => {
                exact_object(response, &["kind", "text"], &[])?;
                if required_string(response, "text")?.trim().is_empty() {
                    return Err(LocalAgentStoreError::new(
                        "session_command_invalid",
                        "Plan revision text cannot be empty.",
                    ));
                }
            }
            _ => {
                return Err(LocalAgentStoreError::new(
                    "session_command_invalid",
                    "Invalid plan.respond response kind.",
                ))
            }
        }
    }
    Ok(())
}

pub(super) fn validate_feedback(value: &Value) -> Result<(), LocalAgentStoreError> {
    if value.is_null() || matches!(value.as_str(), Some("up" | "down")) {
        return Ok(());
    }
    Err(LocalAgentStoreError::new(
        "local_agent_message_invalid",
        "feedback must be up, down or null.",
    ))
}

pub(super) fn validate_reasoning_override(value: &Value) -> Result<(), LocalAgentStoreError> {
    if value.is_null()
        || matches!(
            value.as_str(),
            Some("low" | "medium" | "high" | "xhigh" | "max")
        )
    {
        return Ok(());
    }
    Err(LocalAgentStoreError::new(
        "session_model_settings_invalid",
        "Reasoning effort must be low, medium, high, xhigh, max or null.",
    ))
}

pub(crate) fn validate_model_settings(value: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(value, &["profileId", "reasoningEffortOverride"], &[])?;
    validate_id("profileId", required_string(value, "profileId")?)?;
    validate_reasoning_override(&value["reasoningEffortOverride"])
}

pub(super) fn validate_reply(reply: &Value) -> Result<(), LocalAgentStoreError> {
    if reply.get("schemaVersion").and_then(Value::as_str) != Some(REPLY_VERSION) {
        return Err(LocalAgentStoreError::new(
            "session_reply_version_invalid",
            "Expected achbit.command-reply.v3.",
        ));
    }
    let status = required_string(reply, "status")?;
    if !["accepted", "rejected"].contains(&status) {
        return Err(LocalAgentStoreError::new(
            "session_reply_status_invalid",
            "Persisted reply must be accepted or rejected.",
        ));
    }
    Ok(())
}
