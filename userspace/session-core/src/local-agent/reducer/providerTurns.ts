import {
  type SessionState, type ReplayIndexes, assertProviderRun, compositionIndex, writableRecord,
  requiredRunRuntimeSnapshot, type ProviderCallFactState, toolActivityId, isRecord,
} from './state.js';
import { type SessionEvent, providerRuntimeForPurpose, decodeProviderNativeReplay } from '@achbit/protocol';
import { selectedProcessResults, deliveryKey } from '../processDelivery.js';
import { validateOrderedProviderOutputBlocks } from './providerOutput.js';
import { withProviderCompletion } from '../projection/usage.js';
import { hasHostedSearchSteps } from '../contextBudget.js';


export function applyProviderAttemptUpdated(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'provider.attempt.updated' }>,
  replay: ReplayIndexes | undefined,
): void {
  assertProviderRun(next, event.runId, event.payload.purpose, 'provider_attempt_run_not_active');
  const fact = event.payload;
  const previousAttempt = next.providerAttempts[fact.providerAttemptId];
  const related = replay ? [...(replay.attempts.get(fact.providerRequestId)?.values() ?? [])]
    : Object.values(next.providerAttempts).filter((item) => item.providerRequestId === fact.providerRequestId);
  const composition = replay?.transcriptCompositions?.get(fact.providerRequestId)
    ?? next.contextCompositions[compositionIndex(next, fact.providerRequestId, replay)];
  if (!composition || composition.runId !== event.runId || composition.purpose !== fact.purpose) throw new Error('provider_attempt_composition_missing');
  if (fact.phase === 'started') {
    if (previousAttempt || fact.attempt !== related.length + 1
      || related.some((item) => !['retryWaiting'].includes(item.phase))) throw new Error('provider_attempt_start_invalid');
  } else if (!previousAttempt || previousAttempt.runId !== event.runId || previousAttempt.providerRequestId !== fact.providerRequestId
    || previousAttempt.attempt !== fact.attempt
    || (fact.phase === 'retryWaiting' ? previousAttempt.phase !== 'failed' : previousAttempt.phase !== 'started')) throw new Error('provider_attempt_transition_invalid');
  writableRecord(next, 'providerAttempts')[fact.providerAttemptId] = { ...structuredClone(fact), runId: event.runId, updatedAt: event.occurredAt };
  if (replay) {
    const attempts = replay.attempts.get(fact.providerRequestId) ?? new Map();
    attempts.set(fact.providerAttemptId, next.providerAttempts[fact.providerAttemptId]);
    replay.attempts.set(fact.providerRequestId, attempts);
  }
}

export function applyProviderTurnSettled(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'provider.turn.settled' }>,
  replay: ReplayIndexes | undefined,
): void {
  writableRecord(next, 'activities');
  writableRecord(next, 'providerTurns');
  writableRecord(next, 'tokenUsageHistory');
  assertProviderRun(next, event.runId, event.payload.purpose, 'provider_turn_run_not_active');
  const runtime = requiredRunRuntimeSnapshot(next, event.runId);
  if (event.payload.providerRuntimeRef !== providerRuntimeForPurpose(runtime, event.payload.purpose).providerRuntimeRef) {
    throw new Error('provider_turn_runtime_identity_mismatch');
  }
  const receipt = replay?.transcriptCompositions?.get(event.payload.providerRequestId) ?? next.contextCompositions[compositionIndex(next, event.payload.providerRequestId, replay)];
  if (!receipt || receipt.sequence >= event.sequence || receipt.runId !== event.runId || receipt.purpose !== event.payload.purpose) {
    throw new Error('provider_turn_composition_missing');
  }
  if (next.providerTurns[event.payload.providerRequestId]) {
    throw new Error('provider_turn_completion_duplicate');
  }
  const currentTurnCallFacts: [string, ProviderCallFactState][] = replay ? [] : Object.entries(next.providerCallFacts)
    .filter(([, fact]) => (
      fact.runId === event.runId
      && fact.sequence > receipt.sequence
      && fact.sequence < event.sequence
    ))
    .sort((left, right) => left[1].sequence - right[1].sequence);
  if (replay) {
    for (let index = replay.calls.length - 1; index >= 0; index--) {
      const entry = replay.calls[index];
      if (entry[1].sequence <= receipt.sequence) break;
      if (entry[1].runId === event.runId && entry[1].sequence < event.sequence) currentTurnCallFacts.push(entry);
    }
    currentTurnCallFacts.reverse();
  }
  const currentTurnCallIds = currentTurnCallFacts.map(([callId]) => callId);
  const settlement = event.payload;
  if (settlement.outcome === 'completed' && settlement.purpose === 'agent') {
    const results = settlement.processResults ?? (Object.keys(next.processResultCarriers).length ? selectedProcessResults('messages' in receipt
      ? receipt.messages.map(m => m.contributionId) : receipt.processResultContributionIds ?? [],
      id => next.processResultCarriers[id], event.runId, receipt.sequence) : []);
    for (const ref of results) {
      if (ref.sessionId !== event.sessionId || ref.runId !== event.runId) continue;
      const key = deliveryKey(ref);
      writableRecord(next, 'processDeliveries')[ref.jobId] = key;
      const job = next.processes[ref.jobId];
      if (!job || job.status === 'active' || deliveryKey(job) !== key) continue;
      const id = toolActivityId(job.callId), activity = next.activities[id], process = activity?.tool?.process;
      if (process?.jobId === ref.jobId && activity?.tool) writableRecord(next, 'activities')[id] = { ...activity,
        tool: { ...activity.tool, process: { ...process, delivery: 'sent' } } };
    }
  }
  const native = settlement.outcome === 'completed' && settlement.providerReplay !== undefined
    ? decodeProviderNativeReplay(settlement.providerReplay) : undefined;
  if (settlement.outcome === 'completed') {
    if (native) {
      if (providerRuntimeForPurpose(runtime, settlement.purpose).apiSurface !== native.apiSurface
        || settlement.orderedOutputBlocks !== undefined || settlement.hostedWebSearchCalls !== undefined
        || settlement.reasoningSignature !== undefined) throw new Error('provider_native_replay_source_mismatch');
      const calls = native.content.filter(block => block.type === 'tool_use');
      if (calls.length !== (settlement.toolCallInputs?.length ?? 0)
        || calls.some((block, index) => block.id !== settlement.toolCallInputs?.[index]?.providerCallId)) throw new Error('provider_native_replay_calls_mismatch');
    }
    if (settlement.purpose === 'approvalReview'
      && (currentTurnCallFacts.some(([, fact]) => !['fs.read', 'session.read'].includes(fact.toolName))
        || settlement.hostedWebSearchCalls?.length
        || settlement.orderedOutputBlocks?.some(block => block.kind === 'providerHosted'))) {
      throw new Error('approval_review_tool_invalid');
    }
    if (new Set(settlement.orderedCallIds).size !== settlement.orderedCallIds.length) {
      throw new Error('provider_turn_call_order_invalid');
    }
    if (
      currentTurnCallIds.length !== settlement.orderedCallIds.length
      || currentTurnCallIds.some((callId, index) => (
        callId !== settlement.orderedCallIds[index]
      ))
    ) {
      throw new Error('provider_turn_call_order_mismatch');
    }
    if (settlement.toolCallInputs) {
      const accepted = settlement.toolCallInputs.filter((call) => !call.error);
      if (settlement.orderedOutputBlocks || accepted.length !== currentTurnCallFacts.length
        || accepted.some((call, index) => {
          const fact = currentTurnCallFacts[index];
          return !fact || fact[0] !== call.callId || fact[1].providerCallId !== call.providerCallId
            || fact[1].toolName !== call.toolName;
        })) throw new Error('provider_turn_call_identity_mismatch');
    }
    if (settlement.orderedOutputBlocks !== undefined) {
      validateOrderedProviderOutputBlocks(
        settlement.orderedOutputBlocks,
        settlement.orderedCallIds,
      );
      const orderedToolCalls = settlement.orderedOutputBlocks.filter((block) => (
        block.kind === 'toolCall'
      ));
      if (orderedToolCalls.some((block, index) => {
        const fact = currentTurnCallFacts[index];
        return !fact
          || fact[0] !== block.callId
          || fact[1].providerCallId !== block.providerCallId
          || fact[1].toolName !== block.toolName;
      })) {
        throw new Error('provider_turn_call_identity_mismatch');
      }
      if (settlement.purpose !== 'agent' && settlement.purpose !== 'approvalReview') {
        throw new Error('provider_output_blocks_purpose_invalid');
      }
      if (
        settlement.orderedOutputBlocks.some((block) => block.kind === 'providerHosted')
        && runtime.webSearch.owner !== 'providerHosted'
      ) {
        throw new Error('provider_hosted_search_owner_mismatch');
      }
    }
  } else if (currentTurnCallIds.length > 0) {
    throw new Error('provider_turn_terminal_call_facts_invalid');
  }
  if (settlement.outcome !== 'completed' && settlement.outcome !== 'cancelled' && settlement.toolCallInputs) {
    const calls = settlement.toolCallInputs;
    if (settlement.outcome !== 'failed' || settlement.purpose !== 'agent' || settlement.error.code !== 'provider_output_truncated'
      || !calls.length || new Set(calls.map(call => call.callId)).size !== calls.length
      || new Set(calls.map(call => call.providerCallId)).size !== calls.length
      || calls.some(call => !call.error || !['provider_output_truncated', 'provider_tool_alias_unknown'].includes(call.error.code))) {
      throw new Error('provider_truncated_calls_invalid');
    }
  }
  next.providerTurns[event.payload.providerRequestId] = {
    ...(event.payload.outputAudience ? {outputAudience:event.payload.outputAudience} : {}),
    runId: event.runId,
    providerRequestId: event.payload.providerRequestId,
    purpose: event.payload.purpose,
    providerRuntimeRef: event.payload.providerRuntimeRef,
    outcome: event.payload.outcome,
    ...(event.payload.outcome === 'completed'
      ? {
          orderedCallIds: [...event.payload.orderedCallIds],
          ...(native ? { providerReplay: native } : {}),
          ...(event.payload.toolCallInputs ? { toolCallInputs: structuredClone(event.payload.toolCallInputs) } : {}),
          ...(event.payload.reasoningContent !== undefined
            ? { reasoningContent: event.payload.reasoningContent }
            : {}),
          ...(event.payload.reasoningSignature !== undefined
            ? { reasoningSignature: event.payload.reasoningSignature }
            : {}),
          ...(event.payload.hostedWebSearchCalls !== undefined
            ? {
                hostedWebSearchCalls: event.payload.hostedWebSearchCalls
                  .map((item) => structuredClone(item)),
              }
            : {}),
          ...(event.payload.orderedOutputBlocks !== undefined
            ? {
                orderedOutputBlocks: event.payload.orderedOutputBlocks.map((block) => ({
                  ...block,
                  item: structuredClone(block.item),
                })),
              }
            : {}),
        }
      : event.payload.outcome === 'cancelled' ? {} : { error: { ...event.payload.error },
        ...(event.payload.toolCallInputs ? { toolCallInputs: structuredClone(event.payload.toolCallInputs) } : {}) }),
    sequence: event.sequence,
  };
  if (settlement.outcome !== 'cancelled') {
    for (const call of settlement.toolCallInputs ?? []) {
      if (!call.error) continue;
      if (next.providerCallFacts[call.callId] || next.activities[toolActivityId(call.callId)]) {
        throw new Error('provider_turn_rejected_call_identity_duplicate');
      }
      next.activities[toolActivityId(call.callId)] = {
        activityId: toolActivityId(call.callId), kind: 'tool', status: 'rejected',
        label: call.toolName, runId: event.runId, callId: call.callId, sequence: event.sequence,
        inputRejection: structuredClone(call.error),
      };
    }
    for (const block of settlement.outcome === 'completed' ? settlement.orderedOutputBlocks ?? [] : []) {
      if (block.kind === 'toolCallRejected') {
        if (next.providerCallFacts[block.callId] || next.activities[toolActivityId(block.callId)]) {
          throw new Error('provider_turn_rejected_call_identity_duplicate');
        }
        next.activities[toolActivityId(block.callId)] = {
          activityId: toolActivityId(block.callId),
          kind: 'tool',
          status: 'rejected',
          label: block.toolName,
          runId: event.runId,
          callId: block.callId,
          sequence: event.sequence,
          inputRejection: structuredClone(block.error),
        };
      }
      if (block.kind !== 'providerHosted') continue;
      const status = block.item.status;
      const action = block.item.action;
      if (
        status !== 'completed' && status !== 'failed'
        || action !== undefined && !isRecord(action)
      ) throw new Error('provider_hosted_search_item_invalid');
      next.activities[block.activityId] = {
        activityId: block.activityId,
        kind: 'providerHosted',
        status,
        label: 'web.search',
        runId: event.runId,
        sequence: event.sequence,
        providerHosted: {
          providerToolType: block.providerToolType,
          providerCallId: block.providerCallId,
          ...(action === undefined ? {} : { action: structuredClone(action) }),
        },
      };
    }
  }
  next.tokenUsage = withProviderCompletion(next.tokenUsage);
  const runUsage = next.tokenUsageHistory[event.runId];
  if (!runUsage) throw new Error('token_usage_run_missing');
  next.tokenUsageHistory[event.runId] = withProviderCompletion(runUsage);
  // Auxiliary calls retain their own receipts and billing totals.
  if (settlement.purpose === 'agent') {
    // Hosted totals span multiple steps. Preserve the last single input only
    // for estimation while the current turn has no window measurement.
    const hosted = settlement.outcome === 'completed'
      && hasHostedSearchSteps(settlement.hostedWebSearchCalls, settlement.orderedOutputBlocks);
    next.inputCalibrationBeforeSearch = hosted ? next.contextUsage ?? next.inputCalibrationBeforeSearch : null;
    next.contextUsage = null;
  }
}
