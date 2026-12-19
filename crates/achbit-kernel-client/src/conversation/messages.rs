use super::activities::deserialize_hosted_search_action;
use super::{
    invalid_filesystem_references, FilesystemReference, PluginSelectionInput, SessionProjection,
};
use achbit_kernel_abi::valid_plugin_uri;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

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

    pub(super) fn invalid(&self) -> bool {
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

impl SessionProjection {
    pub(super) fn validate_assistant_draft(&self) -> Result<(), String> {
        if self.assistant_draft.as_ref().is_some_and(|draft| {
            draft.run_id.is_empty()
                || draft.turn_id.is_empty()
                || draft
                    .provider_attempt_id
                    .as_deref()
                    .is_some_and(str::is_empty)
                || draft.plan_preview.as_ref().is_some_and(|preview| {
                    preview.provider_call_id.is_empty()
                        || preview.title.encode_utf16().count() > 256
                        || preview.summary.encode_utf16().count() > 4096
                        || preview.steps.len() > 12
                        || preview
                            .steps
                            .iter()
                            .any(|title| title.encode_utf16().count() > 256)
                })
                || draft.activity.as_ref().is_some_and(|activity| {
                    !matches!(
                        activity.purpose.as_str(),
                        "agent" | "contextCompaction" | "approvalReview"
                    ) || !matches!(
                        activity.phase.as_str(),
                        "waitingResponse" | "reasoning" | "awaitingOutput" | "generatingOutput"
                    ) || activity.started_at.is_empty()
                        || activity
                            .last_content_at
                            .as_deref()
                            .is_some_and(str::is_empty)
                })
                || self
                    .run
                    .as_ref()
                    .is_none_or(|run| run.run_id != draft.run_id)
                || {
                    let mut stream_ids = HashSet::new();
                    draft.blocks.iter().enumerate().any(|(index, block)| {
                        block.invalid()
                            || block
                                .text()
                                .is_some_and(|(stream_id, _)| !stream_ids.insert(stream_id))
                            || block.output_index().is_none() && draft.blocks.len() != 1
                            || index > 0
                                && block.output_index() <= draft.blocks[index - 1].output_index()
                    })
                }
        }) {
            return Err("shared Session projection has an invalid assistant draft".to_string());
        }
        Ok(())
    }

    pub(super) fn validate_messages(&self) -> Result<(), String> {
        if self.messages.iter().any(|message| {
            message.message_id.is_empty()
                || !matches!(
                    message.role.as_str(),
                    "user" | "assistant" | "tool" | "system"
                )
                || message.sequence == 0
                || message.sequence > self.revision
                || message
                    .feedback
                    .as_deref()
                    .is_some_and(|feedback| !matches!(feedback, "up" | "down"))
                || message.publication_kind.is_some() && message.role != "assistant"
                || message.feedback.is_some() && message.role != "assistant"
                || message
                    .command_id
                    .as_deref()
                    .is_some_and(|id| message.role != "user" || id.is_empty() || id.trim() != id)
                || message
                    .assignment_task_id
                    .as_deref()
                    .is_some_and(|id| message.role != "user" || id.is_empty() || id.trim() != id)
                || message.branch_origin.as_ref().is_some_and(|origin| {
                    origin.session_id.is_empty()
                        || origin.session_id == self.session_id
                        || origin.message_id != message.message_id
                        || origin.sequence < 2
                        || origin.tip && message.role != "assistant"
                        || origin
                            .question
                            .as_ref()
                            .is_some_and(|q| message.role != "user" || q.trim().is_empty())
                        || origin.choice.as_ref().is_some_and(|answer| {
                            origin.question.is_none() || answer.trim().is_empty()
                        })
                })
                || message.reply_to_interaction.as_ref().is_some_and(|reply| {
                    message.role != "user"
                        || reply.interaction_id.is_empty()
                        || reply.prompt.trim().is_empty()
                })
                || message.run_id.as_deref().is_some_and(str::is_empty)
                || message
                    .provider_request_id
                    .as_deref()
                    .is_some_and(str::is_empty)
                || if message.role == "assistant" {
                    message.run_id.is_none() || message.provider_request_id.is_none()
                } else {
                    message.provider_request_id.is_some()
                }
                || invalid_filesystem_references(&message.filesystem_references)
                || message
                    .plugin_selections
                    .iter()
                    .any(invalid_plugin_selection)
        }) {
            return Err("shared Session projection has invalid messages".to_string());
        }
        if self.queued_inputs.iter().any(|input| {
            input.command_id.is_empty()
                || input.message_id.is_empty()
                || input.run_id.is_empty()
                || input.sequence == 0
                || input.sequence > self.revision
                || input.created_at.is_empty()
                || !matches!(input.status.as_str(), "queued" | "notApplied")
                || invalid_filesystem_references(&input.filesystem_references)
                || input.plugin_selections.iter().any(invalid_plugin_selection)
        }) {
            return Err("shared Session projection has invalid queued inputs".to_string());
        }
        if self.narratives.iter().any(|narrative| {
            narrative.narrative_id.is_empty()
                || narrative.run_id.is_empty()
                || narrative.provider_request_id.is_empty()
                || narrative.sequence == 0
                || narrative.sequence > self.revision
                || narrative.created_at.is_empty()
        }) {
            return Err("shared Session projection has invalid narratives".to_string());
        }
        Ok(())
    }
}

fn invalid_plugin_selection(selection: &PluginSelectionInput) -> bool {
    selection.selection_id.is_empty()
        || !valid_plugin_uri(&selection.uri)
        || selection.label.trim().is_empty()
}
