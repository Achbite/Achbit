import {
  type SessionState, assertRunningRun, pluginActivationActivityId, toolActivityId,
  recordProviderCallFact, writableRecord, type ReplayIndexes, settleActivity,
} from './state.js';
import { type SessionEvent, SESSION_CONTROL_PLUGIN_ACTIVATE } from '@achbit/protocol';


export function applySessionPluginsRequested(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'session.plugins.requested' }>,
): void {
  assertRunningRun(next, event.runId, 'plugin_activation_run_not_active');
  if (next.pendingPluginActivation) throw new Error('plugin_activation_already_pending');
  const activityId = pluginActivationActivityId(event.callId);
  if (next.activities[toolActivityId(event.callId)]) throw new Error('provider_call_fact_duplicate');
  recordProviderCallFact(next, event.callId, event.runId, event.payload.providerCallId,
    SESSION_CONTROL_PLUGIN_ACTIVATE, event.sequence);
  next.pendingPluginActivation = { ...structuredClone(event.payload), runId: event.runId, callId: event.callId, phase: 'requested' };
  // Display the Session operation and its targets, never a fabricated Kernel execution record.
  writableRecord(next, 'activities')[activityId] = { activityId, kind: 'tool', status: 'requested',
    label: SESSION_CONTROL_PLUGIN_ACTIVATE, runId: event.runId, callId: event.callId, sequence: event.sequence,
    tool: { operation: SESSION_CONTROL_PLUGIN_ACTIVATE, resources: event.payload.pluginUris.map(label => ({ kind: 'logicalTarget', label })) } };
}

export function applySessionPluginsPreparing(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'session.plugins.preparing' | 'session.plugins.failed' }>,
  replay: ReplayIndexes | undefined,
): void {
  const slot = next.pendingPluginActivation;
  // A transcript page may omit the parent request. It is a read, never a scheduling input.
  if (!slot && replay?.transcriptCompositions) return;
  if (!slot || slot.callId !== event.callId || slot.runId !== event.runId) throw new Error('plugin_activation_request_missing');
  if (event.type === 'session.plugins.preparing') {
    assertRunningRun(next, event.runId, 'plugin_activation_run_not_active');
    if (slot.phase !== 'requested') throw new Error('plugin_activation_already_preparing');
    next.pendingPluginActivation = { ...slot, phase: 'preparing' };
    settleActivity(next, pluginActivationActivityId(event.callId), 'active');
  } else {
    const { outcome, error } = event.payload;
    if (slot.phase === 'requested' ? outcome !== 'notExecuted' : outcome !== 'failed' && outcome !== 'indeterminate') {
      throw new Error('plugin_activation_outcome_mismatch');
    }
    const id = pluginActivationActivityId(event.callId);
    const activity = next.activities[id];
    writableRecord(next, 'activities')[id] = { ...activity, status: outcome === 'notExecuted' ? 'cancelled' : outcome,
      tool: { ...activity.tool!, error: structuredClone(error) } };
    delete next.pendingPluginActivation;
  }
}

export function applySessionPluginsActivated(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'session.plugins.activated' }>,
): void {
  const slot = next.pendingPluginActivation;
  if (slot) {
    if (slot.phase !== 'preparing' || slot.runId !== event.runId || slot.callId !== event.callId
      || slot.providerCallId !== event.payload.providerCallId
      || JSON.stringify(slot.pluginUris) !== JSON.stringify(event.payload.pluginUris)) throw new Error('plugin_activation_result_mismatch');
    settleActivity(next, pluginActivationActivityId(event.callId), 'completed');
    delete next.pendingPluginActivation;
  } else {
    // Standalone historical activations registered their provider call on success.
    assertRunningRun(next, event.runId, 'plugin_activation_run_not_active');
    recordProviderCallFact(next, event.callId, event.runId, event.payload.providerCallId,
      SESSION_CONTROL_PLUGIN_ACTIVATE, event.sequence);
  }
}

export function applySessionControlRejected(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'session.control.rejected' }>,
): void {
  writableRecord(next, 'activities');
  assertRunningRun(next, event.runId, 'session_control_rejection_run_not_active');
  recordProviderCallFact(
    next,
    event.callId,
    event.runId,
    event.payload.providerCallId,
    event.payload.toolName,
    event.sequence,
  );
  if (event.payload.error.code !== 'plan_revision_unchanged') {
    next.activities[toolActivityId(event.callId)] = {
      activityId: toolActivityId(event.callId),
      kind: 'tool',
      status: 'rejected',
      label: event.payload.toolName,
      runId: event.runId,
      callId: event.callId,
      sequence: event.sequence,
      inputRejection: {
        ...event.payload.error,
        issues: [{ path: '$', rule: 'session_control_schema', message: event.payload.error.message }],
      },
    };
  }
}
