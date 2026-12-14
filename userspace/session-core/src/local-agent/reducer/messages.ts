import {
  type SessionState, type ReplayIndexes, requiredProviderTurn, assertRunningRun, writableRecord,
  recordProviderCallFact, interactionActivityId, settleActivity,
} from './state.js';
import { type SessionEvent, SESSION_CONTROL_INTERACTION_REQUEST } from '@achbit/protocol';
import { assertProviderMessageReference } from './providerOutput.js';


export function applyMessageCommitted(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'message.committed' }>,
  replay: ReplayIndexes | undefined,
): void {
  if (!replay) next.messages = [...next.messages];
  next.acceptedInputs = { ...next.acceptedInputs };
  {
    next.queuedInputs = next.queuedInputs.filter((input) => input.messageId !== event.payload.messageId);
    const acceptedInput = Object.entries(next.acceptedInputs).find(([, input]) => input.messageId === event.payload.messageId);
    const replyToInteraction = acceptedInput?.[1].replyToInteraction;
    if (replyToInteraction && event.payload.role !== 'user') throw new Error('interaction_response_role_invalid');
    if (acceptedInput) delete next.acceptedInputs[acceptedInput[0]];
    const common = {
      messageId: event.payload.messageId,
      ...(event.payload.branchOrigin ? {branchOrigin: {...event.payload.branchOrigin}} : {}),
      ...(event.payload.role === 'user' && acceptedInput ? { commandId: acceptedInput[0] } : {}),
      content: event.payload.content,
      ...(event.payload.guidanceReferences?.length ? {guidanceReferences:structuredClone(event.payload.guidanceReferences)} : {}),
      filesystemReferences: (event.payload.filesystemReferences ?? []).map((reference) => ({
        ...reference,
      })),
      pluginSelections: (event.payload.pluginSelections ?? []).map((selection) => ({
        ...selection,
      })),
      feedback: null,
      sequence: event.sequence,
      createdAt: event.occurredAt,
      ...(replyToInteraction ? { replyToInteraction: { ...replyToInteraction } } : {}),
    };
    if (event.payload.role === 'assistant') {
      if (!event.runId) throw new Error('assistant_message_run_identity_missing');
      if (event.payload.branchOrigin) {
        // Branch rows are read-only history in a fresh journal. No provider
        // state, run or costs are replayed into the destination.
        const origin = event.payload.branchOrigin;
        const expected = `branch-reply:${origin.sequence}`;
        if (!replay || next.run || origin.sessionId === event.sessionId || origin.messageId !== common.messageId
          || event.runId !== expected || event.payload.providerRequestId !== expected) throw new Error('branch_reply_invalid');
        next.messages.push({ ...common, role: 'assistant', runId: expected, providerRequestId: expected });
        return;
      }
      const turn = requiredProviderTurn(
        next,
        event.runId,
        event.payload.providerRequestId,
        'agent',
      );
      assertProviderMessageReference(
        turn,
        'finalMessage',
        event.payload.messageId,
        event.payload.content,
      );
      next.messages.push({
        ...common,
        role: 'assistant',
        runId: event.runId,
        providerRequestId: event.payload.providerRequestId,
      });
    } else {
      if (event.payload.role === 'user' && event.runId && event.payload.filesystemReferences?.length) {
        assertRunningRun(next, event.runId, 'input_resources_run_not_active');
      }
      next.messages.push({
        ...common,
        role: event.payload.role,
        ...(event.payload.assignmentTaskId ? {assignmentTaskId:event.payload.assignmentTaskId} : {}),
        ...(event.runId ? { runId: event.runId } : {}),
      });
    }
  }
}

export function applyMessageFeedbackUpdated(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'message.feedback.updated' }>,
  replay: ReplayIndexes | undefined,
): void {
  if (!replay) next.messages = [...next.messages];
  const index = next.messages.findIndex((message) => message.messageId === event.payload.messageId);
  if (index < 0 || next.messages[index].role !== 'assistant') {
    throw new Error('message_feedback_target_missing');
  }
  next.messages[index] = { ...next.messages[index], feedback: event.payload.feedback };
}

export function applyNarrativeCommitted(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'narrative.committed' }>,
  replay: ReplayIndexes | undefined,
): void {
  if (!replay) next.narratives = [...next.narratives];
  assertProviderMessageReference(
    requiredProviderTurn(next, event.runId, event.payload.providerRequestId, 'agent'),
    'narrative',
    event.payload.narrativeId,
    event.payload.content,
  );
  next.narratives.push({
    narrativeId: event.payload.narrativeId,
    runId: event.runId,
    providerRequestId: event.payload.providerRequestId,
    content: event.payload.content,
    sequence: event.sequence,
    createdAt: event.occurredAt,
  });
}

export function applyInteractionRequested(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'interaction.requested' }>,
): void {
  writableRecord(next, 'activities');
  recordProviderCallFact(
    next,
    event.callId,
    event.runId,
    event.payload.providerCallId,
    SESSION_CONTROL_INTERACTION_REQUEST,
    event.sequence,
  );
  if (next.interactions.some(item => item.interactionId === event.payload.interactionId)) throw new Error('interaction_duplicate');
  next.interactions = [...next.interactions, {
    interactionId: event.payload.interactionId,
    runId: event.runId,
    callId: event.callId,
    kind: event.payload.kind,
    prompt: event.payload.prompt,
    allowFreeform: event.payload.allowFreeform,
    ...(event.payload.mode ? { mode: event.payload.mode } : {}),
    status: 'pending',
    ...(event.payload.options
      ? { options: event.payload.options.map((option) => ({ ...option })) }
      : {}),
    sequence: event.sequence,
    createdAt: event.occurredAt,
  }];
  next.activities[interactionActivityId(event.payload.interactionId)] = {
    activityId: interactionActivityId(event.payload.interactionId),
    kind: 'interaction',
    status: 'waiting',
    label: event.payload.prompt,
    runId: event.runId,
    callId: event.callId,
    sequence: event.sequence,
  };
}

export function applyInteractionResolved(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'interaction.resolved' }>,
): void {
  const interaction = next.interactions.find(item => item.interactionId === event.payload.interactionId
    && item.runId === event.runId && item.status === 'pending');
  if (!interaction) throw new Error('interaction_request_missing');
  next.acceptedInputs = { ...next.acceptedInputs };
  const input = next.acceptedInputs[event.payload.commandId];
  const queued = next.queuedInputs.find(item => item.commandId === event.payload.commandId
    && item.interactionId === interaction.interactionId && item.text === event.payload.response);
  if (!input && !queued) throw new Error('interaction_response_input_missing');
  if (input) next.acceptedInputs[event.payload.commandId] = { ...input, replyToInteraction: {
    interactionId: interaction.interactionId, prompt: interaction.prompt,
  } };
  next.interactions = next.interactions.map(item => item === interaction
    ? { ...item, status: 'answered', response: event.payload.response } : item);
  settleActivity(next, interactionActivityId(event.payload.interactionId), 'completed');
}
