import {useState, type ReactNode} from 'react';
import {CONVERSATION_COMMAND_VERSION, type CollaborationSnapshot, type CollaborationTask, type InteractionProjection, type SessionProjection} from '@achbit/protocol';
import {t, type UiLanguage} from '../../i18n';
import {DisclosureSummary} from '../../ui-components';
import {useLocalAgentStore} from '../../state/localAgentStore';
import {ConversationSessionScope} from '../local-agent/ConversationSessionScope';
import {InteractionCard} from '../local-agent/InteractionCard';
import {useAgentChildConversation} from '../local-agent/useAgentChildConversation';
import {CollaborationErrorNotice} from './CollaborationErrorNotice';
import {memberReadingPreview} from './MemberReadingSection';
import {presentAssignment} from './attemptPresentation';
import {useProject, useProjectId} from './projectView';
import {VendorInputCard} from './VendorInputCard';

export function activeQuestions(source:SessionProjection|null, sessionId:string, runId:string|undefined) {
  if (!source || !runId || source.sessionId!==sessionId || source.run?.runId!==runId
    || !['running','waiting'].includes(source.run.status)) return [];
  return source.interactions.filter(q=>q.runId===runId && q.status==='pending');
}

/** An investigation is allowed to involve the user only while its source still assigns it this duty. */
export function questionLineage(snapshot:CollaborationSnapshot, duty:CollaborationTask, language:UiLanguage) {
  const names=[snapshot.members.find(m=>m.id===duty.memberId)?.name ?? duty.memberId];
  const seen=new Set([duty.id]);
  let current=duty;
  while(current.supervises) {
    const ref=current.supervises;
    const source=snapshot.tasks.find(t=>t.id===ref.taskId && t.memberId===ref.memberId);
    const attempt=source?.attempts.find(a=>a.id===ref.attemptId);
    const receipt=attempt?.supervision;
    if (!source || seen.has(source.id) || !receipt || receipt.status!=='assigned' || receipt.ownerId!==current.memberId
      || (receipt.ownerRole!=='coordinator' && receipt.ownerRole!=='specialist')
      || receipt.triageTaskId!==current.id || receipt.taskId!==source.id || receipt.attemptId!==ref.attemptId) return;
    seen.add(source.id);
    names.unshift(snapshot.members.find(m=>m.id===source.memberId)?.name ?? source.memberId);
    current=source;
  }
  if (current!==duty) return {names,subject:memberReadingPreview(presentAssignment(current,language).heading)};
}

type Drafts={read(id:string):string;write(id:string,value:string):void};
type QuestionProps={sessionId:string;questions:InteractionProjection[];names:string[];subject?:string;language:UiLanguage;drafts:Drafts;
  busy:boolean;respond(text:string,id:string):Promise<unknown>};

export function ProjectQuestionCards({sessionId,questions,names,subject,language,drafts,busy,respond}:QuestionProps) {
  return <ConversationSessionScope.Provider value={sessionId}>{questions.map((question,index)=>
    <QuestionNotice key={JSON.stringify([sessionId,question.runId,question.interactionId])} sessionId={sessionId}
      question={question} source={[names.join(' › '), subject].filter(Boolean).join(' · ')} first={index===0}>
      {key=><InteractionCard language={language} interaction={question} scrollablePrompt disabled={busy} onRespond={respond} draft={drafts.read(key)}
        onDraftChange={(_,value)=>drafts.write(key,value)} renderError={error=><CollaborationErrorNotice language={language} error={error}/>}/>}
    </QuestionNotice>)}
  </ConversationSessionScope.Provider>;
}

function QuestionNotice({sessionId,question,source,first,children}:{
  sessionId:string; question:InteractionProjection; source:string; first:boolean; children(key:string):ReactNode;
}) {
  const [open,setOpen]=useState(first);
  const key=JSON.stringify([sessionId,question.runId,question.interactionId]);
  return <details className="project-question-notice" data-question-source={sessionId} data-question-id={question.interactionId} open={open}
    onToggle={event=>{if(event.target===event.currentTarget)setOpen(event.currentTarget.open);}}>
    <DisclosureSummary><span>{source}</span>
      {!open && <strong>{memberReadingPreview(question.prompt.split('\n',1)[0])}</strong>}</DisclosureSummary>
    {open && children(key)}
  </details>;
}

function DutyQuestions({sessionId,runId,names,subject,language,drafts}:Pick<QuestionProps,'sessionId'|'names'|'subject'|'language'|'drafts'> & {runId:string}) {
  const child=useAgentChildConversation(sessionId,true);
  const questions=activeQuestions(child.projection,sessionId,runId);
  if (child.readError) return <CollaborationErrorNotice language={language} error={child.readError} onRetry={child.refresh}/>;
  return <ProjectQuestionCards {...{sessionId,questions,names,subject,language,drafts}} busy={child.submitting}
    respond={(response,interactionId)=>child.submit({sessionId,runId,interactionId,response,type:'interaction.respond',
      schemaVersion:CONVERSATION_COMMAND_VERSION,commandId:'command:'+crypto.randomUUID()})}/>;
}

export function ProjectQuestions({source,language,drafts}:{source:SessionProjection;language:UiLanguage;drafts:Drafts}) {
  const projectId=useProjectId();
  const {snapshot}=useProject(projectId,true,source.sessionId,false);
  const respond=useLocalAgentStore(s=>s.respondInteraction);
  const center=snapshot?.members.find(m=>m.sessionId===source.sessionId);
  const questions=activeQuestions(source,source.sessionId,source.run?.runId);
  // Each source is read at most once, even when the user reopened several task Readers.
  const seen=new Set<string>();
  const duties=snapshot?.tasks.flatMap(task=>{
    const attempt=task.attempts.at(-1);
    if (attempt?.registration?.kind!=='native' || !attempt.sessionId || !attempt.runId
      || !['running','waiting'].includes(attempt.status)) return [];
    const path=questionLineage(snapshot,task,language);
    if(!path || seen.has(attempt.sessionId))return [];
    seen.add(attempt.sessionId);
    return [{...path,sessionId:attempt.sessionId,runId:attempt.runId}];
  }) ?? [];
  const own=duties.find(d=>d.sessionId===source.sessionId && d.runId===source.run?.runId);
  return <div className="project-questions" aria-label={t(language,'agent.question.title')}>
    <ProjectQuestionCards sessionId={source.sessionId} questions={questions} names={own?.names ?? [center?.name ?? (t(language, 'collaboration.projectQuestions.coordinator'))]}
      subject={own?.subject} language={language} drafts={drafts} busy={false} respond={respond}/>
    {snapshot?.pendingVendorInputs?.map(question=>{
      const member=snapshot.members.find(item=>item.id===question.memberId);
      const task=snapshot.tasks.find(item=>item.id===question.taskId && item.memberId===question.memberId);
      const kind=task?.attempts.find(item=>item.id===question.attemptId)?.registration?.kind;
      return <QuestionNotice key={question.interactionId} sessionId={question.vendorSessionId} question={question} first
        source={member?.name ?? t(language,'collaboration.question.external')}>
        {key=><VendorInputCard projectId={snapshot.projectId} {...{question,language,kind}} draft={drafts.read(key)}
          onDraftChange={value=>drafts.write(key,value)}/>}
      </QuestionNotice>;
    })}
    {duties.filter(d=>d.sessionId!==source.sessionId).map(d=><DutyQuestions key={JSON.stringify([d.sessionId,d.runId])} {...d} language={language} drafts={drafts}/>)}
  </div>;
}
