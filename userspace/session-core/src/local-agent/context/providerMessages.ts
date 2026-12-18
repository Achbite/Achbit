import type { SessionEvent, ModelMessage } from '@achbit/protocol';
import { LoopFailure } from '../loopFailure.js';
import type { ContextMessageContribution } from '../plugins.js';


type ProviderTurnSettledEvent = Extract<SessionEvent, { type: 'provider.turn.settled' }>;
export type CompletedProviderTurnEvent = ProviderTurnSettledEvent & {
  payload: Extract<ProviderTurnSettledEvent['payload'], { outcome: 'completed' }>;
};

export function providerCallIdsFromEvents(events: readonly SessionEvent[]): Map<string, string> {
  const byLogicalCallId = new Map<string, string>();
  for (const event of events) {
    if (event.type === 'todo.updated' && event.callId && event.payload.providerCallId) {
      byLogicalCallId.set(event.callId, event.payload.providerCallId);
      continue;
    }
    if (
      event.type !== 'tool.requested'
      && event.type !== 'interaction.requested'
      && event.type !== 'plan.published'
      && event.type !== 'session.control.rejected'
      && event.type !== 'session.plugins.activated'
      && event.type !== 'session.plugins.requested'
      && event.type !== 'artifacts.presented'
      && event.type !== 'agent.control.completed'
      && event.type !== 'session.control.completed'
    ) continue;
    const providerCallId = event.payload.providerCallId;
    const existing = byLogicalCallId.get(event.callId);
    if (existing !== undefined && existing !== providerCallId) {
      throw new LoopFailure(
        'provider_call_identity_conflict',
        `LogicalCallId ${event.callId} maps to multiple ProviderCallIds.`,
      );
    }
    byLogicalCallId.set(event.callId, providerCallId);
  }
  return byLogicalCallId;
}

export function requiredProviderCallId(
  providerCallIds: ReadonlyMap<string, string>,
  logicalCallId: string,
): string {
  const providerCallId = providerCallIds.get(logicalCallId);
  if (!providerCallId) {
    throw new LoopFailure(
      'provider_call_identity_missing',
      `LogicalCallId ${logicalCallId} has no ProviderCallId.`,
    );
  }
  return providerCallId;
}

export function runInputMessageEvent(
  events: readonly SessionEvent[],
  runId: string,
): Extract<SessionEvent, { type: 'message.committed' }> | null {
  const started = events.find((event): event is Extract<SessionEvent, { type: 'run.started' }> => (
    event.type === 'run.started' && event.runId === runId
  ));
  if (!started) return null;
  return events.find((event): event is Extract<SessionEvent, { type: 'message.committed' }> => (
    event.type === 'message.committed'
    && event.payload.messageId === started.payload.inputMessageId
  )) ?? null;
}

export function providerReasoning(
  completion: CompletedProviderTurnEvent | undefined,
  providerRequestId: string,
): Pick<ModelMessage, 'reasoningContent' | 'reasoningSignature' | 'providerItems' | 'providerReplay'> {
  if (!completion) {
    throw new LoopFailure(
      'provider_message_completion_missing',
      `Missing provider completion for output message: ${providerRequestId}`,
    );
  }
  return {
    ...(completion.payload.providerReplay ? { providerReplay: structuredClone(completion.payload.providerReplay) } : {}),
    ...(completion.payload.reasoningContent !== undefined
      ? { reasoningContent: completion.payload.reasoningContent }
      : {}),
    ...(completion.payload.reasoningSignature !== undefined
      ? { reasoningSignature: completion.payload.reasoningSignature }
      : {}),
    ...(completion.payload.hostedWebSearchCalls !== undefined
      ? {
          providerItems: completion.payload.hostedWebSearchCalls
            .map((item) => structuredClone(item)),
        }
      : {}),
  };
}

export function mergeNarrativeIntoProviderCall(
  messages: ContextMessageContribution[],
  completion: CompletedProviderTurnEvent | undefined,
  narrative: Extract<SessionEvent, { type: 'narrative.committed' }>,
): boolean {
  if (!completion) {
    throw new LoopFailure(
      'provider_message_completion_missing',
      `Missing provider completion for narrative: ${narrative.payload.providerRequestId}`,
    );
  }
  const callIds = new Set(completion.payload.toolCallInputs?.map((call) => call.callId) ?? completion.payload.orderedCallIds);
  if (callIds.size === 0) return false;
  const targets = messages.filter((contribution) => (
    contribution.message.toolCalls?.some((call) => callIds.has(call.callId))
  ));
  if (targets.length !== 1) {
    throw new LoopFailure(
      'provider_turn_call_projection_split',
      'A provider turn must project its narrative and tool calls into a single assistant message.',
    );
  }
  targets[0]!.contributionId = `narrative:${narrative.payload.narrativeId}`;
  targets[0]!.label = 'Run narrative';
  targets[0]!.message.content = narrative.payload.content;
  targets[0]!.sourceSequence = narrative.sequence;
  return true;
}

export function isCompletedProviderTurn(event: SessionEvent): event is CompletedProviderTurnEvent {
  return event.type === 'provider.turn.settled' && event.payload.outcome === 'completed';
}

export function applyProviderTurnCompletions(
  messages: ContextMessageContribution[],
  events: readonly SessionEvent[],
): void {
  const messageByCallId = new Map<string, ModelMessage>();
  for (const contribution of messages) {
    for (const call of contribution.message.toolCalls ?? []) {
      if (messageByCallId.has(call.callId)) {
        throw new LoopFailure('provider_call_projection_duplicate', 'Duplicate projection of a LogicalCallId.');
      }
      messageByCallId.set(call.callId, contribution.message);
    }
  }
  for (const event of events) {
    if (
      event.type !== 'provider.turn.settled'
      || event.payload.outcome !== 'completed'
    ) continue;
    const turnMessages = new Set<ModelMessage>();
    let projectedCallCount = 0;
    for (const callId of event.payload.orderedCallIds) {
      const message = messageByCallId.get(callId);
      if (!message) continue;
      projectedCallCount += 1;
      turnMessages.add(message);
    }
    if (
      projectedCallCount > 0
      && projectedCallCount !== event.payload.orderedCallIds.length
    ) {
      throw new LoopFailure(
        'provider_turn_call_projection_partial',
        'A context boundary splits calls from the same provider turn.',
      );
    }
    for (const message of turnMessages) {
      if (event.payload.reasoningContent !== undefined) {
        message.reasoningContent = event.payload.reasoningContent;
      }
      if (event.payload.reasoningSignature !== undefined) {
        message.reasoningSignature = event.payload.reasoningSignature;
      }
      if (event.payload.hostedWebSearchCalls !== undefined) {
        message.providerItems = event.payload.hostedWebSearchCalls
          .map((item) => structuredClone(item));
      }
    }
  }
}

export function attachToolCall(
  messages: ContextMessageContribution[],
  call: NonNullable<ModelMessage['toolCalls']>[number],
): void {
  const last = messages.at(-1);
  if (
    last?.message.role === 'assistant'
    && !last.message.toolCalls?.some((candidate) => candidate.callId === call.callId)
  ) {
    last.message.toolCalls = [...(last.message.toolCalls ?? []), call];
    return;
  }
  messages.push({
    contributionId: `tool-call:${call.callId}`,
    contributionKind: 'journalMessages',
    label: call.name,
    message: { role: 'assistant', content: '', toolCalls: [call] },
  });
}
