import type { CollaborationAttempt, CollaborationSnapshot, CollaborationTask } from '@achbit/protocol';
import type { UiLanguage } from '../../i18n';
import type { ProjectAttemptAnchor, ProjectAttemptTarget } from '../local-agent/readerState';
import { projectAttention, taskHeading } from './projectView';

const systemAssignments = {
  execute: ['按计划执行', 'Carry out the plan', '完成分配的工作，提交结果和验证依据。', 'Complete the assigned work and submit the result and verification evidence.'],
  review: ['复核执行结果', 'Check the delivery', '对照计划和验收标准检查本次交付。', 'Check this delivery against the plan and acceptance criteria.'],
  investigation: ['故障排查', 'Investigate a failed attempt', '检查原任务的执行记录并决定如何处理。', 'Inspect the original attempt and determine a response.'],
  deliveryReview: ['交付复核', 'Review a delivery', '核对交付结果并记录复核决定。', 'Check the delivery against the request and record a decision.'],
  inbox: ['处理成员来信', 'Respond to member messages', '读取发给该成员的消息并回复。', 'Read and respond to messages addressed to this member.'],
  opinion: ['独立复核', 'Independent review', '检查所引用的工作并提供独立意见。', 'Examine the referenced work and give an independent opinion.'],
  messageReview: ['消息复核', 'Review a message', '检查这条消息并给出复核意见。', 'Review the referenced message and give an opinion.'],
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
  const [zh, en, zhDescription, enDescription] = systemAssignments[kind];
  return { heading: language === 'zh-CN' ? zh : en, description: language === 'zh-CN' ? zhDescription : enDescription, generated: true };
}

export function failureSummary(raw: string | undefined, language: UiLanguage) {
  const label = (zh: string, en: string) => language === 'zh-CN' ? zh : en;
  if (raw?.trim() === 'External history binding is inactive or belongs to another session')
    return label('无法把这次执行关联到成员的原会话记录，任务已中断。', 'This attempt stopped because it could not link to the member’s original session history.');
  const code = raw?.match(/\b(?:HTTP(?:\/\d(?:\.\d)?)?|(?:unexpected\s+)?status(?:\s+code)?)\s*[:=：]?\s*([45]\d\d)\b/i)?.[1];
  if (code === '400' && /no tool output found for tool call|missing tool (?:output|result)/i.test(raw ?? ''))
    return label('模型服务未收到对应的工具结果（HTTP 400）。','The model service could not find the tool result (HTTP 400).');
  switch (code) {
    case '401': return label('服务未能验证登录身份（HTTP 401）。','The service could not authenticate the request (HTTP 401).');
    case '403': return label('服务拒绝了这次访问（HTTP 403）。','The service denied access (HTTP 403).');
    case '429': return label('请求受到服务限流（HTTP 429）。','The service rate-limited the request (HTTP 429).');
    case '408': case '504': return label(`请求超时（HTTP ${code}）。`,`The request timed out (HTTP ${code}).`);
  }
  if (code) return code.startsWith('5') ? label(`服务处理请求时出错（HTTP ${code}）。`,`The service encountered an error (HTTP ${code}).`)
    : label(`服务拒绝了此请求（HTTP ${code}）。`,`The service rejected the request (HTTP ${code}).`);
  return label('此次执行未能完成。', 'This attempt could not finish.');
}

export function supervisionReason(reason:string, language:UiLanguage) {
  const labels:Record<string,[string,string]>={
    specialist_escalated:['专职复核员已向中心提交需决定的问题。','The specialist sent the decision request to the coordinator.'],
    coordinator_investigation_failed:['中心执行故障排查时也未能完成，需要你决定下一步。','The coordinator could not complete the investigation. A decision is needed.'],
    no_authorized_supervisor:['没有可接手的负责人。','No authorized supervisor is available.'],
    planner_role_changed:['会话已改为普通模式，请决定如何继续。','The session changed to standard mode. Choose how to continue.'],
    supervised_retry_exhausted:['负责人安排的重试也未完成。','The retry requested by the supervisor also failed.'],
    supervisor_requires_manual_pairing:['负责人需要手动连接。','The supervisor needs a manual connection.'],
    supervisor_mandate_revoked:['负责人的处置权限已变更。','The supervisor’s authority has changed.'],
    failure_notified:['已通知负责人。','The supervisor has been notified.'],
    triage_queued:['已安排故障排查。','An investigation has been assigned.'],
  };
  return labels[reason]?.[language==='zh-CN'?0:1];
}

export function incidentAnchor(attempt:CollaborationAttempt):ProjectAttemptAnchor {
  return attempt.status==='failed' ? 'failure' : 'supervision';
}

type AttentionRow = {task:CollaborationTask; target:ProjectAttemptTarget; headline:string; subject?:string; reason?:string};

export function attentionRows(snapshot: CollaborationSnapshot, language: UiLanguage) {
  const {incidents,reviews}=projectAttention(snapshot);
  const human:AttentionRow[]=[], managed:AttentionRow[]=[], history:AttentionRow[]=[];
  const tasks=new Map(snapshot.tasks.map(task=>[task.id,task]));
  const name=(id?:string)=>snapshot.members.find(member=>member.id===id)?.name;
  const zh=language==='zh-CN';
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
        headline:zh?'专职复核员已上报中心':'Specialist notified the coordinator'});
      continue;
    }
    if (stage!=='human') {
      const centerOwns=supervision.ownerRole==='coordinator' || supervision.ownerId && supervision.ownerId===center;
      const owner=centerOwns ? (zh?'中心':'Coordinator') : name(supervision.ownerId) ?? (zh?'负责人':'Supervisor');
      const target=duty && dutyAttempt ? {taskId:duty.id,attemptId:dutyAttempt.id} : {taskId:task.id,attemptId:attempt.id,anchor:'supervision' as const};
      managed.push({task,target,subject,headline:dutyAttempt && dutyAttempt.status==='running' ? (zh ? owner+'正在排查' : owner+' is investigating') : (zh ? owner+'跟进中' : owner+' is handling the failure'),
        reason:supervisionReason(supervision.reason,language)});
      continue;
    }
    const failed=attempt.status==='failed';
    const headline=failed ? presentation.generated ? presentation.heading+(zh?'失败':' · Failed') : (zh?'任务执行失败':'Task execution failed')
      : zh?'执行需要处理':'Execution needs attention';
    // The failed duty remains readable after a later attempt replaces its source.
    const replacedTriage=source && origin && source.attempts.some(a=>a.id===origin.attemptId) && source.attempts.at(-1)?.id!==origin.attemptId;
    const covered=task.reviewWake ? snapshot.tasks.flatMap(t=>t.attempts.map(a=>a.review))
      .filter(review=>review?.recovery?.failedWakeTaskId===task.id && review.recovery.failedWakeAttemptId===attempt.id) : [];
    const replacedWake=covered.length>0 && covered.every(review=>review?.status!=='pending' ||
      Boolean(review.ownerId && review.wakeTaskId!==task.id)) &&
      !snapshot.tasks.some(t=>t.attempts.some(a=>a.review?.status==='pending' && a.review.wakeTaskId===task.id));
    const stale=replacedTriage || replacedWake;
    const reason=stale ? zh?'后续执行已接手此项工作。':'A later attempt took over this work.' :
      [failed && attempt.outcomePreview ? failureSummary(attempt.outcomePreview,language) : '',supervisionReason(supervision.reason,language)].filter(Boolean).join(' ');
    (stale?history:human).push({task,target:{taskId:task.id,attemptId:attempt.id,anchor:incidentAnchor(attempt)},headline,subject,reason});
  }
  for (const task of snapshot.tasks) {
    const attempt=task.attempts.at(-1);
    if (attempt?.supervision?.escalationMessageId && !managed.some(row=>row.target.attemptId===attempt.id) &&
      !human.some(row=>row.target.attemptId===attempt.id)) {
      history.push({task,target:{taskId:task.id,attemptId:attempt.id,anchor:'supervision'},
        headline:zh?'专职复核员已上报中心':'Specialist notified the coordinator',subject:presentAssignment(task,language).heading});
    }
    if (!attempt || !task.supervises || !attempt.outcomePreview || attempt.status!=='succeeded') continue;
    const actor=name(task.memberId) ?? (zh?'负责人':'Supervisor');
    history.push({task,target:{taskId:task.id,attemptId:attempt.id,anchor:'delivery'},
      headline:task.memberId===center ? (zh?'中心排查结论':'Coordinator findings') : (zh?actor+'的排查结论':actor+'’s findings'),
      reason:attempt.outcomePreview});
  }
  for (const {task,attempt} of reviews) {
    const review=attempt.review!;
    const subject=presentAssignment(task,language).heading;
    const target={taskId:task.id,attemptId:attempt.id,anchor:'review' as const};
    if (review.opinionStatus==='waiting') continue;
    if (review.opinionStatus==='blocked' || !review.ownerId) {
      human.push({task,target,subject,headline:zh?'交付待人工复核':'Delivery needs your review',
        reason:review.opinionStatus==='blocked' ? (zh?'独立复核未完成。':'Independent review could not finish.') : (zh?'没有可复核此交付的负责人。':'No responsible reviewer is available.')});
    } else if (review.recovery) {
      const wake=review.wakeTaskId && tasks.get(review.wakeTaskId);
      if (!wake || !['failed','cancelled'].includes(wake.status)) {
        managed.push({task,target,subject,headline:zh?'中心正在恢复交付复核':'Coordinator review is recovering',
          reason:failureSummary(review.recovery.reason ?? undefined,language)});
      }
    }
  }
  return {human,managed,history};
}
