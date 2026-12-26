import type { FileAddresses } from '../fileAddresses.js';
import type { SessionEvent } from '@achbit/protocol';
import type { JournalReplay } from './journalIndex.js';
import { attachToolCall, requiredProviderCallId, providerReasoning } from './providerMessages.js';
import { rejectionContent, toolResultContent, processResult } from '../modelToolResult.js';


export function appendToolUpdate(
  event: Extract<SessionEvent, { type: 'tool.requested' |
    'tool.input-rejected' |
    'tool.not-executed' |
    'tool.interrupted' |
    'tool.completed' |
    'process.updated' |
    'process.wait.changed' |
    'run.host.rebound' |
    'context.composed' }>,
  replay: JournalReplay,
  addresses?: FileAddresses,
): void {
  const {
    resultHandles, messages, pendingHostRebinds, pendingRunEvidence, pendingProcessUpdates,
    deliveredProcessResults, flushProcessUpdates, flushRunEvidence, callCodecs, resourceGuidance,
    reader, approvalsByCallId, orderedProviderCallIds, providerCallIdByLogicalCallId,
  } = replay;
  if (event.type === 'tool.requested') {
    if (orderedProviderCallIds.has(event.callId)) return;
    attachToolCall(messages, {
      callId: event.callId,
      providerCallId: event.payload.providerCallId,
      name: event.payload.toolName,
      input: event.payload.input,
    });
  } else if (event.type === 'tool.input-rejected') {
    messages.push({
      contributionId: `tool-result:${event.callId}`,
      contributionKind: 'journalMessages',
      label: `${event.payload.rejection.toolName} input rejected`,
      message: {
        role: 'tool',
        toolCallId: event.callId,
        providerCallId: requiredProviderCallId(providerCallIdByLogicalCallId, event.callId),
        toolOutcome: 'inputRejected',
        content: rejectionContent(event.payload.rejection.error, resultHandles(event.callId), callCodecs?.get(event.callId)?.codingTools, 'input'),
      },
    });
  } else if (event.type === 'tool.not-executed') {
    messages.push({
      contributionId: `tool-result:${event.callId}`, contributionKind: 'journalMessages', label: 'Tool not executed',
      message: { role: 'tool', toolOutcome: 'notExecuted', toolCallId: event.callId,
        providerCallId: requiredProviderCallId(providerCallIdByLogicalCallId, event.callId),
        content: JSON.stringify({ status: 'notExecuted', executed: false, reason: event.payload.reason }) },
    });
  } else if (event.type === 'tool.interrupted') {
    messages.push({
      contributionId: `tool-result:${event.callId}`,
      contributionKind: 'journalMessages',
      label: 'Tool result unknown',
      message: {
        role: 'tool',
        toolCallId: event.callId,
        providerCallId: requiredProviderCallId(providerCallIdByLogicalCallId, event.callId),
        toolOutcome: 'indeterminate',
        content: rejectionContent(event.payload.error, resultHandles(event.callId), callCodecs?.get(event.callId)?.codingTools, 'indeterminate'),
      },
    });
  } else if (event.type === 'tool.completed') {
    const approval = approvalsByCallId.get(event.callId);
    messages.push({
      contributionId: `tool-result:${event.callId}`,
      contributionKind: 'journalMessages',
      label: `${event.payload.record.preparedEffect.operation} result`,
      message: {
        role: 'tool',
        toolCallId: event.callId,
        providerCallId: requiredProviderCallId(providerCallIdByLogicalCallId, event.callId),
        toolOutcome: event.payload.record.outcome,
        content: toolResultContent(event.payload.record, approval, resultHandles(event.callId), callCodecs?.get(event.callId)?.codingTools,
          resourceGuidance.get(`tool-result:${event.callId}`), reader, addresses),
      },
    });
  } else if (event.type === 'process.updated') {
    const job = event.payload.job;
    if (job.status !== 'active' && !deliveredProcessResults.has(job.jobId)) {
      pendingProcessUpdates.set(job.jobId, {
        contributionId: `process-update:${event.eventId}`, contributionKind: 'journalMessages',
        sourceSequence: event.sequence, label: 'Managed process result',
        message: { role: 'user', content: JSON.stringify({ process: processResult(job, 'notification', reader) }) },
      });
    }
  } else if (event.type === 'process.wait.changed' && event.payload.phase === 'review') {
    pendingRunEvidence.push(event);
  } else if (event.type === 'run.host.rebound') {
    // Rebinding happens while a tool is waiting. Its notice belongs to the next
    // Agent request, after the pending result, not inside the call/result pair.
    pendingHostRebinds.push({ contributionId: `host-rebind:${event.sequence}`, contributionKind: 'journalMessages', label: 'GUI target changed',
      sourceSequence: event.sequence,
      message: { role: 'user', content: 'The user selected a new GUI target. Earlier observationId and previewId handles are invalid. Observe again or open a new preview before interacting; do not replay previous actions.' } });
  } else if (event.type === 'context.composed' && event.payload.purpose === 'agent') {
    flushProcessUpdates();
    messages.push(...pendingHostRebinds.splice(0));
    flushRunEvidence();
  }
}

export function appendProviderTurn(
  event: Extract<SessionEvent, { type: 'provider.turn.settled' }>,
  replay: JournalReplay,
): void {
  const { resultHandles, messages, completionResults, callCodecs, completedTurns } = replay;
  if (event.type === 'provider.turn.settled' && event.payload.outcome !== 'cancelled') {
    if (event.payload.toolCallInputs) {
      messages.push({
        contributionId: `provider-inputs:${event.payload.providerRequestId}`,
        contributionKind: 'journalMessages',
        label: 'Provider calls',
        message: {
          role: 'assistant',
          content: '',
          ...(event.payload.outcome === 'completed'
            ? providerReasoning(completedTurns.get(event.payload.providerRequestId), event.payload.providerRequestId) : {}),
          toolCalls: event.payload.toolCallInputs.map((call) => ({
            callId: call.callId,
            providerCallId: call.providerCallId,
            name: call.toolName,
            input: call.arguments,
            ...(call.thoughtSignature !== undefined ? { thoughtSignature: call.thoughtSignature } : {}),
          })),
        },
      });
      for (const call of event.payload.toolCallInputs) {
        if (!call.error) continue;
        messages.push({
          contributionId: `provider-input-rejection:${call.callId}`,
          contributionKind: 'journalMessages',
          label: `${call.toolName} input rejected`,
          message: {
            role: 'tool',
            toolCallId: call.callId,
            providerCallId: call.providerCallId,
            toolOutcome: 'inputRejected',
            content: rejectionContent(call.error, resultHandles(call.callId), callCodecs?.get(call.callId)?.codingTools, 'input'),
          },
        });
      }
    }

    if (event.payload.outcome === 'completed' && event.payload.providerReplay
      && event.payload.purpose !== 'contextCompaction' && !event.payload.toolCallInputs?.length) {
      messages.push({ contributionId: `provider-native:${event.payload.providerRequestId}`,
        contributionKind: 'journalMessages', label: 'Provider native output',
        message: { role: 'assistant', content: '', providerReplay: structuredClone(event.payload.providerReplay) } });
    }
    if (event.payload.outcome === 'completed' && event.payload.orderedOutputBlocks !== undefined) {
      messages.push({
        contributionId: `provider-output:${event.payload.providerRequestId}`,
        contributionKind: 'journalMessages',
        label: 'Provider output',
        message: {
          role: 'assistant',
          content: '',
          providerOutputBlocks: event.payload.orderedOutputBlocks.map((block) => ({
            ...block,
            item: structuredClone(block.item),
          })),
        },
      });
      for (const block of event.payload.orderedOutputBlocks) {
        if (block.kind !== 'toolCallRejected') continue;
        messages.push({
          contributionId: `provider-input-rejection:${block.callId}`,
          contributionKind: 'journalMessages',
          label: `${block.toolName} input rejected`,
          message: {
            role: 'tool',
            toolCallId: block.callId,
            providerCallId: block.providerCallId,
            toolOutcome: 'inputRejected',
            content: rejectionContent(block.error, resultHandles(block.callId), callCodecs?.get(block.callId)?.codingTools, 'input'),
          },
        });
      }
    }
    for (const callId of event.payload.outcome === 'completed' ? event.payload.orderedCallIds : []) {
      const result = completionResults.get(callId);
      if (!result) continue;
      messages.push(result);
      completionResults.delete(callId);
    }
  }
}
