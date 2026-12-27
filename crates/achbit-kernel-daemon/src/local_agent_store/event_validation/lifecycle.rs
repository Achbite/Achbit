use super::*;

pub(super) fn run_failure_recorded(payload: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(
        payload,
        &[
            "revision",
            "phase",
            "error",
            "providerAttemptIds",
            "toolRecordIds",
            "pendingCallIds",
            "queuedMessageIds",
            "planRef",
        ],
        &["providerRequestId", "lastMessageId"],
    )?;
    if !payload["revision"].is_u64() {
        return Err(LocalAgentStoreError::new(
            "failure_snapshot_invalid",
            "Invalid failure snapshot revision.",
        ));
    }
    required_string(payload, "phase")?;
    validate_local_agent_error(&payload["error"])?;
    for field in [
        "providerAttemptIds",
        "toolRecordIds",
        "pendingCallIds",
        "queuedMessageIds",
    ] {
        validate_unique_ids(payload, field)?;
    }
    for field in ["providerRequestId", "lastMessageId"] {
        if payload.get(field).is_some() {
            validate_id(field, required_string(payload, field)?)?;
        }
    }
    if !payload["planRef"].is_null() {
        exact_object(&payload["planRef"], &["planId", "revision"], &[])?;
        validate_id("planId", required_string(&payload["planRef"], "planId")?)?;
        if !payload["planRef"]["revision"]
            .as_u64()
            .is_some_and(|n| n > 0)
        {
            return Err(LocalAgentStoreError::new(
                "failure_snapshot_invalid",
                "Invalid plan revision.",
            ));
        }
    }

    Ok(())
}

pub(super) fn process_wait_changed(payload: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(
        payload,
        &[
            "waitId",
            "phase",
            "jobIds",
            "startedAt",
            "reviewAt",
            "reviewed",
            "afterSequence",
        ],
        &[],
    )?;
    validate_id("waitId", required_string(payload, "waitId")?)?;
    validate_unique_ids(payload, "jobIds")?;
    if !matches!(
        payload["phase"].as_str(),
        Some("waiting" | "review" | "resumed" | "released")
    ) || payload["reviewed"].as_bool().is_none()
        || payload["startedAt"].as_u64().is_none()
        || payload["reviewAt"].as_u64().is_none()
        || payload["afterSequence"].as_u64().is_none()
    {
        return Err(LocalAgentStoreError::new(
            "process_wait_invalid",
            "Invalid dependency wait state.",
        ));
    }

    Ok(())
}

pub(super) fn process_updated(event: &Value) -> Result<(), LocalAgentStoreError> {
    let job = &event["payload"]["job"];
    if !job.is_object()
        || job["sessionId"] != event["sessionId"]
        || job["runId"] != event["runId"]
        || job["callId"] != event["callId"]
        || job["revision"].as_u64().is_none_or(|v| v == 0)
        || !matches!(
            job["status"].as_str(),
            Some("active" | "completed" | "failed" | "cancelled")
        )
    {
        return Err(LocalAgentStoreError::new(
            "managed_process_snapshot_invalid",
            "Managed process identity or status is invalid.",
        ));
    }
    validate_id("jobId", required_string(job, "jobId")?)?;

    Ok(())
}

pub(super) fn runtime_view(payload: &Value, event_type: &str) -> Result<(), LocalAgentStoreError> {
    if event_type == "run.host.rebound" {
        exact_object(
            payload,
            &["commandId", "previousBinding", "hostBinding", "toolView"],
            &[],
        )?;
        validate_id("commandId", required_string(payload, "commandId")?)?;
        for name in ["previousBinding", "hostBinding"] {
            let binding = &payload[name];
            exact_object(binding, &["hostInstanceId", "windowLabel"], &[])?;
            validate_id(
                "hostInstanceId",
                required_string(binding, "hostInstanceId")?,
            )?;
            validate_id("windowLabel", required_string(binding, "windowLabel")?)?;
        }
    } else {
        exact_object(payload, &["toolView"], &[])?;
    }
    exact_object(
        &payload["toolView"],
        &[
            "extensionGenerationRef",
            "kernelCatalogSnapshotRef",
            "instructions",
            "tools",
            "toolPromptContributions",
            "providerToolAliases",
            "selectedPlugins",
        ],
        &["skillReferences"],
    )?;
    validate_skill_references(&payload["toolView"])?;

    Ok(())
}

pub(super) fn run_started(payload: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(
        payload,
        &["inputMessageId", "workspaceBindings", "runtimeSnapshot"],
        &["contextStart", "continuation", "reassessedRunId"],
    )?;
    if payload.get("reassessedRunId").is_some() {
        validate_id(
            "reassessedRunId",
            required_string(payload, "reassessedRunId")?,
        )?;
        if payload.get("continuation").is_some() || payload.get("contextStart").is_some() {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Reassessment requires the original context and cannot also retry a Provider request.",
            ));
        }
    }
    if let Some(source) = payload.get("continuation") {
        exact_object(source, &["runId", "providerRequestId", "retryAt"], &[])?;
        for key in ["runId", "providerRequestId"] {
            validate_id(key, required_string(source, key)?)?;
        }
        if required_u64(source, "retryAt")? > 8_640_000_000_000_000 {
            return Err(LocalAgentStoreError::new(
                "provider_retry_time_invalid",
                "Invalid model wait duration.",
            ));
        }
    }
    if let Some(start) = payload.get("contextStart") {
        exact_object(start, &["historyThroughSequence", "previousProfileId"], &[])?;
        if required_u64(start, "historyThroughSequence")? == 0 {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "History cutoff must be a positive integer.",
            ));
        }
        validate_id(
            "previousProfileId",
            required_string(start, "previousProfileId")?,
        )?;
    }
    validate_id(
        "inputMessageId",
        required_string(payload, "inputMessageId")?,
    )?;
    validate_workspace_bindings(payload.get("workspaceBindings").ok_or_else(|| {
        LocalAgentStoreError::new(
            "session_event_invalid",
            "run.started lacks workspaceBindings.",
        )
    })?)?;
    validate_run_runtime_snapshot(
        payload
            .get("runtimeSnapshot")
            .expect("validated runtime snapshot"),
    )?;

    Ok(())
}

pub(super) fn run_runtime_released(payload: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(
        payload,
        &[
            "runRuntimeSnapshotRef",
            "extensionGenerationRef",
            "kernelCatalogSnapshotRef",
            "providerRuntimeRef",
            "pluginInstanceRefs",
            "alreadyReleased",
        ],
        &["recoveredAfterRestart"],
    )?;
    for field in [
        "runRuntimeSnapshotRef",
        "extensionGenerationRef",
        "kernelCatalogSnapshotRef",
        "providerRuntimeRef",
    ] {
        validate_runtime_identity(field, required_string(payload, field)?)?;
    }
    validate_unique_ids(payload, "pluginInstanceRefs")?;
    if payload
        .get("recoveredAfterRestart")
        .is_some_and(|value| value != &json!(true))
    {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "recoveredAfterRestart must be true when present.",
        ));
    }
    if !payload
        .get("alreadyReleased")
        .is_some_and(Value::is_boolean)
    {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "run.runtime.released alreadyReleased must be a boolean.",
        ));
    }

    Ok(())
}

pub(super) fn run_runtime_release_failed(payload: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(
        payload,
        &[
            "runRuntimeSnapshotRef",
            "extensionGenerationRef",
            "kernelCatalogSnapshotRef",
            "providerRuntimeRef",
            "error",
        ],
        &[],
    )?;
    for field in [
        "runRuntimeSnapshotRef",
        "extensionGenerationRef",
        "kernelCatalogSnapshotRef",
        "providerRuntimeRef",
    ] {
        validate_runtime_identity(field, required_string(payload, field)?)?;
    }
    validate_local_agent_error(payload.get("error").expect("validated error"))?;

    Ok(())
}
