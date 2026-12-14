import type { SessionProjection } from '@achbit/protocol';

/** Non-blocking questions stay in history until the Session requires user input. */
export function foregroundInteractions(projection: Pick<SessionProjection, 'run' | 'interactions'> | null) {
  const run = projection?.run;
  if (!projection || !run || !['running', 'waiting'].includes(run.status)) return [];
  const awaitingAnswers = run.status === 'waiting' && run.waitingReason === 'userInput';
  return projection.interactions.filter(item => item.runId === run.runId && item.status === 'pending'
    && (item.mode !== 'continue' || awaitingAnswers));
}

/** One UI selection controls both the composer and its matching transcript card. */
export function composerDecisionView(composer: Pick<SessionProjection, 'pendingApproval' | 'pendingPlan' | 'pendingInteraction'>
  & { conversationKey: string }, selectedTextDecision?: string | null) {
  const concurrentDecisionKey = composer.pendingApproval && (composer.pendingPlan || composer.pendingInteraction)
    ? JSON.stringify([composer.conversationKey, composer.pendingApproval.approvalId,
      composer.pendingPlan?.planId, composer.pendingPlan?.revision])
    : null;
  const approval = composer.pendingApproval;
  const messageViewKey = approval ? JSON.stringify(['message', composer.conversationKey, approval.runId, approval.callId, approval.approvalId]) : null;
  const showMessage = messageViewKey !== null && selectedTextDecision === messageViewKey;
  const showApproval = Boolean(approval && !showMessage && (!concurrentDecisionKey || selectedTextDecision !== concurrentDecisionKey));
  const foregroundInteractionId = !showMessage && !showApproval && !composer.pendingPlan
    ? composer.pendingInteraction?.interactionId ?? null : null;
  const stacked = !composer.pendingPlan && Boolean(approval || composer.pendingInteraction);
  return { stacked, concurrentDecisionKey, messageViewKey, showMessage, showApproval, foregroundInteractionId };
}

/** A run-level wait may belong to another call. Only this approval's handoff changes its owner. */
export function awaitsApprovalReviewer(approval: SessionProjection['pendingApproval']): boolean {
  return approval?.preview.approvalReviewer === 'agent' && approval.preview.review?.decision !== 'ask';
}

/** Automatic review remains a process fact, not a foreground user decision. */
export function isAutomaticApproval(approval: SessionProjection['pendingApproval'], run: SessionProjection['run'] | undefined): boolean {
  return awaitsApprovalReviewer(approval) && (run?.status === 'running' || run?.status === 'waiting');
}
export function isAutomaticPlanReview(plan: SessionProjection['pendingPlan'], permissions: SessionProjection['effectivePermissions'] | undefined): boolean {
  return plan?.review?.status === 'reviewing' && permissions?.['agent.permissions.workspaceMutation'] === 'review';
}
export function foregroundApproval(approval: SessionProjection['pendingApproval'], run: SessionProjection['run'] | undefined) {
  return isAutomaticApproval(approval, run) ? null : approval;
}
export type ApprovalIdentity = Pick<NonNullable<SessionProjection['pendingApproval']>, 'runId' | 'callId' | 'approvalId'>;

/** Keep the Session's order for presentation; a named action never falls back to another call. */
export function selectPendingApproval(projection: Pick<SessionProjection, 'run' | 'pendingApprovals' | 'pendingApproval'> | null, target?: ApprovalIdentity, humanOnly = true) {
  const run = projection?.run;
  if (!projection || !run || (run.status !== 'running' && run.status !== 'waiting')) return null;
  const pending = projection.pendingApprovals ?? (projection.pendingApproval ? [projection.pendingApproval] : []);
  return pending.find(item => item.runId === run.runId && (!humanOnly || foregroundApproval(item, run))
    && (!target || (item.runId === target.runId && item.callId === target.callId && item.approvalId === target.approvalId))) ?? null;
}
export function foregroundPlan(plan: SessionProjection['pendingPlan'], permissions: SessionProjection['effectivePermissions'] | undefined) {
  return isAutomaticPlanReview(plan, permissions) ? null : plan;
}
