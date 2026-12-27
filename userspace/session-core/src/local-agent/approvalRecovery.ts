import type { RunProjection, SessionEvent } from '@achbit/protocol';
import type { SessionState } from './reducer/state.js';
import { pendingToolRequests } from './loopTools.js';

export type ApprovalStateProbe = (request: {
  sessionId: string; runId: string; kernelCatalogSnapshotRef: string; checkEvidence?: true;
}) => Promise<'live' | 'previous' | 'missing' | 'blocked'>;

export interface DetachedApproval { runId: string; action: 'stop' | 'reassess' }

function canReassess(state: SessionState) {
  const { run, pendingApprovals } = state;
  return run?.status === 'waiting' && run.waitingReason === 'approval'
    && !state.agentContext && !state.runRuntimeSnapshots[run.runId]?.projectAssignment
    && !state.pendingPlan && !state.pendingPluginActivation
    && !state.queuedInputs.some(input => input.runId === run.runId)
    && !state.agentTasks.some(task => task.status === 'running'
      || task.parentRunId === run.runId && task.status === 'indeterminate')
    && !state.interactions.some(i => i.runId === run.runId && i.status === 'pending')
    && !Object.values(state.processes).some(job => job.runId === run.runId && job.status === 'active')
    && pendingApprovals.every(approval => state.activities[`tool:${approval.callId}`]?.status === 'requested');
}

// The Host owns binding identity. Only examine the current run's calls after finding a lost binding.
export async function detachedApproval(
  view: SessionState, events: readonly SessionEvent[], lookup?: ApprovalStateProbe, checkEvidence = false,
): Promise<undefined | { runId: string; action: 'stop' }
  | { runId: string; action: 'reassess'; pending: ReturnType<typeof pendingToolRequests> }> {
  const { run, pendingApprovals } = view;
  if (!lookup || !run || !pendingApprovals?.length || !['running', 'waiting'].includes(run.status)) return;
  const runtime = view.runRuntimeSnapshots[run.runId]!;
  const binding = await lookup({ sessionId: view.sessionId, runId: run.runId,
    kernelCatalogSnapshotRef: runtime.kernelCatalogSnapshotRef, ...(checkEvidence ? { checkEvidence: true } : {}) });
  if (binding === 'live') return;
  const stop = { runId: run.runId, action: 'stop' as const };
  if (binding !== 'previous' || !canReassess(view)) return stop;

  const index = events.findLastIndex(event => event.type === 'run.started' && event.runId === run.runId);
  const start = events[index];
  if (start?.type !== 'run.started') throw new Error('run_started_event_missing');
  // Older continuations of managed assignments may lack projectAssignment.
  if (start.payload.continuation && events.some(event => event.type === 'run.started'
    && event.payload.inputMessageId === start.payload.inputMessageId && event.payload.runtimeSnapshot.projectAssignment)) return stop;
  const current = events.slice(index);
  const pending = pendingToolRequests(current, run.runId);
  const gates = new Set(pendingApprovals.map(approval => approval.callId));
  if (pending.length !== gates.size || !pending.length
    || pending.some(call => !gates.has(call.callId))
    || current.some(event => 'runId' in event && event.runId === run.runId && (
      event.type === 'tool.interrupted'
      || event.type === 'agent.control.completed' && event.payload.result.status === 'indeterminate'
      || event.type === 'tool.completed' && event.payload.record.outcome === 'indeterminate'
      || event.type === 'session.plugins.failed' && event.payload.outcome === 'indeterminate'
    ))) return stop;
  return { runId: run.runId, action: 'reassess' as const, pending };
}

export function projectDetachedApproval(run: RunProjection | null, detached?: DetachedApproval) {
  if (run && detached?.runId === run.runId && (run.status === 'waiting' || run.status === 'running')) {
    run.approvalRecovery = detached.action;
  }
}
