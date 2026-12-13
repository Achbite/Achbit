import type { SessionEvent, SessionProjection } from '@achbit/protocol';
import { type SessionState, assertCurrentRun, writableRecord, approvalActivityId } from './state.js';
import { reduceWorkspaceBindings } from '../resourceProjection.js';


export function queuedInput(event: Extract<SessionEvent, { type: 'input.queued' }>, status: 'queued' | 'notApplied'): SessionProjection['queuedInputs'][number] {
  return {
    ...event.payload,
    runId: event.runId,
    filesystemReferences: (event.payload.filesystemReferences ?? []).map((reference) => ({ ...reference })),
    pluginSelections: (event.payload.pluginSelections ?? []).map((selection) => ({ ...selection })),
    sequence: event.sequence,
    createdAt: event.occurredAt,
    status,
  };
}

export function runInputTitle(message: { content: string; filesystemReferences: ReadonlyArray<{ displayName: string }> }) {
  return message.content.trim() ? message.content : message.filesystemReferences.map(ref => ref.displayName).join(', ');
}

export function applyRunTimingUpdated(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'run.timing.updated' }>,
): void {
  assertCurrentRun(next, event.runId, 'run_timing_run_mismatch');
  // Same own data property as a computed object-literal key, including unusual IDs.
  Object.defineProperty(writableRecord(next, 'runTimings'), event.runId, {
    value: { ...structuredClone(event.payload), runId: event.runId }, enumerable: true, writable: true, configurable: true,
  });
}

export function applyInputQueued(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'input.queued' }>,
): void {
  assertCurrentRun(next, event.runId, 'queued_input_run_not_current');
  if (!['running', 'waiting'].includes(next.run!.status)) throw new Error('queued_input_run_not_active');
  if (next.queuedInputs.some((input) => input.messageId === event.payload.messageId)) {
    throw new Error('queued_input_duplicate');
  }
  next.queuedInputs = [...next.queuedInputs, queuedInput(event, 'queued')];
}

export function applyRunHostRebound(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'run.host.rebound' }>,
): void {
  const binding = next.run?.hostBinding;
  if (next.run?.runId !== event.runId || next.run.status !== 'waiting'
    || binding?.hostInstanceId !== event.payload.previousBinding.hostInstanceId
    || binding?.windowLabel !== event.payload.previousBinding.windowLabel) throw new Error('host_rebind_state_invalid');
  next.run = { ...next.run, hostBinding: { ...event.payload.hostBinding } };
  next.runToolViews = { ...next.runToolViews, [event.runId]: structuredClone(event.payload.toolView) };
}

export function applyInputAccepted(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'input.accepted' }>,
): void {
  next.acceptedInputs = { ...next.acceptedInputs };
  const queued = next.queuedInputs.find(item => item.commandId === event.payload.commandId);
  const interaction = queued?.interactionId ? next.interactions.find(item => item.interactionId === queued.interactionId) : undefined;
  if (queued?.interactionId && (!interaction || interaction.status !== 'answered')) throw new Error('queued_interaction_response_missing');
  next.acceptedInputs[event.payload.commandId] = { messageId: event.payload.messageId,
    ...(interaction ? { replyToInteraction: { interactionId: interaction.interactionId, prompt: interaction.prompt } } : {}) };
}

export function applyApprovalReviewed(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'approval.reviewed' }>,
): void {
  const pending = next.pendingApprovals.find(item => item.approvalId === event.payload.approvalId && item.callId === event.callId);
  if (!pending) throw new Error('approval_review_request_missing');
  const review = { decision: event.payload.decision, reason: event.payload.reason };
  const activityId = approvalActivityId(event.payload.approvalId);
  const activity = next.activities[activityId];
  // A first malformed reply gets one format correction. Keep its diagnostic on the
  // activity; only the final verdict belongs in the pending decision shown to people.
  if (pending.preview.reviewPolicy?.subject === 'subagentCapacity' || event.payload.error?.code !== 'approval_review_invalid' || activity.approvalReview) {
    next.pendingApprovals = next.pendingApprovals.map(item => item.approvalId === event.payload.approvalId
      ? { ...item, preview: { ...item.preview, review } } : item);
  }
  writableRecord(next, 'activities')[activityId] = { ...activity, approvalReview: review };
}

export function applySessionCreated(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'session.created' }>,
): void {
  if (event.payload.subagentSettings) next.subagentSettings = structuredClone(event.payload.subagentSettings);
  if (event.payload.recipe) next.recipe = structuredClone(event.payload.recipe);
  next.permissionOverrides = structuredClone(event.payload.recipe?.permissions ?? {});
  if (event.payload.agentContext) next.agentContext = structuredClone(event.payload.agentContext);
  next.modelSettings = event.payload.profileId
    ? { profileId: event.payload.profileId, reasoningEffortOverride: event.payload.recipe?.reasoningEffort ?? null } : null;
  next.display = { creationTitle: event.payload.displayTitle };
  Object.assign(next, reduceWorkspaceBindings(next, event));
}

export function applyWorkspaceChange(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'session.workspaces.updated' | 'session.directory-index.attached' | 'session.directory-index.detached' }>,
): void {
  Object.assign(next, reduceWorkspaceBindings(next, event));
  if (next.run && ['running', 'waiting'].includes(next.run.status)) {
    next.run = { ...next.run, workspaceBindings: structuredClone(next.workspaceBindings) };
  }
}
