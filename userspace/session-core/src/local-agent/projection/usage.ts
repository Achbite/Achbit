import type { SessionProjection, SessionEvent } from '@achbit/protocol';
import { isNaturalSafeInteger, emptySessionState } from '../reducer/state.js';


export function withProviderCompletion<T extends SessionProjection['tokenUsage']>(usage: T): T {
  return recomputeCacheAggregate({
    ...usage,
    providerCallCount: addTokenCount(usage.providerCallCount, 1),
  });
}

export function withProviderUsage<T extends SessionProjection['tokenUsage']>(
  usage: T,
  reported: Extract<SessionEvent, { type: 'context.updated' }>['payload'],
): T {
  const cacheReported = reported.cacheReadInputTokens !== undefined;
  if (reported.reasoningOutputTokens !== undefined && (!isNaturalSafeInteger(reported.reasoningOutputTokens)
    || reported.reasoningOutputTokens > reported.outputTokens)) throw new Error('provider_usage_reasoning_invalid');
  const reasoning = reported.reasoningOutputTokens === undefined ? undefined
    : { outputTokens: reported.reasoningOutputTokens, reportedCallCount: 1, complete: false };
  return recomputeCacheAggregate({
    ...usage,
    ...combinedReasoningUsage(usage.reasoningUsage, reasoning),
    reportedCallCount: addTokenCount(usage.reportedCallCount, cacheReported ? 1 : 0),
    inputTokens: addTokenCount(usage.inputTokens, reported.inputTokens),
    outputTokens: addTokenCount(usage.outputTokens, reported.outputTokens),
    cacheReadInputTokens: addTokenCount(
      usage.cacheReadInputTokens,
      reported.cacheReadInputTokens ?? 0,
    ),
    cacheMissInputTokens: addTokenCount(
      usage.cacheMissInputTokens,
      reported.cacheMissInputTokens ?? 0,
    ),
  });
}

function combinedReasoningUsage(left: SessionProjection['tokenUsage']['reasoningUsage'],
  right: SessionProjection['tokenUsage']['reasoningUsage']): Pick<SessionProjection['tokenUsage'], 'reasoningUsage'> {
  if (!left && !right) return {};
  return { reasoningUsage: {
    outputTokens: addTokenCount(left?.outputTokens ?? 0, right?.outputTokens ?? 0),
    reportedCallCount: addTokenCount(left?.reportedCallCount ?? 0, right?.reportedCallCount ?? 0),
    complete: false,
  } };
}

export function combineTokenUsage(
  own: SessionProjection['tokenUsage'],
  descendant: SessionProjection['tokenUsage'],
): SessionProjection['tokenUsage'] {
  return recomputeCacheAggregate({
    ...own,
    ...combinedReasoningUsage(own.reasoningUsage, descendant.reasoningUsage),
    providerCallCount: addTokenCount(own.providerCallCount, descendant.providerCallCount),
    reportedCallCount: addTokenCount(own.reportedCallCount, descendant.reportedCallCount),
    inputTokens: addTokenCount(own.inputTokens, descendant.inputTokens),
    outputTokens: addTokenCount(own.outputTokens, descendant.outputTokens),
    cacheReadInputTokens: addTokenCount(own.cacheReadInputTokens, descendant.cacheReadInputTokens),
    cacheMissInputTokens: addTokenCount(own.cacheMissInputTokens, descendant.cacheMissInputTokens),
  });
}

/** Replay compact receipts without loading child prompts, outputs or execution state. */
export function providerUsageFromEvents(read: import('@achbit/protocol').ProviderUsageRead): SessionProjection['tokenUsage'] {
  let usage = emptySessionState(read.sessionId).tokenUsage;
  const completed = new Set<string>(), reported = new Set<string>();
  let previous = 0;
  for (const event of read.events) {
    if (event.sessionId !== read.sessionId) throw new Error('session_event_identity_mismatch');
    if (event.sequence <= previous || event.sequence > read.revision) throw new Error('provider_usage_sequence_invalid');
    previous = event.sequence;
    const requestId = event.payload.providerRequestId;
    if (event.type === 'provider.turn.settled') {
      if (completed.has(requestId)) throw new Error('provider_turn_completion_duplicate');
      completed.add(requestId);
      usage = withProviderCompletion(usage);
    } else {
      if (!completed.has(requestId)) throw new Error('provider_turn_missing');
      if (reported.has(requestId)) throw new Error('provider_usage_duplicate');
      reported.add(requestId);
      usage = withProviderUsage(usage, event.payload);
    }
  }
  return usage;
}

function recomputeCacheAggregate<T extends SessionProjection['tokenUsage']>(usage: T): T {
  const cacheAvailable = usage.reportedCallCount > 0;
  return {
    ...usage,
    ...(usage.reasoningUsage ? { reasoningUsage: { ...usage.reasoningUsage,
      complete: usage.providerCallCount > 0 && usage.reasoningUsage.reportedCallCount === usage.providerCallCount } } : {}),
    cacheAvailable,
    cacheComplete: usage.providerCallCount > 0
      && usage.reportedCallCount === usage.providerCallCount,
    cacheHitRatio: cacheAvailable && usage.inputTokens > 0
      ? usage.cacheReadInputTokens / usage.inputTokens
      : null,
  };
}

export function addTokenCount(left: number, right: number): number {
  const total = left + right;
  if (!Number.isSafeInteger(total)) throw new Error('token_usage_overflow');
  return total;
}
