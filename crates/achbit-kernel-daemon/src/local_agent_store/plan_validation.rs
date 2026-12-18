use super::*;

pub(super) fn validate_display_text(
    value: &Value,
    field: &str,
    max_chars: usize,
) -> Result<(), LocalAgentStoreError> {
    let text = required_string(value, field)?;
    if text.trim() != text || text.chars().count() > max_chars || text.chars().any(char::is_control)
    {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            format!("{field} must be valid display text."),
        ));
    }
    Ok(())
}

pub(super) fn validate_focus_text(text: &str) -> Result<(), LocalAgentStoreError> {
    if text.trim() != text || text.chars().count() > 16_384 || text.contains('\0') {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "Invalid task text in context focus.",
        ));
    }
    Ok(())
}

pub(super) fn validate_plan_steps(value: &Value) -> Result<(), LocalAgentStoreError> {
    let steps = value.as_array().ok_or_else(|| {
        LocalAgentStoreError::new("session_event_invalid", "Plan steps must be an array.")
    })?;
    if steps.is_empty() {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "A plan requires at least one step.",
        ));
    }
    let mut step_ids = std::collections::HashSet::with_capacity(steps.len());
    for step in steps {
        exact_object(step, &["stepId", "title", "details"], &["verification"])?;
        let step_id = required_string(step, "stepId")?;
        validate_id("stepId", step_id)?;
        if !step_ids.insert(step_id) {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Duplicate plan stepId.",
            ));
        }
        validate_display_text(step, "title", 240)?;
        required_string(step, "details")?;
        if let Some(verification) = step.get("verification") {
            let items = verification.as_array().ok_or_else(|| {
                LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Plan verification must be an array.",
                )
            })?;
            if items
                .iter()
                .any(|item| item.as_str().is_none_or(|text| text.trim().is_empty()))
            {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Invalid plan verification.",
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn validate_plan_operations(value: &Value) -> Result<(), LocalAgentStoreError> {
    let operations = value.as_array().ok_or_else(|| {
        LocalAgentStoreError::new(
            "session_event_invalid",
            "Plan mutationManifest must be an array.",
        )
    })?;
    for operation in operations {
        let name = required_string(operation, "operation")?;
        if matches!(name, "bash" | "powershell") {
            exact_object(
                operation,
                &["workspaceId", "operation", "writablePaths"],
                &["command", "terminal"],
            )?;
            {
                let paths = operation
                    .get("writablePaths")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        LocalAgentStoreError::new(
                            "session_event_invalid",
                            "Shell plans must declare writablePaths.",
                        )
                    })?;
                for target in paths {
                    exact_object(target, &["path", "kind"], &[])?;
                    let path = required_string(target, "path")?;
                    if !valid_logical_path(path)
                        || path == "."
                        || !matches!(required_string(target, "kind")?, "file" | "directory")
                    {
                        return Err(LocalAgentStoreError::new(
                            "session_event_invalid",
                            "Shell write scope must refer to a file or directory in the workspace.",
                        ));
                    }
                }
            }
            let valid_command = operation.get("command").is_none_or(|value| {
                value.as_str().is_some_and(|command| {
                    !command.is_empty() && command.len() <= 16_384 && !command.contains('\0')
                })
            });
            if !valid_command {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Shell plan commands must be nonempty strings of at most 16384 bytes.",
                ));
            }
            if let Some(terminal) = operation.get("terminal") {
                exact_object(terminal, &["stdin"], &[])?;
                let stdin = terminal
                    .get("stdin")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        LocalAgentStoreError::new(
                            "session_event_invalid",
                            "Shell terminal.stdin must be a string.",
                        )
                    })?;
                if stdin.len() > 65_536 {
                    return Err(LocalAgentStoreError::new(
                        "session_event_invalid",
                        "Shell terminal.stdin exceeds 65536 bytes.",
                    ));
                }
            }
        } else if name == "fs.delete" {
            exact_object(
                operation,
                &["workspaceId", "operation", "target", "targetKind"],
                &[],
            )?;
            if !matches!(
                required_string(operation, "targetKind")?,
                "file" | "directoryTree"
            ) {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Invalid targetKind for fs.delete.",
                ));
            }
        } else {
            exact_object(
                operation,
                &["workspaceId", "operation", "target"],
                &["targetKind"],
            )?;
            if operation
                .get("targetKind")
                .is_some_and(|value| !matches!(value.as_str(), Some("file" | "directoryTree")))
            {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Write targetKind must be file or directoryTree.",
                ));
            }
            if !matches!(
                name,
                "fs.write" | "fs.edit" | "document.render" | "browser.capture"
            ) {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Unknown plan mutation operation.",
                ));
            }
        }
        validate_id("workspaceId", required_string(operation, "workspaceId")?)?;
        if !matches!(name, "bash" | "powershell") {
            let target = required_string(operation, "target")?;
            if target.trim() != target
                || target.starts_with('/')
                || target.contains('\\')
                || target.contains('\0')
                || target
                    .split('/')
                    .any(|segment| segment.is_empty() || matches!(segment, "." | ".."))
            {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Plan target must be a normalized workspace-relative path.",
                ));
            }
        }
    }
    Ok(())
}

pub(super) fn validate_plan_authorities(
    payload: &Value,
    session_id: &str,
    run_id: &str,
) -> Result<(), LocalAgentStoreError> {
    let plan_id = required_string(payload, "planId")?;
    let revision = required_positive_revision(payload, "revision")?;
    let decision_id = required_string(payload, "decisionId")?;
    let authorities = payload
        .get("authorities")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            LocalAgentStoreError::new(
                "session_event_invalid",
                "plan.confirmed authorities must be an array.",
            )
        })?;
    let mut workspace_ids = std::collections::HashSet::with_capacity(authorities.len());
    if payload["source"] == "sessionWorkdir" && !authorities.is_empty() {
        return Err(LocalAgentStoreError::new(
            "workdir_plan_authority_invalid",
            "SessionWorkdir uses existing directory permissions and cannot create a plan authority.",
        ));
    }
    for authority in authorities {
        exact_object(
            authority,
            &[
                "authorityId",
                "planId",
                "revision",
                "decisionId",
                "sessionId",
                "runId",
                "workspaceId",
                "coveredOperations",
            ],
            &[],
        )?;
        for field in [
            "authorityId",
            "planId",
            "decisionId",
            "sessionId",
            "runId",
            "workspaceId",
        ] {
            validate_id(field, required_string(authority, field)?)?;
        }
        required_positive_revision(authority, "revision")?;
        if payload["source"] == "parent" && authority["sessionId"] == session_id {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "A parent plan reference cannot grant new permissions to the child session.",
            ));
        }
        if payload["source"] != "parent"
            && (required_string(authority, "planId")? != plan_id
                || required_positive_revision(authority, "revision")? != revision
                || required_string(authority, "decisionId")? != decision_id
                || required_string(authority, "runId")? != run_id)
        {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Plan authority identity does not match the confirmation.",
            ));
        }
        let workspace_id = required_string(authority, "workspaceId")?;
        if !workspace_ids.insert(workspace_id) && payload["source"] != "parent" {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Only one plan authority per workspace is allowed.",
            ));
        }
        let operations = authority.get("coveredOperations").ok_or_else(|| {
            LocalAgentStoreError::new(
                "session_event_invalid",
                "Plan authority is missing coveredOperations.",
            )
        })?;
        validate_plan_operations(operations)?;
        if operations.as_array().is_some_and(|items| {
            items.iter().any(|operation| {
                operation.get("workspaceId").and_then(Value::as_str) != Some(workspace_id)
            })
        }) {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Plan authority cannot cover another workspace.",
            ));
        }
    }
    Ok(())
}

pub(super) fn validate_todo_items(value: &Value) -> Result<(), LocalAgentStoreError> {
    let items = value.as_array().ok_or_else(|| {
        LocalAgentStoreError::new("session_event_invalid", "Todo items must be an array.")
    })?;
    for item in items {
        exact_object(item, &["text", "status"], &[])?;
        if required_string(item, "text")?.trim().is_empty()
            || !matches!(
                required_string(item, "status")?,
                "pending" | "inProgress" | "completed" | "blocked"
            )
        {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Invalid todo text or status.",
            ));
        }
    }
    Ok(())
}
