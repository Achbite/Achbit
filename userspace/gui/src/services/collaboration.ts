import type { CollaborationAttemptCommunication, ExternalMemberAccountTarget, CollaborationFileApproval, MemberRetirementPolicy, MemberRetirementReceipt, CollaborationBusDetail, CollaborationBusFilter, ExternalAccountAction, ExternalAccountReceipt, RegistrationRemovalReceipt, CollaborationAttempt, CollaborationAttemptActivity, CollaborationToolPart, CollaborationEvent, CollaborationMember, CollaborationMemberHistory, CollaborationMemberHistoryCursor, CollaborationRegistration,
  CollaborationVendorInput, CollaborationReviewRoute, CollaborationRule, CollaborationSnapshot, CollaborationTask, CollaborationTemplate, CollaborationUserCommand, CollaborationEventsPage } from '@achbit/protocol';
import { getKernelApiBase } from './hostTarget';
import { request } from './localAgentApi';

export type AttemptIdentity = { projectId: string; taskId: string; attemptId: string } &
  ({ scopeSessionId: string; memberId: string } | { scopeSessionId?: never; memberId?: never });
export type MemberHistoryOptions = {before?: CollaborationMemberHistoryCursor; focusTaskId?: string; ifRevision?: string};
export type MemberHistoryTarget = { projectId: string; scopeSessionId: string; memberId: string };

function call<T>(command: CollaborationUserCommand, signal?: AbortSignal): Promise<T> {
  return request<T>(getKernelApiBase() + '/conversation/collaboration', {
    method: 'POST', body: JSON.stringify(command), signal,
  });
}

export const collaboration = {
  answerVendorInput: (projectId: string, question: CollaborationVendorInput, response: string) => {
    const {scopeSessionId,memberId,taskId,attemptId,interactionId,vendorSessionId,vendorTurnId,vendorRequestId} = question;
    return call<CollaborationVendorInput>({action:'vendor.input.respond',projectId,scopeSessionId,memberId,taskId,attemptId,
      interactionId,vendorSessionId,vendorTurnId,vendorRequestId,response,requestId:crypto.randomUUID()});
  },
  setFailureReviewer: (projectId:string, scopeSessionId:string, reviewerId:string|null) =>
    call({action:'team.setFailureReviewer',projectId,scopeSessionId,reviewerId,requestId:crypto.randomUUID()}),
  setClassic: (projectId: string, scopeSessionId: string, requestId: string, choices: {
    enabled: boolean; plannerId?: string; workerIds?: string[]; reviewerId?: string; templateId?: string; templateRevision?: number;
    bindings?: import('@achbit/protocol').RoleBinding[];
    roleModels?: import('@achbit/protocol').ClassicRoleModels;
  }) => call({ action:'team.setClassic', projectId, scopeSessionId, requestId, ...choices }),
  setCustomizationPolicy: (projectId: string, scopeSessionId: string, enabled: boolean) =>
    call({action:'team.setCustomizationPolicy', projectId, scopeSessionId, enabled, requestId:crypto.randomUUID()}),
  async busPage(projectId: string, scopeSessionId: string, filters: CollaborationBusFilter | undefined, signal: AbortSignal, beforeSequence?: number) {
    const page = filters === undefined
      ? await collaboration.events(projectId, 0, signal, 0, scopeSessionId, beforeSequence)
      : await call<CollaborationEventsPage>({
        action:'bus.query', projectId, scopeSessionId, ...filters, beforeSequence, limit:80,
      }, signal);
    if (typeof page.hasEarlierEvents !== 'boolean' || !Array.isArray(page.events) || page.events.some(e => e.scopeSessionId !== scopeSessionId ||
        !Number.isSafeInteger(e.sequence) || (beforeSequence !== undefined && e.sequence >= beforeSequence)))
      throw new Error('collaboration_bus_scope_mismatch');
    return page;
  },
  async busDetail(projectId: string, scopeSessionId: string, target: {sequence:number} | {messageId:string} | {eventRef:string}, signal: AbortSignal) {
    const detail = await call<CollaborationBusDetail>({action:'bus.detail', projectId, scopeSessionId, ...target},signal);
    if (detail.event.scopeSessionId !== scopeSessionId || ('sequence' in target ? detail.event.sequence !== target.sequence :
        'eventRef' in target ? detail.event.eventRef !== target.eventRef : detail.event.messageId !== target.messageId) || !Array.isArray(detail.deliveries)) throw new Error('collaboration_bus_detail_mismatch');
    return detail;
  },
  activateTeam: (projectId: string, scopeSessionId: string, signal: AbortSignal) => call({ action: 'team.activate', projectId, scopeSessionId }, signal),
  templates: (signal?: AbortSignal) => call<{ templates: CollaborationTemplate[] }>({ action: 'template.list' }, signal),
  deleteTemplate: (template:CollaborationTemplate, requestId:string) =>
    call({action:'template.delete', templateId:template.id, expectedRevision:template.revision, requestId}),
  saveTemplate: (entity: CollaborationTemplate) => call<CollaborationTemplate>({ action: 'template.save', entity, expectedRevision: entity.revision }),
  applyTemplate: (projectId: string, templateId: string, templateRevision: number, requestId: string, managerId?: string, scopeSessionId?: string, rememberAsDefault?:boolean,
    bindings?:import('@achbit/protocol').RoleBinding[]) =>
    call({ action: 'template.apply', projectId, templateId, templateRevision, requestId, managerId, scopeSessionId, rememberAsDefault, bindings }),
  registrations: (signal?: AbortSignal) => call<{ registrations: CollaborationRegistration[] }>({ action: 'registry.list' }, signal),
  saveRegistration: (entity: CollaborationRegistration) => call<CollaborationRegistration>({ action: 'registry.save', entity, expectedRevision: entity.revision }),
  account: async (id:string, action:ExternalAccountAction, signal:AbortSignal, attemptId?:string, target?:ExternalMemberAccountTarget,
    logoutTarget?:ExternalAccountReceipt['logoutTarget']) => {
    const query={action:`registry.account.${action}` as const,id,attemptId,logoutTarget,locale:navigator.language,
      timezoneOffsetSeconds:-new Date().getTimezoneOffset()*60};
    const receipt=await call<ExternalAccountReceipt>(target ? {...query,...target} : query,signal);
    if (receipt.registrationId!==id || (target
      ? receipt.accountScope!=='member' || receipt.scopeSessionId!==target.scopeSessionId || receipt.memberId!==target.memberId
      : receipt.accountScope==='member')) throw new Error('collaboration_account_identity_mismatch');
    return receipt;
  },
  probe: (id: string) => call<Record<string, unknown>>({ action: 'registry.probe', id }),
  previewRemoval: (entry: CollaborationRegistration, signal: AbortSignal) => call<RegistrationRemovalReceipt>({
    action: 'registry.remove.preview', id: entry.id, expectedRevision: entry.revision, instanceId: entry.instanceId ?? 'legacy',
  }, signal),
  removeRegistration: (entry: CollaborationRegistration, instanceId: string) => call<RegistrationRemovalReceipt>({
    action: 'registry.remove', id: entry.id, expectedRevision: entry.revision, instanceId,
  }),
  saveMember: (projectId: string, entity: CollaborationMember, adoptRegistration = false, scopeSessionId?: string, rememberAsDefault?: boolean,
    reciprocalContacts?: Array<{id:string;revision:number}>) =>
    call({ action: 'member.save', projectId, entity, expectedRevision: entity.revision, adoptRegistration, scopeSessionId, rememberAsDefault, reciprocalContacts }),
  retireMember: (projectId:string, scopeSessionId:string, member:CollaborationMember, policy:MemberRetirementPolicy, requestId:string, replacementMemberId?:string, rememberAsDefault=false) =>
    call<MemberRetirementReceipt>({action:'member.retire', projectId,scopeSessionId,memberId:member.id,expectedRevision:member.revision,requestId,policy,replacementMemberId,rememberAsDefault}),
  decideEvidence: (projectId: string, approvalId: string, decision: 'allow' | 'deny', scopeSessionId?:string) =>
    call<{ status: string }>({ action: 'evidence.decide', projectId, scopeSessionId, approvalId, decision }),
  saveReviewRoute: (projectId: string, {revision, ...entity}: CollaborationReviewRoute, scopeSessionId?: string, rememberAsDefault?: boolean) =>
    call({ action: 'reviewRoute.save', projectId, expectedRevision: revision, entity, scopeSessionId, rememberAsDefault }),
  saveRule: (projectId: string, entity: CollaborationRule, scopeSessionId?: string, rememberAsDefault?: boolean) =>
    call({ action: 'rule.save', projectId, scopeSessionId, entity, expectedRevision: entity.revision, rememberAsDefault }),
  previewRule: (projectId: string, ruleId: string, scopeSessionId?:string) =>
    call<{ eligible: boolean; targetId: string; reason: string }>({ action: 'rule.preview', projectId, scopeSessionId, ruleId }),
  changeTask: (action: 'retry' | 'cancel', projectId: string, taskId: string, requestId: string, scopeSessionId?:string, attemptId?:string) =>
    call({ action: action === 'retry' ? 'task.retry' : 'task.cancel', projectId, scopeSessionId, taskId, attemptId, requestId }),
  dispatch: (projectId: string, memberId: string, title: string, dependsOn: string[], requestId: string, scopeSessionId?: string, deliverTo?:string) =>
    call({ action: 'task.create', projectId, memberId, title, dependsOn, requestId, scopeSessionId, deliverTo }),
  memberHistory: (target: MemberHistoryTarget, signal: AbortSignal, options: MemberHistoryOptions = {}) =>
    call<CollaborationMemberHistory>({ action: 'member.history', ...target, ...options, limit:20 }, signal),
  snapshot: (projectId: string, signal?: AbortSignal, scopeSessionId?: string, afterRevision?: string) =>
    call<CollaborationSnapshot>({ action: 'project.snapshot', projectId, scopeSessionId, afterRevision, waitMs: afterRevision ? 25000 : 0 }, signal),
  events: (projectId: string, afterSequence: number, signal?: AbortSignal, waitMs = 25000, scopeSessionId?: string, beforeSequence?: number) =>
    call<CollaborationEventsPage>({ action: 'events.read', projectId, afterSequence, waitMs, scopeSessionId, beforeSequence }, signal),
  issuePairing: (target: AttemptIdentity & { memberId: string }) =>
    call<{ code: string; pairingId: string; expiresAt: number; address: string; routingProjectId?:string; projectId?:string }>({ action: 'pairing.issue', ...target }),
  revokePairing: (projectId: string, pairingId: string, scopeSessionId?:string) => call({ action: 'pairing.revoke', projectId, scopeSessionId, pairingId }),
  review: (target: AttemptIdentity, decisionId: string, decision: 'accept' | 'revise', note: string, requestId: string) =>
    call({ action: 'task.review', ...target, decisionId, decision, note, requestId }),
  attempt: (target: AttemptIdentity, signal?: AbortSignal, afterActivityCursor?: string, beforeActivitySequence?: number, beforeCommunicationSequence?: number) =>
    call<{ task: CollaborationTask; attempt: CollaborationAttempt; vendorInputs?: CollaborationVendorInput[]; fileApprovals?: CollaborationFileApproval[]; communications?: CollaborationAttemptCommunication[]; nextBeforeCommunicationSequence?: number | null; activity?: CollaborationAttemptActivity[]; hostActivity?: CollaborationAttemptActivity[]; activityCursor?: string; nextBeforeActivitySequence?: number | null }>({
      action: 'attempt.read', ...target, ...(afterActivityCursor ? {afterActivityCursor, waitMs:25000} : {}), beforeActivitySequence, beforeCommunicationSequence,
    }, signal),
};

type FileDecision = Extract<CollaborationUserCommand, {action:'file.decide'}>;

export async function decideFileApproval(command:FileDecision) {
  const record = await call<CollaborationFileApproval>(command);
  if (record.approvalId !== command.approvalId || record.taskId !== command.taskId ||
      record.memberId !== command.memberId || record.attemptId !== command.attemptId) {
    throw new Error('collaboration_file_approval_identity_mismatch');
  }
  return record;
}

/** One snapshot owns membership, work and receipts at the same durable project cursor. */
export async function watchProject(projectId: string, signal: AbortSignal, publish: (snapshot: CollaborationSnapshot) => void, scopeSessionId?: string, initializeTeam?: () => boolean) {
  if (scopeSessionId) {
    let revision: string | undefined;
    while (!signal.aborted) {
      const view = await collaboration.snapshot(projectId, signal, scopeSessionId, revision);
      if (signal.aborted) return;
      if (view.projectId !== projectId || view.scopeSessionId !== scopeSessionId || !view.snapshotRevision)
        throw new Error('collaboration_session_view_mismatch');
      if (!view.members.length && initializeTeam?.()) {
        initializeTeam = undefined;
        await collaboration.activateTeam(projectId, scopeSessionId, signal);
        continue;
      }
      if (view.snapshotRevision !== revision) publish(view);
      revision = view.snapshotRevision;
    }
    return;
  }
  let snapshot = await collaboration.snapshot(projectId, signal);
  while (!signal.aborted) {
    if (snapshot.projectId !== projectId) throw new Error('collaboration_project_mismatch');
    publish(snapshot);
    for (;;) {
      if (signal.aborted) return;
      const next = await collaboration.events(projectId, snapshot.throughSequence, signal);
      if (signal.aborted) return;
      if (next.events.some(event => event.sequence > snapshot.throughSequence)) break;
    }
    snapshot = await collaboration.snapshot(projectId, signal);
  }
}

export type AttemptToolTarget = Pick<CollaborationToolPart, 'projectId' | 'scopeSessionId' | 'memberId' | 'taskId' | 'attemptId' | 'itemId'>;
export type RequestTarget=Pick<AttemptToolTarget,'projectId'|'scopeSessionId'|'memberId'|'taskId'|'attemptId'>;
export type MemberRequest={id:string;sequence:number;purpose:string;outcome:string;model?:string;profileId?:string;apiSurface?:string;inputCount?:number;toolCallIds:string[];errorCode?:string;errorMessage?:string};
export type RequestMessage={index:number;role:string;label:string;source:string;contributionId:string;blocks:Array<{kind:string;callId?:string;resultForCallId?:string;providerCallId?:string}>;filesystemReferences:Array<{itemId:string;label:string}>};
type RequestReply=RequestTarget & {sessionId:string;runId:string};
export type RequestList=RequestReply & {requests:MemberRequest[];nextBefore:number|null};
export type RequestDetail=RequestReply & {request:MemberRequest;messages:RequestMessage[];partitions:Array<{kind:string;count:number}>;nextMessageOffset:number|null};
export type RequestInput=RequestReply & {request:MemberRequest;messageIndex:number;available:boolean;text:string;nextOffset:number|null};
type MemberRequestQuery=Extract<CollaborationUserCommand,{action:'attempt.requests.list'|'attempt.request.read'}>;
export async function readMemberRequest<T extends RequestList|RequestDetail|RequestInput>(command:MemberRequestQuery,signal:AbortSignal):Promise<T>{
  const result=await call<T>(command,signal);
  for(const field of ['projectId','scopeSessionId','memberId','taskId','attemptId'] as const){
    if(result[field]!==command[field])throw Error('collaboration_request_identity_mismatch');
  }
  if(command.action==='attempt.request.read' && (!('request' in result) || result.request.id!==command.providerRequestId
      || (command.messageIndex!==undefined && (!('messageIndex' in result) || result.messageIndex!==command.messageIndex)))){
    throw Error('collaboration_request_identity_mismatch');
  }
  return result;
}
export type ToolContentPart = CollaborationToolPart['part'];

export async function readAttemptTool(target: AttemptToolTarget, part: ToolContentPart, offset: number, signal: AbortSignal) {
  const page = await call<CollaborationToolPart>(
    { action: 'attempt.tool.read', ...target, part, offset }, signal);
  if (page.projectId !== target.projectId || page.scopeSessionId !== target.scopeSessionId || page.memberId !== target.memberId
      || page.taskId !== target.taskId || page.attemptId !== target.attemptId || page.itemId !== target.itemId || page.part !== part
      || typeof page.available !== 'boolean' || typeof page.text !== 'string'
      || (!page.available && (page.text !== '' || page.nextOffset !== null))
      || (page.nextOffset !== null && (!Number.isSafeInteger(page.nextOffset) || page.nextOffset <= offset))) {
    throw new Error('collaboration_tool_content_mismatch');
  }
  return page;
}

export async function readProjectAttempt(target: AttemptIdentity, signal: AbortSignal, afterActivityCursor?: string, beforeActivitySequence?: number, beforeCommunicationSequence?: number) {
  const receipt = await collaboration.attempt(target, signal, afterActivityCursor, beforeActivitySequence, beforeCommunicationSequence);
  if (receipt.task.id !== target.taskId || receipt.attempt.id !== target.attemptId
    || target.memberId && receipt.task.memberId !== target.memberId
    || receipt.vendorInputs?.some(row => row.memberId !== target.memberId || row.scopeSessionId !== target.scopeSessionId || row.taskId !== target.taskId || row.attemptId !== target.attemptId)
    || receipt.fileApprovals?.some(row => row.memberId !== receipt.task.memberId || row.taskId !== target.taskId || row.attemptId !== target.attemptId)) {
    throw new Error('collaboration_attempt_mismatch');
  }
  return receipt;
}

export async function readMemberHistory(target: MemberHistoryTarget, signal: AbortSignal, options?: MemberHistoryOptions) {
  const receipt = await collaboration.memberHistory(target, signal, options);
  if (receipt.sessionId !== target.scopeSessionId || receipt.projectId !== target.projectId || receipt.member.id !== target.memberId
    || receipt.tasks.some(task => task.memberId !== target.memberId)
    || receipt.focusedTask && (receipt.focusedTask.memberId !== target.memberId || receipt.focusedTask.id !== options?.focusTaskId)
    || receipt.unchanged && (!receipt.revision || receipt.revision !== options?.ifRevision || receipt.tasks.length)) throw new Error('collaboration_member_history_mismatch');
  return receipt;
}

export function isAttemptActive(status: CollaborationAttempt['status']) {
  return status === 'queued' || status === 'running' || status === 'waiting';
}

/** The Host returns attempts in creation order. A resumed task keeps the old waiting record. */
export function activeTaskAttempt(task: Partial<Pick<CollaborationTask, 'attempts' | 'status'>>, legacyAttempt?: CollaborationAttempt) {
  if (task.status && !isAttemptActive(task.status)) return undefined;
  const latest = task.attempts ? task.attempts.at(-1) : legacyAttempt;
  return latest && isAttemptActive(latest.status) ? latest : undefined;
}

/** Wait only for ongoing work. A terminal receipt can still be refreshed when its review changes. */
export function projectAttemptReader(target: AttemptIdentity, signal: AbortSignal,
  publish: (receipt: Awaited<ReturnType<typeof readProjectAttempt>>) => void, fail: (error: unknown) => void, follow = true) {
  let busy = false;
  let requested = false;
  return async function refresh() {
    requested = true;
    if (busy) return;
    busy = true;
    let cursor: string | undefined;
    try {
      while ((requested || cursor) && !signal.aborted) {
        requested = false;
        try {
          const receipt = await readProjectAttempt(target, signal, cursor);
          if (signal.aborted) return;
          if (!cursor || receipt.activityCursor !== cursor) publish(receipt);
          const current = activeTaskAttempt(receipt.task, receipt.attempt);
          cursor = follow && current?.id === target.attemptId && isAttemptActive(receipt.attempt.status) ? receipt.activityCursor : undefined;
        } catch (error) {
          if (!signal.aborted) fail(error);
          return;
        }
      }
    } finally { busy = false; }
  };
}

/** The summary has a bounded tail. Read archived pages up to the exact displayed boundary. */
export async function readEarlierEvents(projectId: string, before: number, signal: AbortSignal) {
  const rows: CollaborationEvent[] = [];
  let cursor = Math.max(0, before - 257);
  while (cursor < before - 1 && !signal.aborted) {
    const page = await collaboration.events(projectId, cursor, signal, 0);
    if (!page.events.length || page.throughSequence <= cursor) throw new Error('collaboration_event_history_incomplete');
    rows.push(...page.events.filter(event => event.sequence > cursor && event.sequence < before));
    cursor = page.throughSequence;
  }
  return rows;
}
