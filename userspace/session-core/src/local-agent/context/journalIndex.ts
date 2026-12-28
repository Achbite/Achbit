import { type WaitingControl, controlWait } from '../sessionWake.js';
import {
  type SessionEvent, type JsonObject, type ManagedProcessSnapshot, SESSION_CONTROL_PLUGIN_ACTIVATE,
  type WorkspaceBindingDisplay,
} from '@achbit/protocol';
import { type ConfirmedProjectReply, matchesProjectReply } from '../projectMailbox.js';
import { type ReadSurface, managedJobFromRecord, processResult } from '../modelToolResult.js';
import { LoopFailure } from '../loopFailure.js';
import { journalModelViews } from '../modelView.js';
import { type CompletedProviderTurnEvent, isCompletedProviderTurn, providerCallIdsFromEvents, runInputMessageEvent } from './providerMessages.js';
import { type CapacitySettlement, settledCapacityCall } from '../agentCapacity.js';
import { requestResourceBindings } from '../workspaceBindings.js';
import { type ProviderToolCodec, workspaceHandleMap } from '../providerToolCodec.js';
import type { SkillSurface } from '../skillDiscovery.js';
import type { ContextMessageContribution } from '../plugins.js';


/** Form one normal result at its first request boundary, then journal modelView freezes it. */
function controlResultForModel(event: WaitingControl, events: readonly SessionEvent[], projectReply?: ConfirmedProjectReply): { result: JsonObject; sourceSequence: number } {
  const wait = controlWait(event.payload.result);
  if (!wait) return { result: event.payload.result, sourceSequence: event.sequence };
  const { wait: _wait, ...result } = event.payload.result;
  if (event.type === 'agent.control.completed') {
    if (event.payload.operation.action === 'spawn') {
      const completed = events.findLast(item => item.type === 'agent.task.completed' && item.runId === event.runId
        && item.payload.taskId === result.taskId);
      if (completed?.type === 'agent.task.completed') return {
        result: { ...result, ...completed.payload.result }, sourceSequence: Math.max(event.sequence, completed.sequence),
      };
    } else if ((event.payload.operation.action === 'projectWait' || result.managedDependency === true) && typeof result.replyTo === 'string') {
      // A send receipt owns its original message ID even after its dependency resolves.
      const ready = (messageId: string | undefined) => event.payload.operation.action === 'projectSend'
        ? {...result, ready:true, replyMessageId:messageId} : {...result, ready:true, messageId};
      if (projectReply?.callId === event.callId) return {
        result: ready(projectReply.messageId), sourceSequence: Math.max(event.sequence, projectReply.sourceSequence),
      };
      const ticket = result.replyTo;
      const delivery = events.findLast(item => item.type === 'agent.message.received' && item.runId === event.runId
        && matchesProjectReply(item.payload, ticket));
      if (delivery?.type === 'agent.message.received') return {
        result: ready(delivery.payload.messageId),
        sourceSequence: Math.max(event.sequence, delivery.sequence),
      };
    } else if (event.payload.operation.action === 'wait') {
      const taskIds = event.payload.operation.taskIds as string[] | undefined;
      const completed = events.filter((item): item is Extract<SessionEvent, { type: 'agent.task.completed' }> =>
        item.type === 'agent.task.completed' && item.runId === event.runId && (!taskIds || taskIds.includes(item.payload.taskId)));
      return { result: { completedTaskIds: completed.map(item => item.payload.taskId) },
        sourceSequence: Math.max(event.sequence, ...completed.map(item => item.sequence)) };
    }
  }
  return { result, sourceSequence: event.sequence };
}

function processReviewJobs(events: readonly SessionEvent[], review: Extract<SessionEvent, {type: 'process.wait.changed'}>,
  reader?: ReadSurface) {
  // Freeze the evidence as of this decision, including jobs first seen in a tool receipt.
  const wanted = new Set(review.payload.jobIds);
  const latest = new Map<string, ManagedProcessSnapshot>();
  for (const fact of events) {
    if (fact.sequence > review.sequence) break;
    if (!('runId' in fact) || fact.runId !== review.runId) continue;
    const job = fact.type === 'process.updated' ? fact.payload.job
      : fact.type === 'tool.completed' ? managedJobFromRecord(fact.payload.record) : undefined;
    if (job && wanted.has(job.jobId) && job.revision > (latest.get(job.jobId)?.revision ?? 0)) latest.set(job.jobId, job);
  }
  return review.payload.jobIds.map(id => {
    const job = latest.get(id);
    if (!job) throw new LoopFailure('process_review_job_missing', 'Dependency review is missing its recorded job.');
    return processResult(job, 'notification', reader);
  });
}

export interface JournalSegments {
  from?: number;
  olderSummaryBytes: number;
  /** Only frozen checkpoints from the preceding conversation request may accompany a new range. */
  backgroundCheckpoints?: ReadonlySet<string>;
}

function indexJournal(
  events: readonly SessionEvent[],
  modelViewEvents: readonly SessionEvent[],
  runId: string,
  fixed: ReturnType<typeof journalModelViews>,
  projectReply?: ConfirmedProjectReply,
  segments?: JournalSegments,
) {
  const approvalsByCallId = new Map(events.flatMap((event) => (
    event.type === 'approval.resolved' ? [[event.callId, event.payload] as const] : []
  )));
  const completedTurns = new Map(events.filter(isCompletedProviderTurn).map((event) => [event.payload.providerRequestId, event]));
  const nativeReplayTurns = new Set([...completedTurns.values()].filter(event => event.payload.providerReplay)
    .map(event => event.payload.providerRequestId));
  const orderedProviderTurns = new Map(events.flatMap((event) => (
    event.type === 'provider.turn.settled'
    && event.payload.outcome === 'completed'
    && event.payload.orderedOutputBlocks !== undefined
      ? [[event.payload.providerRequestId, event.payload.orderedOutputBlocks] as const]
      : []
  )));
  const aggregateProviderTurns = new Map(events.flatMap((event) => (
    event.type === 'provider.turn.settled' && event.payload.outcome === 'completed' && event.payload.toolCallInputs
      ? [[event.payload.providerRequestId, event.payload.toolCallInputs] as const] : []
  )));
  const orderedProviderCallIds = new Set([...orderedProviderTurns.values()].flatMap((blocks) => (
    blocks.flatMap((block) => block.kind === 'toolCall' ? [block.callId] : [])
  )));
  for (const calls of aggregateProviderTurns.values()) {
    for (const call of calls) orderedProviderCallIds.add(call.callId);
  }
  const activationFacts = new Map(events.flatMap(event => event.type === 'session.plugins.requested'
    || event.type === 'session.control.rejected' && event.payload.toolName === SESSION_CONTROL_PLUGIN_ACTIVATE
    ? [[event.callId, event.type] as const] : []));
  const providerCallIdByLogicalCallId = providerCallIdsFromEvents(events);
  const interactionCallIds = new Map(events.flatMap((event) => (
    event.type === 'interaction.requested'
      ? [[event.payload.interactionId, event.callId] as const]
      : []
  )));
  const interactions = new Map(events.flatMap(event => event.type === 'interaction.requested'
    ? [[event.payload.interactionId, event] as const] : []));
  const agentTasks = new Map(modelViewEvents.flatMap(event => event.type === 'agent.task.created'
    ? [[event.payload.taskId, event.payload] as const] : []));
  const capacityResults = new Map<string, CapacitySettlement>(events.flatMap(event =>
    event.type === 'agent.capacity.settled' ? [[event.callId, event] as const] : []));
  const controlResults = new Map(modelViewEvents.flatMap(event => {
    if (event.type !== 'agent.control.completed' && event.type !== 'session.control.completed') return [];
    const firstView = fixed.contributions.get(`agent-control:${event.callId}`);
    return [[event.callId, firstView
      ? { result: JSON.parse(firstView.message.content) as JsonObject, sourceSequence: firstView.sourceSequence }
      : controlResultForModel(event.type === 'agent.control.completed' && capacityResults.has(event.callId)
        ? settledCapacityCall(event, capacityResults.get(event.callId)!) : event, events, projectReply)] as const];
  }));
  const checkpoints = events.filter((event): event is Extract<SessionEvent, {type: 'context.compacted'}> =>
    event.type === 'context.compacted');
  const checkpoint = checkpoints.at(-1);
  const covered = segments?.from !== undefined ? segments.from - 1 : checkpoint?.payload.coveredThroughSequence;
  // An immediately ready wait can race inbox admission. Preserve the call pair and
  // each journal event, but only expose one copy of the same delivery body.
  const deliveredByWait = new Set<string>();
  const inbox = new Map(events.flatMap(event => event.type === 'agent.message.received' && event.payload.deliveryId
    && event.sequence > (covered ?? 0) ? [[event.payload.deliveryId, event] as const] : []));
  const results = new Map([...inbox.values()].flatMap(mail => mail.payload.resultRef?.attemptId
    ? [[mail.payload.resultRef.attemptId, mail] as const] : []));
  for (const event of modelViewEvents) {
    if (event.type !== 'agent.control.completed' || event.sequence <= (covered ?? 0)) continue;
    const view = controlResults.get(event.callId);
    if (!view) continue;
    const frozen = fixed.contributions.has(`agent-control:${event.callId}`);
    const operation = event.payload.operation;
    if (operation.action === 'projectInspect' && view.result.directDelivery && !frozen) {
      const mail = results.get(operation.attemptId as string);
      const attempt = view.result.attempt as JsonObject | undefined;
      if (mail && mail.runId === event.runId && mail.sequence < event.sequence
        && mail.payload.resultRef?.taskId === operation.taskId && attempt && attempt.id === operation.attemptId
        && attempt.result === mail.payload.text) {
        const {result: _result, ...fields} = attempt;
        view.result = {...view.result, attempt:{...fields, resultMessageId:mail.payload.messageId}};
      }
      continue;
    }
    if (operation.action !== 'projectWait' && view.result.managedDependency !== true) continue;
    const receipt = view.result.delivery as JsonObject | undefined;
    if (!receipt || typeof receipt !== 'object' || Array.isArray(receipt) || typeof receipt.deliveryId !== 'string') continue;
    const mail = inbox.get(receipt.deliveryId);
    if (!mail || mail.runId !== event.runId || !mail.payload.messageId || mail.payload.messageId !== receipt.messageId
      || mail.payload.text !== receipt.text) continue;
    if (frozen) {
      deliveredByWait.add(mail.eventId);
    } else {
      const {text: _text, ...identity} = receipt;
      view.result = {...view.result, delivery:identity};
    }
  }
  const returnedAgentResults = new Set(modelViewEvents.flatMap(event => event.type === 'agent.control.completed'
    && event.payload.operation.action === 'spawn' && event.payload.operation.delivery === 'wait'
    && typeof controlResults.get(event.callId)?.result.taskId === 'string' && typeof controlResults.get(event.callId)?.result.outcome === 'string'
    ? [controlResults.get(event.callId)!.result.taskId] : []));
  const responses = new Map(events.flatMap(event => event.type === 'interaction.resolved'
    ? [[event.payload.commandId, event.payload] as const] : []));
  const repliesByMessage = new Map(events.flatMap(event => event.type === 'input.accepted' && responses.has(event.payload.commandId)
    ? [[event.payload.messageId, responses.get(event.payload.commandId)!] as const] : []));
  const retainedRunInputId = runInputMessageEvent(events, runId)?.payload.messageId;
  const runs = events.filter((event): event is Extract<SessionEvent, { type: 'run.started' }> => event.type === 'run.started');
  const runForInput = new Map(runs.map((event) => [event.payload.inputMessageId, event]));
  const projectInputs = new Set(runs.filter(event => event.payload.runtimeSnapshot?.projectAssignment)
    .map(event => `message:${event.payload.inputMessageId}`));
  const bindingsByRun = new Map(runs.map(event => [event.runId,
    requestResourceBindings(event.payload.workspaceBindings, events, event.sequence)]));
  return {
    approvalsByCallId, completedTurns, nativeReplayTurns, orderedProviderTurns, orderedProviderCallIds,
    activationFacts, providerCallIdByLogicalCallId, interactionCallIds, interactions, agentTasks,
    capacityResults, controlResults, deliveredByWait, returnedAgentResults, repliesByMessage, retainedRunInputId, runs,
    runForInput, projectInputs, bindingsByRun, checkpoints, checkpoint, covered,
  };
}

type EventOf<Kind extends SessionEvent['type']> = Extract<SessionEvent, { type: Kind }>;

interface JournalInput {
  events: readonly SessionEvent[];
  modelViewEvents: readonly SessionEvent[];
  runId: string;
  workspaceBindings: readonly WorkspaceBindingDisplay[];
  includeReviewEvidence: boolean;
  callCodecs?: ReadonlyMap<string, Pick<ProviderToolCodec, 'workspaceHandleById' | 'codingTools' | 'sharedCoreTools'>>;
  resourceGuidance: ReadonlyMap<string, string>;
  fixed: ReturnType<typeof journalModelViews>;
  reader?: ReadSurface;
  skills?: SkillSurface;
  projectReply?: ConfirmedProjectReply;
  segments?: JournalSegments;
}

// One replay owns the mutable output buffers and the delivery sets. Handlers
// share these references until the last provider turn has been assembled.
export interface JournalReplay extends Omit<JournalInput, 'workspaceBindings' | 'modelViewEvents' | 'projectReply'> {
  messages: ContextMessageContribution[];
  retained: ContextMessageContribution[];
  throughSequence: number;
  pendingHostRebinds: ContextMessageContribution[];
  pendingRunEvidence: (ContextMessageContribution | EventOf<'process.wait.changed'>)[];
  pendingProcessUpdates: Map<string, ContextMessageContribution>;
  deliveredProcessResults: Set<string>;
  completionResults: Map<string, ContextMessageContribution>;
  /** Logical search IDs in a single Provider turn share its visible pages and their scopes. */
  searchPagesByCall?: Map<string, Map<string, string>>;
  flushProcessUpdates(): void;
  flushRunEvidence(): void;
  resultHandles(callId: string): ProviderToolCodec['workspaceHandleById'];
  approvalsByCallId: ReadonlyMap<string, EventOf<'approval.resolved'>['payload']>;
  completedTurns: ReadonlyMap<string, CompletedProviderTurnEvent>;
  nativeReplayTurns: ReadonlySet<string>;
  orderedProviderTurns: ReadonlyMap<string, NonNullable<CompletedProviderTurnEvent['payload']['orderedOutputBlocks']>>;
  orderedProviderCallIds: ReadonlySet<string>;
  activationFacts: ReadonlyMap<string, 'session.plugins.requested' | 'session.control.rejected'>;
  providerCallIdByLogicalCallId: ReadonlyMap<string, string>;
  interactionCallIds: ReadonlyMap<string, string>;
  interactions: ReadonlyMap<string, EventOf<'interaction.requested'>>;
  agentTasks: ReadonlyMap<string, EventOf<'agent.task.created'>['payload']>;
  capacityResults: ReadonlyMap<string, CapacitySettlement>;
  controlResults: ReadonlyMap<string, ReturnType<typeof controlResultForModel>>;
  deliveredByWait: ReadonlySet<string>;
  returnedAgentResults: ReadonlySet<unknown>;
  repliesByMessage: ReadonlyMap<string, EventOf<'interaction.resolved'>['payload']>;
  retainedRunInputId?: string;
  runs: readonly EventOf<'run.started'>[];
  runForInput: ReadonlyMap<string, EventOf<'run.started'>>;
  projectInputs: ReadonlySet<string>;
  bindingsByRun: Map<string, ReturnType<typeof requestResourceBindings>>;
  checkpoints: readonly EventOf<'context.compacted'>[];
  checkpoint?: EventOf<'context.compacted'>;
  covered?: number;
}

export function createJournalReplay({
  events, runId, workspaceBindings, modelViewEvents, includeReviewEvidence, callCodecs,
  resourceGuidance, fixed, reader, skills, projectReply, segments,
}: JournalInput): JournalReplay {
  const handles = workspaceHandleMap(workspaceBindings);
  const resultHandles = (callId: string) => callCodecs?.get(callId)?.workspaceHandleById ?? handles;
  if (!includeReviewEvidence) {
    // Reviewer reads belong to that independent review, not the working Agent's
    // transcript. Their ordinary Kernel records remain in the Session journal.
    const reviewCalls = new Set(events.flatMap(event => event.type === 'provider.turn.settled'
      && event.payload.purpose === 'approvalReview' && event.payload.outcome === 'completed'
      ? event.payload.orderedCallIds : []));
    events = events.filter(event => !(event.type === 'provider.turn.settled' && event.payload.purpose === 'approvalReview')
      && !('callId' in event && event.callId && reviewCalls.has(event.callId)));
  }
  const messages: ContextMessageContribution[] = [];
  const throughSequence = events.at(-1)?.sequence ?? 0;
  const retained: ContextMessageContribution[] = [];
  const pendingHostRebinds: ContextMessageContribution[] = [];
  const pendingRunEvidence: JournalReplay['pendingRunEvidence'] = [];
  const pendingProcessUpdates = new Map<string, ContextMessageContribution>();
  const deliveredProcessResults = new Set<string>();
  const flushProcessUpdates = () => {
    for (const [jobId, contribution] of pendingProcessUpdates) {
      messages.push(contribution);
      deliveredProcessResults.add(jobId);
    }
    pendingProcessUpdates.clear();
  };
  const flushRunEvidence = () => {
    for (const item of pendingRunEvidence.splice(0)) {
      if ('message' in item) {
        messages.push(item);
        continue;
      }
      // A result that wins the race to the next request supersedes an unseen review.
      const { jobIds } = item.payload;
      if (jobIds.some(id => deliveredProcessResults.has(id))) continue;
      messages.push({
        contributionId: `process-review:${item.eventId}`, contributionKind: 'journalMessages',
        sourceSequence: item.sequence, label: 'Dependency wait review',
        message: {role: 'user', content: JSON.stringify({
          jobs: processReviewJobs(events, item, reader),
        })},
      });
    }
  };
  const completionResults = new Map<string, ContextMessageContribution>();
  const facts = indexJournal(events, modelViewEvents, runId, fixed, projectReply, segments);
  return {
    ...facts, resultHandles, messages, throughSequence, retained, pendingHostRebinds,
    pendingRunEvidence, pendingProcessUpdates, deliveredProcessResults, flushProcessUpdates,
    flushRunEvidence, completionResults, events, runId, includeReviewEvidence, callCodecs,
    resourceGuidance, fixed, reader, skills, segments,
  };
}
