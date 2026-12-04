import type { ExternalAccountAction, ExternalAccountReceipt, RegistrationRemovalReceipt, CollaborationAttempt, CollaborationAttemptActivity, CollaborationToolPart, CollaborationEvent, CollaborationMember, CollaborationMemberHistory, CollaborationRegistration,
  CollaborationReviewRoute, CollaborationRule, CollaborationSnapshot, CollaborationTask, CollaborationTemplate, CollaborationUserCommand, CollaborationEventsPage } from '@achbit/protocol';
import { getKernelApiBase } from './hostTarget';
import { request } from './localAgentApi';

export type AttemptIdentity = { projectId: string; taskId: string; attemptId: string } &
  ({ scopeSessionId: string; memberId: string } | { scopeSessionId?: never; memberId?: never });
export type MemberHistoryTarget = { projectId: string; scopeSessionId: string; memberId: string };

function call<T>(command: CollaborationUserCommand, signal?: AbortSignal): Promise<T> {
  return request<T>(getKernelApiBase() + '/conversation/collaboration', {
    method: 'POST', body: JSON.stringify(command), signal,
  });
}

export const collaboration = {
  activateTeam: (projectId: string, scopeSessionId: string, signal: AbortSignal) => call({ action: 'team.activate', projectId, scopeSessionId }, signal),
  templates: (signal?: AbortSignal) => call<{ templates: CollaborationTemplate[] }>({ action: 'template.list' }, signal),
  saveTemplate: (entity: CollaborationTemplate) => call({ action: 'template.save', entity, expectedRevision: entity.revision }),
  applyTemplate: (projectId: string, templateId: string, templateRevision: number, requestId: string, managerId?: string, scopeSessionId?: string) =>
    call({ action: 'template.apply', projectId, templateId, templateRevision, requestId, managerId, scopeSessionId }),
  registrations: (signal?: AbortSignal) => call<{ registrations: CollaborationRegistration[] }>({ action: 'registry.list' }, signal),
  saveRegistration: (entity: CollaborationRegistration) => call<CollaborationRegistration>({ action: 'registry.save', entity, expectedRevision: entity.revision }),
  account: (id: string, action: ExternalAccountAction, signal: AbortSignal, attemptId?: string) =>
    call<ExternalAccountReceipt>({ action: `registry.account.${action}`, id, attemptId,
      locale: navigator.language, timezoneOffsetSeconds: -new Date().getTimezoneOffset() * 60 }, signal),
  probe: (id: string) => call<Record<string, unknown>>({ action: 'registry.probe', id }),
  previewRemoval: (entry: CollaborationRegistration, signal: AbortSignal) => call<RegistrationRemovalReceipt>({
    action: 'registry.remove.preview', id: entry.id, expectedRevision: entry.revision, instanceId: entry.instanceId ?? 'legacy',
  }, signal),
  removeRegistration: (entry: CollaborationRegistration, instanceId: string) => call<RegistrationRemovalReceipt>({
    action: 'registry.remove', id: entry.id, expectedRevision: entry.revision, instanceId,
  }),
  saveMember: (projectId: string, entity: CollaborationMember, adoptRegistration = false, scopeSessionId?: string) =>
    call({ action: 'member.save', projectId, entity, expectedRevision: entity.revision, adoptRegistration, scopeSessionId }),
  decideEvidence: (projectId: string, approvalId: string, decision: 'allow' | 'deny') =>
    call<{ status: string }>({ action: 'evidence.decide', projectId, approvalId, decision }),
  saveReviewRoute: (projectId: string, {revision, ...entity}: CollaborationReviewRoute, scopeSessionId?: string) =>
    call({ action: 'reviewRoute.save', projectId, expectedRevision: revision, entity, scopeSessionId }),
  saveRule: (projectId: string, entity: CollaborationRule, scopeSessionId?: string) =>
    call({ action: 'rule.save', projectId, scopeSessionId, entity, expectedRevision: entity.revision }),
  previewRule: (projectId: string, ruleId: string) =>
    call<{ eligible: boolean; targetId: string; reason: string }>({ action: 'rule.preview', projectId, ruleId }),
  changeTask: (action: 'retry' | 'cancel', projectId: string, taskId: string, requestId: string) =>
    call({ action: action === 'retry' ? 'task.retry' : 'task.cancel', projectId, taskId, requestId }),
  dispatch: (projectId: string, memberId: string, title: string, dependsOn: string[], requestId: string, scopeSessionId?: string) =>
    call({ action: 'task.create', projectId, memberId, title, dependsOn, requestId, scopeSessionId }),
  memberHistory: (target: MemberHistoryTarget, signal: AbortSignal) =>
    call<CollaborationMemberHistory>({ action: 'member.history', ...target }, signal),
  snapshot: (projectId: string, signal?: AbortSignal, scopeSessionId?: string, afterRevision?: string) =>
    call<CollaborationSnapshot>({ action: 'project.snapshot', projectId, scopeSessionId, afterRevision, waitMs: afterRevision ? 25000 : 0 }, signal),
  events: (projectId: string, afterSequence: number, signal?: AbortSignal, waitMs = 25000, scopeSessionId?: string, beforeSequence?: number) =>
    call<CollaborationEventsPage>({ action: 'events.read', projectId, afterSequence, waitMs, scopeSessionId, beforeSequence }, signal),
  issuePairing: (target: AttemptIdentity, memberId: string) =>
    call<{ code: string; pairingId: string; expiresAt: number; address: string }>({ action: 'pairing.issue', ...target, memberId }),
  revokePairing: (projectId: string, pairingId: string) => call({ action: 'pairing.revoke', projectId, pairingId }),
  review: (target: AttemptIdentity, decisionId: string, decision: 'accept' | 'revise', note: string, requestId: string) =>
    call({ action: 'task.review', ...target, decisionId, decision, note, requestId }),
  attempt: (target: AttemptIdentity, signal?: AbortSignal, afterActivityCursor?: string, beforeActivitySequence?: number) =>
    call<{ task: CollaborationTask; attempt: CollaborationAttempt; activity?: CollaborationAttemptActivity[]; activityCursor?: string; nextBeforeActivitySequence?: number | null }>({
      action: 'attempt.read', ...target, ...(afterActivityCursor ? {afterActivityCursor, waitMs:25000} : {}), beforeActivitySequence,
    }, signal),
};

/** One snapshot owns membership, work and receipts at the same durable project cursor. */
export async function watchProject(projectId: string, signal: AbortSignal, publish: (snapshot: CollaborationSnapshot) => void, scopeSessionId?: string, initializeTeam = false) {
  if (scopeSessionId) {
    let revision: string | undefined;
    while (!signal.aborted) {
      const view = await collaboration.snapshot(projectId, signal, scopeSessionId, revision);
      if (signal.aborted) return;
      if (view.projectId !== projectId || view.scopeSessionId !== scopeSessionId || !view.snapshotRevision)
        throw new Error('collaboration_session_view_mismatch');
      if (initializeTeam && !view.members.length) {
        initializeTeam = false;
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

export async function readProjectAttempt(target: AttemptIdentity, signal: AbortSignal, afterActivityCursor?: string, beforeActivitySequence?: number) {
  const receipt = await collaboration.attempt(target, signal, afterActivityCursor, beforeActivitySequence);
  if (receipt.task.id !== target.taskId || receipt.attempt.id !== target.attemptId
    || target.memberId && receipt.task.memberId !== target.memberId) {
    throw new Error('collaboration_attempt_mismatch');
  }
  return receipt;
}

export async function readMemberHistory(target: MemberHistoryTarget, signal: AbortSignal) {
  const receipt = await collaboration.memberHistory(target, signal);
  if (receipt.sessionId !== target.scopeSessionId || receipt.projectId !== target.projectId || receipt.member.id !== target.memberId
    || receipt.tasks.some(task => task.memberId !== target.memberId)) throw new Error('collaboration_member_history_mismatch');
  return receipt;
}

export function isAttemptActive(status: CollaborationAttempt['status']) {
  return status === 'queued' || status === 'running' || status === 'waiting';
}

/** Wait only for ongoing work. A terminal receipt can still be refreshed when its review changes. */
export function projectAttemptReader(target: AttemptIdentity, signal: AbortSignal,
  publish: (receipt: Awaited<ReturnType<typeof readProjectAttempt>>) => void, fail: (error: unknown) => void) {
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
          cursor = isAttemptActive(receipt.attempt.status) ? receipt.activityCursor : undefined;
        } catch (error) {
          if (!signal.aborted) fail(error);
          return;
        }
      }
    } finally { busy = false; }
  };
}

/** The summary has a bounded tail. Read archived pages up to the exact displayed boundary. */
export async function readEarlierEvents(projectId: string, before: number, signal: AbortSignal, scopeSessionId?: string) {
  if (scopeSessionId) {
    return (await collaboration.events(projectId, 0, signal, 0, scopeSessionId, before)).events;
  }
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
