use super::{
    ContextCompositionItem, ContextCompositionMessage, ContextCompositionMessageBlock,
    ContextCompositionPartitionProjection, ContextCompositionProjection, ContextCompositionTool,
};
use achbit_kernel_abi::valid_plugin_uri;
use std::collections::HashSet;

pub(super) fn invalid_context_composition_shape(receipt: &ContextCompositionProjection) -> bool {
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
