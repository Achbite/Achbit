import type { SessionEvent, WorkspaceBindingDisplay } from '@achbit/protocol';
import type { ProviderToolCodec } from '../providerToolCodec.js';
import { journalModelViews } from '../modelView.js';
import { type ReadSurface, managedJobFromRecord } from '../modelToolResult.js';
import type { SkillSurface } from '../skillDiscovery.js';
import type { ConfirmedProjectReply } from '../projectMailbox.js';
import type { FileAddresses } from '../fileAddresses.js';
import type { ContextMessageContribution } from '../plugins.js';
import { createJournalReplay, type JournalSegments } from './journalIndex.js';
import { retainJournalHistory, finishJournalMessages } from './journalHistory.js';
import { appendResourceBindings } from '../workspaceBindings.js';
import { appendConversationMessage } from './journalMessages.js';
import { appendInteraction, appendPlanUpdate, appendSessionUpdate, appendAgentUpdate } from './journalControls.js';
import { appendToolUpdate, appendProviderTurn } from './journalTools.js';


export function messagesFromJournal(
  events: readonly SessionEvent[],
  runId: string,
  workspaceBindings: readonly WorkspaceBindingDisplay[],
  modelViewEvents: readonly SessionEvent[] = events,
  includeReviewEvidence = false,
  callCodecs?: ReadonlyMap<string, Pick<ProviderToolCodec, 'workspaceHandleById' | 'codingTools' | 'sharedCoreTools'>>,
  resourceGuidance: ReadonlyMap<string, string> = new Map(),
  fixed = journalModelViews(modelViewEvents),
  reader?: ReadSurface,
  skills?: SkillSurface,
  projectReply?: ConfirmedProjectReply,
  segments?: JournalSegments,
  addresses?: FileAddresses,
): ContextMessageContribution[] {
  const replay = createJournalReplay({
    events, runId, workspaceBindings, modelViewEvents, includeReviewEvidence, callCodecs,
    resourceGuidance, fixed, reader, skills, projectReply, segments,
  });
  retainJournalHistory(replay);
  const { messages, pendingProcessUpdates, deliveredProcessResults, retainedRunInputId, runs, runForInput, bindingsByRun, covered } = replay;
  for (const event of replay.events) {
    // A paired status/wait/cancel result can already deliver this job's terminal fact.
    if (event.type === 'tool.completed') {
      const job = managedJobFromRecord(event.payload.record);
      if (job && job.status !== 'active') {
        deliveredProcessResults.add(job.jobId);
        pendingProcessUpdates.delete(job.jobId);
      }
    }
    let messageBindings = workspaceBindings;
    let changedBindings = false;
    if (event.type === 'message.committed') {
      const inputRun = runForInput.get(event.payload.messageId);
      const ownerRunId = inputRun?.runId ?? event.runId;
      const before = (ownerRunId ? bindingsByRun.get(ownerRunId) : undefined) ?? workspaceBindings;
      messageBindings = event.payload.role === 'user' || event.payload.branchOrigin || inputRun?.payload.runtimeSnapshot?.projectAssignment
        ? appendResourceBindings(before, event.payload.filesystemReferences) : before;
      const previousRun = inputRun ? runs[runs.indexOf(inputRun) - 1] : undefined;
      const previous = inputRun
        ? (previousRun ? bindingsByRun.get(previousRun.runId) : undefined) : before;
      changedBindings = previous !== undefined && JSON.stringify(previous) !== JSON.stringify(messageBindings);
      if (ownerRunId) bindingsByRun.set(ownerRunId, [...messageBindings]);
    }
    if (
      covered !== undefined
      && event.sequence <= covered
      && !(event.type === 'message.committed' && event.payload.messageId === retainedRunInputId)
    ) continue;
    if (event.sequence <= fixed.throughSequence
      && !(event.type === 'message.committed' && event.payload.messageId === retainedRunInputId
        && !fixed.contributions.has(`message:${retainedRunInputId}`))) continue;
    const firstNewMessage = messages.length;
    switch (event.type) {
      case 'message.committed':
      case 'narrative.committed':
        appendConversationMessage(event, replay, messageBindings, changedBindings, addresses);
        break;
      case 'interaction.requested':
      case 'interaction.resolved':
        appendInteraction(event, replay);
        break;
      case 'plan.published':
      case 'plan.confirmed':
      case 'plan.revision.requested':
      case 'plan.cancelled':
      case 'plan.invalidated':
        appendPlanUpdate(event, replay);
        break;
      case 'todo.updated':
      case 'artifacts.presented':
      case 'session.plugins.requested':
      case 'session.plugins.failed':
      case 'session.plugins.activated':
        appendSessionUpdate(event, replay);
        break;
      case 'agent.control.completed':
      case 'session.control.completed':
      case 'agent.task.completed':
      case 'wake.triggered':
      case 'agent.message.received':
      case 'session.control.rejected':
        appendAgentUpdate(event, replay);
        break;
      case 'tool.requested':
      case 'tool.input-rejected':
      case 'tool.not-executed':
      case 'tool.interrupted':
      case 'tool.completed':
      case 'process.updated':
      case 'process.wait.changed':
      case 'run.host.rebound':
      case 'context.composed':
        appendToolUpdate(event, replay, addresses);
        break;
      case 'provider.turn.settled':
        appendProviderTurn(event, replay);
        break;
    }
    for (let index = firstNewMessage; index < messages.length; index += 1) {
      messages[index]!.sourceSequence ??= event.sequence;
    }
  }
  return finishJournalMessages(replay);
}
