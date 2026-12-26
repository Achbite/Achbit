import { conversationBudget } from '../contextBudget.js';
import type { DecisionPort, RunInputPort } from './commandPorts.js';
import { admitPreparedRun, prepareInputRun } from './runInput.js';
import { isTerminal } from './receipts.js';
import {
  type ObservationDelivery, type ObservationReceipt, isObservationMail, observationMail, observationTitle,
} from '../observationDelivery.js';

/** One mailbox writer per Session. While a provider is running, accept at
 * most one unread delivery; further frames remain owned by the source bus. */
export async function receiveObservation(port: RunInputPort & DecisionPort,
  delivery: ObservationDelivery): Promise<ObservationReceipt> {
  const { payload, tokens } = observationMail(delivery);
  const sessionId = port.sessionId;
  const receipt = await port.withWrite(async (): Promise<ObservationReceipt | undefined> => {
    const current = await port.loadSnapshot();
    const { state, events, journalEvents } = current;
    if (state.agentContext) throw new Error('agent_session_requires_managed_task');
    // Keep the acknowledgement even when a later edit supersedes the visible run.
    const prior = journalEvents.find(event => event.type === 'agent.message.received'
      && event.payload.deliveryId === payload.deliveryId);
    if (prior?.type === 'agent.message.received') {
      if (!isObservationMail(prior.payload) || prior.payload.sourceMemberId !== payload.sourceMemberId
        || prior.payload.text !== payload.text) throw new Error('observation_delivery_conflict');
      return { status: 'replayed', runId: prior.runId };
    }
    const run = state.run;
    if (!run || isTerminal(run.status)) return;
    const runId = run.runId;
    if (run.status === 'releaseFailed') throw new Error('observation_target_unavailable');
    // A session.wait runs inside the live Loop. Other gates (approval,
    // confirmation and plan decisions) remain exclusively with their owners.
    const runtime = state.runRuntimeSnapshots[runId];
    if (run.status !== 'running' || port.active?.runId !== runId || port.active.controller.signal.aborted
      || runtime?.projectAssignment) return { status: 'busy' };
    if (!runtime || tokens >= conversationBudget(runtime.provider).pressureAt) throw new Error('observation_budget_exceeded');
    const latest = events.findLast(event => event.type === 'agent.message.received'
      && event.runId === runId && isObservationMail(event.payload));
    if (latest && !events.some(event => event.type === 'context.composed' && event.runId === runId
      && event.payload.purpose === 'agent' && (event.payload.modelView?.throughSequence ?? 0) >= latest.sequence)) {
      return { status: 'busy' };
    }
    await port.appendEvents([{ type: 'agent.message.received', sessionId, runId, payload }], current);
    return { status: 'accepted', runId };
  });
  if (receipt) return receipt;

  // The previous Loop may still be releasing its runtime. Do not join it
  // while holding the journal writer needed for its final publication.
  if (port.active) await port.active.task;
  const before = await port.loadSnapshot();
  const prepared = await prepareInputRun(port, before, { observationId: payload.deliveryId });
  if (prepared.error) throw new Error(prepared.error.code);
  const { runId, messageId, runWorkspaceBindings, runtimeSnapshot, contextStart } = prepared;
  await admitPreparedRun(port, runId, runtimeSnapshot.kernelCatalogSnapshotRef, () => port.withWrite(async () => {
    // A model handoff requires the history reader. A data-only wake cannot
    // initiate this tool call on behalf of the next user request.
    if (contextStart || before.state.contextHandoff?.status === 'reading') throw new Error('observation_target_model_changed');
    if (tokens >= conversationBudget(runtimeSnapshot.provider).pressureAt) throw new Error('observation_budget_exceeded');
    const current = await port.loadSnapshot();
    if (current.state.revision !== before.state.revision) throw new Error('observation_target_changed');
    await port.appendEvents([
      { type: 'message.committed', sessionId, payload: { messageId, role: 'system', content: observationTitle } },
      { type: 'run.started', sessionId, runId, payload: { inputMessageId: messageId, workspaceBindings: runWorkspaceBindings,
        runtimeSnapshot } },
      { type: 'agent.message.received', sessionId, runId, payload },
    ], current);
  }));
  port.startLoop({ type: 'start', runId });
  return { status: 'accepted', runId };
}
