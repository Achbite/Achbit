import type { JournalReplay } from './journalIndex.js';
import { scopedCheckpoint, appendSkillReferences } from '../skillDiscovery.js';
import { cloneModelMessage, contextCompositionBlocks } from './receipts.js';
import type { ContextMessageContribution } from '../plugins.js';
import { LoopFailure } from '../loopFailure.js';
import { applyProviderTurnCompletions } from './providerMessages.js';
import { SESSION_CONTROL_PLUGIN_ACTIVATE } from '@achbit/protocol';
import { processDeliveryIndex, deliveryKey } from '../processDelivery.js';
import { processResult } from '../modelToolResult.js';


export function retainJournalHistory(replay: JournalReplay): void {
  const {
    throughSequence, retained, deliveredProcessResults, events, fixed, skills, segments,
    retainedRunInputId, checkpoints, checkpoint, covered,
  } = replay;
  // Follow the same disjoint ranges and byte budget as the conversation. A
  // compaction may only borrow checkpoints already visible as background.
  if (checkpoint && (segments?.from === undefined || segments.backgroundCheckpoints?.size)) {
    let next = Number.POSITIVE_INFINITY;
    let allowance = segments?.olderSummaryBytes ?? 16_384;
    for (let i = checkpoints.length - 1; i >= 0; i--) {
      const item = checkpoints[i]!;
      const { compactionId, contextFormat, segment, summary, coveredThroughSequence } = item.payload;
      if (coveredThroughSequence >= next) continue;
      const contributionId = `context-checkpoint:${compactionId}`;
      const frozen = fixed.contributions.get(contributionId);
      if (segments?.from !== undefined && (!segment || !contextFormat || coveredThroughSequence >= segments.from
        || !segments.backgroundCheckpoints?.has(contributionId) || !frozen)) break;
      const locator = segment
        ? `Original Session events ${segment.fromSequence}–${coveredThroughSequence} (revision ${segment.revision})` +
          [segment.firstMessageId, segment.firstCallId, segment.firstRunId].filter(Boolean).map(id => ` · ${id}`).join('')
        : '';
      const content = contextFormat
        ? [item === checkpoint && scopedCheckpoint(events, coveredThroughSequence, skills), locator, `Earlier conversation summary:\n${summary}`].filter(Boolean).join('\n\n')
        : summary;
      const contribution = frozen ?? {
        contributionId,
        contributionKind: contextFormat ? 'contextProviders' as const : 'journalMessages' as const,
        label: 'Context compaction summary',
        sourceSequence: item.sequence,
        message: {role: contextFormat ? 'user' as const : 'system' as const, content},
      };
      if (item !== checkpoint) {
        allowance -= new TextEncoder().encode(contribution.message.content).length;
        if (allowance < 0) break;
      }
      retained.unshift(contribution);
      if (!segment) break;
      next = segment.fromSequence;
    }
  }
  for (const contribution of fixed.contributions.values()) {
    // Old diagnostic notices are unpaired messages; the current declarations carry the tool contract.
    // Reattach closed questions to their original call, including views saved by earlier versions.
    if (contribution.contributionId.startsWith('interaction-closed:')) continue;
    if (contribution.contributionId.startsWith('agent-delegation:') || contribution.contributionId.startsWith('tool-view:')
      || contribution.contributionId.startsWith('todo-state:')) continue;
    if (contribution.contributionId.startsWith('context-checkpoint:')
      || contribution.sourceSequence > throughSequence) continue;
    if (covered !== undefined && contribution.sourceSequence <= covered
      && contribution.contributionId !== `message:${retainedRunInputId}`
      && contribution.contributionId !== `workspace-snapshot:${retainedRunInputId}`) continue;
    retained.push({ ...contribution, message: cloneModelMessage(contribution.message) });
    if (contribution.contributionId.startsWith('process-update:')) {
      const previous = JSON.parse(contribution.message.content) as { process: { jobId: string; status: string } };
      if (previous.process.status !== 'active') deliveredProcessResults.add(previous.process.jobId);
    }
  }
}

export function finishJournalMessages(replay: JournalReplay): ContextMessageContribution[] {
  const {
    messages, flushProcessUpdates, flushRunEvidence, completionResults, events, runId,
    includeReviewEvidence, callCodecs, fixed, reader, skills, completedTurns, activationFacts,
    interactions, checkpoint, pendingHostRebinds, retained,
  } = replay;
  flushProcessUpdates();
  messages.push(...pendingHostRebinds);
  flushRunEvidence();
  if (completionResults.size > 0) {
    throw new LoopFailure(
      'provider_call_result_completion_missing',
      'Missing provider turn completion for session control result.',
    );
  }
  applyProviderTurnCompletions(messages, events);
  // Journal facts keep completion order. Coding calls and mixed activations replay in the Provider's source order.
  for (const { payload: turn } of completedTurns.values()) {
    const inputs = turn.toolCallInputs ?? turn.orderedOutputBlocks?.filter(block => 'callId' in block);
    const ids = inputs?.map(call => call.callId) ?? turn.orderedCallIds;
    if (ids.length < 2) continue;
    if (!inputs?.some(call => call.toolName === SESSION_CONTROL_PLUGIN_ACTIVATE)
      && !ids.some(id => activationFacts.has(id) || callCodecs?.get(id)?.sharedCoreTools || callCodecs?.get(id)?.codingTools)) continue;
    const order = new Map(ids.map((id, index) => [id, index]));
    const positions = messages.flatMap((item, index) => item.message.role === 'tool'
      && order.has(item.message.toolCallId ?? '') ? [index] : []);
    const sorted = positions.map(index => messages[index]!).sort((a, b) => order.get(a.message.toolCallId!)! - order.get(b.message.toolCallId!)!);
    positions.forEach((position, index) => { messages[position] = sorted[index]!; });
  }
  const result = [...retained, ...messages];
  const closedRuns = new Map(events.flatMap(event => event.type === 'run.settled'
    && (event.payload.outcome === 'cancelled' || event.payload.outcome === 'failed')
    ? [[event.runId, event] as const] : []));
  const answeredCalls = new Set(result.flatMap(item => item.message.role === 'tool' ? [item.message.toolCallId] : []));
  const closedQuestions = new Map<string, ContextMessageContribution>();
  for (const question of interactions.values()) {
    const closed = closedRuns.get(question.runId);
    if (!closed || question.payload.mode === 'continue' || answeredCalls.has(question.callId)) continue;
    closedQuestions.set(question.callId, {
      contributionId: `interaction-closed:${question.payload.interactionId}`, contributionKind: 'journalMessages',
      sourceSequence: closed.sequence, label: 'Question closed', message: { role: 'tool',
        toolCallId: question.callId, providerCallId: question.payload.providerCallId,
        content: JSON.stringify({ interactionId: question.payload.interactionId, status: closed.payload.outcome }) },
    });
  }
  if (closedQuestions.size) {
    for (let i = result.length - 1; i >= 0; i--) {
      const message = result[i]!.message;
      if (message.role !== 'assistant') continue;
      const results = contextCompositionBlocks(message).flatMap(block =>
        block.kind === 'toolCall' && closedQuestions.has(block.callId) ? [closedQuestions.get(block.callId)!] : []);
      if (results.length) {
        let end = i + 1;
        while (result[end]?.message.role === 'tool') end++;
        result.splice(end, 0, ...results);
      }
    }
  }
  // A compaction checkpoint or an unsent composed view can cover a terminal even
  // though the main request never carried it. Restore only a missing current-run
  // result, never an unpaired tool message, and never replay the command.
  if (checkpoint || fixed.throughSequence) {
    const index = processDeliveryIndex(events, runId);
    const selected = new Set(result.flatMap(item => {
      const source = index.carriers.get(item.contributionId); return source ? [deliveryKey(source.job)] : [];
    }));
    for (const [key, source] of index.terminals) {
      if (index.sent.has(key) || selected.has(key)) continue;
      // Ordinary selected results already survive in the frozen view. Recovery
      // here is only needed for a source omitted at/behind a real cutoff.
      if (source.sequence > Math.max(checkpoint?.payload.coveredThroughSequence ?? 0, fixed.throughSequence)) continue;
      const id = source.id.startsWith('process-update:') ? source.id : `process-resume:${source.id}`;
      result.push({ contributionId: id, contributionKind:'journalMessages', label:'Managed process result',
        sourceSequence:source.sequence, message:{role:'user', content:JSON.stringify({process:processResult(source.job, 'notification', reader)})} });
    }
  }
  if (skills && !includeReviewEvidence) appendSkillReferences(result, events, skills, fixed.contributions);
  return result;
}
