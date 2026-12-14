import type { ProviderOutputBlock } from '@achbit/protocol';
import { isRecord, type ProviderTurnState } from './state.js';


export function validateOrderedProviderOutputBlocks(
  blocks: readonly ProviderOutputBlock[],
  orderedCallIds: readonly string[],
): void {
  if (blocks.length === 0) throw new Error('provider_output_blocks_empty');
  const callIds: string[] = [];
  const allCallIds = new Set<string>();
  const referenceIds = new Set<string>();
  const providerCallIds = new Set<string>();
  let previousOutputIndex = -1;
  let finalMessageCount = 0;
  const addUnique = (values: Set<string>, value: string): boolean => {
    if (values.has(value)) return false;
    values.add(value);
    return true;
  };
  for (const block of blocks) {
    if (
      !Number.isSafeInteger(block.outputIndex)
      || block.outputIndex < 0
      || block.outputIndex <= previousOutputIndex
      || !isRecord(block.item)
    ) throw new Error('provider_output_block_invalid');
    previousOutputIndex = block.outputIndex;
    switch (block.kind) {
      case 'reasoning':
        if (block.item.type !== 'reasoning') throw new Error('provider_output_block_invalid');
        break;
      case 'narrative':
        if (
          block.item.type !== 'message'
          || !addUnique(referenceIds, `narrative:${block.narrativeId}`)
        ) throw new Error('provider_output_block_invalid');
        break;
      case 'finalMessage':
        finalMessageCount += 1;
        if (
          block.item.type !== 'message'
          || !addUnique(referenceIds, `message:${block.messageId}`)
        ) throw new Error('provider_output_block_invalid');
        break;
      case 'toolCall':
      case 'toolCallRejected':
        if (
          block.item.type !== 'function_call'
          || block.item.call_id !== block.providerCallId
          || !block.callId || !block.providerCallId || !block.toolName
          || typeof block.item.name !== 'string' || !block.item.name
          || typeof block.item.arguments !== 'string'
          || !addUnique(allCallIds, block.callId)
          || !addUnique(providerCallIds, block.providerCallId)
        ) throw new Error('provider_output_block_invalid');
        if (block.kind === 'toolCall') callIds.push(block.callId);
        else if (!block.error.code || !block.error.message || !block.error.issues?.length
          || block.error.issues.some((issue) => !issue.path || !issue.rule || !issue.message)) {
          throw new Error('provider_output_rejection_invalid');
        }
        break;
      case 'providerHosted':
        if (
          block.providerToolType !== 'web_search'
          || block.item.type !== 'web_search_call'
          || block.item.id !== block.providerCallId
          || !addUnique(providerCallIds, block.providerCallId)
          || !addUnique(referenceIds, `activity:${block.activityId}`)
        ) throw new Error('provider_output_block_invalid');
        break;
    }
  }
  const narratives = blocks.filter((block) => block.kind === 'narrative');
  const commentaryOnly = narratives.length > 0 && narratives.every((block) => block.item.phase === 'commentary');
  if (
    finalMessageCount > 1
    || callIds.length !== orderedCallIds.length
    || callIds.some((callId, index) => callId !== orderedCallIds[index])
    || allCallIds.size === 0 && finalMessageCount !== 1 && !commentaryOnly
    || allCallIds.size > 0 && finalMessageCount !== 0
  ) throw new Error('provider_output_block_normalization_invalid');
}

export function assertProviderMessageReference(
  turn: ProviderTurnState,
  kind: 'narrative' | 'finalMessage',
  referenceId: string,
  content: string,
): void {
  if (!turn.orderedOutputBlocks) return;
  const matches = turn.orderedOutputBlocks.filter((block) => (
    block.kind === kind
    && (kind === 'narrative'
      ? block.kind === 'narrative' && block.narrativeId === referenceId
      : block.kind === 'finalMessage' && block.messageId === referenceId)
  ));
  if (
    matches.length !== 1
    || providerOutputMessageText(matches[0]!.item) !== content
  ) throw new Error('provider_output_message_reference_invalid');
}

function providerOutputMessageText(item: Record<string, unknown>): string {
  if (item.type !== 'message' || !Array.isArray(item.content)) {
    throw new Error('provider_output_message_item_invalid');
  }
  let text = '';
  for (const part of item.content) {
    if (!isRecord(part) || part.type !== 'output_text') continue;
    if (typeof part.text !== 'string') throw new Error('provider_output_message_item_invalid');
    text += part.text;
  }
  if (!text.trim()) throw new Error('provider_output_message_item_invalid');
  return text;
}
