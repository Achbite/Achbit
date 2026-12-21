import {
  type SessionState, isRecord, assertRunningRun, requiredProviderTurn, type ReplayIndexes,
  assertProviderRun, compositionIndex, writableRecord, requiredRunRuntimeSnapshot,
} from './state.js';
import { type SessionProjection, type SessionEvent, providerRuntimeForPurpose } from '@achbit/protocol';
import { validateContextPartitions, estimatePartitionTokens } from '../context/partitions.js';
import { addTokenCount, withProviderUsage } from '../projection/usage.js';
import { hasHostedSearchSteps } from '../contextBudget.js';


type ReceiptMessages = SessionState['contextCompositions'][number]['messages'];

// Only reuse ordinary decoded receipt trees. Anything the original copy would reject or
// normalize must still go through that copy, even on an old receipt not shown by the UI.
function canBorrowReceiptMessages(messages: ReceiptMessages): boolean {
  return Array.isArray(messages) && messages.every(message => isRecord(message)
    && Array.isArray(message.blocks) && message.blocks.every(isRecord)
    && Array.isArray(message.filesystemReferences) && message.filesystemReferences.every(isRecord));
}

export function cloneContextComposition(
  receipt: SessionProjection['contextCompositions'][number],
): SessionProjection['contextCompositions'][number] {
  return {
    ...receipt,
    messages: cloneReceiptMessages(receipt.messages),
    workspaceBindings: receipt.workspaceBindings.map((binding) => ({ ...binding })),
    tools: receipt.tools.map((tool) => ({ ...tool })),
    partitions: receipt.partitions.map((partition) => ({ ...partition })),
  };
}

export function applyContextCompacted(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'context.compacted' }>,
): void {
  assertRunningRun(next, event.runId, 'context_compaction_run_not_active');
  requiredProviderTurn(
    next,
    event.runId,
    event.payload.providerRequestId,
    'contextCompaction',
  );
}

export function applyContextComposed(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'context.composed' }>,
  replay: ReplayIndexes | undefined,
): void {
  if (!replay) next.contextCompositions = [...next.contextCompositions];
  assertProviderRun(next, event.runId, event.payload.purpose, 'provider_request_run_not_active');
  if (compositionIndex(next, event.payload.providerRequestId, replay) >= 0) throw new Error('provider_request_receipt_duplicate');
  validateContextPartitions(event.payload.partitions);
  next.contextCompositions.push({
    runId: event.runId,
    providerRequestId: event.payload.providerRequestId,
    ...(event.payload.kernelCatalogSnapshotRef ? { kernelCatalogSnapshotRef: event.payload.kernelCatalogSnapshotRef } : {}),
    purpose: event.payload.purpose,
    responseConstraint: event.payload.responseConstraint,
    ...(event.payload.outputAudience ? {outputAudience:event.payload.outputAudience} : {}),
    dynamicInstructionBytes: event.payload.dynamicInstructionBytes,
    messages: replay?.borrowReceiptMessages && canBorrowReceiptMessages(event.payload.messages)
      ? event.payload.messages : cloneReceiptMessages(event.payload.messages),
    workspaceBindings: event.payload.workspaceBindings.map((binding) => ({ ...binding })),
    tools: event.payload.tools.map((tool) => ({ ...tool })),
    partitions: event.payload.partitions.map((partition) => ({ ...partition })),
    sequence: event.sequence,
    createdAt: event.occurredAt,
  });
  replay?.compositions.set(event.payload.providerRequestId, next.contextCompositions.length - 1);
}

export function applyContextUpdated(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'context.updated' }>,
  replay: ReplayIndexes | undefined,
): void {
  if (!replay) next.contextCompositions = [...next.contextCompositions];
  writableRecord(next, 'providerUsageRequestIds');
  writableRecord(next, 'tokenUsageHistory');
  assertProviderRun(next, event.runId, next.providerTurns[event.payload.providerRequestId]?.purpose, 'provider_usage_run_not_active');
  const providerRequestId = event.payload.providerRequestId;
  const settled = next.providerTurns[providerRequestId];
  const exceedsWindow = addTokenCount(event.payload.inputTokens, event.payload.outputTokens) > event.payload.contextWindowTokens;
  const rejectedWindow = exceedsWindow && settled?.runId === event.runId
    && settled.outcome === 'failed' && settled.error?.code === 'provider_usage_invalid';
  const turn = rejectedWindow ? settled : requiredProviderTurn(next, event.runId, providerRequestId);
  const provider = providerRuntimeForPurpose(requiredRunRuntimeSnapshot(next, event.runId), turn.purpose);
  if (
    event.payload.providerRuntimeRef !== provider.providerRuntimeRef
    || event.payload.contextWindowTokens !== provider.contextWindowTokens
  ) {
    throw new Error('provider_usage_runtime_identity_mismatch');
  }
  const cacheReadPresent = event.payload.cacheReadInputTokens !== undefined;
  const cacheMissPresent = event.payload.cacheMissInputTokens !== undefined;
  if (
    cacheReadPresent !== cacheMissPresent
    || cacheReadPresent
      && addTokenCount(
        event.payload.cacheReadInputTokens!,
        event.payload.cacheMissInputTokens!,
      ) !== event.payload.inputTokens
  ) {
    throw new Error('provider_usage_cache_invalid');
  }
  if (next.providerUsageRequestIds[providerRequestId]) {
    throw new Error('provider_usage_duplicate');
  }
  const receiptIndex = compositionIndex(next, providerRequestId, replay);
  if (receiptIndex < 0 || next.contextCompositions[receiptIndex].runId !== event.runId) throw new Error('provider_request_receipt_missing');
  next.providerUsageRequestIds[providerRequestId] = true;
  const hosted = hasHostedSearchSteps(turn.hostedWebSearchCalls, turn.orderedOutputBlocks);
  if (!hosted && exceedsWindow && !rejectedWindow) {
    throw new Error('provider_usage_exceeds_context_window');
  }
  if (!hosted && !exceedsWindow) {
    const receipt = next.contextCompositions[receiptIndex];
    next.contextCompositions[receiptIndex] = {
      ...receipt,
      partitions: estimatePartitionTokens(receipt.partitions, event.payload.inputTokens),
    };
    if (turn.purpose === 'agent') {
      next.contextUsage = { ...event.payload, providerRequestId, runId: event.runId,
        ...(provider.contextTargetTokens !== undefined ? { contextTargetTokens: provider.contextTargetTokens } : {}),
        sequence: event.sequence, updatedAt: event.occurredAt };
      if (replay?.reading) replay.reading.measurement = { usage: next.contextUsage,
        receipt: { sequence: receipt.sequence, partitions: next.contextCompositions[receiptIndex].partitions } };
    }
  }
  next.tokenUsage = withProviderUsage(next.tokenUsage, event.payload);
  const runUsage = next.tokenUsageHistory[event.runId];
  if (!runUsage) throw new Error('token_usage_run_missing');
  next.tokenUsageHistory[event.runId] = withProviderUsage(runUsage, event.payload);
}

function cloneReceiptMessages(messages: ReceiptMessages): ReceiptMessages {
  return messages.map(message => ({
    ...message,
    blocks: message.blocks.map(block => ({ ...block })),
    filesystemReferences: message.filesystemReferences.map(reference => ({ ...reference })),
  }));
}
