import {
  type SessionState, type ReplayIndexes, writableRecord, cloneRunRuntimeSnapshot, runActivityId,
  assertCurrentRun, settleActivity, approvalActivityId, requiredRunRuntimeSnapshot, sameRunSettlement,
  toolActivityId,
} from './state.js';
import type { SessionEvent, RunProjection } from '@achbit/protocol';
import { reduceRunLifecycle } from '../runLifecycle.js';
import { runInputTitle } from './session.js';
import { invalidatePlan, closeInteractions } from './plans.js';
import { authorizationsAfterSettlement } from '../resourceProjection.js';


export function applyRunStarted(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'run.started' }>,
  lifecycle: ReturnType<typeof reduceRunLifecycle> | null,
  replay: ReplayIndexes | undefined,
): void {
  next.processResultCarriers = {};
  delete next.processWait;
  if (event.payload.contextStart) {
    const reading = replay?.reading;
    if (reading?.measurement && reading.measurement.usage.sequence <= event.payload.contextStart.historyThroughSequence) {
      reading.measurement = null;
    }
    next.contextHandoff = { ...event.payload.contextStart, runId: event.runId,
      profileId: event.payload.runtimeSnapshot.provider.profileId, status: 'reading' };
    next.contextUsage = null;
    next.inputCalibrationBeforeSearch = null;
  }
  writableRecord(next, 'activities');
  writableRecord(next, 'tokenUsageHistory');
  writableRecord(next, 'runRuntimeSnapshots');
  {
    const inputMessage = next.messages.find((message) => (
      message.messageId === event.payload.inputMessageId && (message.role === 'user'
        || message.role === 'system' && (event.payload.runtimeSnapshot.projectAssignment || event.payload.continuation))
    ));
    if (!inputMessage) throw new Error('run_input_message_missing');
    next.tokenUsageHistory[event.runId] = {
      runId: event.runId,
      inputMessageId: event.payload.inputMessageId,
      title: runInputTitle(inputMessage),
      sequence: event.sequence,
      startedAt: event.occurredAt,
      providerCallCount: 0,
      reportedCallCount: 0,
      inputTokens: 0,
      outputTokens: 0,
      cacheReadInputTokens: 0,
      cacheMissInputTokens: 0,
      cacheAvailable: false,
      cacheComplete: false,
      cacheHitRatio: null,
    };
    if (next.runRuntimeSnapshots[event.runId]) {
      throw new Error('run_runtime_snapshot_duplicate');
    }
    next.runRuntimeSnapshots[event.runId] = cloneRunRuntimeSnapshot(
      event.payload.runtimeSnapshot,
    );
  }
  next.run = {
    ...lifecycle!.run!,
    ...(event.payload.continuation ? { continuation: { ...event.payload.continuation } } : {}),
    mode: event.payload.runtimeSnapshot.mode ?? 'full',
    ...(event.payload.runtimeSnapshot.collaborationRole ? { collaborationRole: event.payload.runtimeSnapshot.collaborationRole } : {}),
    ...(event.payload.runtimeSnapshot.environment.hostBinding
      ? { hostBinding: structuredClone(event.payload.runtimeSnapshot.environment.hostBinding) as unknown as NonNullable<RunProjection['hostBinding']> } : {}),
    workspaceBindings: event.payload.workspaceBindings.map((binding) => ({ ...binding })),
    profileId: event.payload.runtimeSnapshot.provider.profileId,
    ...(event.payload.runtimeSnapshot.provider.fileInputMediaTypes
      ? { fileInputMediaTypes: [...event.payload.runtimeSnapshot.provider.fileInputMediaTypes] } : {}),
  };
  next.terminalError = null;
  next.activities[runActivityId(event.runId)] = {
    activityId: runActivityId(event.runId),
    kind: 'run',
    status: 'active',
    label: 'Agent run',
    runId: event.runId,
    sequence: event.sequence,
  };
}

export function applyRunFinishing(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'run.finishing' }>,
  lifecycle: ReturnType<typeof reduceRunLifecycle> | null,
): void {
  delete next.processWait;
  next.pendingRunSettlements = { ...next.pendingRunSettlements };
  assertCurrentRun(next, event.runId, 'run_finishing_identity_mismatch');
  if (
    next.pendingRunSettlements[event.runId]
    || next.runRuntimeReleases[event.runId]
    || !['running', 'waiting'].includes(next.run!.status)
  ) throw new Error('run_finishing_state_invalid');
  if (event.payload.outcome === 'completed' && next.interactions.some(item => item.runId === event.runId && item.status === 'pending')) {
    throw new Error('run_finishing_unanswered_interaction');
  }
  next.pendingRunSettlements[event.runId] = structuredClone(event.payload);
  next.activePlanRef = null;
  // An interrupted review has no user verdict. Preserve the published plan
  // in history while retiring the decision with its owning run.
  if (next.pendingPlan && lifecycle?.pendingPlan === null) invalidatePlan(next, next.pendingPlan, event);
  closeInteractions(next, event.runId);
  for (const approval of next.pendingApprovals) {
    settleActivity(next, approvalActivityId(approval.approvalId), 'cancelled');
  }
  next.pendingApprovals = [];
  next.pendingApproval = null;
}

export function applyRunRuntimeReleaseFailed(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'run.runtime.release_failed' }>,
): void {
  assertCurrentRun(next, event.runId, 'run_runtime_release_failure_identity_mismatch');
  const runtime = requiredRunRuntimeSnapshot(next, event.runId);
  if (
    !next.pendingRunSettlements[event.runId]
    || next.runRuntimeReleases[event.runId]
    || !['releasing', 'releaseFailed'].includes(next.run!.status)
    || event.payload.runRuntimeSnapshotRef !== runtime.runRuntimeSnapshotRef
    || event.payload.extensionGenerationRef !== runtime.extensionGenerationRef
    || event.payload.kernelCatalogSnapshotRef !== runtime.kernelCatalogSnapshotRef
    || event.payload.providerRuntimeRef !== runtime.provider.providerRuntimeRef
  ) throw new Error('run_runtime_release_failure_state_invalid');
  next.terminalError = { ...event.payload.error };
}

export function applyRunRuntimeReleased(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'run.runtime.released' }>,
): void {
  writableRecord(next, 'runRuntimeReleases');
  assertCurrentRun(next, event.runId, 'run_runtime_release_identity_mismatch');
  const runtime = requiredRunRuntimeSnapshot(next, event.runId);
  if (
    !next.pendingRunSettlements[event.runId]
    || next.runRuntimeReleases[event.runId]
    || !['releasing', 'releaseFailed'].includes(next.run!.status)
    || event.payload.runRuntimeSnapshotRef !== runtime.runRuntimeSnapshotRef
    || event.payload.extensionGenerationRef !== runtime.extensionGenerationRef
    || event.payload.kernelCatalogSnapshotRef !== runtime.kernelCatalogSnapshotRef
    || event.payload.providerRuntimeRef !== runtime.provider.providerRuntimeRef
    || new Set(event.payload.pluginInstanceRefs).size !== event.payload.pluginInstanceRefs.length
    || event.payload.pluginInstanceRefs.some((pluginInstanceRef) => (
      !(next.runToolViews[event.runId] ?? runtime).selectedPlugins.plugins.some((plugin) => (
        plugin.pluginInstanceRef === pluginInstanceRef
      ))
    ))
  ) throw new Error('run_runtime_release_receipt_invalid');
  next.runRuntimeReleases[event.runId] = {
    ...event.payload,
    pluginInstanceRefs: [...event.payload.pluginInstanceRefs],
  };
  next.terminalError = null;
}

export function applyRunSettled(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'run.settled' }>,
): void {
  assertCurrentRun(next, event.runId, 'run_workspace_snapshot_missing');
  next.shellAuthorizations = authorizationsAfterSettlement(next.shellAuthorizations, event.runId);
  writableRecord(next, 'tokenUsageHistory');
  next.pendingRunSettlements = { ...next.pendingRunSettlements };
  // Session admission enforces tool closure for new settlements. Replaying
  // stored failures must preserve unfinished calls, not hide the entire run.
  if (
    !next.pendingRunSettlements[event.runId]
    || !next.runRuntimeReleases[event.runId]
    || !sameRunSettlement(next.pendingRunSettlements[event.runId], event.payload)
  ) throw new Error('run_settlement_release_receipt_missing');
  if (!next.tokenUsageHistory[event.runId]) throw new Error('token_usage_run_missing');
  next.tokenUsageHistory[event.runId] = {
    ...next.tokenUsageHistory[event.runId],
    completedAt: event.occurredAt,
    outcome: event.payload.outcome,
  };
  closeInteractions(next, event.runId);
  next.pendingApprovals = [];
  next.pendingApproval = null;
  // A settled run has no future delivery turn. Keep confirmed acknowledgements
  // and omit the live waiting indicator for jobs lacking that evidence.
  for (const job of Object.values(next.processes)) {
    if (job.runId !== event.runId) continue;
    const id = toolActivityId(job.callId), activity = next.activities[id];
    if (activity?.tool?.process?.delivery !== 'pending') continue;
    const { delivery: _, ...process } = activity.tool.process;
    writableRecord(next, 'activities')[id] = { ...activity, tool: { ...activity.tool, process } };
  }
  settleActivity(next, runActivityId(event.runId), event.payload.outcome);
  next.terminalError = event.payload.outcome === 'failed'
    || event.payload.outcome === 'indeterminate'
    ? { ...event.payload.error }
    : null;
  if (event.payload.outcome === 'cancelled' && event.payload.reassess) {
    next.run = { ...next.run!, approvalRecovery: 'retry' };
  }
  delete next.pendingRunSettlements[event.runId];
}
