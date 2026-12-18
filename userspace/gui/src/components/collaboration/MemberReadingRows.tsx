import { useEffect, useState } from 'react';
import { readConversation } from '../../services/localAgentApi';
import { Button, DisclosureSummary, UiIcon } from '../../ui-components';
import { CollaborationErrorNotice } from './CollaborationErrorNotice';
import type { CollaborationInputOrigin, CollaborationTask, SessionProjection, TranscriptPage } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import { memberReadingPreview } from './MemberReadingSection';
import { ReaderMessage } from '../local-agent/ReaderMessage';
import { ReadingMarkdown } from '../local-agent/BufferedMarkdown';
import { assistantDraftItems } from '../local-agent/conversationItems';
import { ToolActivityGroup } from '../local-agent/ToolActivityDetails';
import { InteractionCard } from '../local-agent/InteractionCard';
import { ReaderInteractionAnswer } from '../local-agent/InteractionReplyQuote';
import PlanCard from '../local-agent/PlanCard';
import { PlanPreviewCard } from '../local-agent/PlanPreviewCard';
import { requestWorkspacePreview } from '../local-agent/readerState';
import { ConversationSessionScope } from '../local-agent/ConversationSessionScope';
import { presentAssignment } from './attemptPresentation';
import { projectText } from './projectView';
import { sourceSpeaker, type MemberMailRow, type ReadingRow } from './memberReadingFlow';

export function ReadingMessage({author,name,text,itemId,source}:{author:'assistant'|'human'|'input';name?:string;text:string;itemId?:string;source?:CollaborationInputOrigin}) {
  return <ReaderMessage author={author} name={name} itemId={itemId} source={source}>
    <ReadingMarkdown text={text}/>
  </ReaderMessage>;
}

export function originalNarrative(page:TranscriptPage|undefined, sessionId:string, runId:string, sequence:number, itemId:string) {
  const source=page?.sessionId===sessionId && page.content.narratives.find(item=>
    item.runId===runId && item.sequence===sequence && item.narrativeId===itemId);
  if(!source)throw Error('collaboration_narrative_not_found');
  return source.displayContent ?? source.content;
}

/** Native activity supplies a 512-code-point narrative excerpt. Fetch its journal turn only on request. */
export function AttemptMessage({row,language,active}:{row:Extract<ReadingRow,{kind:'reply'}>;language:UiLanguage;active:boolean}) {
  const {fact,attempt}=row;
  const human=sourceSpeaker(fact,attempt)==='human';
  const expandable=!human && attempt.registration.kind==='native' && !!attempt.sessionId && !!attempt.runId && !!fact.itemId
    && Array.from(fact.text ?? '').length===512;
  const [open,setOpen]=useState(false);
  const [full,setFull]=useState<string>();
  const [error,setError]=useState('');
  const [retry,setRetry]=useState(0);
  const tr=projectText(language);
  useEffect(()=>{
    if(!open || !active || !expandable || full!==undefined || !attempt.sessionId || !attempt.runId || !fact.itemId) return;
    const session=attempt.sessionId, run=attempt.runId, itemId=fact.itemId;
    const controller=new AbortController();
    setError('');
    void readConversation(session,{view:'transcript',around:fact.sequence},controller.signal).then(reply=>{
      if(controller.signal.aborted)return;
      setFull(originalNarrative(reply.transcript,session,run,fact.sequence,itemId));
    }).catch(cause=>{if(!controller.signal.aborted)setError(String(cause));});
    return ()=>controller.abort();
  },[active,open,expandable,full,attempt.sessionId,attempt.runId,fact.itemId,fact.sequence,retry]);
  const incomplete=fact.source==='achbit.incompleteAcpOutput';
  return <div data-task-id={row.task.id}>{incomplete && <p className="member-flow-meta" role="status">
    {tr('memberReading.interruptedOutput')}
  </p>}<ReadingMessage author={human?'human':'assistant'} name={human?t(language,'agent.history.user'):undefined}
    text={open && full!==undefined ? full : fact.text!} itemId={fact.itemId} source={human?'user':undefined}/>
    {expandable && <Button size="compact" aria-expanded={open} onClick={()=>setOpen(value=>!value)}>
      {tr(open?'memberReading.excerpt':'memberReading.original')}</Button>}
    {open && error && <CollaborationErrorNotice language={language} error={error} onRetry={()=>setRetry(n=>n+1)}/>}
    {open && full===undefined && !error && <p role="status">{tr('loading')}</p>}
  </div>;
}

export function TaskAnnouncement({task,language}:{task:CollaborationTask;language:UiLanguage}) {
  const tr=projectText(language);
  const assignment=presentAssignment(task,language);
  const text=assignment.generated ? assignment.heading : task.title;
  const preview=memberReadingPreview(text,120);
  const long=!assignment.generated && Array.from(text).length>260;
  const [open,setOpen]=useState(false);
  if (task.inputOrigin==='user') return <div data-task-id={task.id} data-conversation-anchor={'task:'+task.id}>
    <ReadingMessage author="human" name={t(language,'agent.history.user')} text={text} source="user"/>
  </div>;
  const origin = task.inputOrigin;
  const source = origin==='agent' ? (t(language, 'collaboration.memberReadingRows.delegated')) :
    origin==='system' ? (t(language, 'collaboration.memberReadingRows.system')) : undefined;
  return <article data-member-message="assignment" data-input-origin={origin} data-task-id={task.id} className="member-flow-assignment" data-conversation-anchor={'task:'+task.id}>
    <header className="member-flow-meta"><UiIcon name="activity" size={13}/><strong>{tr('task')}</strong>{source && <span>{source}</span>}
    </header>
    {long ? <details open={open} onToggle={event=>{if(event.target===event.currentTarget)setOpen(event.currentTarget.open);}}>
      <DisclosureSummary>{open ? (t(language, 'collaboration.memberReadingRows.collapseTask')) : preview}</DisclosureSummary>
      {open && <ReadingMarkdown text={text}/>}
    </details> : <ReadingMarkdown text={text}/>}
  </article>;
}

export function LoopInput({row,language}:{row:Extract<ReadingRow,{kind:'loopInput'}>;language:UiLanguage}) {
  const label=row.trigger==='mail' ? (t(language, 'collaboration.memberReadingRows.resumeAfterReply')) : row.trigger==='retry'
    ? (t(language, 'collaboration.memberReadingRows.retry')) : row.trigger==='revision' ? (t(language, 'collaboration.memberReadingRows.revision')) : (t(language, 'collaboration.memberReadingRows.nextInput'));
  return <article className="member-flow-assignment" data-member-message="loop-input" data-task-id={row.task.id}
    data-input-origin={row.trigger==='mail'?'mail':row.attempt.readerDispatchOrigin} data-loop-trigger={row.trigger}>
    <header className="member-flow-meta"><UiIcon name="activity" size={13}/>
      <strong>{projectText(language)('task')}</strong><span>{label}</span>
    </header>
  </article>;
}

export function MemberMail({row,language,initiallyOpen=false,onDisclosureChange}:{row:MemberMailRow;language:UiLanguage;
  initiallyOpen?:boolean;onDisclosureChange?(open:boolean):void}) {
  const [open,setOpen]=useState(initiallyOpen);
  const {mail}=row, zh=language==='zh-CN', sent=mail.direction==='sent';
  const contacts=sent ? mail.recipients : [mail.sender];
  const other=contacts.map(person=>{
    if (person.name && person.name!==person.id) return person.name;
    if (person.id.startsWith('coordinator-session:')) return t(language, 'collaboration.memberReadingRows.centerAgent');
    return t(language, 'collaboration.memberReadingRows.teamMember');
  }).join(zh?'、':', ');
  const label=mail.type==='question' ? (sent ? (t(language, 'collaboration.memberReadingRows.questionSent')) : (t(language, 'collaboration.memberReadingRows.questionReceived'))) :
    mail.type==='answer' ? (sent ? (t(language, 'collaboration.memberReadingRows.replySent')) : (t(language, 'collaboration.memberReadingRows.replyReceived'))) :
    sent ? (t(language, 'collaboration.memberReadingRows.messageSent')) : (t(language, 'collaboration.memberReadingRows.messageReceived'));
  return <details data-member-message="mail" data-input-origin="mail" data-source-item={mail.messageId} data-mail-direction={mail.direction}
    data-task-id={row.task.id} className="member-flow-mail" open={open} onToggle={event=>{
      if(event.target!==event.currentTarget || event.currentTarget.open===open) return;
      setOpen(event.currentTarget.open);onDisclosureChange?.(event.currentTarget.open);
    }}>
    <DisclosureSummary><span className="member-flow-meta"><UiIcon name="session" size={13}/><strong>{label}</strong>
      <span>{other}</span></span></DisclosureSummary>
    {open && <ReadingMarkdown text={mail.text}/>}
  </details>;
}

export function MemberConversationRow({row,projection,language}:{
  row: Extract<ReadingRow,{kind:'session'}>;projection:SessionProjection;language:UiLanguage;
}) {
  const {item}=row;
  if(item.type==='message' || item.type==='narrative') {
    const human=item.type==='message' && item.value.role==='user';
    if (item.type === 'message' && human && item.value.replyToInteraction) {
      return <ReaderMessage author="human" name={t(language,'agent.history.user')} itemId={item.value.messageId} source="user">
        <ReaderInteractionAnswer sessionId={projection.sessionId} message={item.value} interactions={projection.interactions} language={language}/>
      </ReaderMessage>;
    }
    return <ReadingMessage author={human?'human':'assistant'} name={human?t(language,'agent.history.user'):undefined}
      text={item.value.displayContent ?? item.value.content}
      itemId={item.type==='message'?item.value.messageId:item.value.narrativeId} source={human?'user':undefined}/>;
  }
  if(item.type==='plan') return <PlanCard plan={item.value} active={false} language={language} workspaceBindings={projection.workspaceBindings}/>;
  if(item.type==='interaction') return <InteractionCard interaction={item.value} language={language} disabled/>;
  return <MemberNativeTools item={item} projection={projection} language={language}/>;
}

export function MemberNativeTools({item,projection,language}:{item:Extract<ReadingRow,{kind:'sessionTool'}>['item'];projection:SessionProjection;language:UiLanguage}) {
  return <ConversationSessionScope.Provider value={projection.sessionId}>
    <ToolActivityGroup run={projection.run} activities={item.values} hostedKeys={item.hostedKeys} batchConflicts={item.batchConflicts} artifacts={projection.artifacts}
      pendingApprovals={projection.pendingApprovals} pendingApproval={projection.pendingApproval} language={language} onExpand={()=>{}}
      onOpenWorkspaceResource={(workspaceId,path)=>requestWorkspacePreview(projection.sessionId,workspaceId,path)}/>
  </ConversationSessionScope.Provider>;
}

export function MemberDraft({projection,language}:{projection:SessionProjection;language:UiLanguage}) {
  return <>{assistantDraftItems(projection.assistantDraft).map(item=>{
    if(item.type==='planPreview') return <PlanPreviewCard key={item.key} preview={item.value} language={language}/>;
    if(item.type==='text') return <ReadingMessage key={item.block.streamId} author="assistant"
      text={item.block.displayContent ?? item.block.content}/>;
    return <ToolActivityGroup run={projection.run} key={item.turnId+':'+item.blocks[0]?.providerCallId} hostedDraft={item} activities={[]} language={language} onExpand={()=>{}}
      onOpenWorkspaceResource={(workspaceId,path)=>requestWorkspacePreview(projection.sessionId,workspaceId,path)}/>;
  })}</>;
}
