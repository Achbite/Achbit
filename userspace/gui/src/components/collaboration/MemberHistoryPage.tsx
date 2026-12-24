import './memberHistoryPage.css';
import { collaboration } from '../../services/collaboration';
import { InteractionCard } from '../local-agent/InteractionCard';
import { ConversationSessionScope } from '../local-agent/ConversationSessionScope';
import { MemberRequests } from './MemberRequests';
import { AgentReaderBody } from '../local-agent/AgentReaderBody';
import { ReaderProcessRows } from '../local-agent/ConversationProcess';
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import type { CollaborationAttempt, CollaborationMemberHistory, CollaborationTask, SessionProjection } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import { Button, CloseButton, IconButton, UiIcon } from '../../ui-components';
import { activeTaskAttempt, isAttemptActive, projectAttemptReader, readProjectAttempt, type MemberHistoryTarget } from '../../services/collaboration';
import { MemberFileApproval } from './MemberFileApproval';
import { NativeDecisionCard } from './NativeMemberDecision';
import type { resolveAttemptDelivery } from './memberDelivery';
import { ConversationReadingLinks } from '../local-agent/useConversationBodyLinks';
import { MemberToolGroup } from './MemberToolRow';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { SessionRunStatus } from '../local-agent/SessionRunStatus';
import { AttemptMessage, LoopInput, MemberConversationRow, MemberDraft, MemberMail, ReadingMessage, TaskAnnouncement } from './MemberReadingRows';
import { memberFlow, memberProcessFor, memberReadingScopes, visibleFlow } from './memberReadingFlow';
import { effectiveAttemptModel, projectText, useProject } from './projectView';

import { CollaborationErrorNotice } from './CollaborationErrorNotice';
import { AttemptFailure } from './AttemptFailure';

import type { ProjectAttemptTarget as FocusAttempt } from '../local-agent/readerState';
import { useAttemptAnchor } from './useAttemptAnchor';
import { appendAttemptPage, retainAttemptPage, updateAttemptReading, type AttemptDetail, type AttemptPageKind, type AttemptReading } from './memberAttemptHistory';
import { memberHistoryTasks } from './memberHistoryView';
import { useMemberHistoryOwner, useMemberHistoryView } from './useMemberHistoryView';
type AttemptControls = (task: CollaborationTask, attempt: CollaborationAttempt) => ReactNode;
type ReaderProps = MemberHistoryTarget & {
  language: UiLanguage; active: boolean; inDialog?: boolean; back(): void; focusAttempt?: FocusAttempt; renderAttemptControls?: AttemptControls;
};

/** A member Reader fetches only this conversation's authorized assignments, even when restored directly. */
export function MemberHistoryPage(props: ReaderProps) {
  const owner = useMemberHistoryOwner(props);
  return <ScopedMemberHistory key={JSON.stringify([owner.epoch,owner.incarnation,props.projectId,props.scopeSessionId,props.memberId])}
    {...props} owner={owner}/>;
}

type PageChange = (id: string, kind: AttemptPageKind, before: number, older?: AttemptDetail) => void;
const windowSize=20;

function ScopedMemberHistory({ projectId, scopeSessionId, memberId, language, active, back, inDialog, focusAttempt, renderAttemptControls, owner }:
  ReaderProps & { owner: ReturnType<typeof useMemberHistoryOwner> }) {
  const tr = projectText(language);
  const [count,setCount]=useState(windowSize);
  const [details,setDetails]=useState<ReadonlyMap<string,AttemptReading>>(()=>new Map());
  const [showDetails,setShowDetails]=useState(false);
  const [openTools,setOpenTools]=useState<ReadonlySet<string>>(() => new Set());
  const [openToolItems,setOpenToolItems]=useState<ReadonlySet<string>>(() => new Set());
  const resetDetails = useCallback(() => {
    setDetails(new Map());
    setOpenTools(new Set());
    setOpenToolItems(new Set());
    setCount(windowSize);
  }, []);
  // A retry may belong to an old task outside the visible history page.
  const { snapshot } = useProject(projectId, active, scopeSessionId, false);
  const history = useMemberHistoryView({ projectId, scopeSessionId, memberId }, active, owner,
    focusAttempt?.taskId, resetDetails, snapshot?.tasks);
  const { view, error } = history, data = view?.latest;
  const tasks = useMemo(() => view ? memberHistoryTasks(view) : [], [view]);
  const ownSession = data?.member.sessionId === scopeSessionId && data.member.historical !== true;
  const conversation = useLocalAgentStore(state => ownSession && state.sessionId === scopeSessionId
    && state.projection?.sessionId === scopeSessionId ? state.projection : null);
  const focusedTask = focusAttempt && tasks.find(task => task.id === focusAttempt.taskId
    && task.attempts.some(attempt => attempt.id === focusAttempt.attemptId));
  const changePage = useCallback<PageChange>((id, kind, before, older) => {
    setDetails(previous => {
      const current = previous.get(id);
      if (!current) return previous;
      const changed = older ? appendAttemptPage(current, kind, before, older) : retainAttemptPage(current, kind, before);
      return changed === current ? previous : new Map(previous).set(id, changed);
    });
  }, []);
  const publish = useCallback((reply: AttemptDetail) => {
    setDetails(previous => new Map(previous).set(reply.attempt.id, updateAttemptReading(previous.get(reply.attempt.id), reply)));
  }, []);
  const flow = useMemo(() => {
    let replyCount = count;
    for (const detail of details.values()) replyCount += (detail.activityPage?.added ?? 0) + (detail.mailPage?.added ?? 0);
    return visibleFlow(memberFlow(tasks, conversation, details), count, focusAttempt?.attemptId, replyCount);
  }, [tasks, conversation, details, count, focusAttempt?.attemptId]);
  const processFor = useMemo(() => memberProcessFor(flow.rows, details, conversation), [flow, details, conversation]);
  function showEarlier() {
    if (flow.earlier > 0) setCount(n => n + windowSize);
    else void history.loadEarlier().then(found => { if (found) setCount(n => n + windowSize); });
  }
  return <section className="agent-tasks__page project-member-page" onKeyDown={event => {
    if (event.key === 'Escape' && !event.defaultPrevented && !event.nativeEvent.isComposing && !event.repeat) { event.preventDefault(); back(); }
  }}>
    <header className="document-preview__toolbar agent-tasks__toolbar">
      {!inDialog && <><IconButton icon="chevronLeft" size="compact" aria-label={tr('memberHistory.back')} aria-keyshortcuts="Escape" onClick={back} />
      <UiIcon name="subagents" size={16} /></>}
      {data ? <MemberHistoryHeading data={data} language={language} conversation={conversation} scopedTasks={snapshot?.tasks} /> : <strong>{tr('memberHistory.title')}</strong>}
      {data && <IconButton icon="info" size="compact" aria-pressed={showDetails}
        aria-label={t(language, 'collaboration.memberHistoryPage.taskDetails')} title={t(language, 'collaboration.memberHistoryPage.taskDetails')}
        onClick={()=>setShowDetails(open=>!open)}/>}
      {inDialog && <CloseButton aria-label={t(language,'window.close')} onClick={back}/>}
    </header>
    <AgentReaderBody viewKey={JSON.stringify([projectId,scopeSessionId,memberId,focusAttempt?.attemptId,focusAttempt?.anchor])}
      active={active} ready={!!data || !!error} addressed={!!focusedTask} language={language} className="project-member-history">
      {error ? <CollaborationErrorNotice language={language} error={error} onRetry={history.retry}/> :
        !data ? <p role="status">{tr('loading')}</p> : <>
          {focusAttempt && !focusedTask && <p role="status">{tr(history.checkedFocus ? 'memberHistory.missingAttempt' : 'loading')}</p>}
          {!flow.rows.length && !conversation?.assistantDraft && <p>{tr('memberHistory.empty')}</p>}
          {(flow.earlier > 0 || view?.nextBefore) && <Button size="compact" data-member-history-earlier
            disabled={history.readingEarlier} onClick={showEarlier}>{tr(history.readingEarlier ? 'loading' : 'memberReading.earlier')}</Button>}
          {history.refreshError && <CollaborationErrorNotice language={language} error={history.refreshError} onRetry={history.retryRefresh}/>}
          {history.olderError && <CollaborationErrorNotice language={language} error={history.olderError} onRetry={showEarlier}/>}
          <div data-member-flow className="member-message-flow">
            {memberReadingScopes(flow.rows,scopeSessionId,data.member.sessionId).map(source=>
              <ConversationReadingLinks key={source.key} sessionId={source.sessionId} absoluteOnly={source.absoluteOnly} language={language}>
              <ReaderProcessRows rows={source.rows} processFor={processFor} sessionId={source.sessionId} language={language} renderRow={row=>{
              if(row.kind==='assignment') return <TaskAnnouncement key={row.key} task={row.task} language={language}/>;
              if(row.kind==='loopInput') return <LoopInput key={row.key} row={row} language={language}/>;
              if(row.kind==='loopMail') return <MemberMail key={row.key} row={row} language={language} initiallyOpen/>;
              if(row.kind==='session') return conversation && <MemberConversationRow key={row.key} row={row} projection={conversation} language={language}/>;
              if(row.kind==='tools') return <MemberToolGroup key={row.key} row={row} projectId={projectId} scopeSessionId={scopeSessionId}
                memberId={memberId} language={language} active={active} openItems={openToolItems}
                onItemExpanded={(key,open) => setOpenToolItems(previous => {
                  const next = new Set(previous);
                  if (open) next.add(key); else next.delete(key);
                  return next;
                })}
                expanded={openTools.has(row.key) || row.items.some(tool => openTools.has(tool.key))} onExpanded={open => setOpenTools(previous => {
                  const next = new Set(previous);
                  for (const key of [row.key,...row.items.map(tool => tool.key)]) {
                    if (open) next.add(key); else next.delete(key);
                  }
                  return next;
                })}/>;
              if(row.kind==='reply') return <AttemptMessage key={row.key} row={row} language={language} active={active}/>;
              return <MemberAttempt key={row.key} target={{projectId,scopeSessionId,memberId}} task={row.task} attempt={row.attempt}
                delivery={row.delivery} showDetails={showDetails} detail={details.get(row.attempt.id)} publish={publish}
                changePage={changePage}
                focusRequest={focusedTask?.id===row.task.id && focusAttempt?.attemptId===row.attempt.id ? focusAttempt : undefined}
                renderAttemptControls={renderAttemptControls} active={active} language={language}/>;
            }}/></ConversationReadingLinks>)}
            {conversation?.assistantDraft && <ConversationReadingLinks sessionId={conversation.sessionId} language={language}>
              <MemberDraft projection={conversation} language={language}/></ConversationReadingLinks>}
          </div>
        </>}
    </AgentReaderBody>
  </section>;
}

export function MemberHistoryHeading({ data, language, conversation, scopedTasks }: {
  data: CollaborationMemberHistory; language: UiLanguage; conversation?: SessionProjection | null; scopedTasks?: CollaborationTask[];
}) {
  const tr = projectText(language);
  const { member } = data;
  const tasks = scopedTasks?.filter(task => task.memberId === member.id) ?? data.tasks;
  const current = tasks.map(task => activeTaskAttempt(task)).filter(a => a !== undefined);
  const status = member.historical ? 'memberHistory.historical' : member.enabled === false ? 'disabled' : current.find(a => a.status === 'waiting')?.status ??
    current.find(a => a.status === 'running')?.status ?? current[0]?.status ?? 'idle';
  const assigned = [...new Set(current.map(effectiveAttemptModel).filter(Boolean))];
  const model = conversation?.agentContext?.model?.model || (current.length ? assigned.join(' · ') :
    member.model || member.templateModel || member.registrationDefaults?.model);
  return <><strong className="project-member-heading-name">{member.name}</strong>
    {conversation ? <SessionRunStatus language={language} run={conversation.run} /> :
      <small className="project-status" data-status={status}>{tr(status)}</small>}
    {model && <span className="agent-tasks__model" title={tr(member.historical ? 'memberHistory.lastModel' :
      assigned.length ? 'memberHistory.activeModel' : 'memberHistory.defaultModel')}>
      <span>{model}</span>
    </span>}</>;
}

function MemberAttempt({target,task,attempt,delivery,showDetails,detail,publish,changePage,active,language,focusRequest,renderAttemptControls}: {
  target: MemberHistoryTarget; task: CollaborationTask; attempt: CollaborationAttempt; delivery:ReturnType<typeof resolveAttemptDelivery>; showDetails:boolean;
  changePage: PageChange;
  detail?: AttemptReading; publish(reply:AttemptDetail):void; active:boolean; language:UiLanguage;
  focusRequest?: FocusAttempt; renderAttemptControls?:AttemptControls;
}) {
  const tr=projectText(language);
  const taskId=task.id;
  const anchor=useRef<HTMLDivElement>(null);
  const focusAnchor=focusRequest?.anchor;
  useLayoutEffect(()=>{
    if(active && focusRequest && !focusAnchor) {
      anchor.current?.focus({preventScroll:true});
      anchor.current?.scrollIntoView({block:'nearest'});
    }
  },[active,focusRequest,focusAnchor]);
  useAttemptAnchor(anchor,focusRequest,active);
  const [error, setError] = useState('');
  const [retry, setRetry] = useState(0);
  const [retrying, setRetrying] = useState(false);
  const { projectId, scopeSessionId, memberId } = target;
  const visible = active;
  const follow = activeTaskAttempt(task)?.id === attempt.id;
  const refresh = useRef<(() => Promise<void>) | null>(null);
  useEffect(() => {
    if (!visible) return;
    const controller = new AbortController();
    refresh.current = projectAttemptReader({ projectId, scopeSessionId, memberId, taskId, attemptId:attempt.id }, controller.signal,
      reply => { publish(reply); setError(''); setRetrying(false); },
      cause => { setError(String(cause)); setRetrying(false); }, follow);
    return () => { controller.abort(); refresh.current = null; };
  }, [projectId, scopeSessionId, memberId, taskId, attempt.id, visible, follow, publish, retry]);
  // The attempt reader owns live following. A session-wide bus sequence cannot
  // tell us that this attempt changed, and sealed attempts don't follow that clock.
  const revision = JSON.stringify([attempt.review, attempt.supervision, attempt.commandEvidence, attempt.historySource, attempt.executionBackend, attempt.replyTo]);
  useEffect(() => { void refresh.current?.(); }, [projectId, scopeSessionId, memberId, taskId, attempt.id, visible, follow, attempt.status, attempt.result, revision, retry]);
  const current = detail?.attempt ?? attempt;
  const retryRead=()=>{setError('');setRetrying(true);setRetry(n=>n+1);};
  const [readingOlder,setReadingOlder]=useState(false);
  const [archiveError,setArchiveError]=useState<{kind:'activity'|'mail';message:string}>();
  const olderRead=useRef<AbortController|null>(null);
  useEffect(()=>{setReadingOlder(false);return ()=>{olderRead.current?.abort();olderRead.current=null;};},[visible]);
  const before=detail?.activityPage ? detail.activityPage.before : detail?.nextBeforeActivitySequence;
  const beforeMail=detail?.mailPage ? detail.mailPage.before : detail?.nextBeforeCommunicationSequence;
  async function loadEarlier(kind:'activity'|'mail') {
    const boundary=kind==='activity'?before:beforeMail;
    if (!visible || olderRead.current || boundary==null) return;
    const controller=new AbortController();
    olderRead.current=controller;
    changePage(attempt.id, kind, boundary);
    setReadingOlder(true);
    setArchiveError(undefined);
    try {
      const reply=await readProjectAttempt({...target,taskId,attemptId:attempt.id},controller.signal,undefined,
        kind==='activity'?boundary:undefined,kind==='mail'?boundary:undefined);
      if(!controller.signal.aborted) changePage(attempt.id, kind, boundary, reply);
    } catch(cause) {
      if(!controller.signal.aborted) setArchiveError({kind,message:String(cause)});
    } finally {
      if(olderRead.current===controller) {olderRead.current=null;setReadingOlder(false);}
    }
  }
  const fileRows=detail?.fileApprovals ?? [];
  const firstLevelFile=(row:typeof fileRows[number])=>row.state==='human' || row.state==='failed' || focusAnchor==='file:'+row.approvalId;
  const fileCard=(row:typeof fileRows[number])=><MemberFileApproval key={row.approvalId} record={row} language={language}
    projectId={projectId} scopeSessionId={scopeSessionId} refresh={retryRead}/>;
  const expanded=showDetails || !!focusRequest;
  return <div data-task-id={taskId} data-attempt-id={attempt.id} ref={anchor} tabIndex={-1} className="member-flow-attempt">
    {before!=null && <Button size="compact" disabled={readingOlder} onClick={()=>void loadEarlier('activity')}>{tr('memberReading.earlierActivity')}</Button>}
    {beforeMail!=null && <Button size="compact" disabled={readingOlder} onClick={()=>void loadEarlier('mail')}>
      {t(language, 'collaboration.memberHistoryPage.earlierMessages')}</Button>}
    {archiveError && <CollaborationErrorNotice language={language} error={archiveError.message} onRetry={()=>void loadEarlier(archiveError.kind)}/>}
    {current.status==='succeeded' && current.result && <div data-attempt-anchor="delivery" tabIndex={-1}>
      <ReadingMessage author="assistant" text={delivery?.text ?? current.result} itemId={delivery?.itemId ?? current.deliveryItemId}/>
    </div>}

    {current.registration?.kind==='native' && current.sessionId && current.runId && current.sessionId!==scopeSessionId && follow && isAttemptActive(current.status)
      && <NativeDecisionCard key={current.runId} attempt={current} active={visible} language={language}/>}
    {error ? <CollaborationErrorNotice language={language} error={error} onRetry={retryRead}/> :
      visible && <MemberAttemptHistoryNotice detail={detail} attempt={current} retrying={retrying} follow={follow}
        language={language} onRetry={retryRead}/>}
    {detail?.vendorInputs?.filter(question=>expanded || question.status==='pending').map(question=>
      <ConversationSessionScope.Provider key={question.interactionId} value={question.vendorSessionId}>
        <InteractionCard language={language} interaction={question} onRespond={response=>collaboration.answerVendorInput(projectId,question,response)}
          renderError={cause=><CollaborationErrorNotice language={language} error={cause}/>}/>
      </ConversationSessionScope.Provider>)}
    {fileRows.filter(firstLevelFile).map(fileCard)}
    {current.status==='failed' && <AttemptFailure attempt={current} language={language}/>}
    {expanded && fileRows.filter(row=>!firstLevelFile(row)).map(fileCard)}
    {expanded && <div className="member-attempt-meta">
      {current.status !== 'succeeded' && current.status !== 'failed' &&
        <span className="member-flow-meta" role="status">{tr(current.status)}</span>}
      {current.executionBackend?.kind === 'vendor-cli' && <small className="member-flow-meta" data-execution-backend="vendor-cli">
        {t(language, 'collaboration.memberHistoryPage.cliManaged')}</small>}
      {current.executionBackend?.kind==='achbit-windows-lpac'  && <small className="member-flow-meta" data-execution-backend="achbit-windows-lpac">
        {tr('memberReading.windowsLpac')} · {t(language, current.executionBackend.networkAccess ? 'agent.tool.shell.networkGranted' : 'agent.tool.shell.networkOffline')}
      </small>}
      {visible && current.registration?.kind==='native' && current.sessionId && current.runId &&
        <MemberRequests target={{projectId,scopeSessionId,memberId,taskId,attemptId:current.id}}
          run={current.runId} session={current.sessionId} status={current.status} language={language}/>}
      {renderAttemptControls?.(task,current)}
    </div>}
    {!expanded && current.status==='queued' && <span className="member-flow-meta member-attempt-queued" role="status">{tr('queued')}</span>}
  </div>;
}

export function MemberAttemptHistoryNotice({ detail, attempt, retrying, follow, language, onRetry }: {
  detail?: AttemptDetail; attempt: CollaborationAttempt; retrying: boolean; follow: boolean;
  language: UiLanguage; onRetry(): void;
}) {
  if (attempt.registration.kind === 'native') return null;
  const tr = projectText(language);
  const source = detail?.attempt.historySource;
  if (!detail || retrying || (source?.reason === 'pending' && follow && isAttemptActive(attempt.status))) {
    return <small role="status" data-member-history-read="loading" aria-busy="true">{tr('memberHistory.loadingActivity')}</small>;
  }
  if (source?.kind !== 'unavailable' || (source.reason === 'liveOnly' && detail.activity?.length)) return null;
  const retryable = !['unsupported', 'legacyEphemeral', 'legacyUnbound', 'liveOnly'].includes(source.reason ?? '');
  return <div data-member-history-read="unavailable" className="member-flow-history-state">
    <small role="status">{tr('memberHistory.sourceUnavailable')}</small>
    {retryable && <Button size="compact" onClick={onRetry}>{tr('memberHistory.retryActivity')}</Button>}
  </div>;
}
