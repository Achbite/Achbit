import {
  type SessionState, type ReplayIndexes, assertRunningRun, recordProviderCallFact, writableRecord,
  toolActivityId, settleActivity, approvalActivityId, isRecord, settleUnrecordedTool,
} from './state.js';
import { type SessionEvent, isManagedProcessSnapshot } from '@achbit/protocol';
import { advanceDeliverables } from '../deliverables.js';
import { advanceTodoList } from '../todoState.js';
import { shellCommandIntents } from '../shellIntent.js';
import { computerRequest } from '../computerActivity.js';
import { resolvedFileAuthorization } from '../resourceProjection.js';
import { projectToolRecord, projectProcess } from '../projection/tools.js';
import { isHandoffRead } from '../modelContext.js';


export function applyArtifactsPresented(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'artifacts.presented' }>,
  replay: ReplayIndexes | undefined,
): void {
  assertRunningRun(next, event.runId, 'artifact_presentation_run_not_active');
  recordProviderCallFact(next, event.callId, event.runId, event.payload.providerCallId, 'artifact.present', event.sequence);
  // The transcript needs the call identity; presentation ownership can refer to an earlier turn.
  if (!replay?.transcriptCompositions) next.deliverables = advanceDeliverables(next, event);
}

export function applyTodoUpdated(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'todo.updated' }>,
  replay: ReplayIndexes | undefined,
): void {
  assertRunningRun(next, event.runId, 'todo_run_not_active');
  if (Boolean(event.callId) !== Boolean(event.payload.providerCallId)) throw new Error('todo_call_identity_invalid');
  if (event.callId && event.payload.providerCallId) {
    recordProviderCallFact(next, event.callId, event.runId, event.payload.providerCallId, 'todo.update', event.sequence);
  }
  if (!replay?.transcriptCompositions) next.todoList = advanceTodoList(next.todoList, event);
}

export function applyToolRequested(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'tool.requested' }>,
): void {
  writableRecord(next, 'activities');
  recordProviderCallFact(
    next,
    event.callId,
    event.runId,
    event.payload.providerCallId,
    event.payload.toolName,
    event.sequence,
  );
  next.activities[toolActivityId(event.callId)] = {
    activityId: toolActivityId(event.callId),
    kind: 'tool',
    status: 'requested',
    label: event.payload.toolName,
    runId: event.runId,
    callId: event.callId,
    sequence: event.sequence,
  };
  // The request already owns the command. Do not wait for a terminal record
  // to make a long-running Shell visible; result/exit status remain absent.
  const input = event.payload.input;
  if (['bash', 'powershell'].includes(event.payload.toolName) && typeof input.command === 'string') {
    next.activities[toolActivityId(event.callId)].tool = {
      operation: event.payload.toolName, resources: [],
      shellIntents: shellCommandIntents(input.command, event.payload.toolName),
      shell: { command: input.command, cwd: '.',
        executionScope: typeof input.requestHostPermission === 'string' ? 'host' : 'workspace',
        terminal: input.terminal !== undefined },
    };
  }
  const computer = computerRequest(event.payload.toolName, event.payload.input);
  if (computer) next.activities[toolActivityId(event.callId)].tool = {
    operation: event.payload.toolName, resources: [], computer,
  };
}

export function applyToolStarted(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'tool.started' }>,
): void {
  writableRecord(next, 'activities');
  const activity = next.activities[toolActivityId(event.callId)];
  if (!activity || activity.status !== 'requested') throw new Error('tool_started_without_request');
  next.activities[activity.activityId] = { ...activity, status: 'active', startedAt: event.payload.startedAt };
}

export function applyApprovalRequested(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'approval.requested' }>,
): void {
  const previousApproval = next.pendingApprovals.find(item => item.callId === event.callId);
  if (previousApproval) settleActivity(next, approvalActivityId(previousApproval.approvalId), 'cancelled');
  writableRecord(next, 'activities');
  // Older journals recorded the login probe as a start. The connection
  // challenge confirms this same operation still awaits authorization.
  const tool = next.activities[toolActivityId(event.callId)];
  const preview = event.payload.preview;
  if (tool?.status === 'active' && tool.runId === event.runId && preview.reviewPolicy?.githubConnection === true
    && preview.operation?.toolName === tool.label && tool.label.startsWith('github.')) {
    const { startedAt: _probe, ...pending } = tool;
    next.activities[tool.activityId] = { ...pending, status: 'requested' };
  }
  const approval = {
    approvalId: event.payload.approvalId,
    runId: event.runId,
    callId: event.callId,
    preview: {
      ...event.payload.preview,
      summary: event.payload.preview.summary,
      effects: [...event.payload.preview.effects],
      logicalTargets: [...event.payload.preview.logicalTargets],
    },
    sequence: event.sequence,
    createdAt: event.occurredAt,
  };
  next.pendingApprovals = [...next.pendingApprovals.filter(item => item.callId !== event.callId), approval];
  next.activities[approvalActivityId(event.payload.approvalId)] = {
    activityId: approvalActivityId(event.payload.approvalId),
    kind: 'approval',
    status: 'waiting',
    label: event.payload.preview.summary,
    runId: event.runId,
    callId: event.callId,
    sequence: event.sequence,
  };
}

export function applyApprovalResolved(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'approval.resolved' }>,
): void {
  const approval = next.pendingApprovals.find(item => item.callId === event.callId);
  const grant = resolvedFileAuthorization(approval, event);
  if (grant) next.shellAuthorizations = [...next.shellAuthorizations, grant];
  next.pendingApprovals = next.pendingApprovals.filter(item => item.callId !== event.callId);
  settleActivity(next, approvalActivityId(event.payload.approvalId), event.payload.decision === 'allow' ? 'completed' : 'denied');
}

export function applyToolCompleted(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'tool.completed' }>,
  replay: ReplayIndexes | undefined,
): void {
  const approval = next.pendingApprovals.find(item => item.callId === event.callId);
  if (approval) settleActivity(next, approvalActivityId(approval.approvalId), 'completed');
  next.pendingApprovals = next.pendingApprovals.filter(item => item.callId !== event.callId);
  settleActivity(
    next,
    toolActivityId(event.callId),
    event.payload.record.outcome,
  );
  const { tool, artifacts } = projectToolRecord(event.payload.record, next.activities);
  next.activities[toolActivityId(event.callId)] = {
    ...next.activities[toolActivityId(event.callId)],
    tool,
  };
  if (replay?.reading && event.payload.record.outcome === 'completed' && tool.recordId
    && tool.shell?.result && (tool.shell.result.stdout || tool.shell.result.stderr)) {
    replay.reading.shellCompletions.set(toolActivityId(event.callId), event.sequence);
  }
  const record = event.payload.record;
  if (next.contextHandoff?.status === 'reading'
    && isHandoffRead(record, next.sessionId, next.contextHandoff.historyThroughSequence)) {
    next.contextHandoff = { ...next.contextHandoff, status: 'ready' };
  }
  if (['process', 'bash', 'powershell', 'container'].includes(record.toolName)
    && record.outcome === 'completed' && isRecord(record.output)) {
    const initial = record.output.job;
    if (isManagedProcessSnapshot(initial) && initial.callId === event.callId && initial.runId === event.runId
      && initial.sessionId === event.sessionId && !next.processes[initial.jobId]) {
      writableRecord(next, 'processes')[initial.jobId] = structuredClone(initial);
    }
  }
  const job = Object.values(next.processes).find(job => job.callId === event.callId);
  if (job) projectProcess(next, job);
  writableRecord(next, 'artifacts');
  for (const artifact of artifacts) {
    next.artifacts[artifact.artifactId] = artifact;
  }
}

export function applyToolNotExecuted(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'tool.not-executed' }>,
): void {
  settleUnrecordedTool(next, event.callId, event.payload.reason === 'cancelled' ? 'cancelled' : 'rejected', {
    notExecuted: { reason: event.payload.reason,
      ...(event.payload.predecessorCallId ? { predecessorCallId: event.payload.predecessorCallId } : {}) },
  });
}

export function applyToolInterrupted(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'tool.interrupted' }>,
): void {
  if (!next.runRuntimeReleases[event.runId]
    || !['requested', 'active'].includes(next.activities[toolActivityId(event.callId)]?.status ?? '')) {
    throw new Error('tool_interruption_state_invalid');
  }
  settleUnrecordedTool(next, event.callId, 'indeterminate', {
    interruption: structuredClone(event.payload.error),
  });
}
