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
            format!("{field} 不是有效的可显示文本。"),
        ));
    }
    Ok(())
}

pub(super) fn validate_focus_text(text: &str) -> Result<(), LocalAgentStoreError> {
    if text.trim() != text || text.chars().count() > 16_384 || text.contains('\0') {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "context focus 不是有效任务文本。",
        ));
    }
    Ok(())
}

pub(super) fn validate_plan_steps(value: &Value) -> Result<(), LocalAgentStoreError> {
    let steps = value.as_array().ok_or_else(|| {
        LocalAgentStoreError::new("session_event_invalid", "Plan steps 必须是数组。")
    })?;
    if steps.is_empty() {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "Plan 必须包含至少一个阶段。",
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
                "Plan stepId 不能重复。",
            ));
        }
        validate_display_text(step, "title", 240)?;
        required_string(step, "details")?;
        if let Some(verification) = step.get("verification") {
            let items = verification.as_array().ok_or_else(|| {
                LocalAgentStoreError::new("session_event_invalid", "Plan verification 必须是数组。")
            })?;
            if items
                .iter()
                .any(|item| item.as_str().is_none_or(|text| text.trim().is_empty()))
            {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Plan verification 无效。",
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
            "Plan mutationManifest 必须是数组。",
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
                            "Shell Plan 必须声明 writablePaths。",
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
                            "Bash 可写范围必须是工作区内的文件或目录。",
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
                    "Shell Plan command 必须是非空字符串且不超过 16384 bytes。",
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
                            "bash Plan operation terminal.stdin 必须是字符串。",
                        )
                    })?;
                if stdin.len() > 65_536 {
                    return Err(LocalAgentStoreError::new(
                        "session_event_invalid",
                        "bash Plan operation terminal.stdin 超过 65536 bytes。",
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
                    "fs.delete Plan operation 的 targetKind 无效。",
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
                    "文件写入范围的 targetKind 必须是 file 或 directoryTree。",
                ));
            }
            if !matches!(
                name,
                "fs.write" | "fs.edit" | "document.render" | "browser.capture"
            ) {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "Plan operation 不属于闭合 mutation 集合。",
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
                    "Plan target 必须是 normalized workspace-relative path。",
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
                "plan.confirmed authorities 必须是数组。",
            )
        })?;
    let mut workspace_ids = std::collections::HashSet::with_capacity(authorities.len());
    if payload["source"] == "sessionWorkdir" && !authorities.is_empty() {
        return Err(LocalAgentStoreError::new(
            "workdir_plan_authority_invalid",
            "SessionWorkdir 准入使用既有目录权限，不能生成 Plan authority。",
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
                "父 Plan 引用不能生成当前子会话的新授权。",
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
                "Plan authority identity 与 confirmation 不一致。",
            ));
        }
        let workspace_id = required_string(authority, "workspaceId")?;
        if !workspace_ids.insert(workspace_id) && payload["source"] != "parent" {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "每个 workspace 只能有一个 Plan authority。",
            ));
        }
        let operations = authority.get("coveredOperations").ok_or_else(|| {
            LocalAgentStoreError::new(
                "session_event_invalid",
                "Plan authority 缺少 coveredOperations。",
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
                "Plan authority 只能覆盖自己的 workspace。",
            ));
        }
    }
    Ok(())
}

pub(super) fn validate_todo_items(value: &Value) -> Result<(), LocalAgentStoreError> {
    let items = value.as_array().ok_or_else(|| {
        LocalAgentStoreError::new("session_event_invalid", "Todo items 必须是数组。")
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
                "Todo text 或 status 无效。",
            ));
        }
    }
    Ok(())
}
