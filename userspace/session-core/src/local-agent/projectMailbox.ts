import { setTimeout as delay } from 'node:timers/promises';
import { isProjectDeliveryMode, type AgentHostPort, type AgentOperation, type JsonObject, type SessionEvent } from '@achbit/protocol';

type Rpc = NonNullable<AgentHostPort['collaboration']>;
type Mail = Extract<SessionEvent, { type: 'agent.message.received' }>['payload'];
export type ProjectOperation = Extract<AgentOperation, { action: 'projectPublish'|'projectCreateMember'|'projectConnectMembers'|'projectMembers'|'projectAssign'|'projectSend'|'projectWait'|'projectInspect'|'projectRetry'|'projectReview'|'projectRequestOpinion'|'projectConfigureModel'|'projectSetFailureReviewer' }>;

/** Directed business inputs the coordinator can act on while a different delivery is outstanding. */
export function actionableProjectMessage(kind: unknown, senderAwaitingReply = false): boolean {
  return typeof kind === 'string' && kind !== 'ready' && (senderAwaitingReply || !['answer', 'task.result', 'note', 'update'].includes(kind));
}

export interface ConfirmedProjectReply {
  callId: string;
  messageId: string;
  sourceSequence: number;
}

/** Message and attempt tickets name an exact reply. The Host resolves a logical task across retries. */
export function matchesProjectReply(message: Mail, replyTo: string): boolean {
  if (message.resultRef?.taskId === replyTo) return false;
  return message.replyTo === replyTo || message.resultRef?.attemptId === replyTo;
}

export function senderAwaitsProjectReply(delivery: JsonObject): boolean {
  const address = delivery.replyWith;
  return delivery.type !== 'question' && typeof delivery.messageId === 'string' && !!address
    && typeof address === 'object' && 'replyTo' in address && address.replyTo === delivery.messageId;
}

export async function projectContext(rpc: Rpc, sessionId: string, runId: string, planner: boolean, signal: AbortSignal) {
  const read = () => rpc('project.context', { sessionId, runId }, signal);
  let context = await read();
  if (planner && typeof context.projectId === 'string' && !context.memberId) {
    await rpc('coordinator.bind', { sessionId, runId, projectId: context.projectId }, signal);
    context = await read();
  }
  return context;
}

// Only automatic handoffs own a dependency. Direct assignments without a pipeline
// and independent messages return immediately, so their siblings can make progress.
export function managedProjectTicket(context: JsonObject, operation: ProjectOperation, result: JsonObject): string | undefined {
  if (operation.action === 'projectAssign' && result.classic && typeof result.classic === 'object'
    && !Array.isArray(result.classic) && result.replyTo === result.taskId && typeof result.replyTo === 'string') {
    const {stage, workerIds} = result.classic as JsonObject;
    if (stage === 'plan' || stage === 'execute' && Array.isArray(workerIds) && workerIds.length === 1) return result.replyTo;
  }
  if (operation.action === 'projectSend' && result.status === 'received') {
    if (operation.type === 'question' && (context.activeClassicStage === 'execute' || context.activeClassicStage === 'plan')
      && Array.isArray(result.deliveries) && result.deliveries.length === 1 && typeof result.messageId === 'string') return result.messageId;
    if (operation.type === 'answer' && operation.replyTo && typeof context.waitingClassicOrder === 'string') return context.waitingClassicOrder;
  }
  if (operation.action === 'projectReview' && operation.decision === 'revise' && result.nextAttemptId
      && result.replyTo === operation.taskId) return operation.taskId;
}

export async function runProjectOperation(rpc: Rpc, context: JsonObject, sessionId: string, runId: string,
  requestId: string, operation: ProjectOperation, signal: AbortSignal): Promise<JsonObject> {
  const receipt = await projectOperation(rpc, context, sessionId, runId, requestId, operation, signal);
  const ticket = managedProjectTicket(context, operation, receipt);
  if (!ticket) return receipt;
  try {
    const registered = await projectOperation(rpc, context, sessionId, runId, requestId + ':dependency',
      {action:'projectWait',replyTo:ticket},signal);
    if (registered.replyTo !== ticket || typeof registered.ready !== 'boolean') throw new Error('project_wait_receipt_invalid');
    return {...receipt, ...registered, managedDependency:true};
  } catch (error) {
    signal.throwIfAborted();
    // The first operation committed. Retrying it could duplicate an assignment.
    return {...receipt,replyTo:ticket,dependencyError:error instanceof Error ? error.message : String(error)};
  }
}

function orderAcceptance(receipt: JsonObject) {
  const state = receipt.orderAcceptance;
  if (!state || typeof state !== 'object' || !('status' in state)) return {};
  return { orderAcceptance: state.status === 'ready'
    ? { ...state, availableAction: { action: 'projectPublish', kind: 'acceptance' } }
    : state };
}

export async function projectOperation(rpc: Rpc, context: JsonObject, sessionId: string, runId: string,
  requestId: string, operation: ProjectOperation, signal: AbortSignal): Promise<JsonObject> {
  if (typeof context.projectId !== 'string' || !context.memberId) throw new Error('project_membership_required');
  const address = { sessionId, runId, projectId: context.projectId, requestId };
  switch (operation.action) {
    case 'projectPublish': {
      if (operation.kind !== 'acceptance') return {audience:'user',kind:'progress'};
      const receipt=await rpc('project.accept',address,signal);
      if (typeof receipt.requiredCount !== 'number' || !Number.isSafeInteger(receipt.requiredCount) || receipt.requiredCount < 0)
        throw new Error('project_acceptance_receipt_invalid');
      if (receipt.accepted === false && Array.isArray(receipt.pending)
          && (receipt.pending.length > 0 || receipt.requiredCount===0 && receipt.reason==='no_required_deliveries')) return receipt;
      if (receipt.accepted !== true || typeof receipt.acceptanceSequence !== 'number' || !Number.isSafeInteger(receipt.acceptanceSequence) || receipt.acceptanceSequence < 1)
        throw new Error('project_acceptance_receipt_invalid');
      return {...receipt,kind:'acceptance',audience:'user'};
    }
    case 'projectMembers': return context;
    case 'projectSetFailureReviewer': {
      const {action:_, ...settings}=operation;
      const result=await rpc('team.setFailureReviewer',{...address,...settings},signal);
      if (result.scopeSessionId!==(context.scopeSessionId ?? sessionId) || typeof result.reviewerId!=='string' || !result.reviewerId ||
          result.source!=='user' && result.source!=='coordinator' ||
          'reviewerId' in settings && result.source==='coordinator' && result.reviewerId!==settings.reviewerId)
        throw new Error('project_failure_reviewer_receipt_invalid');
      return result;
    }
    case 'projectConnectMembers': {
      if (context.allowCustomMembers !== true) throw new Error('project_custom_members_not_allowed');
      const result = await rpc('member.connectForSession', {...address, member:operation.member, peer:operation.peer}, signal);
      if (typeof result.memberId !== 'string' || !result.memberId || typeof result.peerId !== 'string' || !result.peerId || result.memberId === result.peerId)
        throw new Error('project_contact_receipt_invalid');
      return result;
    }
    case 'projectCreateMember': {
      if (context.allowCustomMembers !== true) throw new Error('project_custom_members_not_allowed');
      const {action:_, ...fields}=operation;
      const member=await rpc('member.createForSession', {...address,...fields}, signal);
      if (typeof member.id!=='string' || !member.id || member.name!==operation.name || (typeof member.registrationId!=='string' || !member.registrationId || operation.registrationId!==undefined && member.registrationId!==operation.registrationId))
        throw new Error('project_member_receipt_invalid');
      return member;
    }
    case 'projectInspect': {
      const result = await rpc('attempt.read', { ...address, taskId: operation.taskId, attemptId: operation.attemptId }, signal);
      const receipt: JsonObject = { ...result, ...orderAcceptance(result) };
      const task = receipt.task;
      if (!task || typeof task !== 'object' || !('attempts' in task) || !Array.isArray(task.attempts)) return receipt;
      if (receipt.directDelivery) {
        // The selected attempt carries the evidence. Keep the order identity and
        // current status without replaying every launch snapshot or the prompt.
        const {id, memberId, deliverTo, deliveryMode, status, requiredForAcceptance} = task as JsonObject;
        const {userRequest, ...inspection} = receipt;
        const source = (userRequest as JsonObject | undefined)?.source as JsonObject | undefined;
        return {...inspection, task:{id, memberId, deliverTo, status, requiredForAcceptance, ...(deliveryMode ? {deliveryMode} : {})},
          ...(source?.sessionId === sessionId && source.runId === runId ? {} : {userRequest})};
      }
      const attempts = task.attempts.map((attempt: unknown) => {
        if (!attempt || typeof attempt !== 'object' || !('result' in attempt)) return attempt;
        const {result: _result, ...summary} = attempt;
        return summary;
      });
      return {...receipt, task: {...task, attempts}};
    }
    case 'projectConfigureModel': {
      const { action: _, ...settings } = operation;
      const result = await rpc('member.configureModel', { ...address, ...settings }, signal);
      const record = (value: unknown): value is JsonObject => !!value && typeof value === 'object' && !Array.isArray(value);
      const {source, before, after} = result;
      if (typeof result.memberId !== 'string' || result.name !== settings.member && result.memberId !== settings.member ||
          result.actorId !== context.memberId || !record(source) || source.sessionId !== sessionId || source.runId !== runId ||
          typeof source.messageId !== 'string' || !record(before) || !record(after) || typeof before.revision !== 'number' ||
          !Number.isSafeInteger(before.revision) || after.revision !== before.revision + 1)
        throw new Error('project_model_receipt_invalid');
      return {memberId:result.memberId, name:result.name, source, before, after};
    }
    case 'projectRequestOpinion': {
      const { action: _, ...request } = operation;
      const task = await rpc('task.opinion', { ...address, ...request }, signal);
      const attempt = Array.isArray(task.attempts) ? task.attempts.at(-1) : null;
      const source = task.opinionFor;
      if (typeof task.id !== 'string' || !attempt || typeof attempt !== 'object' || Array.isArray(attempt) || typeof attempt.id !== 'string' ||
          !source || typeof source !== 'object' || Array.isArray(source) ||
          (operation.taskId ? !('taskId' in source && source.taskId === operation.taskId && 'attemptId' in source && source.attemptId === operation.attemptId)
            : !('sessionId' in source && source.sessionId === sessionId && 'runId' in source && source.runId === runId)) ||
          task.memberId !== operation.reviewerId) throw new Error('project_opinion_receipt_invalid');
      return { taskId: task.id, attemptId: attempt.id, reviewerId: task.memberId, status: task.status, replyTo: task.id };
    }
    case 'projectReview': {
      const { action: _, ...review } = operation;
      const result = await rpc('task.review', { ...address, ...review }, signal);
      const attempts=Array.isArray(result.attempts) ? result.attempts : [];
      const index=attempts.findIndex(item=>item && typeof item==='object' && !Array.isArray(item) && item.id===operation.attemptId);
      const attempt=attempts[index];
      if (result.id !== operation.taskId || !attempt || typeof attempt !== 'object' || Array.isArray(attempt) || attempt.id !== operation.attemptId ||
          !attempt.review || typeof attempt.review !== 'object' || Array.isArray(attempt.review) || attempt.review.decisionId !== operation.decisionId ||
          attempt.review.status !== (operation.decision === 'accept' ? 'accepted' : 'revisionRequested'))
        throw new Error('project_review_receipt_invalid');
      const next=attempts[index+1];
      const nextAttemptId=operation.decision==='revise' && next && typeof next==='object' && !Array.isArray(next) && next.revisionOf===attempt.id && typeof next.id==='string' ? next.id : undefined;
      // A task manager can request further work across multiple revisions.
      // The Host follows the current attempt when given the logical task ticket.
      const replyTo = result.classic ? result.id : nextAttemptId;
      return { taskId: result.id, attemptId: attempt.id, review: attempt.review, ...orderAcceptance(result),
        ...(nextAttemptId ? {nextAttemptId,replyTo} : {}) };
    }
    case 'projectRetry': {
      const task = await rpc('task.retry', { ...address, taskId: operation.taskId, attemptId: operation.attemptId }, signal);
      const attempt = Array.isArray(task.attempts) ? task.attempts.at(-1) : null;
      if (!attempt || typeof attempt !== 'object' || Array.isArray(attempt) || typeof attempt.id !== 'string') throw new Error('project_attempt_receipt_invalid');
      return { taskId: task.id, attemptId: attempt.id, status: task.status, replyTo: task.classic ? task.id : attempt.id };
    }
    case 'projectAssign': {
      const recipient = operation.member !== undefined ? { member: operation.member } : { memberId: operation.memberId };
      const task = await rpc('task.create', { ...address, ...recipient, title: operation.task,
        ...(operation.deliveryMode ? {deliveryMode:operation.deliveryMode} : {}),
        ...(operation.deliverTo ? {deliverTo:operation.deliverTo} : {}),
        ...(operation.classicWorkerIds ? {classicWorkerIds:operation.classicWorkerIds} : {}),
        ...(operation.requiredForAcceptance === undefined ? {} : {requiredForAcceptance:operation.requiredForAcceptance}),
        ...(operation.referenceIds?.length ? {referenceIds:operation.referenceIds} : {}),
        ...(operation.reviewerId ? {reviewerId:operation.reviewerId} : {}),
        ...(operation.failureReviewerId ? {failureReviewerId:operation.failureReviewerId} : {}), ...(operation.consult ? {consult:operation.consult} : {}), ...(operation.model ? {model:operation.model} : {}), ...(operation.effort ? {effort:operation.effort} : {}) }, signal);
      if (typeof task.id !== 'string' || !Array.isArray(task.attempts)) throw new Error('project_dispatch_receipt_invalid');
      const attempt = task.attempts.at(-1);
      if (!attempt || typeof attempt !== 'object' || Array.isArray(attempt) || typeof attempt.id !== 'string') throw new Error('project_attempt_receipt_invalid');
      const receipt = { taskId: task.id, attemptId: attempt.id, status: task.status, replyTo: task.id,
        ...(isProjectDeliveryMode(task.deliveryMode) ? {deliveryMode:task.deliveryMode} : {}),
        ...(operation.deliverTo && typeof task.deliverTo==='string' ? {deliverTo:task.deliverTo} : {}) };
      const classic = task.classic;
      if (classic === undefined) return receipt;
      if (!classic || typeof classic !== 'object' || !('stage' in classic) || (classic.stage !== 'plan' && classic.stage !== 'execute')
          || !('orderId' in classic) || classic.orderId !== task.id) throw new Error('project_dispatch_receipt_invalid');
      const automaticHandoff = classic.stage === 'plan'
        ? 'The Host manages projectWait on replyTo, starts execution and collects independent reports automatically. Do not assign those roles again.'
        : 'The Host collects reports. Use projectWait on replyTo only if the result is pending. The Host collects an independent report automatically. Do not assign the reviewer again.';
      return { ...receipt, classic, automaticHandoff };
    }
    case 'projectSend': {
      const { action: _, ...message } = operation;
      return rpc('message.send', { ...address, ...message }, signal);
    }
    case 'projectWait': return rpc('message.await', { ...address, replyTo: operation.replyTo }, signal);
  }
}

type Receiver = (payload: Mail) => Promise<void>;
export interface ProjectInbox {
  drain(): Promise<void>;
  listen(): Promise<void>;
  blockingQuestion?(): Promise<string | undefined>;
}

/** Scope each transport to the authenticated recipient. The same journal acceptor handles replay and live work. */
export function openProjectInbox(rpc: Rpc, sessionId: string, runId: string, planner: boolean,
  receive: Receiver, signal: AbortSignal): ProjectInbox {
  let lookup: Promise<JsonObject> | undefined;
  function address() {
    lookup ??= projectContext(rpc, sessionId, runId, planner, signal).catch(error => {
      lookup = undefined;
      throw error;
    });
    return lookup;
  }

  // A long poll and the turn-start read can return the same unacknowledged mail.
  // Track confirmations only for overlapping snapshots, including late responses.
  const snapshots = new Set<Set<string>>();
  const accepting = new Map<string, Promise<void>>();

  async function accept(target: JsonObject, mail: Mail & { deliveryId: string }) {
    const { deliveryId } = mail;
    while (accepting.has(deliveryId)) {
      try {
        return await accepting.get(deliveryId);
      } catch {
        // The owner reports its failure. An independent reader can still retry.
        signal.throwIfAborted();
      }
    }
    const receipt = receive(mail).then(async () => {
      signal.throwIfAborted();
      await rpc('message.ack', { ...target, deliveryId }, signal);
      for (const confirmed of snapshots) confirmed.add(deliveryId);
    });
    accepting.set(deliveryId, receipt);
    try {
      await receipt;
    } finally {
      accepting.delete(deliveryId);
    }
  }

  async function page(wait: boolean, boundary?: number) {
    const context = await address();
    if (typeof context.projectId !== 'string' || !context.memberId) return;
    const target = { sessionId, runId, projectId: context.projectId };
    const confirmed = new Set<string>();
    snapshots.add(confirmed);
    try {
      const response = wait ? await rpc('message.wait', { ...target, waitMs: 25000 }, signal)
        : await rpc('message.recv', target, signal);
      return await acceptPage(target, response, confirmed, context.inboxWake === true, boundary);
    } finally {
      snapshots.delete(confirmed);
    }
  }

  async function acceptPage(target: JsonObject, response: JsonObject, confirmed: Set<string>, inboxWake: boolean, boundary?: number) {
    if (!Array.isArray(response.deliveries) || typeof response.throughSequence !== 'number') throw new Error('project_inbox_invalid');
    const through = boundary ?? response.throughSequence;
    let last = 0;
    for (const item of response.deliveries) {
      if (!item || typeof item !== 'object' || Array.isArray(item) || typeof item.from !== 'string'
        || typeof item.sequence !== 'number' || item.sequence < last
        || typeof item.deliveryId !== 'string' || typeof item.messageId !== 'string' || typeof item.text !== 'string'
        || item.replyTo !== undefined && typeof item.replyTo !== 'string') throw new Error('project_delivery_invalid');
      last = item.sequence;
      if (last > through) break;
      const ref = item.resultRef;
      if (ref !== undefined && (!ref || typeof ref !== 'object' || Array.isArray(ref)
        || typeof ref.taskId !== 'string' || typeof ref.attemptId !== 'string')) throw new Error('project_result_reference_invalid');
      signal.throwIfAborted();
      if (confirmed.has(item.deliveryId)) continue;
      await accept(target, { sourceMemberId: item.from, deliveryId: item.deliveryId, messageId: item.messageId,
        ...(isProjectDeliveryMode(item.deliveryMode) ? { deliveryMode: item.deliveryMode } : {}),
        ...(typeof item.reviewStatus === 'string' ? { reviewStatus: item.reviewStatus } : {}),
        ...(inboxWake ? { inboxWake: true } : {}),
        ...(senderAwaitsProjectReply(item) ? { senderAwaitingReply: true } : {}),
        ...(typeof item.fromName === 'string' && item.fromName ? { sourceMemberName: item.fromName } : {}),
        text: item.text, ...(typeof item.type === 'string' ? { messageType: item.type } : {}),
        ...(ref ? { resultRef: { taskId: ref.taskId as string, attemptId: ref.attemptId as string } } : {}),
        ...(typeof item.outcome === 'string' ? { outcome: item.outcome } : {}),
        ...(typeof item.replyMessageId === 'string' ? { replyMessageId: item.replyMessageId } : {}),
        ...(Array.isArray(item.tags) && item.tags.every((tag: unknown): tag is string => typeof tag === 'string') ? { tags: item.tags } : {}),
        ...(typeof item.replyTo === 'string' ? { replyTo: item.replyTo } : {}) });
    }
    return { through, more: response.deliveries.length >= 100 && last < through };
  }

  return {
    async blockingQuestion() {
      if (!planner) return;
      // The cached address identifies this inbox. Dependencies change on each reply.
      const context = await rpc('project.context', {sessionId,runId}, signal);
      const question = context.blockingClassicQuestion;
      if (typeof question === 'string' && typeof context.waitingClassicOrder === 'string') return question;
    },
    async drain() {
      // Fix the high-water mark at turn start. New arrivals cannot postpone composition indefinitely.
      let result = await page(false);
      while (result?.more) result = await page(false, result.through);
    },
    async listen() {
      let retryMs = 250;
      while (!signal.aborted) {
        try {
          if (!await page(true)) return;
          retryMs = 250;
        } catch (error) {
          if (signal.aborted) return;
          process.stderr.write(`Project inbox ${sessionId}: ${error instanceof Error ? error.message : String(error)}\n`);
          await delay(retryMs, undefined, { signal }).catch(() => undefined);
          retryMs = Math.min(10000, retryMs * 2);
        }
      }
    },
  };
}
