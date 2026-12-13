import type { NewSessionEvent } from '@achbit/protocol';
import type { LoopSnapshot } from './loopTypes.js';
import { estimateContextInput } from './contextBudget.js';
import type {
  ContextCompositionReceipt,
  ContextManagementSettings,
  ProviderRequest,
  RunRuntimeSnapshot,
  SessionEvent,
  WorkspaceBindingDisplay,
} from '@achbit/protocol';
import {
  buildConversationProviderRequest,
  runInputMessageEvent,
} from './contextComposer.js';
import type { PromptContributions } from './plugins.js';
import type { SessionState } from './reducer.js';

export type ContextCompactionRequestEvent = Extract<
  SessionEvent,
  { type: 'context.compaction.requested' }
>;

export interface PreparedContextCompaction {
  segment?: Extract<SessionEvent, { type: 'context.compacted' }>['payload']['segment'];
  request: ProviderRequest;
  receipt: Extract<ContextCompositionReceipt, { purpose: 'agent' | 'contextCompaction' }>;
}

const COMPACTION_INSTRUCTIONS = `Write a concise Markdown handoff for continuing the user's task.
Preserve the goal, confirmed decisions and plans, constraints, open questions, completed and pending work, and the identifiers, paths, commands, errors and tool results needed to continue.
Use the conversation's response language and preserve any explicit language request for the next turn. Distinguish facts, inferences and unknowns. Keep exact evidence references, note superseded conclusions, and describe past observations as past. Return only the handoff.`;

export function prepareContextCompaction(input: PromptContributions & {
  sessionId: string;
  runId: string;
  runtime: RunRuntimeSnapshot;
  workspaceBindings: readonly WorkspaceBindingDisplay[];
  directoryBindings?: readonly WorkspaceBindingDisplay[];
  events: readonly SessionEvent[];
  historyEvents?: readonly SessionEvent[];
  requestEvent: ContextCompactionRequestEvent;
  projectReply?: import('./projectMailbox.js').ConfirmedProjectReply;
  toolStage?: import('./plugins.js').SessionToolStage;
  optionalControlTools?: readonly string[];
}, signal?: AbortSignal): PreparedContextCompaction {
  signal?.throwIfAborted();
  const cutoff = input.requestEvent.payload.coveredThroughSequence;
  const sourceEvents = input.events.filter((event) => event.sequence <= cutoff);
  const previous = sourceEvents.findLast(event => event.type === 'context.compacted');
  let fromSequence = previous ? previous.payload.coveredThroughSequence + 1 : sourceEvents[0]?.sequence ?? 1;
  // A second /focus without new work re-reads the last original range. Never
  // summarize an already summarized model view just to change the focus.
  if (previous && input.requestEvent.payload.trigger === 'userFocus' && !sourceEvents.some(event =>
    event.sequence >= fromSequence && (event.type === 'message.committed' || event.type === 'tool.completed'
      || event.type === 'narrative.committed'))) {
    fromSequence = previous.payload.segment?.fromSequence ?? sourceEvents[0]!.sequence;
  }
  const facts = sourceEvents.filter(event => event.sequence >= fromSequence);
  const message = facts.find(event => event.type === 'message.committed');
  const call = facts.find(event => event.type === 'tool.completed');
  const run = facts.find(event => event.type === 'run.started');
  const segment = { fromSequence, revision: Math.max(cutoff, (input.requestEvent.sequence ?? cutoff + 1) - 1),
    ...(message ? { firstMessageId: message.payload.messageId } : {}),
    ...(call ? { firstCallId: call.callId } : {}),
    ...(run || call ? { firstRunId: (run ?? call)!.runId } : {}) };
  const focus = 'focus' in input.requestEvent.payload
    ? input.requestEvent.payload.focus
    : undefined;
  const { request, receipt } = buildConversationProviderRequest({
    sessionId: input.sessionId,
    runId: input.runId,
    runtime: input.runtime,
    events: sourceEvents,
    modelViewEvents: input.events,
    historyEvents: input.historyEvents,
    projectReply: input.projectReply && input.projectReply.sourceSequence <= cutoff ? input.projectReply : undefined,
    workspaceBindings: input.workspaceBindings,
    directoryBindings: input.directoryBindings,
    providerRequestId: input.requestEvent.payload.providerRequestId,
    purpose: 'contextCompaction',
    compactionFrom: fromSequence,
    responseConstraint: 'answerOnly',
    toolStage: input.toolStage,
    optionalControlTools: input.optionalControlTools,
    instructionProjectors: input.instructionProjectors,
    toolGuidance: input.toolGuidance,
    summaryInstruction: COMPACTION_INSTRUCTIONS + (focus
      ? `\n\nFocus the handoff on existing evidence relevant to:\n${focus}` : ''),
  });
  signal?.throwIfAborted();
  return { request, receipt, segment };
}

/** Resume a known failed summary at its original history boundary and focus. */
export function continueCompaction(snapshot: LoopSnapshot, sourceRequestId: string, runId: string,
  nextId: (kind: string) => string): NewSessionEvent[] {
  if (snapshot.state.providerTurns[sourceRequestId]?.purpose !== 'contextCompaction'
    || snapshot.events.some(event => event.type === 'context.compaction.requested' && event.runId === runId)) return [];
  const source = snapshot.events.find(event => event.type === 'context.compaction.requested'
    && event.payload.providerRequestId === sourceRequestId);
  if (source?.type !== 'context.compaction.requested') throw new Error('context_compaction_request_missing');
  const compactionId = nextId('compaction'), sessionId = snapshot.state.sessionId;
  const events: NewSessionEvent[] = [];
  if (source.payload.trigger === 'agent') {
    const previous = snapshot.events.find(event => event.type === 'context.compaction.scheduled'
      && event.payload.compactionId === source.payload.compactionId);
    if (previous?.type !== 'context.compaction.scheduled') throw new Error('context_compaction_schedule_missing');
    events.push({ type: 'context.compaction.scheduled', sessionId, payload: { ...previous.payload, compactionId } });
  }
  return [...events, { type: 'context.compaction.requested', sessionId, runId,
    payload: { ...source.payload, compactionId, providerRequestId: nextId('provider-request') } }];
}

export function pendingContextCompaction(
  events: readonly SessionEvent[],
  runId: string,
): ContextCompactionRequestEvent | null {
  const completed = new Set(events
    .filter((event): event is Extract<SessionEvent, { type: 'context.compacted' }> => (
      event.type === 'context.compacted' && event.runId === runId
    ))
    .map((event) => event.payload.compactionId));
  return [...events]
    .reverse()
    .find((event): event is ContextCompactionRequestEvent => (
      event.type === 'context.compaction.requested'
      && event.runId === runId
      && !completed.has(event.payload.compactionId)
    )) ?? null;
}

export function pressureCompactionCutoff(
  snapshot: { events: readonly SessionEvent[]; state: SessionState },
  runId: string,
  currentReceipt: ContextCompositionReceipt,
  runtime: RunRuntimeSnapshot,
  budget = runtime.provider.contextWindowTokens,
): number | null {
  const latestCheckpoint = [...snapshot.events].reverse().find((event): event is Extract<SessionEvent, { type: 'context.compacted' }> => event.type === 'context.compacted');
  if (estimateContextInput(snapshot, currentReceipt, runtime) + runtime.provider.maxOutputTokens < budget) return null;
  const input = runInputMessageEvent(snapshot.events, runId);
  if (!input) return null;
  const coveredThrough = latestCheckpoint?.payload.coveredThroughSequence ?? 0;
  const priorRunCutoff = input.sequence - 1;
  const priorJournalFacts = snapshot.events.some((event) => (
    event.sequence <= priorRunCutoff
    && event.sequence > coveredThrough
    && (event.type === 'message.committed' || event.type === 'narrative.committed')
  ));
  if (priorRunCutoff >= 1 && priorJournalFacts) return priorRunCutoff;

  const sameRunCutoff = snapshot.state.revision;
  if (sameRunCutoff <= coveredThrough) return null;
  const sameRunProgress = snapshot.events.some((event) => (
    event.sequence > Math.max(coveredThrough, input.sequence)
    && event.sequence <= sameRunCutoff
    && closesModelContextPrefix(event)
  ));
  return sameRunProgress ? sameRunCutoff : null;
}

export function scheduledContextCompaction(events: readonly SessionEvent[]): Extract<SessionEvent, { type: 'context.compaction.scheduled' }> | undefined {
  const started = new Set(events.flatMap(event => event.type === 'context.compaction.requested' ? [event.payload.compactionId] : []));
  return events.find((event): event is Extract<SessionEvent, { type: 'context.compaction.scheduled' }> =>
    event.type === 'context.compaction.scheduled' && !started.has(event.payload.compactionId));
}

export function automaticCompactionCutoff(
  snapshot: { events: readonly SessionEvent[]; state: SessionState },
  runId: string,
  receipt: ContextCompositionReceipt,
  runtime: RunRuntimeSnapshot,
  settings: ContextManagementSettings,
  boundary: 'nextRun' | 'idle',
): number | null {
  if (!settings.enabled || estimateContextInput(snapshot, receipt, runtime) < settings.thresholdTokens) return null;
  const input = runInputMessageEvent(snapshot.events, runId);
  if (!input) return null;
  const cutoff = boundary === 'nextRun' ? input.sequence - 1 : snapshot.state.revision;
  const checkpoint = snapshot.events.findLast(event => event.type === 'context.compacted');
  const coveredThrough = checkpoint?.payload.coveredThroughSequence ?? 0;
  return snapshot.events.some(event => event.sequence > coveredThrough && event.sequence <= cutoff
    && (event.type === 'message.committed' || event.type === 'narrative.committed' || event.type === 'tool.completed')) ? cutoff : null;
}

function closesModelContextPrefix(event: SessionEvent): boolean {
  return event.type === 'narrative.committed'
    || event.type === 'interaction.resolved'
    || event.type === 'plan.confirmed'
    || event.type === 'plan.revision.requested'
    || event.type === 'plan.cancelled'
    || event.type === 'plan.invalidated'
    || event.type === 'todo.updated'
    || event.type === 'artifacts.presented'
    || event.type === 'session.plugins.activated'
    || event.type === 'session.plugins.failed'
    || event.type === 'agent.control.completed'
    || event.type === 'session.control.completed'
    || event.type === 'wake.triggered'
    || event.type === 'agent.task.completed'
    || event.type === 'agent.message.received'
    || event.type === 'session.control.rejected'
    || event.type === 'tool.input-rejected'
    || event.type === 'tool.not-executed'
    || event.type === 'tool.completed';
}

// Keep the existing estimator export for contribution consumers.
export { estimateContextInput } from './contextBudget.js';
