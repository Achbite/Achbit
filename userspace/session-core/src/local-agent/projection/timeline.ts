import type { SessionState, ProviderTurnState } from '../reducer/state.js';
import type { TranscriptComposition, ActivityProjection, SessionProjection } from '@achbit/protocol';
import type { TimelineGroup } from '../transcriptPage.js';
import { providerTextStreamId } from '../streamIdentity.js';
import { isInternalOutput } from '../conversationHistory.js';


function timelineIndexes(state: SessionState, compositions: readonly TranscriptComposition[] = state.contextCompositions) {
  // Preserve first-match semantics while avoiding a full history scan per call.
  const firstBy = <T>(values: readonly T[], key: (value: T) => string) => {
    const result = new Map<string, T>();
    for (const value of values) if (!result.has(key(value))) result.set(key(value), value);
    return result;
  };
  const requestKey = (value: { runId: string; providerRequestId: string }) => JSON.stringify([value.runId, value.providerRequestId]);
  const activities = Object.values(state.activities);
  const approvals = new Map<string, ActivityProjection[]>();
  for (const activity of activities) if (activity.kind === 'approval' && activity.callId) {
    const group = approvals.get(activity.callId) ?? [];
    group.push(activity); approvals.set(activity.callId, group);
  }
  for (const group of approvals.values()) group.sort((a, b) => a.sequence - b.sequence);
  const messages = state.messages.filter(message => message.role === 'assistant');
  return {
    requestKey, approvals,
    compositions: firstBy(compositions, requestKey),
    messages: firstBy(messages, requestKey),
    messageIds: firstBy(messages, message => JSON.stringify([message.messageId, message.providerRequestId])),
    narratives: firstBy(state.narratives, requestKey),
    narrativeIds: firstBy(state.narratives, narrative => JSON.stringify([narrative.narrativeId, narrative.providerRequestId])),
    plans: firstBy(state.plans, plan => plan.callId),
    calls: firstBy(activities.filter(activity => activity.kind === 'tool' || activity.kind === 'interaction'), activity => activity.callId!),
  };
}

export function projectTimeline(state: SessionState, compositions?: readonly TranscriptComposition[]): SessionProjection['timeline'] {
  return timelineGroups(state, compositions).flatMap(group => group.items);
}

export function timelineGroups(state: SessionState, compositions?: readonly TranscriptComposition[]): TimelineGroup[] {
  const index = timelineIndexes(state, compositions);
  const groups: TimelineGroup[] = [];
  for (const message of state.messages) {
    if (message.role !== 'user' && !(message.role === 'assistant' && message.branchOrigin)) continue;
    groups.push({
      sequence: message.sequence, runId: message.runId,
      items: [{
        kind: 'message',
        timelineId: `message:${message.messageId}`,
        sequence: message.sequence,
        messageId: message.messageId,
        ...(message.role === 'assistant' ? {
          streamId: providerTextStreamId(state.sessionId, message.runId, message.providerRequestId),
        } : {}),
      }],
    });
  }
  for (const activity of Object.values(state.activities)) {
    if (activity.kind !== 'agent') continue;
    groups.push({ sequence: activity.sequence, runId: activity.runId, items: [{ kind: 'toolGroup',
      timelineId: activity.activityId, sequence: activity.sequence, activityIds: [activity.activityId] }] });
  }
  for (const turn of Object.values(state.providerTurns)) {
    if (isInternalOutput(turn)) continue;
    if (turn.purpose === 'contextCompaction' || turn.outcome !== 'completed' && !turn.toolCallInputs?.length) continue;
    const composition = index.compositions.get(index.requestKey(turn));
    if (!composition) throw new Error('provider_turn_composition_missing');
    if (turn.purpose === 'approvalReview' || turn.outcome !== 'completed') {
      // Reviews expose evidence calls, not their reasoning or decision JSON.
      // Truncated turns expose rejected calls, never partial assistant output.
      const callIds = turn.orderedOutputBlocks
        ? turn.orderedOutputBlocks.flatMap(block => block.kind === 'toolCall' || block.kind === 'toolCallRejected' ? [block.callId] : [])
        : turn.toolCallInputs?.map(call => call.callId) ?? turn.orderedCallIds ?? [];
      const item = providerToolGroup(turn, callIds, index);
      if (item) groups.push({ sequence: composition.sequence, runId: turn.runId, items: [item] });
      continue;
    }
    if (turn.orderedOutputBlocks) {
      const items = projectOrderedProviderTurnTimeline(state, turn, index);
      if (items.length > 0) groups.push({ sequence: composition.sequence, runId: turn.runId, items });
      continue;
    }
    const items: SessionProjection['timeline'] = [];
    const message = index.messages.get(index.requestKey(turn));
    if (message) {
      items.push({
        kind: 'message',
        timelineId: `message:${message.messageId}`,
        sequence: message.sequence,
        messageId: message.messageId,
        streamId: providerTextStreamId(state.sessionId, turn.runId, turn.providerRequestId),
      });
    }
    const narrative = index.narratives.get(index.requestKey(turn));
    if (narrative) {
      items.push({
        kind: 'narrative',
        timelineId: `provider-turn:${turn.providerRequestId}:narrative`,
        sequence: narrative.sequence,
        providerRequestId: turn.providerRequestId,
        narrativeId: narrative.narrativeId,
        streamId: providerTextStreamId(state.sessionId, turn.runId, turn.providerRequestId),
      });
    }
    const orderedCallIds = turn.toolCallInputs?.map((call) => call.callId) ?? turn.orderedCallIds ?? [];
    for (const callId of orderedCallIds) {
      const plan = index.plans.get(callId);
      if (!plan) continue;
      items.push({
        kind: 'plan',
        timelineId: `provider-turn:${turn.providerRequestId}:plan:${callId}`,
        sequence: plan.sequence,
        providerRequestId: turn.providerRequestId,
        planId: plan.planId,
        revision: plan.revision,
      });
    }
    const toolGroup = providerToolGroup(turn, orderedCallIds, index);
    if (toolGroup) items.push(toolGroup);
    if (items.length > 0) groups.push({ sequence: composition.sequence, runId: turn.runId, items });
  }
  return groups.sort((left, right) => left.sequence - right.sequence);
}

function providerToolGroup(
  turn: ProviderTurnState,
  callIds: readonly string[],
  index: ReturnType<typeof timelineIndexes>,
): Extract<SessionProjection['timeline'][number], { kind: 'toolGroup' }> | undefined {
  const activities = callIds.flatMap(callId => callActivities(index, callId));
  if (!activities.length) return undefined;
  return {
    kind: 'toolGroup', timelineId: `provider-turn:${turn.providerRequestId}:tools`,
    sequence: Math.max(...activities.map(activity => activity.sequence)),
    providerRequestId: turn.providerRequestId,
    activityIds: activities.map(activity => activity.activityId),
  };
}

// A Session-owned dispatch can have an approval without a Kernel tool activity.
function callActivities(index: ReturnType<typeof timelineIndexes>, callId: string): ActivityProjection[] {
  const approvals = index.approvals.get(callId) ?? [];
  const call = index.calls.get(callId);
  return call ? [...approvals, call] : approvals;
}

function projectOrderedProviderTurnTimeline(
  state: SessionState,
  turn: ProviderTurnState,
  index: ReturnType<typeof timelineIndexes>,
): SessionProjection['timeline'] {
  const items: SessionProjection['timeline'] = [];
  let groupedActivities: ActivityProjection[] = [];
  let activityGroupIndex = 0;
  const flushActivities = (): void => {
    if (groupedActivities.length === 0) return;
    items.push({
      kind: 'toolGroup',
      timelineId: `provider-turn:${turn.providerRequestId}:activities:${activityGroupIndex}`,
      sequence: Math.max(...groupedActivities.map((activity) => activity.sequence)),
      providerRequestId: turn.providerRequestId,
      activityIds: groupedActivities.map((activity) => activity.activityId),
    });
    activityGroupIndex += 1;
    groupedActivities = [];
  };
  for (const block of turn.orderedOutputBlocks ?? []) {
    switch (block.kind) {
      case 'reasoning':
        break;
      case 'narrative': {
        flushActivities();
        const narrative = index.narrativeIds.get(JSON.stringify([block.narrativeId, turn.providerRequestId]));
        if (!narrative) throw new Error('provider_output_narrative_missing');
        items.push({
          kind: 'narrative',
          timelineId: `provider-turn:${turn.providerRequestId}:narrative:${block.outputIndex}`,
          sequence: narrative.sequence,
          providerRequestId: turn.providerRequestId,
          narrativeId: narrative.narrativeId,
          outputIndex: block.outputIndex,
          streamId: providerTextStreamId(
            state.sessionId, turn.runId, turn.providerRequestId, block.outputIndex,
          ),
        });
        break;
      }
      case 'finalMessage': {
        flushActivities();
        const message = index.messageIds.get(JSON.stringify([block.messageId, turn.providerRequestId]));
        if (!message) throw new Error('provider_output_final_message_missing');
        items.push({
          kind: 'message',
          timelineId: `message:${message.messageId}`,
          sequence: message.sequence,
          messageId: message.messageId,
          outputIndex: block.outputIndex,
          streamId: providerTextStreamId(
            state.sessionId, turn.runId, turn.providerRequestId, block.outputIndex,
          ),
        });
        break;
      }
      case 'providerHosted': {
        const activity = state.activities[block.activityId];
        if (!activity || activity.kind !== 'providerHosted') {
          throw new Error('provider_hosted_activity_missing');
        }
        groupedActivities.push(activity);
        break;
      }
      case 'toolCallRejected':
      case 'toolCall': {
        const plan = index.plans.get(block.callId);
        if (plan) {
          flushActivities();
          items.push({
            kind: 'plan',
            timelineId: `provider-turn:${turn.providerRequestId}:plan:${block.callId}`,
            sequence: plan.sequence,
            providerRequestId: turn.providerRequestId,
            planId: plan.planId,
            revision: plan.revision,
          });
          break;
        }
        groupedActivities.push(...callActivities(index, block.callId));
        break;
      }
    }
  }
  flushActivities();
  return items;
}
