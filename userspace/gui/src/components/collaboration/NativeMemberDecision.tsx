import {questionLineage} from './ProjectQuestions';
import {CollaborationErrorNotice} from './CollaborationErrorNotice';
import type { CollaborationAttempt, CollaborationSnapshot, ConversationSessionStatus, SessionProjection } from '@achbit/protocol';
import type { ProjectAttemptTarget as Target } from '../local-agent/readerState';
import { useSessionStatuses } from '../../state/useSessionStatuses';
import { t, type UiLanguage } from '../../i18n';
import { Button } from '../../ui-components';
import { isAutomaticPlanReview, selectPendingApproval } from '../local-agent/composerDecisions';
import { ChildDecisions, type ChildReviewItem } from '../local-agent/AgentTasksPanel';
import { ConversationSessionScope } from '../local-agent/ConversationSessionScope';
import { useAgentChildConversation } from '../local-agent/useAgentChildConversation';
import { projectText } from './projectView';

function nativeDecisionReason(runId:string, run:ConversationSessionStatus['run'] | undefined) {
  return run?.runId===runId && run.status==='waiting' ? run.waitingReason : undefined;
}

export function nativeDecisionItem(sessionId:string, runId:string, source:SessionProjection|null):ChildReviewItem|undefined {
  if (!source || source.sessionId!==sessionId) return;
  const reason=nativeDecisionReason(runId,source.run);
  const plan=source.pendingPlan;
  if (reason==='plan' && plan?.runId===runId && !isAutomaticPlanReview(plan,source.effectivePermissions)) return {kind:'plan',plan};
  if (reason==='approval') {
    const approval=selectPendingApproval(source);
    if (approval?.runId===runId) return {kind:'approval',approval};
  }
  if (reason==='userInput') {
    const interaction=source.interactions.find(item=>item.runId===runId && item.status==='pending');
    if (interaction) return {kind:'interaction',interaction};
  }
}

function title(language:UiLanguage, reason:ChildReviewItem['kind']) {
  return t(language,reason==='plan'?'agent.plan.review':reason==='approval'?'agent.approval.toolPermission':'agent.interaction.question');
}

function decisionAnchor(item:ChildReviewItem):`native:${string}` {
  return `native:${item.kind==='plan' ? item.plan.planId+':'+item.plan.revision : item.kind==='approval' ? item.approval.approvalId : item.interaction.interactionId}`;
}
export function NativeDecisionNotices({snapshot, scopeSessionId, active, language, open}:{
  snapshot:CollaborationSnapshot; scopeSessionId:string; active:boolean; language:UiLanguage; open(target:Target):void;
}) {
  const statuses=useSessionStatuses();
  return <>{snapshot.tasks.flatMap(task=>task.attempts.flatMap(attempt=>{
    const member=snapshot.members.find(m=>m.id===task.memberId);
    if (!active || !member || attempt.registration?.kind!=='native' || !attempt.sessionId || !attempt.runId
      || attempt.sessionId===scopeSessionId || !['waiting','running'].includes(attempt.status)) return [];
    return [<DecisionNotice key={attempt.id} sessionId={attempt.sessionId} runId={attempt.runId} member={member.name}
      allowQuestion={Boolean(questionLineage(snapshot,task,language))} observed={statuses[attempt.sessionId]} language={language} open={item=>open({taskId:task.id,attemptId:attempt.id,anchor:decisionAnchor(item)})}/>];
  }))}</>;
}

function DecisionNotice({sessionId,runId,member,observed,language,open,allowQuestion}:{
  sessionId:string; runId:string; member:string; allowQuestion:boolean; observed?:ConversationSessionStatus; language:UiLanguage; open(item:ChildReviewItem):void;
}) {
  // Members omitted from the public conversation catalog still have an authorized native Session.
  const inspect=!observed || Boolean(nativeDecisionReason(runId,observed.run));
  const source=useAgentChildConversation(sessionId,inspect);
  const item=inspect && nativeDecisionItem(sessionId,runId,source.projection);
  if (inspect && source.readError) return <CollaborationErrorNotice language={language} error={source.readError} summary={projectText(language)('problem.memberRequest',{name:member})} onRetry={source.refresh}/>;
  // Collaboration questions have their own form at the main conversation, scoped to the assigned investigation.
  if (item && item.kind==='interaction' && !allowQuestion) return null;
  return item ? <div role="alert"><Button size="compact" onClick={()=>open(item)}>{member} · {title(language,item.kind)}</Button></div> : null;
}

export function NativeDecisionCard({attempt,active,language}:{attempt:CollaborationAttempt; active:boolean; language:UiLanguage}) {
  const child=useAgentChildConversation(attempt.sessionId!,active);
  const projection=child.projection;
  if (child.readError) return <CollaborationErrorNotice language={language} error={child.readError} onRetry={child.refresh}/>;
  const item=nativeDecisionItem(attempt.sessionId!,attempt.runId!,projection);
  if (!projection || !item) return null;
  return <ConversationSessionScope.Provider value={projection.sessionId}><section data-attempt-anchor={decisionAnchor(item)} tabIndex={-1}>
    {child.commandError && <CollaborationErrorNotice language={language} error={child.commandError}/>}
    <ChildDecisions child={child} projection={projection} language={language} only={item}/>
  </section></ConversationSessionScope.Provider>;
}
