mod validation;

use super::SessionProjection;
use serde::Deserialize;
use std::collections::HashSet;
use validation::invalid_context_composition_shape;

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
pub struct ContextUsageProjection {
    pub provider_request_id: String,
    pub provider_runtime_ref: String,
    pub run_id: String,
    pub sequence: u64,
    pub updated_at: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub context_window_tokens: u64,
    /// Optional working budget below the physical context window.
    #[serde(default, deserialize_with = "deserialize_present_field")]
    pub context_target_tokens: Option<u64>,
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

impl SessionProjection {
    pub(super) fn validate_context_handoff(&self) -> Result<(), String> {
        if self.context_handoff.as_ref().is_some_and(|handoff| {
            handoff.run_id.is_empty()
                || handoff.history_through_sequence == 0
                || handoff.previous_profile_id.is_empty()
                || handoff.profile_id.is_empty()
                || !matches!(handoff.status.as_str(), "reading" | "ready")
        }) {
            return Err("shared model context handoff projection is invalid".into());
        }
        Ok(())
    }

    pub(super) fn validate_usage(&self) -> Result<(), String> {
        if self.context_usage.as_ref().is_some_and(|usage| {
            usage.provider_request_id.is_empty()
                || usage.provider_runtime_ref.is_empty()
                || usage.run_id.is_empty()
                || usage.sequence == 0
                || usage.sequence > self.revision
                || usage.updated_at.is_empty()
                || usage.context_window_tokens == 0
                || usage
                    .context_target_tokens
                    .is_some_and(|target| target == 0 || target >= usage.context_window_tokens)
                || usage
                    .reasoning_output_tokens
                    .is_some_and(|tokens| tokens > usage.output_tokens)
                || usage
                    .input_tokens
                    .checked_add(usage.output_tokens)
                    .is_none_or(|total| total > usage.context_window_tokens)
                || usage.cache_read_input_tokens.is_some()
                    != usage.cache_miss_input_tokens.is_some()
                || usage
                    .cache_read_input_tokens
                    .zip(usage.cache_miss_input_tokens)
                    .is_some_and(|(read, miss)| {
                        read.checked_add(miss)
                            .is_none_or(|sum| sum != usage.input_tokens)
                    })
        }) {
            return Err("shared Session projection has invalid context usage".to_string());
        }
        let mut provider_request_ids = HashSet::new();
        if self.context_compositions.iter().any(|receipt| {
            receipt.provider_request_id.is_empty()
                || receipt.run_id.is_empty()
                || !matches!(
                    receipt.purpose.as_str(),
                    "agent" | "contextCompaction" | "approvalReview"
                )
                || receipt.sequence == 0
                || receipt.sequence > self.revision
                || receipt.created_at.is_empty()
                || !provider_request_ids.insert(receipt.provider_request_id.as_str())
                || !matches!(
                    receipt.response_constraint.as_str(),
                    "normal" | "answerOnly"
                )
                || invalid_context_composition_shape(receipt)
        }) || self
            .context_compositions
            .windows(2)
            .any(|pair| pair[0].sequence >= pair[1].sequence)
        {
            return Err(
                "shared Session projection has invalid context composition receipts".to_string(),
            );
        }
        if self.context_usage.as_ref().is_some_and(|usage| {
            !self.context_compositions.iter().any(|receipt| {
                receipt.provider_request_id == usage.provider_request_id
                    && receipt.run_id == usage.run_id
                    && receipt.sequence < usage.sequence
            })
        }) {
            return Err(
                "shared Session projection context usage has no exact request receipt".to_string(),
            );
        }
        if [&self.token_usage, &self.total_token_usage]
            .iter()
            .any(|usage| {
                !valid_token_usage_fields(
                    usage.provider_call_count,
                    usage.reported_call_count,
                    usage.input_tokens,
                    usage.output_tokens,
                    usage.cache_read_input_tokens,
                    usage.cache_miss_input_tokens,
                    usage.cache_available,
                    usage.cache_complete,
                    usage.cache_hit_ratio,
                    usage.reasoning_usage.as_ref(),
                )
            })
        {
            return Err("shared Session projection has invalid cumulative token usage".to_string());
        }
        let mut usage_run_ids = HashSet::new();
        if self.token_usage_history.iter().any(|round| {
            round.run_id.is_empty()
                || round.input_message_id.is_empty()
                || round.title.is_empty()
                || round.sequence == 0
                || round.sequence > self.revision
                || round.started_at.is_empty()
                || !usage_run_ids.insert(round.run_id.as_str())
                || round.completed_at.is_some() != round.outcome.is_some()
                || round.outcome.as_deref().is_some_and(|outcome| {
                    !matches!(
                        outcome,
                        "completed" | "failed" | "cancelled" | "indeterminate"
                    )
                })
                || !valid_token_usage_fields(
                    round.provider_call_count,
                    round.reported_call_count,
                    round.input_tokens,
                    round.output_tokens,
                    round.cache_read_input_tokens,
                    round.cache_miss_input_tokens,
                    round.cache_available,
                    round.cache_complete,
                    round.cache_hit_ratio,
                    round.reasoning_usage.as_ref(),
                )
        }) || self
            .token_usage_history
            .windows(2)
            .any(|pair| pair[0].sequence < pair[1].sequence)
        {
            return Err("shared Session projection has invalid per-run token usage".to_string());
        }
        Ok(())
    }
}
