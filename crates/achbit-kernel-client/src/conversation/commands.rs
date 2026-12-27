use super::{
    ApprovalProjection, FilesystemReference, InteractionProjection, PendingPlanProjection,
    PluginSelectionInput, WorkspaceBindingDisplay, CONVERSATION_COMMAND_VERSION,
};
use serde_json::{json, Value};

pub fn message_command(session_id: &str, command_id: &str, text: &str) -> Value {
    message_command_with_profile(session_id, command_id, text, None)
}

pub fn directory_index_attach_command(
    session_id: &str,
    command_id: &str,
    binding: &WorkspaceBindingDisplay,
) -> Value {
    json!({
        "schemaVersion": CONVERSATION_COMMAND_VERSION,
        "type": "session.directory-index.attach",
        "commandId": command_id,
        "sessionId": session_id,
        "workspaceBinding": binding,
    })
}

pub fn directory_index_detach_command(
    session_id: &str,
    command_id: &str,
    workspace_id: &str,
) -> Value {
    json!({
        "schemaVersion": CONVERSATION_COMMAND_VERSION,
        "type": "session.directory-index.detach",
        "commandId": command_id,
        "sessionId": session_id,
        "workspaceId": workspace_id,
    })
}

pub fn message_command_with_profile(
    session_id: &str,
    command_id: &str,
    text: &str,
    profile_id: Option<&str>,
) -> Value {
    let mut command = json!({
        "schemaVersion": CONVERSATION_COMMAND_VERSION,
        "type": "message.submit",
        "commandId": command_id,
        "sessionId": session_id,
        "text": text,
    });
    if let Some(profile_id) = profile_id {
        command["profileId"] = json!(profile_id);
    }
    command
}

pub fn message_command_with_profile_and_plugins(
    session_id: &str,
    command_id: &str,
    text: &str,
    profile_id: Option<&str>,
    filesystem_references: &[FilesystemReference],
    plugin_selections: &[PluginSelectionInput],
) -> Value {
    let command = message_command_with_profile(session_id, command_id, text, profile_id);
    attach_message_inputs(command, filesystem_references, plugin_selections)
}

pub fn focus_command(
    session_id: &str,
    command_id: &str,
    task: &str,
    profile_id: Option<&str>,
    filesystem_references: &[FilesystemReference],
    plugin_selections: &[PluginSelectionInput],
) -> Value {
    let mut command = json!({
        "schemaVersion": CONVERSATION_COMMAND_VERSION,
        "type": "context.focus",
        "commandId": command_id,
        "sessionId": session_id,
        "task": task,
    });
    if let Some(profile_id) = profile_id {
        command["profileId"] = json!(profile_id);
    }
    attach_message_inputs(command, filesystem_references, plugin_selections)
}

fn attach_message_inputs(
    mut command: Value,
    filesystem_references: &[FilesystemReference],
    plugin_selections: &[PluginSelectionInput],
) -> Value {
    if !filesystem_references.is_empty() {
        command["filesystemReferences"] = json!(filesystem_references);
    }
    if !plugin_selections.is_empty() {
        command["pluginSelections"] = json!(plugin_selections);
    }
    command
}

pub fn cancel_command(session_id: &str, command_id: &str, run_id: &str) -> Value {
    run_command(session_id, command_id, run_id, "run.cancel")
}

pub fn reassess_command(session_id: &str, command_id: &str, run_id: &str) -> Value {
    run_command(session_id, command_id, run_id, "run.reassess")
}

fn run_command(session_id: &str, command_id: &str, run_id: &str, kind: &str) -> Value {
    json!({
        "schemaVersion": CONVERSATION_COMMAND_VERSION,
        "type": kind,
        "commandId": command_id,
        "sessionId": session_id,
        "runId": run_id,
    })
}

pub fn interaction_response_command(
    session_id: &str,
    command_id: &str,
    interaction: &InteractionProjection,
    response: &str,
) -> Value {
    json!({
        "schemaVersion": CONVERSATION_COMMAND_VERSION,
        "type": "interaction.respond",
        "commandId": command_id,
        "sessionId": session_id,
        "runId": interaction.run_id,
        "interactionId": interaction.interaction_id,
        "response": response,
    })
}

/// Shells display only scopes offered by the shared Kernel preview.
pub const AUTHORIZATION_OPTIONS: &[(&str, &str)] = &[
    ("runCommand", "allow-run"),
    ("sessionCommand", "allow-session"),
    ("runHostShell", "allow-host-run"),
    ("sessionHostShell", "allow-host-session"),
    ("runNetwork", "allow-network-run"),
    ("sessionNetwork", "allow-network-session"),
    ("runContainer", "allow-container-run"),
    ("sessionContainer", "allow-container-session"),
    ("runFiles", "allow-files-run"),
    ("sessionFiles", "allow-files-session"),
];

pub fn approval_scope_for_input(decision: &str) -> Option<&'static str> {
    AUTHORIZATION_OPTIONS
        .iter()
        .find(|(_, input)| *input == decision)
        .map(|(scope, _)| *scope)
}

pub fn approval_response_command(
    session_id: &str,
    command_id: &str,
    approval: &ApprovalProjection,
    decision: &str,
) -> Value {
    let mut command = json!({
        "schemaVersion": CONVERSATION_COMMAND_VERSION,
        "type": "approval.respond",
        "commandId": command_id,
        "sessionId": session_id,
        "runId": approval.run_id,
        "callId": approval.call_id,
        "approvalId": approval.approval_id,
        "decision": if approval_scope_for_input(decision).is_some() { "allow" } else { decision },
    });
    if let Some(scope) = approval_scope_for_input(decision) {
        command["authorizationScope"] = json!(scope);
    }
    command
}

pub fn plan_confirm_command(
    session_id: &str,
    command_id: &str,
    plan: &PendingPlanProjection,
) -> Value {
    plan_response_command(session_id, command_id, plan, json!({ "kind": "confirm" }))
}

pub fn plan_revision_command(
    session_id: &str,
    command_id: &str,
    plan: &PendingPlanProjection,
    text: &str,
) -> Value {
    plan_response_command(
        session_id,
        command_id,
        plan,
        json!({
            "kind": "requestRevision",
            "text": text,
        }),
    )
}

pub fn plan_cancel_command(
    session_id: &str,
    command_id: &str,
    plan: &PendingPlanProjection,
) -> Value {
    plan_response_command(session_id, command_id, plan, json!({ "kind": "cancel" }))
}

fn plan_response_command(
    session_id: &str,
    command_id: &str,
    plan: &PendingPlanProjection,
    response: Value,
) -> Value {
    json!({
        "schemaVersion": CONVERSATION_COMMAND_VERSION,
        "type": "plan.respond",
        "commandId": command_id,
        "sessionId": session_id,
        "runId": plan.run_id,
        "planId": plan.plan_id,
        "revision": plan.revision,
        "response": response,
    })
}
