mod activities;
mod agents;
mod commands;
mod context;
mod decisions;
mod messages;
mod plans;
mod projection_validation;
mod resources;
mod runs;

pub use activities::*;
pub use agents::*;
pub use commands::*;
pub use context::*;
pub use decisions::*;
pub use messages::*;
pub use plans::*;
pub use resources::*;
pub use runs::*;

use achbit_kernel_abi::{valid_media_type, valid_plugin_uri};
use serde::{Deserialize, Serialize};
#[cfg(test)]
use serde_json::json;
use serde_json::Value;
use std::collections::HashSet;

pub const CONVERSATION_COMMAND_VERSION: &str = "achbit.command.v3";
pub const SESSION_PROJECTION_VERSION: &str = "achbit.session-projection.v6";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationCatalog {
    pub projects: Vec<ConversationProject>,
    pub sessions: Vec<ConversationSessionSummary>,
    #[serde(default)]
    pub deletion_failures: Vec<SessionDeletionFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionDeletionFailure {
    pub session_id: String,
    pub title: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationProject {
    pub id: String,
    pub title: String,
    pub workspace_bindings: Vec<WorkspaceBindingDisplay>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationSessionSummary {
    pub id: String,
    pub title: String,
    pub project_id: Option<String>,
    pub profile_id: Option<String>,
    pub workspace_bindings: Vec<WorkspaceBindingDisplay>,
    pub created_at: String,
    pub updated_at: String,
}

impl ConversationCatalog {
    pub fn validate(&self) -> Result<(), String> {
        let mut ids = HashSet::new();
        if self.sessions.iter().any(|session| {
            session.id.trim().is_empty()
                || session.id.chars().any(char::is_whitespace)
                || !ids.insert(&session.id)
        }) {
            return Err("conversation catalog session identities are invalid".into());
        }
        if self.deletion_failures.iter().any(|failure| {
            failure.session_id.is_empty()
                || failure.session_id.trim() != failure.session_id
                || failure.title.trim().is_empty()
                || failure.message.trim().is_empty()
        }) {
            return Err("conversation catalog deletion failure is invalid".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CreateConversationSessionRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subagent_settings: Option<AgentSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipe: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_paths: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandReply {
    pub schema_version: String,
    pub command_id: String,
    pub session_id: String,
    pub status: String,
    pub revision: u64,
    pub error: Option<ConversationError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginCatalogProjection {
    pub revision: String,
    pub plugins: Vec<PluginCatalogItem>,
    #[serde(default)]
    pub setup_media_types: Vec<String>,
}

impl PluginCatalogProjection {
    pub fn validate(&self) -> Result<(), String> {
        if self.setup_media_types.iter().any(|m| !valid_media_type(m)) {
            return Err("invalid setup media type".to_string());
        }
        if self.revision.is_empty() {
            return Err("plugin catalog revision is invalid".to_string());
        }
        let mut uris = HashSet::new();
        if self.plugins.iter().any(|plugin| {
            let mut activation_media_types = HashSet::new();
            !valid_plugin_uri(&plugin.uri)
                || plugin.display_name.trim().is_empty()
                || plugin.short_description.trim().is_empty()
                || plugin.activation_media_types.iter().any(|media_type| {
                    !valid_media_type(media_type)
                        || !activation_media_types.insert(media_type.as_str())
                })
                || !uris.insert(plugin.uri.as_str())
        }) {
            return Err("plugin catalog entries are invalid".to_string());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginCatalogItem {
    pub management: Option<Value>,
    pub source: String,
    pub category: String,
    pub contribution_kind: String,
    pub discovery: String,
    pub reference: Option<Value>,
    pub uri: String,
    pub display_name: String,
    pub short_description: String,
    pub icon_ref: Option<String>,
    pub activation_media_types: Vec<String>,
    pub enabled: bool,
    pub available: bool,
    pub error: Option<ConversationError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginSelectionInput {
    pub selection_id: String,
    pub uri: String,
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CollaborationRole {
    Standard,
    Planner,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionProjection {
    pub mode: Option<String>,
    pub collaboration_role: Option<CollaborationRole>,
    #[serde(default)]
    pub recipe: Option<Value>,
    pub schema_version: String,
    pub session_id: String,
    pub revision: u64,
    pub display: SessionDisplayProjection,
    pub model_settings: Option<SessionModelSettings>,
    pub subagent_settings: Option<AgentSettings>,
    pub permission_overrides: Value,
    pub effective_permissions: Option<Value>,
    pub shell_authorizations: Vec<ShellAuthorizationProjection>,
    pub workspace_bindings: Vec<WorkspaceBindingDisplay>,
    pub session_directory_indexes: Vec<WorkspaceBindingDisplay>,
    pub timeline: Vec<SessionTimelineItem>,
    pub messages: Vec<ProjectionMessage>,
    pub queued_inputs: Vec<QueuedInputProjection>,
    pub narratives: Vec<NarrativeProjection>,
    pub assistant_draft: Option<AssistantDraftProjection>,
    pub interactions: Vec<InteractionProjection>,
    pub pending_interaction: Option<InteractionProjection>,
    pub pending_approval: Option<ApprovalProjection>,
    pub pending_approvals: Option<Vec<ApprovalProjection>>,
    pub plans: Vec<PlanProjection>,
    pub active_plan_ref: Option<PlanRef>,
    pub pending_plan: Option<PendingPlanProjection>,
    pub todo_list: Option<TodoListProjection>,
    pub context_usage: Option<ContextUsageProjection>,
    pub context_handoff: Option<ContextHandoffProjection>,
    pub context_compositions: Vec<ContextCompositionProjection>,
    pub token_usage: TokenUsageProjection,
    pub total_token_usage: TokenUsageProjection,
    pub token_usage_history: Vec<TokenUsageRoundProjection>,
    pub run: Option<RunProjection>,
    #[serde(default)]
    pub run_timings: Vec<RunTimingProjection>,
    pub activities: Vec<ActivityProjection>,
    #[serde(default)]
    pub file_change_rounds: Vec<FileChangeRound>,
    pub artifacts: Vec<ArtifactProjection>,
    pub deliverables: Vec<DeliverableProjection>,
    pub terminal_error: Option<ConversationError>,
    #[serde(default)]
    pub provider_attempts: Vec<ProviderAttemptProjection>,
    pub failure_snapshot: Option<RunFailureSnapshot>,
    pub agent_context: Option<AgentContext>,
    pub agent_tasks: Option<Vec<AgentTaskProjection>>,
    pub agent_children: Option<Vec<AgentChildProjection>>,
    pub pending_agent_decisions: Option<Vec<PendingAgentDecision>>,
}

impl SessionProjection {
    /// Terminal pickers select a child run, not each of its pending tool calls.
    pub fn pending_decision_children(&self) -> impl Iterator<Item = &PendingAgentDecision> {
        let mut seen = HashSet::new();
        self.pending_agent_decisions
            .iter()
            .flatten()
            .filter(move |item| seen.insert((&item.agent_session_id, &item.run_id)))
    }

    pub fn approval_recovery(&self) -> Option<ApprovalRecovery> {
        self.run.as_ref()?.approval_recovery
    }

    pub fn current_approvals(&self) -> impl Iterator<Item = &ApprovalProjection> {
        self.pending_approvals
            .as_deref()
            .unwrap_or(self.pending_approval.as_slice())
            .iter()
            .filter(|item| {
                self.run.as_ref().is_some_and(|run| {
                    run.run_id == item.run_id
                        && matches!(run.status.as_str(), "running" | "waiting")
                })
            })
    }

    pub fn human_approvals(&self) -> impl Iterator<Item = &ApprovalProjection> {
        self.current_approvals()
            .filter(|item| !item.is_model_reviewing(self.run.as_ref()))
    }

    pub fn file_changes_for_run(&self, run_id: &str) -> Vec<(&str, usize, &FileChangeProjection)> {
        self.file_change_rounds
            .iter()
            .filter(|round| round.run_id == run_id)
            .flat_map(|round| round.record_ids.iter())
            .flat_map(|record| {
                self.activities
                    .iter()
                    .filter_map(|activity| activity.tool.as_ref())
                    .filter(move |tool| tool.record_id.as_ref() == Some(record))
                    .flat_map(move |tool| {
                        tool.file_changes
                            .iter()
                            .enumerate()
                            .map(move |(index, change)| (record.as_str(), index, change))
                    })
            })
            .collect()
    }

    pub fn last_assistant_message(&self, after_message_count: usize) -> Option<&ProjectionMessage> {
        self.timeline.iter().rev().find_map(|item| match item {
            SessionTimelineItem::Message { message_id, .. } => self
                .messages
                .iter()
                .skip(after_message_count)
                .find(|message| message.role == "assistant" && message.message_id == *message_id),
            _ => None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum SessionTimelineItem {
    #[serde(rename = "message")]
    Message {
        #[serde(rename = "timelineId")]
        timeline_id: String,
        sequence: u64,
        #[serde(rename = "messageId")]
        message_id: String,
        #[serde(rename = "streamId")]
        stream_id: Option<String>,
        #[serde(rename = "outputIndex")]
        output_index: Option<u64>,
    },
    #[serde(rename = "narrative")]
    Narrative {
        #[serde(rename = "timelineId")]
        timeline_id: String,
        sequence: u64,
        #[serde(rename = "providerRequestId")]
        provider_request_id: String,
        #[serde(rename = "narrativeId")]
        narrative_id: String,
        #[serde(rename = "streamId")]
        stream_id: String,
        #[serde(rename = "outputIndex")]
        output_index: Option<u64>,
    },
    #[serde(rename = "plan")]
    Plan {
        #[serde(rename = "timelineId")]
        timeline_id: String,
        sequence: u64,
        #[serde(rename = "providerRequestId")]
        provider_request_id: String,
        #[serde(rename = "planId")]
        plan_id: String,
        revision: u64,
    },
    #[serde(rename = "toolGroup")]
    ToolGroup {
        #[serde(rename = "timelineId")]
        timeline_id: String,
        sequence: u64,
        #[serde(rename = "providerRequestId")]
        provider_request_id: Option<String>,
        #[serde(rename = "activityIds")]
        activity_ids: Vec<String>,
    },
}

impl SessionTimelineItem {
    pub fn timeline_id(&self) -> &str {
        match self {
            Self::Message { timeline_id, .. }
            | Self::Narrative { timeline_id, .. }
            | Self::Plan { timeline_id, .. }
            | Self::ToolGroup { timeline_id, .. } => timeline_id,
        }
    }

    pub fn sequence(&self) -> u64 {
        match self {
            Self::Message { sequence, .. }
            | Self::Narrative { sequence, .. }
            | Self::Plan { sequence, .. }
            | Self::ToolGroup { sequence, .. } => *sequence,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionDisplayProjection {
    pub creation_title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceBindingDisplay {
    pub workspace_id: String,
    pub display_name: String,
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod provider_diagnostic_tests;
