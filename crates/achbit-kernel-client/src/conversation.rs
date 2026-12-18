mod projection_validation;
use achbit_kernel_abi::{valid_logical_path, valid_media_type, valid_plugin_uri};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;

pub const CONVERSATION_COMMAND_VERSION: &str = "achbit.command.v3";
pub const SESSION_PROJECTION_VERSION: &str = "achbit.session-projection.v6";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationCatalog {
    pub projects: Vec<ConversationProject>,
    pub sessions: Vec<ConversationSessionSummary>,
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

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentSettings {
    pub enabled: bool,
    pub profile_id: String,
    pub reasoning_effort: String,
    pub max_concurrent: u64,
    pub max_calls_per_run: u64,
    pub max_members_per_session: u64,
    pub allow_member_analysis: bool,
    pub allow_full_configuration: bool,
    pub presets: String,
}

impl AgentSettings {
    pub fn validate(&self) -> Result<(), String> {
        if self.profile_id.trim() != self.profile_id
            || self.profile_id.chars().any(char::is_control)
            || !matches!(
                self.reasoning_effort.as_str(),
                "" | "low" | "medium" | "high" | "xhigh" | "max"
            )
            || [
                self.max_concurrent,
                self.max_calls_per_run,
                self.max_members_per_session,
            ]
            .iter()
            .any(|value| *value == 0 || *value > 9_007_199_254_740_991)
            || !serde_json::from_str::<Value>(&self.presets).is_ok_and(|value| value.is_array())
        {
            return Err("subagent settings are invalid".into());
        }
        Ok(())
    }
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
#[serde(rename_all = "camelCase")]
pub struct ConversationError {
    pub code: String,
    pub message: String,
    pub diagnostics: Option<ErrorDiagnostics>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ErrorDiagnostics {
    pub source: String,
    pub phase: String,
    pub category: String,
    pub retryable: bool,
    pub causes: Vec<DiagnosticCause>,
    pub is_connect: Option<bool>,
    pub is_timeout: Option<bool>,
    pub is_body: Option<bool>,
    pub stop_reason: Option<String>,
    pub archive_path: Option<String>,
    pub provider_error: Option<ProviderErrorDetails>,
    #[serde(default)]
    pub secondary: Vec<DiagnosticSecondary>,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderErrorDetails {
    pub code: Option<String>,
    pub r#type: Option<String>,
    pub status: Option<String>,
    pub http_status: Option<u16>,
    pub retry_directive: Option<String>,
    pub retry_at: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiagnosticCause {
    pub message: String,
    pub kind: Option<String>,
    pub os_code: Option<i64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiagnosticSecondary {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderAttemptProjection {
    pub provider_request_id: String,
    pub provider_attempt_id: String,
    pub attempt: u8,
    pub purpose: String,
    pub phase: String,
    pub run_id: String,
    pub updated_at: String,
    pub error: Option<ConversationError>,
    pub retry_at: Option<String>,
    pub timing: Option<ProviderAttemptTiming>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderAttemptTiming {
    pub clock_domain: String,
    pub started_at: String,
    pub completed_at: Option<String>,
    pub duration_ms: Option<f64>,
    pub text_segments: Option<Vec<ProviderTextSegmentTiming>>,
    pub first_content_at: Option<String>,
    pub first_content_ms: Option<f64>,
    pub first_content_kind: Option<String>,
    pub first_text_at: Option<String>,
    pub first_text_ms: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderTextSegmentTiming {
    pub output_item_id: String,
    pub output_index: Option<u64>,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub duration_ms: Option<f64>,
    pub characters: u64,
    pub outcome: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunTimingProjection {
    pub run_id: String,
    pub clock_domain: String,
    pub accepted_at: String,
    pub started_at: Option<String>,
    pub first_response_at: Option<String>,
    pub first_response_kind: Option<String>,
    pub first_response_ms: Option<f64>,
    pub first_text_at: Option<String>,
    pub first_text_ms: Option<f64>,
    pub settled_at: Option<String>,
    pub total_ms: Option<f64>,
    pub response_elapsed_ms: Option<f64>,
    pub coverage: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunFailureSnapshot {
    pub revision: u64,
    pub phase: String,
    pub error: ConversationError,
    pub provider_request_id: Option<String>,
    pub provider_attempt_ids: Vec<String>,
    pub last_message_id: Option<String>,
    pub tool_record_ids: Vec<String>,
    pub pending_call_ids: Vec<String>,
    pub queued_message_ids: Vec<String>,
    pub plan_ref: Option<PlanRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginCatalogProjection {
    pub revision: String,
    pub plugins: Vec<PluginCatalogItem>,
}

impl PluginCatalogProjection {
    pub fn validate(&self) -> Result<(), String> {
        if self.revision.is_empty() {
            return Err("plugin catalog revision is invalid".to_string());
        }
        let mut uris = HashSet::new();
        let mut activation_media_types = HashSet::new();
        if self.plugins.iter().any(|plugin| {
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

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContextHandoffProjection {
    pub run_id: String,
    pub history_through_sequence: u64,
    pub previous_profile_id: String,
    pub profile_id: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingAgentDecision {
    pub agent_session_id: String,
    pub display_name: String,
    pub run_id: String,
    pub plan: Option<PlanRef>,
    pub interaction_ids: Vec<String>,
    pub approval: Option<PendingAgentApproval>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingAgentApproval {
    pub approval_id: String,
    pub call_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentCapabilities {
    pub messaging: AgentMessaging,
    pub continuation: bool,
    pub delegation: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum AgentMessaging {
    Enabled(bool),
    Scope(AgentMessagingScope),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentMessagingScope {
    Parent,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentContext {
    pub peer_group: Option<String>,
    pub helpers: Option<Vec<Value>>,
    pub capabilities: AgentCapabilities,
    pub configuration: Option<AgentConfiguration>,
    pub model: Option<AgentModelConfiguration>,
    pub owner_session_id: String,
    pub parent_session_id: String,
    pub parent_run_id: String,
    pub parent_call_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentContributionSelection {
    pub id: String,
    pub parameters: Option<serde_json::Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentConfiguration {
    pub context: AgentContributionSelection,
    pub compaction: AgentContributionSelection,
    pub controls: AgentContributionSelection,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentModelConfiguration {
    pub profile_id: String,
    pub model: String,
    pub reasoning_effort: Option<String>,
    pub thinking: Option<String>,
    pub parameters: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentTaskDelivery {
    Wait,
    Async,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentTaskOutcome {
    Completed,
    Failed,
    Cancelled,
    Indeterminate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentTaskStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
    Indeterminate,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentTaskResult {
    pub outcome: AgentTaskOutcome,
    pub content: Option<String>,
    pub error: Option<ConversationError>,
    pub final_message_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentTaskProjection {
    pub helper_id: Option<String>,
    pub task_id: String,
    pub agent_session_id: String,
    pub capabilities: AgentCapabilities,
    pub display_name: String,
    pub text: String,
    pub delivery: AgentTaskDelivery,
    pub parent_run_id: String,
    pub child_run_id: Option<String>,
    pub status: AgentTaskStatus,
    pub result: Option<AgentTaskResult>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentChildProjection {
    pub agent_session_id: String,
    pub display_name: String,
    pub capabilities: AgentCapabilities,
    pub closed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueuedInputProjection {
    pub interaction_id: Option<String>,
    pub guidance_references: Option<Vec<GuidanceReference>>,
    pub command_id: String,
    pub message_id: String,
    pub run_id: String,
    pub text: String,
    pub filesystem_references: Vec<FilesystemReference>,
    pub plugin_selections: Vec<PluginSelectionInput>,
    pub sequence: u64,
    pub created_at: String,
    pub status: String,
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

fn invalid_context_composition_shape(receipt: &ContextCompositionProjection) -> bool {
    (receipt.output_audience.is_some() && receipt.purpose != "agent")
        || invalid_context_messages(&receipt.messages)
        || invalid_context_items(&receipt.workspace_bindings)
        || invalid_context_tools(&receipt.tools)
        || invalid_context_partitions(&receipt.partitions)
}

fn invalid_context_partitions(partitions: &[ContextCompositionPartitionProjection]) -> bool {
    const ORDER: [&str; 7] = [
        "instructions",
        "sessionControls",
        "tools",
        "workspaceBindings",
        "contextProviders",
        "journalMessages",
        "filesystemReferences",
    ];
    if partitions.len() != ORDER.len()
        || partitions
            .iter()
            .zip(ORDER)
            .any(|(partition, kind)| partition.kind != kind)
        || partitions
            .iter()
            .all(|partition| partition.request_shape_units == 0)
    {
        return true;
    }
    let has_estimates = partitions[0].estimated_input_tokens.is_some();
    partitions.iter().any(|partition| {
        partition.estimated_input_tokens.is_some() != has_estimates
            || partition.token_source.is_some() != has_estimates
            || partition
                .token_source
                .as_deref()
                .is_some_and(|source| source != "sessionEstimated")
    })
}

fn invalid_context_messages(messages: &[ContextCompositionMessage]) -> bool {
    let mut contribution_ids = HashSet::new();
    let mut call_ids = HashSet::new();
    for (message_index, message) in messages.iter().enumerate() {
        if message.message_index != message_index as u64
            || message.contribution_id.is_empty()
            || !contribution_ids.insert(message.contribution_id.as_str())
            || !matches!(
                message.contribution_kind.as_str(),
                "instructions"
                    | "workspaceBindings"
                    | "sessionControls"
                    | "journalMessages"
                    | "contextProviders"
            )
            || message.label.is_empty()
            || !matches!(
                message.role.as_str(),
                "system" | "user" | "assistant" | "tool"
            )
            || invalid_context_items(&message.filesystem_references)
            || message.role != "user" && !message.filesystem_references.is_empty()
        {
            return true;
        }
        let mut result_count = 0usize;
        for (block_index, block) in message.blocks.iter().enumerate() {
            let invalid = match block {
                ContextCompositionMessageBlock::Text {
                    block_index: actual,
                } => *actual != block_index as u64 || message.role == "tool",
                ContextCompositionMessageBlock::Reasoning {
                    block_index: actual,
                } => *actual != block_index as u64 || message.role != "assistant",
                ContextCompositionMessageBlock::ToolCall {
                    block_index: actual,
                    call_id,
                    tool_name,
                } => {
                    *actual != block_index as u64
                        || message.role != "assistant"
                        || call_id.is_empty()
                        || tool_name.is_empty()
                        || !call_ids.insert(call_id.as_str())
                }
                ContextCompositionMessageBlock::ToolResult {
                    block_index: actual,
                    result_for_call_id,
                } => {
                    result_count += 1;
                    *actual != block_index as u64
                        || message.role != "tool"
                        || result_for_call_id.is_empty()
                        || !call_ids.contains(result_for_call_id.as_str())
                }
                ContextCompositionMessageBlock::HostedWebSearch {
                    block_index: actual,
                    provider_call_id,
                } => {
                    *actual != block_index as u64
                        || message.role != "assistant"
                        || provider_call_id.is_empty()
                }
            };
            if invalid {
                return true;
            }
        }
        if message.role == "tool" && (message.blocks.len() != 1 || result_count != 1) {
            return true;
        }
    }
    false
}

fn invalid_context_items(items: &[ContextCompositionItem]) -> bool {
    let mut item_ids = HashSet::new();
    items.iter().any(|item| {
        item.item_id.is_empty() || item.label.is_empty() || !item_ids.insert(item.item_id.as_str())
    })
}

pub(crate) fn invalid_filesystem_references(references: &[FilesystemReference]) -> bool {
    if references.len() > 8 {
        return true;
    }
    let mut reference_ids = HashSet::new();
    let mut targets = HashSet::new();
    references.iter().any(|reference| {
        reference.reference_id.is_empty()
            || reference.workspace_id.is_empty()
            || reference.display_name.is_empty()
            || !valid_logical_path(&reference.logical_path)
            || !reference_ids.insert(reference.reference_id.as_str())
            || !targets.insert((
                reference.workspace_id.as_str(),
                reference.logical_path.as_str(),
            ))
            || match reference.kind.as_str() {
                "directory" => {
                    reference.logical_path != "."
                        || reference.media_type.is_some()
                        || reference.byte_length.is_some()
                        || reference.source.is_some()
                }
                "file" => {
                    reference.logical_path == "."
                        || reference
                            .media_type
                            .as_deref()
                            .is_none_or(|media_type| !valid_media_type(media_type))
                        || reference.byte_length.is_none()
                        || reference
                            .source
                            .as_deref()
                            .is_some_and(|source| source != "pastedText")
                }
                _ => true,
            }
    })
}

fn invalid_context_tools(tools: &[ContextCompositionTool]) -> bool {
    let mut item_ids = HashSet::new();
    let mut canonical_names = HashSet::new();
    let mut wire_names = HashSet::new();
    tools.iter().any(|tool| {
        tool.item_id.is_empty()
            || tool.label.is_empty()
            || tool.canonical_name.is_empty()
            || tool.wire_name.is_empty()
            || tool.item_id != tool.canonical_name
            || tool.label != tool.wire_name
            || !item_ids.insert(tool.item_id.as_str())
            || !canonical_names.insert(tool.canonical_name.as_str())
            || !wire_names.insert(tool.wire_name.as_str())
            || !matches!(
                tool.origin.as_str(),
                "coreBuiltin" | "extension" | "sessionControl" | "providerHosted"
            )
            || tool.availability != "callable"
            || if tool.origin == "extension" {
                tool.plugin_uri
                    .as_deref()
                    .is_none_or(|uri| !valid_plugin_uri(uri))
            } else {
                tool.plugin_uri.is_some()
            }
    })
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

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BranchOrigin {
    pub session_id: String,
    pub message_id: String,
    pub sequence: u64,
    pub tip: bool,
    pub question: Option<String>,
    pub choice: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PublicationKind {
    Progress,
    Acceptance,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectionMessage {
    pub publication_kind: Option<PublicationKind>,
    pub branch_origin: Option<BranchOrigin>,
    pub guidance_references: Option<Vec<GuidanceReference>>,
    pub assignment_task_id: Option<String>,
    pub message_id: String,
    pub command_id: Option<String>,
    pub run_id: Option<String>,
    pub provider_request_id: Option<String>,
    pub role: String,
    pub content: String,
    pub display_content: Option<String>,
    pub source_references: Option<SourceReferences>,
    pub filesystem_references: Vec<FilesystemReference>,
    pub plugin_selections: Vec<PluginSelectionInput>,
    pub feedback: Option<String>,
    pub sequence: u64,
    pub created_at: String,
    pub reply_to_interaction: Option<InteractionReplyContext>,
}

impl ProjectionMessage {
    pub fn display_text(&self) -> &str {
        self.display_content.as_deref().unwrap_or(&self.content)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InteractionReplyContext {
    pub interaction_id: String,
    pub prompt: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GuidanceReference {
    pub reference_id: String,
    pub uri: String,
    pub label: String,
    pub tool_name: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FilesystemReference {
    pub reference_id: String,
    pub workspace_id: String,
    pub logical_path: String,
    pub display_name: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub byte_length: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl<'de> Deserialize<'de> for FilesystemReference {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(
            tag = "kind",
            rename_all = "camelCase",
            rename_all_fields = "camelCase",
            deny_unknown_fields
        )]
        enum WireReference {
            File {
                reference_id: String,
                workspace_id: String,
                logical_path: String,
                display_name: String,
                media_type: String,
                byte_length: u64,
                source: Option<String>,
            },
            Directory {
                reference_id: String,
                workspace_id: String,
                logical_path: String,
                display_name: String,
            },
        }

        Ok(match WireReference::deserialize(deserializer)? {
            WireReference::File {
                reference_id,
                workspace_id,
                logical_path,
                display_name,
                media_type,
                byte_length,
                source,
            } => Self {
                reference_id,
                workspace_id,
                logical_path,
                display_name,
                kind: "file".to_string(),
                media_type: Some(media_type),
                byte_length: Some(byte_length),
                source,
            },
            WireReference::Directory {
                reference_id,
                workspace_id,
                logical_path,
                display_name,
            } => Self {
                reference_id,
                workspace_id,
                logical_path,
                display_name,
                kind: "directory".to_string(),
                media_type: None,
                byte_length: None,
                source: None,
            },
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NarrativeProjection {
    pub narrative_id: String,
    pub run_id: String,
    pub provider_request_id: String,
    pub content: String,
    pub display_content: Option<String>,
    pub source_references: Option<SourceReferences>,
    pub sequence: u64,
    pub created_at: String,
}

impl NarrativeProjection {
    pub fn display_text(&self) -> &str {
        self.display_content.as_deref().unwrap_or(&self.content)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SourceReferences {
    pub citations: Vec<SourceCitation>,
    pub unresolved: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SourceCitation {
    pub url: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AssistantDraftProjection {
    pub run_id: String,
    pub turn_id: String,
    pub provider_attempt_id: Option<String>,
    pub blocks: Vec<AssistantDraftBlockProjection>,
    pub activity: Option<ProviderActivityProjection>,
    pub plan_preview: Option<PlanPreviewProjection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanPreviewProjection {
    pub call_index: u64,
    pub provider_call_id: String,
    pub output_index: Option<u64>,
    pub title: String,
    pub summary: String,
    pub steps: Vec<String>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderActivityProjection {
    pub purpose: String,
    pub phase: String,
    pub started_at: String,
    pub last_content_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionModelSettings {
    pub profile_id: String,
    pub reasoning_effort_override: Option<String>,
}

fn is_reasoning_effort(value: &str) -> bool {
    matches!(value, "low" | "medium" | "high" | "xhigh" | "max")
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum AssistantDraftBlockProjection {
    #[serde(rename = "narrative")]
    Narrative {
        #[serde(rename = "outputIndex")]
        output_index: Option<u64>,
        #[serde(rename = "streamId")]
        stream_id: String,
        content: String,
        #[serde(rename = "displayContent")]
        display_content: Option<String>,
    },
    #[serde(rename = "finalMessage")]
    FinalMessage {
        #[serde(rename = "outputIndex")]
        output_index: Option<u64>,
        #[serde(rename = "streamId")]
        stream_id: String,
        content: String,
        #[serde(rename = "displayContent")]
        display_content: Option<String>,
    },
    #[serde(rename = "message")]
    Message {
        #[serde(rename = "outputIndex")]
        output_index: Option<u64>,
        #[serde(rename = "streamId")]
        stream_id: String,
        content: String,
        #[serde(rename = "displayContent")]
        display_content: Option<String>,
    },
    #[serde(rename = "providerHosted")]
    ProviderHosted {
        #[serde(rename = "outputIndex")]
        output_index: u64,
        #[serde(rename = "providerCallId")]
        provider_call_id: String,
        #[serde(rename = "providerToolType")]
        provider_tool_type: String,
        status: String,
        #[serde(default, deserialize_with = "deserialize_hosted_search_action")]
        action: Option<serde_json::Map<String, Value>>,
    },
}

impl AssistantDraftBlockProjection {
    fn output_index(&self) -> Option<u64> {
        match self {
            Self::Narrative { output_index, .. }
            | Self::FinalMessage { output_index, .. }
            | Self::Message { output_index, .. } => *output_index,
            Self::ProviderHosted { output_index, .. } => Some(*output_index),
        }
    }

    pub fn text(&self) -> Option<(&str, &str)> {
        match self {
            Self::Narrative {
                stream_id,
                content,
                display_content,
                ..
            }
            | Self::FinalMessage {
                stream_id,
                content,
                display_content,
                ..
            }
            | Self::Message {
                stream_id,
                content,
                display_content,
                ..
            } => Some((stream_id, display_content.as_deref().unwrap_or(content))),
            Self::ProviderHosted { .. } => None,
        }
    }

    fn invalid(&self) -> bool {
        match self {
            Self::Narrative {
                stream_id, content, ..
            }
            | Self::FinalMessage {
                stream_id, content, ..
            }
            | Self::Message {
                stream_id, content, ..
            } => stream_id.is_empty() || content.is_empty(),
            Self::ProviderHosted {
                provider_call_id,
                provider_tool_type,
                status,
                ..
            } => {
                provider_call_id.is_empty()
                    || provider_tool_type != "web_search"
                    || !matches!(status.as_str(), "completed" | "failed")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionOption {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionProjection {
    pub mode: Option<String>,
    pub status: String,
    pub response: Option<String>,
    pub interaction_id: String,
    pub run_id: String,
    pub call_id: String,
    pub kind: String,
    pub prompt: String,
    pub options: Option<Vec<InteractionOption>>,
    pub allow_freeform: bool,
    pub sequence: u64,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectOperation {
    pub tool_name: String,
    pub arguments: serde_json::Map<String, Value>,
    pub workspace_root: Option<String>,
    pub execution_scope: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectPreview {
    pub operation: Option<EffectOperation>,
    pub summary: String,
    pub effects: Vec<String>,
    pub logical_targets: Vec<String>,
    pub authorization_scope: Option<String>,
    pub authorization_context: Option<Value>,
    pub authorization_scopes: Option<Vec<String>>,
    pub file_access: Option<Value>,
    pub approval_reviewer: Option<String>,
    pub review: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShellAuthorizationProjection {
    pub authority_id: String,
    pub run_id: String,
    pub scope: String,
    pub summary: String,
    pub context: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalProjection {
    pub approval_id: String,
    pub run_id: String,
    pub call_id: String,
    pub preview: EffectPreview,
    pub sequence: u64,
    pub created_at: String,
}

impl ApprovalProjection {
    /// Only the review of this approval can hand it off; a sibling may already be waiting.
    pub fn is_model_reviewing(&self, run: Option<&RunProjection>) -> bool {
        run.is_some_and(|run| {
            run.run_id == self.run_id && matches!(run.status.as_str(), "running" | "waiting")
        }) && self.preview.approval_reviewer.as_deref() == Some("agent")
            && self
                .preview
                .review
                .as_ref()
                .and_then(|r| r["decision"].as_str())
                != Some("ask")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanOperation {
    pub workspace_id: String,
    pub operation: String,
    pub target: Option<String>,
    pub target_kind: Option<String>,
    pub command: Option<String>,
    pub terminal: Option<PlanTerminalInput>,
    pub writable_paths: Option<Vec<PlanWritePath>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanWritePath {
    pub path: String,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanTerminalInput {
    pub stdin: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExecutionPlanStep {
    pub step_id: String,
    pub title: String,
    pub details: String,
    pub verification: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanProjection {
    pub review: Option<PlanReviewProjection>,
    #[serde(default)]
    pub workspace_requests: Vec<PlanWorkspaceRequest>,
    pub plan_id: String,
    pub revision: u64,
    pub run_id: String,
    pub call_id: String,
    pub title: String,
    pub summary: String,
    pub steps: Vec<ExecutionPlanStep>,
    pub mutation_manifest: Vec<PlanOperation>,
    pub status: String,
    pub decision_id: Option<String>,
    pub confirmation_source: Option<String>,
    pub sequence: u64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanRef {
    pub plan_id: String,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanWorkspaceRequest {
    pub workspace_id: String,
    pub root_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanReviewProjection {
    pub provider_request_id: String,
    pub status: String,
    pub decision: Option<String>,
    pub reason: Option<String>,
    pub error: Option<ConversationError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingPlanProjection {
    pub review: Option<PlanReviewProjection>,
    #[serde(default)]
    pub workspace_requests: Vec<PlanWorkspaceRequest>,
    pub plan_id: String,
    pub revision: u64,
    pub run_id: String,
    pub call_id: String,
    pub title: String,
    pub summary: String,
    pub steps: Vec<ExecutionPlanStep>,
    pub mutation_manifest: Vec<PlanOperation>,
    pub status: String,
    pub decision_id: Option<String>,
    pub confirmation_source: Option<String>,
    pub response_mode: String,
    pub sequence: u64,
    pub created_at: String,
    pub updated_at: String,
}

impl PendingPlanProjection {
    pub fn is_model_reviewing(&self, run: Option<&RunProjection>) -> bool {
        self.review
            .as_ref()
            .is_some_and(|review| review.status == "reviewing")
            && run.is_some_and(|run| run.status == "running")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TodoListProjection {
    pub run_id: String,
    pub revision: u64,
    pub items: Vec<TodoItem>,
    pub sequence: u64,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TodoItem {
    pub text: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContextUsageProjection {
    pub provider_request_id: String,
    pub provider_runtime_ref: String,
    pub run_id: String,
    pub sequence: u64,
    pub updated_at: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub context_window_tokens: u64,
    /// Reported subset of output_tokens; absent when the Provider does not supply it.
    #[serde(default, deserialize_with = "deserialize_present_field")]
    pub reasoning_output_tokens: Option<u64>,
    pub cache_read_input_tokens: Option<u64>,
    pub cache_miss_input_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TokenUsageProjection {
    #[serde(default, deserialize_with = "deserialize_present_field")]
    pub reasoning_usage: Option<ReasoningUsageProjection>,
    pub provider_call_count: u64,
    pub reported_call_count: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_input_tokens: u64,
    pub cache_miss_input_tokens: u64,
    pub cache_available: bool,
    pub cache_complete: bool,
    pub cache_hit_ratio: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TokenUsageRoundProjection {
    #[serde(default, deserialize_with = "deserialize_present_field")]
    pub reasoning_usage: Option<ReasoningUsageProjection>,
    pub run_id: String,
    pub input_message_id: String,
    pub title: String,
    pub sequence: u64,
    pub started_at: String,
    pub completed_at: Option<String>,
    pub outcome: Option<String>,
    pub provider_call_count: u64,
    pub reported_call_count: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_input_tokens: u64,
    pub cache_miss_input_tokens: u64,
    pub cache_available: bool,
    pub cache_complete: bool,
    pub cache_hit_ratio: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReasoningUsageProjection {
    pub output_tokens: u64,
    pub reported_call_count: u64,
    pub complete: bool,
}

// A missing field is unreported. A present field must carry a concrete, typed value.
fn deserialize_present_field<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContextCompositionProjection {
    #[serde(default, deserialize_with = "deserialize_present_field")]
    pub output_audience: Option<OutputAudience>,
    pub kernel_catalog_snapshot_ref: Option<String>,
    pub provider_request_id: String,
    pub purpose: String,
    pub run_id: String,
    pub response_constraint: String,
    pub dynamic_instruction_bytes: u64,
    pub messages: Vec<ContextCompositionMessage>,
    pub workspace_bindings: Vec<ContextCompositionItem>,
    pub tools: Vec<ContextCompositionTool>,
    pub partitions: Vec<ContextCompositionPartitionProjection>,
    pub sequence: u64,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OutputAudience {
    User,
    Internal,
    Progress,
    Acceptance,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContextCompositionPartitionProjection {
    pub kind: String,
    pub item_count: u64,
    pub request_shape_units: u64,
    pub estimated_input_tokens: Option<u64>,
    pub token_source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContextCompositionMessage {
    pub message_index: u64,
    pub contribution_id: String,
    pub contribution_kind: String,
    pub label: String,
    pub role: String,
    pub blocks: Vec<ContextCompositionMessageBlock>,
    pub filesystem_references: Vec<ContextCompositionItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ContextCompositionMessageBlock {
    Text {
        block_index: u64,
    },
    Reasoning {
        block_index: u64,
    },
    ToolCall {
        block_index: u64,
        call_id: String,
        tool_name: String,
    },
    ToolResult {
        block_index: u64,
        result_for_call_id: String,
    },
    HostedWebSearch {
        block_index: u64,
        provider_call_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContextCompositionItem {
    pub item_id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContextCompositionTool {
    pub item_id: String,
    pub label: String,
    pub canonical_name: String,
    pub wire_name: String,
    pub origin: String,
    pub availability: String,
    pub plugin_uri: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunProjection {
    pub mode: Option<String>,
    pub collaboration_role: Option<CollaborationRole>,
    pub run_id: String,
    pub host_binding: Option<HostWindowBinding>,
    pub profile_id: String,
    pub reasoning_effort: Option<String>,
    pub thinking: Option<String>,
    pub waiting_reason: Option<String>,
    pub workspace_bindings: Vec<WorkspaceBindingDisplay>,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostWindowBinding {
    pub host_instance_id: String,
    pub window_label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentActivityProjection {
    pub agent_session_id: String,
    pub task_id: Option<String>,
    pub phase: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityProjection {
    pub activity_id: String,
    pub kind: String,
    pub status: String,
    pub label: String,
    pub run_id: String,
    pub call_id: Option<String>,
    pub sequence: u64,
    pub started_at: Option<String>,
    pub live_output: Option<ToolOutputProjection>,
    pub tool: Option<ToolActivityProjection>,
    pub input_rejection: Option<ToolInputRejectionProjection>,
    pub not_executed: Option<ToolNotExecutedProjection>,
    pub interruption: Option<ConversationError>,
    pub provider_hosted: Option<ProviderHostedActivityProjection>,
    pub agent: Option<AgentActivityProjection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolOutputProjection {
    pub stdout: String,
    pub stderr: String,
    pub stdout_bytes: u64,
    pub stderr_bytes: u64,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolInputRejectionProjection {
    pub code: String,
    pub message: String,
    pub diagnostics: Option<ErrorDiagnostics>,
    pub issues: Vec<ToolInputIssueProjection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolNotExecutedProjection {
    pub reason: String,
    pub predecessor_call_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolInputIssueProjection {
    pub path: String,
    pub rule: String,
    pub message: String,
    pub expected: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderHostedActivityProjection {
    pub provider_tool_type: String,
    pub provider_call_id: String,
    #[serde(default, deserialize_with = "deserialize_hosted_search_action")]
    pub action: Option<serde_json::Map<String, Value>>,
}

// Missing details are allowed; an explicitly supplied value must be an object.
fn deserialize_hosted_search_action<'de, D>(
    deserializer: D,
) -> Result<Option<serde_json::Map<String, Value>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    serde_json::Map::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolActivityProjection {
    pub record_id: Option<String>,
    pub operation: String,
    pub error: Option<ConversationError>,
    pub projection_error: Option<ConversationError>,
    pub resources: Vec<ActivityResourceProjection>,
    pub shell: Option<ShellActivityProjection>,
    #[serde(default)]
    pub shell_intents: Vec<ShellCommandIntent>,
    pub process: Option<ProcessActivityProjection>,
    #[serde(default)]
    pub file_changes: Vec<FileChangeProjection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellCommandIntent {
    pub kind: String,
    pub targets: Vec<String>,
    pub query: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessActivityProjection {
    pub job_id: String,
    pub blocking: Option<bool>,
    pub command: String,
    pub output: ToolOutputProjection,
    pub result: Option<ProcessActivityResult>,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessActivityResult {
    pub exit_code: Option<i64>,
    pub duration_ms: u64,
    pub timed_out: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChangeProjection {
    pub workspace_id: String,
    pub path: String,
    pub kind: String,
    pub before: FileChangeSide,
    pub after: FileChangeSide,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChangeSide {
    pub exists: bool,
    pub content_ref: Option<String>,
    pub size_bytes: Option<u64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellActivityProjection {
    pub command: String,
    pub cwd: String,
    pub execution_scope: String,
    pub terminal: bool,
    pub result: Option<ShellActivityResultProjection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShellActivityResultProjection {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: Option<i64>,
    pub success: bool,
    pub timed_out: bool,
    pub truncated: bool,
    pub captured_bytes: u64,
    pub duration_ms: u64,
    pub environment: ShellExecutionEnvironmentProjection,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShellExecutionEnvironmentProjection {
    pub shell: String,
    pub interactive: bool,
    pub execution_scope: String,
    pub terminal: bool,
    pub path_source: String,
    pub write_scope: String,
    pub home_writable: bool,
    pub network_access: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityResourceProjection {
    pub kind: String,
    pub label: String,
    pub workspace_id: Option<String>,
    pub logical_path: Option<String>,
    pub uri: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactProjection {
    pub session_id: String,
    pub run_id: String,
    pub call_id: String,
    pub record_id: String,
    pub content_type: String,
    pub content_mode: String,
    pub created_at: String,
    pub modified_at: Option<String>,
    pub resource_key: Option<String>,
    pub source_page: Option<serde_json::Value>,
    pub artifact_id: String,
    pub label: String,
    pub workspace_id: Option<String>,
    pub logical_path: Option<String>,
    pub uri: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliverableProjection {
    #[serde(flatten)]
    pub artifact: ArtifactProjection,
    pub delivery_id: String,
    pub presentation_run_id: String,
    pub presented_at: String,
    pub updated_at: String,
    pub sequence: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationResourceReadRequest<'a> {
    pub workspace_id: &'a str,
    pub logical_path: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachConversationDirectoryIndexRequest<'a> {
    pub path: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FilesystemReferencePathInput {
    pub path: String,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveConversationFilesystemReferencesRequest {
    pub references: Vec<FilesystemReferencePathInput>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationResourceReadResult {
    pub workspace_id: String,
    pub logical_path: String,
    pub content: String,
    pub size_bytes: u64,
    pub start_line: u64,
    pub end_line: u64,
    pub next_byte: Option<u64>,
    #[serde(default)]
    pub truncated: bool,
}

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
    let mut command = message_command_with_profile(session_id, command_id, text, profile_id);
    if !filesystem_references.is_empty() {
        command["filesystemReferences"] = json!(filesystem_references);
    }
    if !plugin_selections.is_empty() {
        command["pluginSelections"] = json!(plugin_selections);
    }
    command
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
    if !filesystem_references.is_empty() {
        command["filesystemReferences"] = json!(filesystem_references);
    }
    if !plugin_selections.is_empty() {
        command["pluginSelections"] = json!(plugin_selections);
    }
    command
}

pub fn cancel_command(session_id: &str, command_id: &str, run_id: &str) -> Value {
    json!({
        "schemaVersion": CONVERSATION_COMMAND_VERSION,
        "type": "run.cancel",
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

fn valid_plan_projection(plan: &PlanProjection) -> bool {
    valid_plan_review(plan.review.as_ref())
        && valid_workspace_requests(&plan.workspace_requests)
        && !plan.plan_id.is_empty()
        && plan.revision > 0
        && !plan.run_id.is_empty()
        && !plan.call_id.is_empty()
        && !plan.title.is_empty()
        && !plan.summary.is_empty()
        && !plan.steps.is_empty()
        && matches!(
            plan.status.as_str(),
            "published"
                | "revisionRequested"
                | "confirmed"
                | "superseded"
                | "cancelled"
                | "invalidated"
        )
        && plan.sequence > 0
        && !plan.created_at.is_empty()
        && !plan.updated_at.is_empty()
        && valid_plan_body(&plan.steps, &plan.mutation_manifest)
}

fn valid_pending_plan_projection(plan: &PendingPlanProjection) -> bool {
    valid_plan_review(plan.review.as_ref())
        && valid_workspace_requests(&plan.workspace_requests)
        && !plan.plan_id.is_empty()
        && plan.revision > 0
        && !plan.run_id.is_empty()
        && !plan.call_id.is_empty()
        && !plan.title.is_empty()
        && !plan.summary.is_empty()
        && plan.status == "published"
        && plan.response_mode == "confirmReviseOrCancel"
        && plan.decision_id.is_none()
        && plan.sequence > 0
        && !plan.created_at.is_empty()
        && !plan.updated_at.is_empty()
        && valid_plan_body(&plan.steps, &plan.mutation_manifest)
}

fn valid_plan_review(review: Option<&PlanReviewProjection>) -> bool {
    review.is_none_or(|review| {
        !review.provider_request_id.is_empty()
            && match review.status.as_str() {
                "reviewing" => {
                    review.decision.is_none() && review.reason.is_none() && review.error.is_none()
                }
                "completed" => {
                    matches!(review.decision.as_deref(), Some("allow" | "deny" | "ask"))
                        && review
                            .reason
                            .as_deref()
                            .is_some_and(|reason| !reason.trim().is_empty())
                }
                _ => false,
            }
    })
}

fn valid_workspace_requests(requests: &[PlanWorkspaceRequest]) -> bool {
    let mut ids = HashSet::new();
    requests.iter().all(|request| {
        !request.workspace_id.is_empty()
            && !request.root_path.is_empty()
            && ids.insert(&request.workspace_id)
    })
}

fn valid_plan_body(steps: &[ExecutionPlanStep], operations: &[PlanOperation]) -> bool {
    let mut step_ids = HashSet::new();
    !steps.is_empty()
        && steps.iter().all(|step| {
            !step.step_id.is_empty()
                && !step.title.is_empty()
                && !step.details.is_empty()
                && step_ids.insert(step.step_id.as_str())
                && step
                    .verification
                    .as_ref()
                    .is_none_or(|items| items.iter().all(|item| !item.trim().is_empty()))
        })
        && operations.iter().all(|operation| {
            !operation.workspace_id.is_empty()
                && match operation.operation.as_str() {
                    "fs.delete" => {
                        matches!(
                            operation.target_kind.as_deref(),
                            Some("file" | "directoryTree")
                        ) && operation
                            .target
                            .as_deref()
                            .is_some_and(|target| !target.is_empty())
                            && operation.command.is_none()
                            && operation.terminal.is_none()
                            && operation.writable_paths.is_none()
                    }
                    "fs.write" | "fs.edit" | "document.render" | "browser.capture" => {
                        operation
                            .target
                            .as_deref()
                            .is_some_and(|target| !target.is_empty())
                            && matches!(
                                operation.target_kind.as_deref(),
                                None | Some("file" | "directoryTree")
                            )
                            && operation.command.is_none()
                            && operation.terminal.is_none()
                            && operation.writable_paths.is_none()
                    }
                    "bash" | "powershell" => {
                        operation.target.is_none()
                            && operation.target_kind.is_none()
                            && operation
                                .command
                                .as_deref()
                                .is_none_or(|command| !command.is_empty())
                            && operation.writable_paths.as_ref().is_some_and(|paths| {
                                paths.iter().all(|target| {
                                    target.path != "."
                                        && is_normalized_logical_path(&target.path)
                                        && matches!(target.kind.as_str(), "file" | "directory")
                                })
                            })
                            && operation
                                .terminal
                                .as_ref()
                                .is_none_or(|terminal| terminal.stdin.len() <= 65_536)
                    }
                    _ => false,
                }
        })
}

pub fn is_terminal_run_status(status: &str) -> bool {
    matches!(
        status,
        "completed" | "failed" | "cancelled" | "indeterminate" | "releaseFailed"
    )
}

/// An explicit cancel retries the original settlement after a failed release.
/// Observers still stop waiting and report that failure.
pub fn can_cancel_run(status: &str) -> bool {
    matches!(
        status,
        "running" | "waiting" | "releasing" | "releaseFailed"
    )
}

fn is_run_status(status: &str) -> bool {
    is_terminal_run_status(status) || can_cancel_run(status)
}

fn invalid_durations(values: &[Option<f64>]) -> bool {
    values
        .iter()
        .flatten()
        .any(|value| !value.is_finite() || *value < 0.0)
}

fn valid_token_usage_fields(
    provider_call_count: u64,
    reported_call_count: u64,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_input_tokens: u64,
    cache_miss_input_tokens: u64,
    cache_available: bool,
    cache_complete: bool,
    cache_hit_ratio: Option<f64>,
    reasoning_usage: Option<&ReasoningUsageProjection>,
) -> bool {
    let Some(cache_population) = cache_read_input_tokens.checked_add(cache_miss_input_tokens)
    else {
        return false;
    };
    if reported_call_count > provider_call_count
        || input_tokens.checked_add(output_tokens).is_none()
        || cache_population > input_tokens
        || cache_available != (reported_call_count > 0)
        || cache_complete != (provider_call_count > 0 && reported_call_count == provider_call_count)
        || reasoning_usage.is_some_and(|reasoning| {
            reasoning.output_tokens > output_tokens
                || reasoning.reported_call_count == 0
                || reasoning.reported_call_count > provider_call_count
                || reasoning.complete != (reasoning.reported_call_count == provider_call_count)
        })
    {
        return false;
    }
    match (cache_available && input_tokens > 0, cache_hit_ratio) {
        (false, None) => true,
        (false, Some(_)) | (true, None) => false,
        (true, Some(ratio)) => {
            let expected = cache_read_input_tokens as f64 / input_tokens as f64;
            ratio.is_finite()
                && (0.0..=1.0).contains(&ratio)
                && (ratio - expected).abs() <= f64::EPSILON * 8.0
        }
    }
}

fn valid_shell_execution_environment(environment: &ShellExecutionEnvironmentProjection) -> bool {
    !environment.shell.trim().is_empty()
        && matches!(environment.execution_scope.as_str(), "workspace" | "host")
        && environment.interactive == environment.terminal
        && !environment.path_source.trim().is_empty()
        && !environment.write_scope.trim().is_empty()
}

fn is_normalized_logical_path(value: &str) -> bool {
    value == "."
        || (!value.is_empty()
            && !value.starts_with('/')
            && !value.ends_with('/')
            && value
                .split('/')
                .all(|segment| !segment.is_empty() && segment != "." && segment != ".."))
}

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChangeRound {
    pub run_id: String,
    pub record_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChangeContent {
    pub workspace_id: String,
    pub path: String,
    pub before: Option<String>,
    pub after: Option<String>,
}
impl FileChangeContent {
    pub fn unified_diff(&self) -> String {
        let before: Vec<_> = self
            .before
            .as_deref()
            .unwrap_or("")
            .split_inclusive('\n')
            .collect();
        let after: Vec<_> = self
            .after
            .as_deref()
            .unwrap_or("")
            .split_inclusive('\n')
            .collect();
        let prefix = before
            .iter()
            .zip(&after)
            .take_while(|(a, b)| a == b)
            .count();
        let suffix = before[prefix..]
            .iter()
            .rev()
            .zip(after[prefix..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let start = prefix.saturating_sub(3);
        let old_end = (before.len() - suffix + 3).min(before.len());
        let new_end = (after.len() - suffix + 3).min(after.len());
        let mut output = format!(
            "--- {}\n+++ {}\n@@ -{},{} +{},{} @@\n",
            if self.before.is_some() {
                self.path.as_str()
            } else {
                "/dev/null"
            },
            if self.after.is_some() {
                self.path.as_str()
            } else {
                "/dev/null"
            },
            if old_end == start { 0 } else { start + 1 },
            old_end - start,
            if new_end == start { 0 } else { start + 1 },
            new_end - start
        );
        let mut line = |marker: char, text: &str| {
            output.push(marker);
            output.push_str(text);
            if !text.ends_with('\n') {
                output.push_str("\n\\ No newline at end of file\n");
            }
        };
        for value in &before[start..prefix] {
            line(' ', value);
        }
        for value in &before[prefix..before.len() - suffix] {
            line('-', value);
        }
        for value in &after[prefix..after.len() - suffix] {
            line('+', value);
        }
        for value in &before[before.len() - suffix..old_end] {
            line(' ', value);
        }
        output
    }
}

#[cfg(test)]
mod provider_diagnostic_tests;
