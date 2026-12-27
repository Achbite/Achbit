import {
  type SessionState, type ReplayIndexes, recordOwnership, writableRecord, assertCurrentRun,
  assertRunningRun, settleUnrecordedTool, requiredRunRuntimeSnapshot, type ArchivedReadingFacts,
  emptySessionState,
} from './reducer/state.js';
import {
  type SessionEvent, validatePermissionPatches, type SessionProjection, type TranscriptFacts,
  type TranscriptPage, type TranscriptContent, type TranscriptComposition,
} from '@achbit/protocol';
import { terminalProcessSource, deliveryRef } from './processDelivery.js';
import { projectRunLifecycleEvent, reduceRunLifecycle } from './runLifecycle.js';
import { applyProviderAttemptUpdated, applyProviderTurnSettled } from './reducer/providerTurns.js';
import {
  applyRunTimingUpdated, applyInputQueued, applyRunHostRebound, applyInputAccepted,
  applyApprovalReviewed, applySessionCreated, applyWorkspaceChange, queuedInput,
} from './reducer/session.js';
import {
  applyRunStarted, applyRunFinishing, applyRunRuntimeReleaseFailed, applyRunRuntimeReleased,
  applyRunSettled,
} from './reducer/runs.js';
import {
  applyMessageCommitted, applyMessageFeedbackUpdated, applyNarrativeCommitted,
  applyInteractionRequested, applyInteractionResolved,
} from './reducer/messages.js';
import {
  applyPlanPublished, updatePlan, applyPlanConfirmed, applyPlanRevisionRequested, applyPlanCancelled,
  applyPlanSuperseded, planFor, invalidatePlan,
} from './reducer/plans.js';
import {
  applyArtifactsPresented, applyTodoUpdated, applyToolRequested, applyToolStarted,
  applyApprovalRequested, applyApprovalResolved, applyToolCompleted, applyToolNotExecuted,
  applyToolInterrupted,
} from './reducer/tools.js';
import { projectProcess } from './projection/tools.js';
import { reduceAgentLifetime, type AgentLifetime, isAgentLifetimeEvent } from './agentLifecycle.js';
import { recordAgentActivity, applyAgentControlCompleted, recordAgentMessageActivity } from './reducer/agents.js';
import {
  applySessionPluginsRequested, applySessionPluginsPreparing, applySessionPluginsActivated,
  applySessionControlRejected,
} from './reducer/plugins.js';
import { applyContextCompacted, applyContextComposed, applyContextUpdated } from './reducer/context.js';
import { projectSession, projectTranscriptRun, transcriptContent } from './projection/session.js';
import { timelineGroups } from './projection/timeline.js';
import { activeConversationEvents, activeSessionEvents } from './conversationHistory.js';
import { selectTranscriptPage } from './transcriptPage.js';
import { withProviderCompletion, withProviderUsage } from './projection/usage.js';


export function reduceSession(previous: SessionState, event: SessionEvent): SessionState {
  return reduceSessionEvent(previous, event);
}

function reduceSessionEvent(previous: SessionState, event: SessionEvent, replay?: ReplayIndexes, readPlanOnly = false): SessionState {
  if (event.sessionId !== previous.sessionId) throw new Error('session_event_identity_mismatch');
  if (event.sequence !== previous.revision + 1) throw new Error('session_event_sequence_gap');

  const next: SessionState = { ...previous, revision: event.sequence };
  recordOwnership.set(next, replay ? 'exclusive' : new Set());
  const terminalSource = terminalProcessSource(event);
  if (terminalSource) writableRecord(next, 'processResultCarriers')[terminalSource.id] = {
    job: deliveryRef(terminalSource.job), sequence: terminalSource.sequence,
  };
  const lifecycleEvent = readPlanOnly ? null : projectRunLifecycleEvent(event);
  const lifecycle = lifecycleEvent ? reduceRunLifecycle({
    run: previous.run ? { runId: previous.run.runId, status: previous.run.status,
      ...(previous.run.waitingReason ? { waitingReason: previous.run.waitingReason } : {}) } : null,
    pendingInteractions: previous.interactions.filter(item => item.status === 'pending'),
    pendingPlan: previous.pendingPlan,
    pendingApprovals: previous.pendingApprovals,
    pendingApproval: previous.pendingApproval,
  }, lifecycleEvent) : null;

  switch (event.type) {
    case 'provider.attempt.updated':
      applyProviderAttemptUpdated(next, event, replay);
      break;
    case 'run.timing.updated':
      applyRunTimingUpdated(next, event);
      break;
    case 'run.failure.recorded':
      assertCurrentRun(next, event.runId, 'failure_snapshot_run_mismatch');
      if (event.payload.revision > previous.revision) throw new Error('failure_snapshot_revision_invalid');
      next.failureSnapshots = { ...next.failureSnapshots, [event.runId]: structuredClone(event.payload) };
      break;
    case 'input.queued':
      applyInputQueued(next, event);
      break;
    case 'run.host.rebound':
      applyRunHostRebound(next, event);
      break;
    case 'run.tools.prepared':
      assertRunningRun(next, event.runId, 'run_tool_view_run_not_active');
      next.runToolViews = { ...next.runToolViews, [event.runId]: structuredClone(event.payload.toolView) };
      break;
    case 'input.accepted':
      applyInputAccepted(next, event);
      break;
    case 'session.permissions.updated':
      validatePermissionPatches(event.payload.patches);
      next.permissionOverrides = { ...next.permissionOverrides, ...event.payload.patches };
      break;
    case 'approval.revoked':
      next.shellAuthorizations = next.shellAuthorizations.filter(grant => grant.authorityId !== event.payload.authorityId);
      break;
    case 'approval.reviewed':
      applyApprovalReviewed(next, event);
      break;
    case 'session.collaboration.updated':
      next.collaborationRole = event.payload.role;
      break;
    case 'session.mode.updated':
      next.mode = event.payload.mode;
      break;
    case 'session.model-settings.updated':
      next.modelSettings = { ...event.payload.settings };
      break;
    case 'session.subagent-settings.updated':
      next.subagentSettings = structuredClone(event.payload.settings);
      break;
    case 'session.created':
      applySessionCreated(next, event);
      break;
    case 'session.workspaces.updated':
    case 'session.directory-index.attached':
    case 'session.directory-index.detached':
      applyWorkspaceChange(next, event);
      break;
    case 'run.started':
      applyRunStarted(next, event, lifecycle, replay);
      break;
    case 'message.committed':
      applyMessageCommitted(next, event, replay);
      break;
    case 'message.feedback.updated':
      applyMessageFeedbackUpdated(next, event, replay);
      break;
    case 'narrative.committed':
      applyNarrativeCommitted(next, event, replay);
      break;
    case 'interaction.requested':
      applyInteractionRequested(next, event);
      break;
    case 'interaction.resolved':
      applyInteractionResolved(next, event);
      break;
    case 'plan.published':
      applyPlanPublished(next, event);
      break;
    case 'plan.review.requested':
      updatePlan(next, event.payload.planId, event.payload.revision, plan => ({ ...plan,
        review: { status: 'reviewing', providerRequestId: event.payload.providerRequestId }, updatedAt: event.occurredAt }));
      break;
    case 'plan.reviewed':
      updatePlan(next, event.payload.planId, event.payload.revision, plan => ({ ...plan,
        review: { status: 'completed', providerRequestId: event.payload.providerRequestId,
          decision: event.payload.decision, reason: event.payload.reason,
          ...(event.payload.error ? { error: structuredClone(event.payload.error) } : {}) }, updatedAt: event.occurredAt }));
      break;
    case 'plan.confirmed':
      applyPlanConfirmed(next, event);
      break;
    case 'plan.revision.requested':
      applyPlanRevisionRequested(next, event);
      break;
    case 'plan.cancelled':
      applyPlanCancelled(next, event);
      break;
    case 'plan.superseded':
      applyPlanSuperseded(next, event);
      break;
    case 'plan.invalidated':
      if (!['published', 'confirmed', 'revisionRequested'].includes(
        planFor(next, event.payload.planId, event.payload.revision).status,
      )) throw new Error('plan_invalidation_state_invalid');
      invalidatePlan(next, event.payload, event);
      break;
    case 'artifacts.presented':
      applyArtifactsPresented(next, event, replay);
      break;
    case 'todo.updated':
      applyTodoUpdated(next, event, replay);
      break;
    case 'tool.requested':
      applyToolRequested(next, event);
      break;
    case 'tool.started':
      applyToolStarted(next, event);
      break;
    case 'approval.requested':
      applyApprovalRequested(next, event);
      break;
    case 'approval.resolved':
      applyApprovalResolved(next, event);
      break;
    case 'tool.input-rejected': {
      settleUnrecordedTool(next, event.callId, 'rejected', {
        inputRejection: structuredClone(event.payload.rejection.error),
      });
      break;
    }
    case 'process.updated': {
      writableRecord(next, 'processes')[event.payload.job.jobId] = structuredClone(event.payload.job);
      projectProcess(next, event.payload.job);
      break;
    }
    case 'tool.completed':
      applyToolCompleted(next, event, replay);
      break;
    case 'tool.not-executed':
      applyToolNotExecuted(next, event);
      break;
    case 'tool.interrupted':
      applyToolInterrupted(next, event);
      break;
    case 'agent.task.created':
      assertRunningRun(next, event.runId, 'agent_task_run_not_active');
      Object.assign(next, reduceAgentLifetime(next, event));
      recordAgentActivity(writableRecord(next, 'activities'), next.agentTasks, event, 'started');
      break;
    case 'agent.task.started':
    case 'agent.task.completed':
    case 'agent.closed':
      Object.assign(next, reduceAgentLifetime(next, event));
      if (event.type === 'agent.task.completed') recordAgentActivity(writableRecord(next, 'activities'), next.agentTasks, event, 'completed');
      break;
    case 'agent.control.completed':
    case 'session.control.completed':
      applyAgentControlCompleted(next, event);
      break;
    case 'process.wait.changed':
      if (next.run?.runId !== event.runId || !['running', 'waiting'].includes(next.run.status)) throw new Error('wake_run_not_active');
      if (event.payload.phase === 'waiting') next.processWait = { runId: event.runId, jobIds: [...event.payload.jobIds] };
      else delete next.processWait; // Review/resumed means the Loop can do other work again.
      break;
    case 'wake.scheduled':
    case 'wake.cancelled':
    case 'wake.triggered':
      if (next.run?.runId !== event.runId || !['running', 'waiting'].includes(next.run.status)) throw new Error('wake_run_not_active');
      break;
    case 'agent.message.received':
      if (next.run?.runId !== event.runId || !['running', 'waiting'].includes(next.run.status)) throw new Error('agent_message_run_not_active');
      recordAgentMessageActivity(next, event);
      break;
    case 'session.plugins.requested':
      applySessionPluginsRequested(next, event);
      break;
    case 'session.plugins.preparing':
    case 'session.plugins.failed':
      applySessionPluginsPreparing(next, event, replay);
      break;
    case 'session.plugins.activated':
      applySessionPluginsActivated(next, event);
      break;
    case 'session.control.rejected':
      applySessionControlRejected(next, event);
      break;
    case 'context.compaction.scheduled':
      break;
    case 'context.compaction.requested':
      assertRunningRun(next, event.runId, 'context_compaction_run_not_active');
      break;
    case 'context.compacted':
      applyContextCompacted(next, event);
      break;
    case 'context.composed':
      applyContextComposed(next, event, replay);
      break;
    case 'provider.turn.settled':
      applyProviderTurnSettled(next, event, replay);
      break;
    case 'context.updated':
      applyContextUpdated(next, event, replay);
      break;
    case 'run.waiting':
      assertCurrentRun(next, event.runId, 'run_workspace_snapshot_missing');
      break;
    case 'run.finishing':
      applyRunFinishing(next, event, lifecycle);
      break;
    case 'run.runtime.release_failed':
      applyRunRuntimeReleaseFailed(next, event);
      break;
    case 'run.runtime.released':
      applyRunRuntimeReleased(next, event);
      break;
    case 'run.settled':
      applyRunSettled(next, event);
      break;
  }
  if (lifecycle?.run && next.run) {
    const { waitingReason: _waitingReason, ...run } = next.run;
    next.run = { ...run, ...lifecycle.run };
  }
  if (next.run) {
    const provider = requiredRunRuntimeSnapshot(next, next.run.runId).provider;
    // Lifecycle transitions preserve the explicitly selected GUI target.
    const binding = event.type === 'run.started' || event.type === 'run.host.rebound'
      ? next.run.hostBinding : previous.run?.hostBinding;
    next.run = {
      ...next.run,
      ...(binding ? { hostBinding: { ...binding } } : {}),
      ...(provider.reasoningEffort ? { reasoningEffort: provider.reasoningEffort } : {}),
      ...(provider.thinking ? { thinking: provider.thinking } : {}),
    };
  }
  next.pendingApproval = next.pendingApprovals[0] ?? null;
  if (replay && 'callId' in event && event.callId) {
    const fact = next.providerCallFacts[event.callId];
    if (fact?.sequence === event.sequence) replay.calls.push([event.callId, fact]);
  }
  recordOwnership.delete(next);
  return next;
}


export function recoverSession(sessionId: string, events: readonly SessionEvent[]): SessionState {
  return replaySession(sessionId, events, false);
}

// An interrupted handoff may still owe physical cleanup. Only a cold read advertises
// this retry. Opening the Actor completes recovery before accepting a successor.
function inspectArchivedRun(state: SessionState, inspect?: (state: SessionState) => void) {
  const run = state.run;
  if (run?.status === 'releasing') {
    const pending = state.pendingRunSettlements[run.runId];
    if (pending?.outcome === 'cancelled' && pending.reassess) state.run = { ...run, approvalRecovery: 'retry' };
  }
  if (state.pendingApprovals.length) inspect?.(state);
}

export function projectSessionHistory(sessionId: string, events: readonly SessionEvent[], reading?: ArchivedReadingFacts,
  inspect?: (state: SessionState) => void): SessionProjection {
  const state = replaySession(sessionId, events, true, undefined, undefined, reading);
  inspectArchivedRun(state, inspect);
  return projectSession(state);
}

export function projectTranscriptFacts(sessionId: string, facts: TranscriptFacts, around = facts.end): TranscriptPage {
  return transcriptPageAt(projectTranscriptTurn(sessionId, facts), around);
}

export function projectTranscriptTurn(sessionId: string, facts: TranscriptFacts, inspect?: (state: SessionState) => void) {
  const { events, compositions, tip, ...range } = facts;
  if (range.sessionId !== sessionId || events[0]?.type !== 'session.created' || events[0].sequence !== 1
    || !(range.start >= 1 && range.start <= range.end && range.end <= range.revision)) throw new Error('conversation_transcript_range_invalid');
  const slots = [...events.filter(e => e.sequence >= range.start && e.sequence <= range.end), ...compositions].map(e => e.sequence).sort((a,b) => a-b);
  if (slots.length !== range.end - range.start + 1 || slots.some((n,i) => n !== range.start + i)) throw new Error('session_event_sequence_gap');
  const edits = events.flatMap(e => e.type === 'conversation.revised' ? [e.payload] : []);
  const visible = compositions.filter(c => !edits.some(e => c.sequence >= e.fromSequence && c.sequence <= e.throughSequence));
  const receipts = new Map(visible.map(c => [c.providerRequestId,c]));
  if (receipts.size !== visible.length) throw new Error('provider_request_receipt_duplicate');
  const state = replaySession(sessionId, events, true, range, receipts);
  const groups = timelineGroups(state, visible);
  if (range.end === range.revision) inspectArchivedRun(state, inspect);
  const current = range.end === range.revision ? projectTranscriptRun(state) : undefined;
  if (current && range.start > 1) {
    const history = activeConversationEvents(events).filter(e => e.sequence < range.start);
    const settled = new Set(history.flatMap(e => e.type === 'run.settled' ? [e.runId] : []));
    current.queuedInputs = [...history.flatMap(e => e.type === 'input.queued'
      ? [queuedInput(e, settled.has(e.runId) ? 'notApplied' : 'queued')] : []), ...current.queuedInputs];
  }
  return { range, groups, content: transcriptContent(state, groups.flatMap(g => g.items)), current };
}

export type TranscriptTurn = ReturnType<typeof projectTranscriptTurn>;

export function transcriptPageAt(turn: TranscriptTurn, around = turn.range.end): TranscriptPage {
  const { range, groups, content: source } = turn;
  const page = selectTranscriptPage(groups, range, around);
  const within = (seq: number) => seq >= page.start && seq <= page.end;
  const { timeline } = page;
  const planKeys = new Set(timeline.flatMap(row => row.kind === 'plan' ? [JSON.stringify([row.planId, row.revision])] : []));
  const toolIds = new Set(timeline.flatMap(row => row.kind === 'toolGroup' ? row.activityIds : []));
  // File summaries need the immutable records for the whole run, even when earlier rows
  // have left the GUI window. Publish the summary with that run's final displayed group.
  const footerRuns = new Set<string>();
  const activities = source.activities;
  for (const activity of activities) {
    if (activity.kind !== 'run') continue;
    if (within(page.lastRowByRun.get(activity.runId) ?? activity.sequence)) footerRuns.add(activity.runId);
  }
  const selected = activities.filter(a => toolIds.has(a.activityId)
    || ((a.kind === 'run' || a.kind === 'plan') && within(a.sequence)));
  const fileActivities = activities.filter(a => footerRuns.has(a.runId) && a.tool?.fileChanges?.length && a.tool.recordId);
  const fileChangeDetails = fileActivities.map(({ runId, activityId, tool }) => ({
    runId, activityId, tool: { recordId: tool!.recordId!, fileChanges: tool!.fileChanges! },
  }));
  const calls = new Set(selected.flatMap(a => a.callId ? [a.callId] : []));
  const messages = source.messages.filter(m => within(m.sequence));
  const replies = new Set(messages.flatMap(m => m.replyToInteraction ? [m.replyToInteraction.interactionId] : []));
  const fileChangeRounds = source.fileChangeRounds?.filter(r => footerRuns.has(r.runId));
  const runTimings = source.runTimings?.filter(t => page.runIds.has(t.runId) || footerRuns.has(t.runId));
  const content: TranscriptContent = {
    sessionId: source.sessionId, revision: source.revision, workspaceBindings: source.workspaceBindings,
    timeline, messages, narratives: source.narratives.filter(n => within(n.sequence)), activities: selected,
    artifacts: source.artifacts.filter(a => calls.has(a.callId)),
    plans: source.plans.filter(p => planKeys.has(JSON.stringify([p.planId, p.revision]))),
    interactions: source.interactions.filter(i => within(i.sequence) || calls.has(i.callId) || replies.has(i.interactionId)),
    ...(fileChangeRounds?.length ? { fileChangeRounds } : {}),
    ...(runTimings?.length ? { runTimings } : {}),
  };
  return {
    ...range, start: page.start, end: page.end, previous: page.start > 1 ? page.start - 1 : null,
    next: page.end < range.revision ? page.end + 1 : null, content, fileChangeDetails,
    ...(page.end === range.revision ? { current: turn.current } : {}),
  };
}

function replaySession(sessionId: string, events: readonly SessionEvent[], borrowReceiptMessages: boolean,
  range?: Pick<TranscriptFacts, 'start' | 'end' | 'revision'>, receipts?: ReadonlyMap<string,TranscriptComposition>, reading?: ArchivedReadingFacts): SessionState {
  let agents: AgentLifetime = { agentTasks: [], agentChildren: [] };
  let expected = 1;
  let previous = 0;
  for (const event of events) {
    if (event.sessionId !== sessionId) throw new Error('session_event_identity_mismatch');
    if (event.sequence <= previous || range && event.sequence > range.revision) throw new Error('session_event_sequence_gap');
    if (!range) {
      if (event.sequence !== expected++) throw new Error('session_event_sequence_gap');
    }
    previous = event.sequence;
    if (isAgentLifetimeEvent(event)) agents = reduceAgentLifetime(agents, event);
  }
  let state = emptySessionState(sessionId);
  // Archived child identities also label received messages during history-only replay.
  state.agentChildren = agents.agentChildren;
  const active = activeSessionEvents(events);
  const replay: ReplayIndexes = { reading, transcriptCompositions: receipts, borrowReceiptMessages, compositions: new Map(), attempts: new Map(), calls: [] };
  const pageMessages = range ? new Set(active.flatMap(event => event.type === 'message.committed'
    && event.sequence >= range.start && event.sequence <= range.end ? [event.payload.messageId] : [])) : undefined;
  for (const event of active) {
    const outside = !!range && (event.sequence < range.start || event.sequence > range.end);
    if (outside && (event.type === 'input.queued' || event.type === 'run.settled')) continue;
    if (pageMessages && event.type === 'message.feedback.updated' && !pageMessages.has(event.payload.messageId)) continue;
    // Delivery and accounting references may span multiple turns. They belong to the
    // current controls / execution read; transcript rows only depend on their source tools.
    if (range && (event.type === 'approval.revoked' || event.type === 'context.updated' || event.type.startsWith('context.compact'))) continue;
    // The lifetime stream above has already reduced these facts exactly once.
    if (isAgentLifetimeEvent(event)) {
      // Lifetime and visible history are different projections of the same fact.
      // Editing may hide an activity without deleting the archived child.
      if (!outside && (event.type === 'agent.task.created' || event.type === 'agent.task.completed')) {
        recordAgentActivity(state.activities, agents.agentTasks, event, event.type === 'agent.task.created' ? 'started' : 'completed');
      }
      continue;
    }
    // Only explicitly superseded journal ranges may create a gap in active history.
    state = reduceSessionEvent({ ...state, revision: event.sequence - 1 }, event, replay, outside && event.type.startsWith('plan.'));
  }
  // Editing changes model history, but cannot erase usage already incurred.
  if (range) return { ...state, ...agents, revision: range.revision };
  const activeSequences = new Set(active.map((event) => event.sequence));
  for (const event of events) {
    if (activeSequences.has(event.sequence)) continue;
    if (event.type === 'provider.turn.settled') state.tokenUsage = withProviderCompletion(state.tokenUsage);
    if (event.type === 'context.updated') state.tokenUsage = withProviderUsage(state.tokenUsage, event.payload);
  }
  return { ...state, ...agents, revision: events.at(-1)?.sequence ?? 0 };
}

export {
  type SessionState, type ProviderTurnState, type ProviderCallFactState, emptySessionState,
  type ArchivedReadingFacts,
} from './reducer/state.js';
export { runInputTitle } from './reducer/session.js';
export { projectTranscriptRun, projectSession } from './projection/session.js';
export { projectTimeline } from './projection/timeline.js';
export { pendingInteraction } from './reducer/plans.js';
export { estimatePartitionTokens } from './context/partitions.js';
export { projectResourceTool, artifactsFromRecord } from './projection/tools.js';
export { combineTokenUsage, providerUsageFromEvents } from './projection/usage.js';
