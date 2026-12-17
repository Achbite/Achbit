mod agents;
mod context;
mod lifecycle;
mod messages;
mod planning;
mod provider;
mod settings;
mod tools;

use super::*;

pub(super) fn validate_new_event(
    event: &Value,
    allow_creation: bool,
) -> Result<ValidatedNewEvent<'_>, LocalAgentStoreError> {
    let object = exact_object(
        event,
        &["type", "sessionId", "payload"],
        &["runId", "callId"],
    )?;
    let session_id = required_string(event, "sessionId")?;
    let event_type = required_string(event, "type")?;
    validate_id("sessionId", session_id)?;
    if !object.get("payload").is_some_and(Value::is_object) {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "Session event payload must be an object.",
        ));
    }
    let allowed = [
        "conversation.revised",
        "session.created",
        "session.model-settings.updated",
        "session.mode.updated",
        "session.collaboration.updated",
        "session.permissions.updated",
        "session.workspaces.updated",
        "session.directory-index.attached",
        "session.directory-index.detached",
        "input.accepted",
        "input.queued",
        "run.tools.prepared",
        "run.host.rebound",
        "run.started",
        "message.committed",
        "message.feedback.updated",
        "narrative.committed",
        "interaction.requested",
        "interaction.resolved",
        "plan.published",
        "plan.review.requested",
        "plan.reviewed",
        "plan.confirmed",
        "plan.revision.requested",
        "plan.superseded",
        "plan.cancelled",
        "plan.invalidated",
        "todo.updated",
        "artifacts.presented",
        "tool.requested",
        "tool.started",
        "approval.requested",
        "approval.resolved",
        "approval.revoked",
        "approval.reviewed",
        "tool.completed",
        "process.updated",
        "process.wait.changed",
        "tool.input-rejected",
        "tool.interrupted",
        "tool.not-executed",
        "session.subagent-settings.updated",
        "session.control.rejected",
        "session.plugins.requested",
        "session.plugins.preparing",
        "session.plugins.failed",
        "session.plugins.activated",
        "agent.task.created",
        "agent.task.started",
        "agent.task.completed",
        "agent.closed",
        "agent.capacity.settled",
        "agent.control.completed",
        "session.control.completed",
        "wake.scheduled",
        "wake.cancelled",
        "wake.triggered",
        "agent.message.received",
        "context.compaction.scheduled",
        "context.compaction.requested",
        "context.compacted",
        "context.composed",
        "provider.attempt.updated",
        "run.timing.updated",
        "run.failure.recorded",
        "provider.turn.settled",
        "context.updated",
        "run.waiting",
        "run.finishing",
        "run.runtime.released",
        "run.runtime.release_failed",
        "run.settled",
    ];
    if !allowed.contains(&event_type) || event_type == "session.created" && !allow_creation {
        return Err(LocalAgentStoreError::new(
            "session_event_type_invalid",
            format!("Unsupported session event: {event_type}"),
        ));
    }
    let needs_run = !matches!(
        event_type,
        "session.created"
            | "conversation.revised"
            | "session.model-settings.updated"
            | "session.mode.updated"
            | "session.collaboration.updated"
            | "session.subagent-settings.updated"
            | "session.permissions.updated"
            | "session.workspaces.updated"
            | "session.directory-index.attached"
            | "session.directory-index.detached"
            | "input.accepted"
            | "message.committed"
            | "message.feedback.updated"
            | "agent.closed"
            | "context.compaction.scheduled"
    );
    let needs_call = matches!(
        event_type,
        "interaction.requested"
            | "plan.published"
            | "plan.review.requested"
            | "plan.reviewed"
            | "plan.confirmed"
            | "plan.revision.requested"
            | "plan.cancelled"
            | "tool.requested"
            | "tool.started"
            | "approval.requested"
            | "approval.resolved"
            | "approval.reviewed"
            | "tool.completed"
            | "process.updated"
            | "tool.input-rejected"
            | "tool.interrupted"
            | "tool.not-executed"
            | "session.control.rejected"
            | "session.plugins.requested"
            | "session.plugins.preparing"
            | "session.plugins.failed"
            | "session.plugins.activated"
            | "artifacts.presented"
            | "agent.task.created"
            | "agent.capacity.settled"
            | "agent.control.completed"
            | "session.control.completed"
    );
    if needs_run {
        validate_id("runId", required_string(event, "runId")?)?;
    } else if let Some(run_id) = event.get("runId") {
        validate_id(
            "runId",
            run_id.as_str().ok_or_else(|| {
                LocalAgentStoreError::new("session_event_invalid", "Invalid runId.")
            })?,
        )?;
    }
    let progress_call = event_type == "todo.updated"
        && event
            .get("payload")
            .and_then(|payload| payload.get("providerCallId"))
            .is_some();
    if event_type == "todo.updated" && event.get("callId").is_some() != progress_call {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "Todo control calls require both callId and providerCallId.",
        ));
    }
    if needs_call || progress_call {
        validate_id("callId", required_string(event, "callId")?)?;
    }
    if matches!(
        event_type,
        "interaction.requested"
            | "plan.published"
            | "tool.requested"
            | "session.control.rejected"
            | "session.plugins.requested"
            | "session.plugins.activated"
            | "artifacts.presented"
            | "agent.control.completed"
            | "session.control.completed"
    ) || progress_call
    {
        let payload = event.get("payload").expect("validated payload");
        let provider_call_id = required_string(payload, "providerCallId")?;
        validate_id("providerCallId", provider_call_id)?;
        let logical_call_id = required_string(event, "callId")?;
        if provider_call_id == logical_call_id {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Session LogicalCallId cannot reuse providerCallId.",
            ));
        }
        if event_type == "interaction.requested" {
            let interaction_id = required_string(payload, "interactionId")?;
            validate_id("interactionId", interaction_id)?;
            if interaction_id == logical_call_id || interaction_id == provider_call_id {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "InteractionId, LogicalCallId and providerCallId must be distinct.",
                ));
            }
        }
        if event_type == "plan.published" {
            let plan_id = required_string(payload, "planId")?;
            validate_id("planId", plan_id)?;
            if plan_id == logical_call_id || plan_id == provider_call_id {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "PlanId, LogicalCallId and providerCallId must be distinct.",
                ));
            }
        }
    }
    let payload = &event["payload"];
    match event_type {
        "agent.task.created" => agents::agent_task_created(payload)?,
        "agent.task.started" => {
            exact_object(payload, &["taskId", "childRunId"], &[])?;
            for field in ["taskId", "childRunId"] {
                validate_id(field, required_string(payload, field)?)?;
            }
        }
        "agent.task.completed" => agents::agent_task_completed(payload)?,
        "agent.closed" => {
            exact_object(payload, &["agentSessionId"], &[])?;
            validate_id(
                "agentSessionId",
                required_string(payload, "agentSessionId")?,
            )?;
        }
        "agent.capacity.settled" => agents::agent_capacity_settled(payload)?,
        "agent.control.completed" | "session.control.completed" => {
            agents::control_completion(payload)?
        }
        "agent.message.received" => agents::agent_message_received(payload)?,
        "wake.scheduled" | "wake.cancelled" | "wake.triggered" => {
            agents::wake_change(payload, event_type)?
        }
        "session.created" => settings::session_created(payload, session_id)?,
        "provider.attempt.updated" => provider::provider_attempt_updated(payload)?,
        "run.timing.updated" => {
            validate_session_timing(payload, true)?;
        }
        "run.failure.recorded" => lifecycle::run_failure_recorded(payload)?,
        "process.wait.changed" => lifecycle::process_wait_changed(payload)?,
        "process.updated" => lifecycle::process_updated(event)?,
        "tool.started" => tools::tool_started(payload)?,
        "tool.not-executed" => tools::tool_not_executed(payload)?,
        "session.subagent-settings.updated" => {
            exact_object(payload, &["commandId", "settings"], &[])?;
            validate_id("commandId", required_string(payload, "commandId")?)?;
            validate_subagent_settings(&payload["settings"])?;
        }
        "tool.interrupted" => {
            exact_object(payload, &["attemptId", "error"], &[])?;
            validate_id("attemptId", required_string(payload, "attemptId")?)?;
            validate_local_agent_error(&payload["error"])?;
            required_string(&payload["error"], "code")?;
            required_string(&payload["error"], "message")?;
        }
        "conversation.revised" => messages::conversation_revised(payload)?,
        "session.collaboration.updated" => {
            exact_object(payload, &["commandId", "role"], &[])?;
            validate_id("commandId", required_string(payload, "commandId")?)?;
            validate_collaboration_role(&payload["role"])?;
        }
        "session.mode.updated" => {
            exact_object(payload, &["commandId", "mode"], &[])?;
            validate_id("commandId", required_string(payload, "commandId")?)?;
            validate_session_mode(&payload["mode"])?;
        }
        "session.model-settings.updated" => {
            exact_object(payload, &["commandId", "settings"], &[])?;
            validate_id("commandId", required_string(payload, "commandId")?)?;
            validate_model_settings(&payload["settings"])?;
        }
        "tool.input-rejected" => tools::tool_input_rejected(event)?,
        "input.accepted" | "input.queued" => messages::input_message(payload, event_type)?,
        "session.workspaces.updated" => settings::session_workspaces_updated(payload)?,
        "session.directory-index.attached" => settings::session_directory_index_attached(payload)?,
        "session.directory-index.detached" => {
            validate_id("commandId", required_string(payload, "commandId")?)?;
            validate_id("workspaceId", required_string(payload, "workspaceId")?)?;
        }
        "run.tools.prepared" | "run.host.rebound" => lifecycle::runtime_view(payload, event_type)?,
        "run.started" => lifecycle::run_started(payload)?,
        "message.committed" => messages::message_committed(event)?,
        "narrative.committed" => messages::narrative_committed(payload)?,
        "message.feedback.updated" => {
            exact_object(payload, &["commandId", "messageId", "feedback"], &[])?;
            validate_id("commandId", required_string(payload, "commandId")?)?;
            validate_id("messageId", required_string(payload, "messageId")?)?;
            validate_feedback(payload.get("feedback").expect("validated feedback"))?;
        }
        "plan.review.requested" | "plan.reviewed" => planning::plan_review(payload, event_type)?,
        "plan.published" => planning::plan_published(payload)?,
        "session.permissions.updated" => {
            exact_object(payload, &["commandId", "patches"], &[])?;
            validate_id("commandId", required_string(payload, "commandId")?)?;
            validate_permission_patches(&payload["patches"])?;
        }
        "approval.revoked" => {
            exact_object(payload, &["commandId", "authorityId"], &[])?;
            validate_id("commandId", required_string(payload, "commandId")?)?;
            validate_id("authorityId", required_string(payload, "authorityId")?)?;
        }
        "approval.reviewed" => planning::approval_reviewed(payload)?,
        "plan.confirmed" => planning::plan_confirmed(event, session_id)?,
        "plan.revision.requested" => {
            exact_object(payload, &["planId", "revision", "commandId", "text"], &[])?;
            validate_id("planId", required_string(payload, "planId")?)?;
            required_positive_revision(payload, "revision")?;
            validate_id("commandId", required_string(payload, "commandId")?)?;
            required_string(payload, "text")?;
        }
        "plan.superseded" => planning::plan_superseded(payload)?,
        "plan.cancelled" => {
            exact_object(payload, &["planId", "revision", "commandId"], &[])?;
            validate_id("planId", required_string(payload, "planId")?)?;
            required_positive_revision(payload, "revision")?;
            validate_id("commandId", required_string(payload, "commandId")?)?;
        }
        "plan.invalidated" => planning::plan_invalidated(payload)?,
        "todo.updated" => {
            exact_object(payload, &["revision", "items"], &["providerCallId"])?;
            required_positive_revision(payload, "revision")?;
            validate_todo_items(payload.get("items").expect("validated todo items"))?;
        }
        "session.plugins.requested" | "session.plugins.activated" => {
            settings::plugin_change(payload, event_type)?
        }
        "session.plugins.preparing" => {
            exact_object(&event["payload"], &[], &[])?;
        }
        "session.plugins.failed" => settings::session_plugins_failed(payload)?,
        "artifacts.presented" => messages::artifacts_presented(payload)?,
        "session.control.rejected" => settings::session_control_rejected(payload)?,
        "context.compaction.scheduled" => context::context_compaction_scheduled(event)?,
        "context.compaction.requested" => context::context_compaction_requested(event)?,
        "context.compacted" => context::context_compacted(event)?,
        "context.composed" => context::context_composed(payload)?,
        "provider.turn.settled" => provider::provider_turn_settled(event)?,
        "context.updated" => context::context_updated(payload)?,
        "run.finishing" | "run.settled" => {
            validate_run_settlement(event.get("payload").expect("validated payload"))?;
        }
        "run.runtime.released" => lifecycle::run_runtime_released(payload)?,
        "run.runtime.release_failed" => lifecycle::run_runtime_release_failed(payload)?,
        _ => {}
    }
    Ok(ValidatedNewEvent(event))
}
