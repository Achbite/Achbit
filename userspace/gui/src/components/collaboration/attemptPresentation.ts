import type { CollaborationAttempt, CollaborationSnapshot, CollaborationTask } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import type { ProjectAttemptAnchor, ProjectAttemptTarget } from '../local-agent/readerState';
import { projectAttention, taskHeading } from './projectView';

const systemAssignments = {
  execute: ['collaboration.attemptPresentation.carryOutThePlan', 'collaboration.attemptPresentation.submitWork'],
  review: ['collaboration.attemptPresentation.checkTheDelivery', 'collaboration.attemptPresentation.verifyAgainstPlan'],
  investigation: ['collaboration.attemptPresentation.investigateFailure', 'collaboration.attemptPresentation.diagnoseCause'],
  deliveryReview: ['collaboration.attemptPresentation.reviewADelivery', 'collaboration.attemptPresentation.verifyAgainstRequest'],
  inbox: ['collaboration.attemptPresentation.respondToMemberMessages', 'collaboration.attemptPresentation.respondToInbox'],
  opinion: ['collaboration.attemptPresentation.independentReview', 'collaboration.attemptPresentation.examineWork'],
  messageReview: ['collaboration.attemptPresentation.reviewAMessage', 'collaboration.attemptPresentation.examineMessage'],
} as const;

export function reviewLabel(task: CollaborationTask, receipt: NonNullable<CollaborationAttempt['review']>) {
  if (receipt.status === 'pending' && receipt.classicHandoffFailed) return 'classicHandoffFailed';
  if (!receipt.classicWaiting) return 'review.' + receipt.status;
  if (task.classic?.stage === 'plan') return 'classicAwaitDelivery';
  if (receipt.classicReport) return 'classicAwaitPeers';
  return 'classicAwaitReviewer';
}

export function presentAssignment(task: CollaborationTask, language: UiLanguage) {
  const kind = task.supervises ? 'investigation' : task.reviewWake ? 'deliveryReview' : task.inboxWake ? 'inbox'
    : task.classic?.stage === 'review' ? 'review'
    : task.opinionFor ? 'messageId' in task.opinionFor ? 'messageReview' : 'opinion'
    : task.classic?.stage === 'execute' && task.classic.orderId !== task.id ? 'execute' : undefined;
  if (!kind) return { heading: taskHeading(task.title), generated: false, description: undefined };
  const [title, description] = systemAssignments[kind];
  return { heading: t(language, title), description: t(language, description), generated: true };
}

export function failureSummary(raw: string | undefined, language: UiLanguage) {
  if (raw?.trim() === 'External history binding is inactive or belongs to another session')
    return t(language, 'collaboration.attemptPresentation.lostSession');
  const code = raw?.match(/\b(?:HTTP(?:\/\d(?:\.\d)?)?|(?:unexpected\s+)?status(?:\s+code)?)\s*[:=：]?\s*([45]\d\d)\b/i)?.[1];
  if (code === '400' && /no tool output found for tool call|missing tool (?:output|result)/i.test(raw ?? ''))
    return t(language, 'collaboration.attemptPresentation.missingToolResult');
  switch (code) {
    case '401': return t(language, 'collaboration.attemptPresentation.authenticationFailed');
    case '403': return t(language, 'collaboration.attemptPresentation.accessDenied');
    case '429': return t(language, 'collaboration.attemptPresentation.rateLimited');
    case '408': case '504': return t(language, 'collaboration.attemptPresentation.theRequestTimedOutHTTP', { code });
  }
  if (code) return code.startsWith('5') ? t(language, 'collaboration.attemptPresentation.serverError', { code })
    : t(language, 'collaboration.attemptPresentation.requestRejected', { code });
  return t(language, 'collaboration.attemptPresentation.incomplete');
}

export function supervisionReason(reason:string, language:UiLanguage) {
  const labels: Record<string, string> = {
    specialist_escalated:'collaboration.attemptPresentation.decisionRequested',
    coordinator_investigation_failed:'collaboration.attemptPresentation.coordinatorUnavailable',
    no_authorized_supervisor:'collaboration.attemptPresentation.supervisorUnavailable',
    planner_role_changed:'collaboration.attemptPresentation.standardMode',
    supervised_retry_exhausted:'collaboration.attemptPresentation.retryRequested',
    supervisor_requires_manual_pairing:'collaboration.attemptPresentation.connectionRequired',
    supervisor_mandate_revoked:'collaboration.attemptPresentation.authorityChanged',
    failure_notified:'collaboration.attemptPresentation.supervisorNotified',
    triage_queued:'collaboration.attemptPresentation.investigationAssigned',
  };
  return Object.hasOwn(labels, reason) ? t(language, labels[reason]) : undefined;
}

export function incidentAnchor(attempt:CollaborationAttempt):ProjectAttemptAnchor {
  return attempt.status==='failed' ? 'failure' : 'supervision';
}

export function canRetryTask(task:CollaborationTask, attempt:CollaborationAttempt) {
  return task.attempts.at(-1)?.id===attempt.id && (task.status==='failed' || task.status==='cancelled');
}

type AttentionRow = {task:CollaborationTask; target:ProjectAttemptTarget; headline:string; subject?:string; reason?:string};

export function attentionRows(snapshot: CollaborationSnapshot, language: UiLanguage) {
  const {incidents,reviews}=projectAttention(snapshot);
  const human:AttentionRow[]=[], managed:AttentionRow[]=[], history:AttentionRow[]=[];
  const tasks=new Map(snapshot.tasks.map(task=>[task.id,task]));
  const name=(id?:string)=>snapshot.members.find(member=>member.id===id)?.name;
  const center=snapshot.members.find(member=>member.sessionId && member.sessionId===snapshot.scopeSessionId)?.id;
  for (const {task,attempt,stage,supervision} of incidents) {
    const presentation=presentAssignment(task,language);
    const origin=task.supervises;
    const source=origin && tasks.get(origin.taskId);
    const duty=supervision.triageTaskId ? tasks.get(supervision.triageTaskId) : undefined;
    const subject=source ? presentAssignment(source,language).heading : presentation.generated ? undefined : presentation.heading;
    const dutyAttempt=duty?.attempts.at(-1);
    if (supervision.escalationMessageId && stage!=='human') {
      managed.push({task,target:{taskId:task.id,attemptId:attempt.id,anchor:'supervision'},subject,
        headline:t(language, 'collaboration.attemptPresentation.coordinatorNotified')});
      continue;
    }
    if (stage!=='human') {
      const centerOwns=supervision.ownerRole==='coordinator' || supervision.ownerId && supervision.ownerId===center;
      const owner=centerOwns ? (t(language, 'collaboration.attemptPresentation.coordinator')) : name(supervision.ownerId) ?? (t(language, 'collaboration.attemptPresentation.supervisor'));
      const target=duty && dutyAttempt ? {taskId:duty.id,attemptId:dutyAttempt.id} : {taskId:task.id,attemptId:attempt.id,anchor:'supervision' as const};
      managed.push({task,target,subject,headline:dutyAttempt && dutyAttempt.status==='running' ? (t(language, 'collaboration.supervision.investigating', { owner })) : (t(language, 'collaboration.supervision.handling', { owner })),
        reason:supervisionReason(supervision.reason,language)});
      continue;
    }
    const failed=attempt.status==='failed';
    const headline=failed ? presentation.generated ? presentation.heading+(t(language, 'collaboration.attemptPresentation.failed')) : (t(language, 'collaboration.attemptPresentation.taskExecutionFailed'))
      : t(language, 'collaboration.attemptPresentation.executionNeedsAttention');
    // The failed duty remains readable after a later attempt replaces its source.
    const replacedTriage=source && origin && source.attempts.some(a=>a.id===origin.attemptId) && source.attempts.at(-1)?.id!==origin.attemptId;
    const covered=task.reviewWake ? snapshot.tasks.flatMap(t=>t.attempts.map(a=>a.review))
      .filter(review=>review?.recovery?.failedWakeTaskId===task.id && review.recovery.failedWakeAttemptId===attempt.id) : [];
    const replacedWake=covered.length>0 && covered.every(review=>review?.status!=='pending' ||
      Boolean(review.ownerId && review.wakeTaskId!==task.id)) &&
      !snapshot.tasks.some(t=>t.attempts.some(a=>a.review?.status==='pending' && a.review.wakeTaskId===task.id));
    const stale=replacedTriage || replacedWake;
    const reason=stale ? t(language, 'collaboration.attemptPresentation.superseded') :
      [failed && attempt.outcomePreview ? failureSummary(attempt.outcomePreview,language) : '',supervisionReason(supervision.reason,language)].filter(Boolean).join(' ');
    (stale?history:human).push({task,target:{taskId:task.id,attemptId:attempt.id,anchor:incidentAnchor(attempt)},headline,subject,reason});
  }
  for (const task of snapshot.tasks) {
    const attempt=task.attempts.at(-1);
    if (attempt?.supervision?.escalationMessageId && !managed.some(row=>row.target.attemptId===attempt.id) &&
      !human.some(row=>row.target.attemptId===attempt.id)) {
      history.push({task,target:{taskId:task.id,attemptId:attempt.id,anchor:'supervision'},
        headline:t(language, 'collaboration.attemptPresentation.coordinatorNotified'),subject:presentAssignment(task,language).heading});
    }
    if (!attempt || !task.supervises || !attempt.outcomePreview || attempt.status!=='succeeded') continue;
    const actor=name(task.memberId) ?? (t(language, 'collaboration.attemptPresentation.supervisor'));
    history.push({task,target:{taskId:task.id,attemptId:attempt.id,anchor:'delivery'},
      headline:task.memberId===center ? (t(language, 'collaboration.attemptPresentation.coordinatorFindings')) : (t(language, 'collaboration.supervision.findings', { actor })),
      reason:attempt.outcomePreview});
  }
  for (const {task,attempt} of reviews) {
    const review=attempt.review!;
    const subject=presentAssignment(task,language).heading;
    const target={taskId:task.id,attemptId:attempt.id,anchor:'review' as const};
    if (review.opinionStatus==='waiting') continue;
    if (review.opinionStatus==='blocked' || !review.ownerId) {
      human.push({task,target,subject,headline:t(language, 'collaboration.attemptPresentation.deliveryNeedsYourReview'),
        reason:review.opinionStatus==='blocked' ? (t(language, 'collaboration.attemptPresentation.reviewIncomplete')) : (t(language, 'collaboration.attemptPresentation.reviewerUnavailable'))});
    } else if (review.recovery) {
      const wake=review.wakeTaskId && tasks.get(review.wakeTaskId);
      if (!wake || !['failed','cancelled'].includes(wake.status)) {
        managed.push({task,target,subject,headline:t(language, 'collaboration.attemptPresentation.reviewRecovering'),
          reason:failureSummary(review.recovery.reason ?? undefined,language)});
      }
    }
  }
  return {human,managed,history};
}
