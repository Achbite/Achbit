import type { LoopSnapshot, LoopCommand, AgentLoopDeps, LoopResult } from './loopTypes.js';
import { providerRuntimeForPurpose } from '@achbit/protocol';
import type { NewSessionEvent, RunSettlement } from '@achbit/protocol';
import {
  hasSettlement, settlementResult, uncompletedProviderComposition, providerTurnTerminalEvent, failedProviderTurnFacts,
  runRuntimeSnapshot, finishingResult, throwIfAborted, latestAgentEvidenceSequence, runWorkspaceContext,
  localAgentError,
} from './loopFacts.js';
import {
  pendingToolRequests, commitToolRecord, expectedToolRecordIdentity, awaitingApproval, cancelRun,
  dispatchPendingTools, interruptedApprovalReviews,
} from './loopTools.js';
import {
  acquireCapabilities, ToolViewRetirementFailure, releaseCapabilities, CapabilityReleaseFailure,
} from './loopCapabilities.js';
import type { ConfirmedProjectReply } from './projectMailbox.js';
import { prepareControlTurn, settleProviderTurn } from './loopTurn.js';
import { continueCompaction, pendingContextCompaction } from './compaction.js';
import { performContextCompaction, prepareTurnBudget } from './loopContext.js';
import { LoopFailure, ProviderReportedFailure, ProviderCompletedFailure } from './loopFailure.js';
import { waitForRetryAt } from './providerAttempts.js';
import { modelContextEvents } from './modelContext.js';
import { stageForRequest } from './sessionCapabilities.js';
import { coordinatorAudience, usesProjectInbox } from './sessionMode.js';
import { consumeProvider, replayCallIds } from './loopProvider.js';
import { capacityTicket, CapacityStartUnknown } from './agentCapacity.js';
import { TruncatedToolOutput } from './truncatedOutput.js';
import { approvedSetup } from './pluginSetup.js';
import { finishPluginActivation, interruptedActivation, preparedToolView } from './pluginActivation.js';
export type { LoopSnapshot } from './loopTypes.js';
export type { LoopCommand } from './loopTypes.js';
export type { LoopResult } from './loopTypes.js';
export type { AgentLoopDeps } from './loopTypes.js';
import { deliveredByRequest } from './processDelivery.js';
export { terminalToolEvents } from './loopTools.js';
export { pendingToolRequests } from './loopTools.js';
export { uncompletedProviderComposition } from './loopFacts.js';
export { providerTurnTerminalEvent } from './loopFacts.js';
export { loopSnapshot } from './loopFacts.js';

/** One durable request/tool/continuation loop; optional capabilities are leased per turn. */
export async function runAgentLoop(
  initial: LoopSnapshot,
  command: LoopCommand,
  deps: AgentLoopDeps,
  signal: AbortSignal,
): Promise<LoopResult> {
  let snapshot = initial;
  const persist = deps.commit;
  deps = { ...deps, commit: async (event) => { snapshot = await persist(event); return snapshot; } };
  const runId = command.runId;
  const commit = async (
    event: NewSessionEvent | readonly NewSessionEvent[] | ((current: LoopSnapshot) => readonly NewSessionEvent[]),
  ): Promise<void> => {
    snapshot = await deps.commit(event);
  };

  if (hasSettlement(snapshot.events, runId)) return settlementResult(snapshot.events, runId);
  const interrupted = uncompletedProviderComposition(snapshot, runId);
  if (interrupted) {
    const settlement: RunSettlement = {
      outcome: 'indeterminate',
      error: {
        code: 'provider_turn_outcome_unknown',
        message: `Provider request ${interrupted.providerRequestId} has a composed context and no recorded completion.`,
      },
    };
    const turn = providerTurnTerminalEvent(snapshot.state.sessionId, runId, interrupted,
      providerRuntimeForPurpose(runRuntimeSnapshot(snapshot, runId), interrupted.purpose).providerRuntimeRef, settlement);
    // Only this exact tool-free request can end indeterminately without making the original dispatch unknown.
    // advanceCapacity will ask a human on the same gate; do not resend the review or disturb Kernel recovery.
    if (interrupted.purpose === 'approvalReview' && interrupted.responseConstraint === 'answerOnly' && !interrupted.tools.length
      && snapshot.events.some(e => e.type === 'agent.control.completed' && e.runId === runId
        && capacityTicket(e.payload.result)?.reviewRequestId === interrupted.providerRequestId)) {
      await commit(turn);
    } else {
      await commit([turn, { type: 'run.finishing', sessionId: snapshot.state.sessionId, runId, payload: settlement }]);
      return finishingResult(runId, settlement);
    }
  }
  let runtime = runRuntimeSnapshot(snapshot, runId);
  const runFileRoots = new Map<string, string | null>();
  let lastRetainedCatalog: string | undefined;
  let restoreApprovals: 'resume' | 'recover' | undefined = command.type === 'resume' || command.type === 'recover' ? command.type : undefined;
  try {
    if (command.type === 'fail') throw command.error;
    const activation = snapshot.state.pendingPluginActivation;
    if (activation && activation.phase === 'preparing') {
      const error = interruptedActivation(snapshot.state.sessionId, activation).payload.error;
      const settlement = { outcome: 'indeterminate' as const, error };
      await commit({ type: 'run.finishing', sessionId: snapshot.state.sessionId, runId, payload: settlement });
      return finishingResult(runId, settlement);
    }
    if (activation && command.type === 'recover') await commit(interruptedActivation(snapshot.state.sessionId, activation));
    for (const requestEvent of pendingToolRequests(snapshot.events, runId)) {
      const existing = await deps.composition.kernel.readRecord(requestEvent.callId);
      if (existing) {
        await commitToolRecord(
          existing,
          expectedToolRecordIdentity(snapshot, requestEvent),
          commit,
        );
      }
    }

    if (command.type === 'recover') {
      const pending = pendingToolRequests(snapshot.events, runId);
      // An answer arriving during this Actor's record lookups is not a dispatch
      // by the old executor. Classify only work outstanding at restart.
      const unresolved = pending.find(request => !awaitingApproval(initial.events, request));
      if (unresolved) {
        await commit({
          type: 'run.finishing',
          sessionId: snapshot.state.sessionId,
          runId,
          payload: {
            outcome: 'indeterminate',
            error: {
              code: 'tool_effect_outcome_unknown',
              message: `During recovery the Kernel had no conclusive execution record for tool call ${unresolved.callId}.`,
            },
          },
        });
        return finishingResult(runId, {
          outcome: 'indeterminate',
          error: {
            code: 'tool_effect_outcome_unknown',
            message: `During recovery the Kernel had no conclusive execution record for tool call ${unresolved.callId}.`,
          },
        });
      }
      if (pending.length) await commit(current => interruptedApprovalReviews(current, runId, deps.nextId));
    }

    // A recovered Kernel receipt predates this dispatch, regardless of
    // whether its journal write finished before the interruption.
    const recoveredThrough = command.type === 'recover' ? snapshot.state.revision : 0;
    if (command.type === 'cancel') return await cancelRun(snapshot, command, deps, commit);
    const continuation = snapshot.state.run?.continuation;
    const start = snapshot.events.findLast(event => event.type === 'run.started' && event.runId === runId);
    const reassessing = start?.type === 'run.started' && start.payload.reassessedRunId;
    // A progress update or a fresh read can precede replay of an older write.
    // The source chain is immutable across all turns of this continuation.
    const sourceCallIds = continuation && replayCallIds(snapshot, continuation.runId);
    let firstContinuationTurn = continuation && !Object.values(snapshot.state.providerTurns)
      .some(turn => turn.runId === runId && turn.purpose === 'agent');
    if (continuation && !snapshot.state.contextCompositions.some(item => item.runId === runId)) {
      await waitForRetryAt(continuation.retryAt, signal);
      const compaction = continueCompaction(snapshot, continuation.providerRequestId, runId, deps.nextId);
      if (compaction.length) await commit(compaction);
    }

    while (true) {
      throwIfAborted(signal);
      const lease = acquireCapabilities(deps);
      let requestFailure: { error: unknown } | undefined;
      try {
        const capabilities = lease.implementation;
        snapshot = await deps.readSnapshot();
        let projectReply: ConfirmedProjectReply | undefined;
        if (capabilities.controls) {
          const prepared = await prepareControlTurn(snapshot, deps, runId, signal, restoreApprovals);
          if ('status' in prepared) return prepared;
          snapshot = prepared;
          projectReply = prepared.projectReply;
        }
        const pendingCompaction = !snapshot.state.pendingPluginActivation && capabilities.compaction && pendingContextCompaction(snapshot.events, runId);
        if (pendingCompaction) {
          await performContextCompaction(snapshot, pendingCompaction, runId, deps, signal, commit, projectReply);
          continue;
        }
        const waitingForTools = await dispatchPendingTools(snapshot, deps, runId, signal, restoreApprovals);
        restoreApprovals = undefined;
        if (waitingForTools) return waitingForTools;
        const pendingActivation = snapshot.state.pendingPluginActivation;
        const setup = capabilities.controls && approvedSetup(snapshot, runId, recoveredThrough);
        const activation = pendingActivation
          ? await finishPluginActivation(snapshot, pendingActivation, capabilities.controls, deps, signal) : undefined;
        if (setup && pendingActivation) {
          // A definitive rejection of a larger selection leaves the approved
          // subset usable. Never repeat an identical or uncertain preparation.
          if (activation === 'activated') {
            const selected = snapshot.state.runToolViews[runId]?.selectedPlugins.plugins;
            setup.pluginUris = setup.pluginUris.filter(uri => !selected?.some(p => p.uri === uri));
          } else if (activation !== 'failed') setup.pluginUris = [];
          else if (pendingActivation.pluginUris.every(uri => setup.pluginUris.includes(uri))) {
            setup.pluginUris = setup.pluginUris.filter(uri => !pendingActivation.pluginUris.includes(uri));
          }
        }
        if (setup?.pluginUris.length && capabilities.controls) {
          // Refresh after every foreground sibling, including explicit activation.
          // The setup call already has a result. Do not invent a provider call.
          signal.throwIfAborted();
          const { sessionId } = snapshot.state;
          const prepared = await capabilities.controls.preparePlugins({ sessionId, runId, ...setup,
            runtime: runRuntimeSnapshot(snapshot, runId), nextId: deps.nextId, preparation: deps.composition.runPreparation });
          signal.throwIfAborted();
          const toolView = preparedToolView(prepared.runtimeSnapshot);
          if (setup.pluginUris.some(uri => !toolView.selectedPlugins.plugins.some(plugin => plugin.uri === uri))) {
            throw new LoopFailure('plugin_setup_unavailable', 'The plugin change succeeded, but its tools could not be activated.');
          }
          await commit({ type: 'run.tools.prepared', sessionId, runId, payload: { toolView } });
        }
        if (deps.activity) await deps.activity.waitPending(await deps.readSnapshot(), signal);

        throwIfAborted(signal);
        snapshot = await deps.takeQueuedInputs(runId);
        // Keep the directories published with the prepared catalog, not a later activity snapshot.
        const workspaceContext = runWorkspaceContext(snapshot, runId);
        const requestDirectoryIds = workspaceContext.directoryBindings.map(binding => binding.workspaceId);
        if (deps.activity) {
          await deps.activity.sync();
          snapshot = await deps.readSnapshot();
        }
        runtime = runRuntimeSnapshot(snapshot, runId);
        if (snapshot.state.contextHandoff?.status === 'reading') {
          const failedRead = snapshot.events.findLast(event => event.type === 'tool.completed' && event.runId === runId
            && event.payload.record.toolName === 'session.read');
          if (failedRead?.type === 'tool.completed') throw new LoopFailure('model_handoff_read_failed',
            'error' in failedRead.payload.record ? (failedRead.payload.record.error?.message ?? 'Model handoff could not finish because the history read was incomplete.') : 'Model handoff could not finish because the history read was incomplete.');
        }
        throwIfAborted(signal);
        if (runtime.kernelCatalogSnapshotRef !== lastRetainedCatalog) {
          try {
            await deps.composition.runPreparation.retireToolViews({
              sessionId: snapshot.state.sessionId, runId,
              keepKernelCatalogSnapshotRef: runtime.kernelCatalogSnapshotRef,
            });
            lastRetainedCatalog = runtime.kernelCatalogSnapshotRef;
          } catch (error) {
            throw new ToolViewRetirementFailure(error);
          }
        }
        deps.activity?.checkpoint(snapshot);
        const agentEvidenceRevision = capabilities.controls ? latestAgentEvidenceSequence(snapshot.events, runId) : 0;
        const audience=coordinatorAudience(runtime, snapshot.events, runId);
        const preparedProviderRequest = await capabilities.context.prepare({
          sessionId: snapshot.state.sessionId,
          runId,
          runtime,
          events: modelContextEvents(snapshot.events),
          historyEvents: snapshot.events,
          projectReply,
          outputAudience: audience,
          child: Boolean(snapshot.state.agentContext),
          responseConstraint: 'normal',
          instructionProjectors: deps.composition.instructionProjectors,
          toolGuidance: deps.composition.toolGuidance,
          runFileRoots,
          resolveAttachmentLocations: deps.composition.runPreparation.resolveAttachmentLocations,
          toolStage: stageForRequest(capabilities, runtime, snapshot.state, snapshot.events),
          ...workspaceContext,
          providerRequestId: deps.nextId('provider-request'),
        }, signal);
        const budget = prepareTurnBudget(snapshot, runId, runtime, preparedProviderRequest.receipt, capabilities, deps.nextId);
        if ('compaction' in budget) {
          throwIfAborted(signal);
          await commit(budget.compaction);
          continue;
        }
        throwIfAborted(signal);
        let directoriesChanged = false;
        await commit(current => {
          // An edit can land during activity sync, view retirement or context composition.
          // Before issuing the request, retry with a matching catalog and workspace receipt.
          // After this commit, activation must use the captured list regardless of later edits.
          const run = current.state.run;
          directoriesChanged = run?.runId === runId && (run.workspaceBindings.length !== requestDirectoryIds.length
            || run.workspaceBindings.some((binding, i) => binding.workspaceId !== requestDirectoryIds[i]));
          return directoriesChanged ? [] : [{ type: 'context.composed', sessionId: current.state.sessionId,
            runId, payload: {...preparedProviderRequest.receipt, ...(audience ? {outputAudience:audience} : {})} }];
        });
        if (directoriesChanged) continue;
        const checkReplay = Boolean(reassessing || firstContinuationTurn);
        firstContinuationTurn = false;
        let turn;
        try {
          turn = await consumeProvider({ ...preparedProviderRequest.request, maxOutputTokens: budget.maxOutputTokens }, preparedProviderRequest.toolCodec,
            runId, audience==='internal' ? {...deps, updateAssistantDraft:()=>{}, updateReasoning:()=>{}, recordVisibleResponse:undefined} : deps,
            signal, capabilities.controls, checkReplay, usesProjectInbox(runtime), sourceCallIds);
        } catch (error) {
          if (!(error instanceof TruncatedToolOutput) || signal.aborted) throw error;
          await commit({ type: 'provider.turn.settled', sessionId: snapshot.state.sessionId, runId,
            payload: { providerRequestId: preparedProviderRequest.request.requestId, purpose: 'agent',
              providerRuntimeRef: runtime.provider.providerRuntimeRef, outcome: 'failed', ...(audience ? {outputAudience:audience} : {}),
              error: error.failure, toolCallInputs: error.calls } });
          continue;
        }
        // A composed request or a failed transport is not acknowledgement. Only after the
        // matching main response completes, attribute the carriers selected for that request.
        if (audience) turn.completion.outputAudience=audience;
        turn.completion.processResults = deliveredByRequest(snapshot.events, runId, preparedProviderRequest.receipt.messages);
        const result = await settleProviderTurn(snapshot, turn, preparedProviderRequest.receipt, runtime,
          capabilities, lease, agentEvidenceRevision, runId, requestDirectoryIds, deps, signal);
        if (result) return result;
      } catch (error) {
        requestFailure = { error };
        throw error;
      } finally {
        await releaseCapabilities(lease, requestFailure);
      }
    }
  } catch (error) {
    snapshot = await deps.readSnapshot();
    // Finalization facts have already been admitted; cleanup errors cannot replace them.
    if (snapshot.state.pendingRunSettlements[runId]) throw error;
    const releaseFailed = error instanceof CapabilityReleaseFailure || error instanceof ToolViewRetirementFailure;
    const requestError = error instanceof CapabilityReleaseFailure && error.requestFailure ? error.requestFailure.error : error;
    const userCancelled = signal.aborted
      && (signal.reason === 'user_cancelled' || signal.reason === 'user_cancelled_plan');
    const pendingProvider = uncompletedProviderComposition(snapshot, runId);
    const completedAttempt = pendingProvider && Object.values(snapshot.state.providerAttempts).some((attempt) => (
      attempt.providerRequestId === pendingProvider.providerRequestId && attempt.phase === 'completed'
    ));
    if (requestError instanceof ProviderReportedFailure || requestError instanceof ProviderCompletedFailure
      || completedAttempt && !(signal.aborted && requestError === signal.reason)) {
      const failure = localAgentError(error);
      if (!hasSettlement(snapshot.events, runId)) {
        await commit([
          ...(pendingProvider
            ? failedProviderTurnFacts(snapshot.state.sessionId, runId, pendingProvider,
                providerRuntimeForPurpose(runRuntimeSnapshot(snapshot, runId), pendingProvider.purpose), requestError, failure)
            : []),
          {
            type: 'run.finishing',
            sessionId: snapshot.state.sessionId,
            runId,
            payload: { outcome: 'failed', error: failure },
          },
        ]);
      }
      return finishingResult(runId, { outcome: 'failed', error: failure });
    }
    // Intentional cancellation is a local terminal outcome, not a failed generation.
    // Only the exact abort reason qualifies; independent errors and cleanup failures keep their facts.
    if (userCancelled && requestError === signal.reason && !releaseFailed) {
      if (pendingProvider) {
        await commit(providerTurnTerminalEvent(snapshot.state.sessionId, runId, pendingProvider,
          providerRuntimeForPurpose(runRuntimeSnapshot(snapshot, runId), pendingProvider.purpose).providerRuntimeRef,
          { outcome: 'cancelled' }));
        snapshot = await deps.readSnapshot();
      }
      return await cancelRun(snapshot, { type: 'cancel', runId }, deps, commit);
    }
    const unknownTurn = pendingProvider;
    if (unknownTurn && !hasSettlement(snapshot.events, runId)) {
      const cause = localAgentError(error);
      const settlement: RunSettlement = {
        outcome: 'indeterminate',
        error: {
          code: 'provider_turn_outcome_unknown',
          message: userCancelled ? 'Cancellation was requested before generation finished. The final provider outcome is unknown.'
            : `Provider request ${unknownTurn.providerRequestId} has an unknown outcome. Original error: ${cause.code}: ${cause.message}`,
          diagnostics: { source: 'session', phase: 'provider', category: userCancelled ? 'cancelled' : 'unknown', retryable: false,
            causes: [{ message: `${cause.code}: ${cause.message}` }],
            ...(cause.diagnostics?.secondary ? { secondary: cause.diagnostics.secondary } : {}),
            ...(signal.aborted ? { stopReason: String(signal.reason) } : {}) },
        },
      };
      await commit([
        providerTurnTerminalEvent(
          snapshot.state.sessionId,
          runId,
          unknownTurn,
          providerRuntimeForPurpose(runRuntimeSnapshot(snapshot, runId), unknownTurn.purpose).providerRuntimeRef,
          settlement,
        ),
        {
          type: 'run.finishing',
          sessionId: snapshot.state.sessionId,
          runId,
          payload: settlement,
        },
      ]);
      return finishingResult(runId, settlement);
    }
    if (
      signal.aborted
      && signal.reason === 'session_service_stopped'
      && !releaseFailed
      && !(error instanceof LoopFailure && error.code === 'tool_cancel_cleanup_failed')
    ) {
      return { status: 'suspended', runId };
    }
    const failure: RunSettlement = { outcome: error instanceof CapacityStartUnknown ? 'indeterminate' : 'failed', error: localAgentError(error) };
    if (!hasSettlement(snapshot.events, runId)) {
      await commit({ type: 'run.finishing', sessionId: snapshot.state.sessionId, runId, payload: failure });
    }
    return finishingResult(runId, failure);
  }
}
