import { setTimeout as delay } from 'node:timers/promises';
import type { AgentHostPort, AgentOperation, JsonObject, SessionEvent } from '@achbit/protocol';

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
      const receipt = await rpc('attempt.read', { ...address, taskId: operation.taskId, attemptId: operation.attemptId }, signal);
      const task = receipt.task;
      if (!task || typeof task !== 'object' || !('attempts' in task) || !Array.isArray(task.attempts)) return receipt;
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
      return { taskId: result.id, attemptId: attempt.id, review: attempt.review, ...(nextAttemptId ? {nextAttemptId,replyTo:nextAttemptId} : {}) };
    }
    case 'projectRetry': {
      const task = await rpc('task.retry', { ...address, taskId: operation.taskId, attemptId: operation.attemptId }, signal);
      const attempt = Array.isArray(task.attempts) ? task.attempts.at(-1) : null;
      if (!attempt || typeof attempt !== 'object' || Array.isArray(attempt) || typeof attempt.id !== 'string') throw new Error('project_attempt_receipt_invalid');
      return { taskId: task.id, attemptId: attempt.id, status: task.status, replyTo: attempt.id };
    }
    case 'projectAssign': {
      const recipient = operation.member !== undefined ? { member: operation.member } : { memberId: operation.memberId };
      const task = await rpc('task.create', { ...address, ...recipient, title: operation.task,
        ...(operation.requiredForAcceptance === undefined ? {} : {requiredForAcceptance:operation.requiredForAcceptance}),
        ...(operation.referenceIds?.length ? {referenceIds:operation.referenceIds} : {}),
        ...(operation.reviewerId ? {reviewerId:operation.reviewerId} : {}),
        ...(operation.failureReviewerId ? {failureReviewerId:operation.failureReviewerId} : {}), ...(operation.consult ? {consult:operation.consult} : {}), ...(operation.model ? {model:operation.model} : {}), ...(operation.effort ? {effort:operation.effort} : {}) }, signal);
      if (typeof task.id !== 'string' || !Array.isArray(task.attempts)) throw new Error('project_dispatch_receipt_invalid');
      const attempt = task.attempts.at(-1);
      if (!attempt || typeof attempt !== 'object' || Array.isArray(attempt) || typeof attempt.id !== 'string') throw new Error('project_attempt_receipt_invalid');
      return { taskId: task.id, attemptId: attempt.id, status: task.status, replyTo: task.id };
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

  async function page(wait: boolean, boundary?: number) {
    const context = await address();
    if (typeof context.projectId !== 'string' || !context.memberId) return;
    const target = { sessionId, runId, projectId: context.projectId };
    const response = wait ? await rpc('message.wait', { ...target, waitMs: 25000 }, signal)
      : await rpc('message.recv', target, signal);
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
      await receive({ sourceMemberId: item.from, deliveryId: item.deliveryId, messageId: item.messageId,
        ...(senderAwaitsProjectReply(item) ? { senderAwaitingReply: true } : {}),
        ...(typeof item.fromName === 'string' && item.fromName ? { sourceMemberName: item.fromName } : {}),
        text: item.text, ...(typeof item.type === 'string' ? { messageType: item.type } : {}),
        ...(ref ? { resultRef: { taskId: ref.taskId as string, attemptId: ref.attemptId as string } } : {}),
        ...(typeof item.outcome === 'string' ? { outcome: item.outcome } : {}),
        ...(typeof item.replyMessageId === 'string' ? { replyMessageId: item.replyMessageId } : {}),
        ...(Array.isArray(item.tags) && item.tags.every((tag: unknown): tag is string => typeof tag === 'string') ? { tags: item.tags } : {}),
        ...(typeof item.replyTo === 'string' ? { replyTo: item.replyTo } : {}) });
      await rpc('message.ack', { ...target, deliveryId: item.deliveryId }, signal);
    }
    return { through, more: response.deliveries.length >= 100 && last < through };
  }

  return {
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
