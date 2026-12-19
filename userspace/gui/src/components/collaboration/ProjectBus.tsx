import {useEffect, useId, useRef, useState} from 'react';
import {collaboration} from '../../services/collaboration';
import type {CollaborationBusDetail, CollaborationBusFilter, CollaborationEventsPage, CollaborationEvent, CollaborationMember, CollaborationTask} from '@achbit/protocol';
import type {UiLanguage} from '../../i18n';
import {ReadingMarkdown} from '../local-agent/BufferedMarkdown';
import {ConversationReadingLinks} from '../local-agent/useConversationBodyLinks';
import {Button, DisclosureSummary, SegmentedControl, UiIcon} from '../../ui-components';
import {useDismissibleLayer} from '../shared/useDismissibleLayer';
import {CollaborationErrorNotice} from './CollaborationErrorNotice';
import {failureSummary, presentAssignment} from './attemptPresentation';
import {projectText} from './projectView';
import { useBusHistory } from './useBusHistory';
import {readViewState,saveViewState} from '../local-agent/readerState';

type Filter = {agents: string[]; words: string};
type SavedFilter = Filter & {objectId?:string; messageType?:string; tag?:string};
type BusScope = {projectId:string; scopeSessionId:string};
type Category = 'all' | 'communication' | 'status';
type Tr = ReturnType<typeof projectText>;
const emptyFilter: Filter = {agents:[],words:''};

const fileEventTitles:Record<string,string> = {
  'file.write.requested':'file.requested', 'file.write.deferred':'file.deferred',
  'file.write.decided':'file.decided', 'file.write.review.started':'file.reviewStarted', 'file.write.reviewed':'file.reviewed', 'file.write.finished':'file.finished',
};
const busPhases: Record<string,string> = {
  'task.created':'dispatch', 'attempt.queued':'dispatch', 'task.cancel.requested':'execution',
  'attempt.running':'execution', 'attempt.waiting':'execution', 'member.waiting':'execution', 'member.resumed':'execution',
  'task.result':'delivery', 'attempt.succeeded':'delivery', 'attempt.cancelled':'closure', 'attempt.failed':'closure',
  'attempt.opinion.requested':'review', 'attempt.opinion.returned':'review', 'attempt.review.assigned':'review',
  'member.assignment.required':'dispatch', 'project.accepted':'review', 'attempt.reviewed':'review', 'message.review.submitted':'review', 'message.review.decided':'review',
  'attempt.supervision':'review', 'failure.escalated':'review', 'team.failureReviewer.updated':'review',
  'vendor.input.requested':'execution', 'vendor.input.answered':'receipt', 'vendor.input.returned':'receipt', 'vendor.input.closed':'closure',
  'message.acknowledged':'receipt', 'message.undeliverable':'receipt',
};

function eventFacts(e: CollaborationEvent) {
  const p = e.payload;
  const fact = (key:string) => typeof p[key] === 'string' ? p[key] as string : '';
  const nested = p.message && typeof p.message === 'object' && !Array.isArray(p.message) ? p.message as Record<string,unknown> : {};
  const fallback = fact('to') || fact('targetId') || (e.type === 'task.created' || e.type === 'message.acknowledged' ? e.memberId : '');
  return {
    category:e.category ? (e.category==='state'?'status':'communication') : e.toStatus || /^(attempt\.(queued|running|waiting|failed|succeeded|cancelled)|member\.(waiting|resumed))$/.test(e.type) ? 'status' : 'communication',
    sender:e.senderId || fact('from') || fact('requestedBy'),
    recipients:e.recipientIds ?? (Array.isArray(p.to) ? p.to.filter((id):id is string=>typeof id==='string') : fallback ? [fallback] : []),
    title:fact('subject') || fact('title') || (typeof nested.title==='string' ? nested.title : ''),
    body:fact('text') || fact('note') || (typeof nested.text==='string' ? nested.text : ''),
    stage:fact('stage'), type:e.messageType || fact('messageType') || fact('type') || e.type, reply:e.replyTo || fact('replyTo'),
  };
}

function searchTerms(input: string) {
  return [...new Set(input.toLowerCase().trim().split(/\s+/).filter(Boolean))];
}

function restoreFilter(saved: SavedFilter): Filter {
  const words=[saved.words,saved.objectId,saved.messageType,saved.tag].filter(Boolean).join(' ');
  return {agents:saved.agents, words};
}

export function filterProjectEvents(events: CollaborationEvent[], tasks: CollaborationTask[], category: Category, filter: Filter) {
  const titles = new Map(tasks.map(t=>[t.id,t.title]));
  const terms = searchTerms(filter.words);
  return events.filter(event => {
    const facts=eventFacts(event), people=[event.memberId,facts.sender,...facts.recipients];
    if (category!=='all' && facts.category!==category) return false;
    if (filter.agents.length && !filter.agents.some(id=>people.includes(id))) return false;
    if (!terms.length) return true;
    const fields = [event.summary, facts.title, facts.body, event.taskId && titles.get(event.taskId),
      ...people, event.taskId, event.attemptId, event.messageId, event.deliveryId, event.eventRef, facts.reply,
      event.type, facts.type, ...(event.tags ?? [])];
    for (const [key,value] of Object.entries(event.payload)) {
      if (/(?:Id|Ids|Ref)$/.test(key) || key==='tags') {
        if (typeof value==='string') fields.push(value);
        else if (Array.isArray(value)) fields.push(...value.filter((v):v is string=>typeof v==='string'));
      }
    }
    return fields.some(field=>field && terms.some(term=>field.toLowerCase().includes(term)));
  }).slice().reverse();
}

export function originalMessageId(event: CollaborationEvent) {
  const referenced=event.payload.replyMessageId;
  if (typeof referenced==='string' && referenced) return referenced;
  if (event.type==='message.acknowledged' || event.type==='message.undeliverable' || event.type.startsWith('message.external.'))
    return event.messageId;
  if (event.type==='message.sent' && event.messageType!=='task.result')
    return event.replyTo || (typeof event.payload.replyTo==='string' ? event.payload.replyTo : undefined);
}

type RowProps = {scope?:BusScope;event:CollaborationEvent; members:CollaborationMember[]; task?: CollaborationTask; inspect(id:string):void; tr:Tr; name(id:string):string;
  open(a:{taskId:string;attemptId:string}):void; language?:UiLanguage};
export function EventRow(props:RowProps) {
  return props.scope ? <ScopedEventRow {...props} scope={props.scope}/> : eventRow(props);
}

function ScopedEventRow(props:RowProps & {scope:BusScope}) {
  const {scope,event}=props;
  const [opened,setOpened]=useState(false), [original,setOriginal]=useState(false);
  const [detail,setDetail]=useState<CollaborationBusDetail|null>(null), [error,setError]=useState('');
  const [retry,setRetry]=useState(0);
  const reference = originalMessageId(event);
  useEffect(()=>{
    setDetail(null);setError('');
    if (!opened || !scope) return;
    const controller=new AbortController();
    const target=original && reference ? {messageId:reference} : event.eventRef ? {eventRef:event.eventRef} : {sequence:event.sequence};
    void collaboration.busDetail(scope.projectId,scope.scopeSessionId,target,controller.signal)
      .then(value=>{if (!controller.signal.aborted) setDetail(value);},
        cause=>{if (!controller.signal.aborted) setError(String(cause));});
    return ()=>controller.abort();
  },[scope?.projectId,scope?.scopeSessionId,opened,original,reference,event.sequence,event.eventRef,retry]);
  return eventRow(props,{detail,error,reference,original,opened,toggle:setOpened,selectOriginal:()=>{setDetail(null);setError('');setOriginal(value=>!value);},retry:()=>setRetry(n=>n+1)});
}

function eventRow({scope,event,members,task,inspect,tr,name,open,language}:RowProps,
  source?:{detail:CollaborationBusDetail|null;error:string;reference?:string;original:boolean;opened:boolean;toggle(value:boolean):void;selectOriginal():void;retry():void}) {
  const {detail,error,original}=source ?? {};
  const reference=source?.reference;
  const f=eventFacts(event), state=f.category==='status';
  const fileTitle=fileEventTitles[event.type];
  const phaseKey=fileTitle ? 'file' : busPhases[f.type] ?? busPhases[event.type];
  const stage=phaseKey ? tr('bus.phase.'+phaseKey) : '';
  const label=state?'status':event.type==='task.created'?'assigned':f.type==='task.result'?'delivery':
    phaseKey==='review'?'review':event.type==='vendor.input.requested'?'question':event.type==='vendor.input.answered' || f.reply?'reply':event.payload.expectsReply===true || /(?:^|\.)(request|question)$/.test(f.type)?'question':'message';
  const translated=(key:string, fallback:string)=>{const label=tr(key);return label==='collaboration.'+key ? fallback : label;};
  const statusName=(value:string)=>fileTitle ? translated('file.state.'+value,tr('problem.unknownStatus')) :
    translated('bus.state.'+value,translated(value,tr('problem.unknownStatus')));
  const routeName=(id:string)=>id==='@user' ? tr('review.user') : id==='@approval-reviewer' ? tr('file.reviewer') :
    id==='@host' ? tr('problem.agentHost') : id==='@source' ? tr('source') :
    members.find(m=>m.id===id)?.name || (name(id)!==id ? name(id) : tr('problem.unknownMember'));
  const targets=f.recipients.map(routeName);
  const route=state ? [event.memberId && routeName(event.memberId),[event.fromStatus,event.toStatus].filter((x):x is string=>!!x).map(statusName).join(' → ')].filter(Boolean).join(' · ') :
    [f.sender && routeName(f.sender), targets.length>1? tr('bus.andOthers',{name:targets[0]!,n:targets.length}):targets[0]].filter(Boolean).join(' → ');
  const fileState=event.toStatus || (typeof event.payload.status==='string' ? event.payload.status : '');
  const assignment=task && presentAssignment(task,language ?? 'en-US');
  const eventTitle=translated('event.'+event.type,tr(state?'bus.status':'problem.recorded'));
  let summary=eventTitle;
  if (fileTitle) summary=tr(fileTitle)+(fileState && !state ? ' · '+statusName(fileState) : '');
  else if (event.type==='task.created' && task) summary=assignment!.heading;
  else if (event.type==='task.delivery.failed') summary=tr('event.task.delivery.failed');
  else if (f.type==='task.result') summary=tr('bus.delivery');
  else if (event.type==='attempt.failed') summary=failureSummary(event.summary===event.type ? undefined : event.summary,language ?? 'en-US');
  else if ((event.type==='message.sent' || event.type==='message.review.submitted' || event.type==='source.received') && event.summary && event.summary!==event.type) summary=event.summary;
  if (event.type==='task.created' || event.messageType==='task.reassigned') {
    if (task?.supervises) summary=assignment!.heading;
    else if (task?.reviewWake) summary=tr('bus.reviewAssignment');
    else if (task?.inboxWake) summary=tr('bus.inboxAssignment');
    else if (task?.opinionFor) summary=tr('bus.opinionAssignment');
  }
  const stamp=new Date(event.createdAt);
  // A task creation refers to its first attempt even after retries. Never redirect an old event to the latest run.
  const attemptId=event.attemptId || (event.type==='task.created' || task?.attempts.length===1 ? task?.attempts[0]?.id : undefined);
  const objects=state ? (event.memberId ? [{role:'subject',id:event.memberId}] : []) :
    [...(f.sender?[{role:'sender',id:f.sender}]:[]),...f.recipients.map(id=>({role:'recipient',id}))];
  const contentEvent=detail?.event ?? event;
  const contentFacts=detail ? eventFacts({...contentEvent,payload:detail.payload}) : f;
  const isAssignment=contentEvent.type==='task.created' || contentEvent.messageType==='task.reassigned';
  const shownTask=isAssignment && task && task.id===contentEvent.taskId ? assignment : undefined;
  const heading=original ? detail && contentFacts.title :
    (assignment?.generated ? assignment.heading : f.title || assignment?.heading);
  const availableBody=contentFacts.body || detail?.result?.text || (shownTask ? task?.title : undefined);
  const body=original && !detail ? undefined : shownTask?.generated ? shownTask.description : availableBody;
  const failed=contentEvent.type==='attempt.failed'
    || contentFacts.type==='task.result' && (detail?.payload ?? event.payload).outcome==='failed';
  const contentRoute=original && detail ? [contentFacts.sender && routeName(contentFacts.sender),
    contentFacts.recipients.map(routeName).join(', ')].filter(Boolean).join(' → ') : '';
  return <li><details className="project-bus-event" onToggle={source ? e=>{if(e.target===e.currentTarget)source.toggle(e.currentTarget.open);} : undefined}><DisclosureSummary><span className="project-event-summary">
    <span className="project-bus-line"><span className="project-bus-type" data-tone={label}>{tr('bus.'+label)}</span>
      {stage && <small>{stage}</small>}<time dateTime={event.createdAt}>{stamp.toLocaleTimeString(language,{hour:'2-digit',minute:'2-digit'})}</time></span>
    <span className="project-bus-route">{route}</span>{summary && <span>{summary}</span>}</span></DisclosureSummary>
    <div className="project-bus-body">
      {heading && heading!==body && <strong>{heading}</strong>}
      {reference && scope && <Button size="compact" aria-pressed={original} onClick={source?.selectOriginal}>{tr(original?'bus.backToEvent':'bus.openOriginal')}</Button>}
      {source?.opened && !detail && !error && !body && <small role="status">{tr('loading')}</small>}
      {contentRoute && <small>{contentRoute}</small>}
      {body && (!source || source.opened) && (failed
        ? <CollaborationErrorNotice announce={false} language={language ?? 'en-US'} error={body} summary={failureSummary(body,language ?? 'en-US')}/>
        : <ReadingMarkdown text={body}/>)}
      {error && <CollaborationErrorNotice language={language ?? 'en-US'} error={error} onRetry={source?.retry}/>}
      {event.taskId && attemptId ? <Button size="compact" className="project-bus-session-link" onClick={()=>open({taskId:event.taskId!,attemptId})}>
        <UiIcon name="activity" size={13}/>{tr('bus.openExecution')}</Button> : task && !members.some(m=>m.id===task.memberId && scope && m.sessionId===scope.scopeSessionId) &&
        <Button size="compact" onClick={()=>inspect(task.memberId)}>{tr('memberHistory.open',{name:routeName(task.memberId)})}</Button>}
      <time dateTime={event.createdAt}>{stamp.toLocaleString(language)}</time>
      <details className="project-bus-technical"><DisclosureSummary>{tr('problem.technical')}</DisclosureSummary>
        <dl className="project-fields"><dt>{tr('problem.messageType')}</dt><dd><code>{f.type}</code></dd>
          <dt>{tr('problem.recordId')}</dt><dd><code>{event.eventRef || '#'+event.sequence}</code></dd>
          {f.stage && <><dt>{tr('problem.stage')}</dt><dd>{f.stage}</dd></>}
          {f.reply && <><dt>{tr('replyTo')}</dt><dd><code>{f.reply}</code></dd></>}
          {assignment?.generated && <><dt>{tr('problem.originalTask')}</dt><dd>{task?.title}</dd></>}
        </dl>
      </details>
      {objects.map(({role,id})=>{
        const member=members.find(m=>m.id===id);
        return <details key={role+':'+id}><DisclosureSummary><small>{tr('bus.'+role)}</small><strong>{routeName(id)}</strong></DisclosureSummary>
          {member?.roleDescription && <p>{member.roleDescription}</p>}
          {member && (!scope || member.sessionId!==scope.scopeSessionId) && <Button size="compact" data-history-member={id} onClick={()=>inspect(id)}>{tr('memberHistory.open',{name:member.name})}</Button>}
        </details>;
      })}
      {detail && <div>
        {detail.deliveries.map(delivery=><div key={delivery.deliveryId}>{routeName(delivery.recipientId)} · {translated(delivery.boundary==='taskClaim' && delivery.state==='accepted' ? 'delivery.taskClaimed' : 'delivery.'+delivery.state,tr('problem.unknownStatus'))}
          {delivery.reason && <details><DisclosureSummary>{tr('problem.reviewNote')}</DisclosureSummary><p>{delivery.reason}</p></details>}</div>)}
      </div>}

    </div>
  </details></li>;
}

function FilterMenu({members, filter, apply, tr}:{members:CollaborationMember[];filter:Filter;apply(value:Filter):void;tr:Tr}) {
  const [draft,setDraft]=useState<Filter|null>(null);
  const [above,setAbove]=useState(false);
  const trigger=useRef<HTMLButtonElement>(null), root=useRef<HTMLDivElement>(null);
  const id=useId();
  const count=filter.agents.length+searchTerms(filter.words).length;
  const canReset=count>0 || (draft && (draft.agents.length>0 || draft.words.trim()!==''));
  const close=()=>{setDraft(null);trigger.current?.focus({preventScroll:true});};
  useDismissibleLayer({open:!!draft,roots:[root],trigger,escapeCapture:true,onDismiss:()=>setDraft(null)});
  return <div className="project-bus-filter" ref={root}>
    <Button ref={trigger} size="compact" aria-expanded={!!draft} aria-haspopup="dialog" aria-controls={id}
      onClick={()=>{const rect=trigger.current?.getBoundingClientRect();
        setAbove(!!rect && window.innerHeight-rect.bottom<300 && rect.top>window.innerHeight-rect.bottom);
        setDraft(draft?null:{...filter,agents:[...filter.agents]});
      }}><UiIcon name="adjustments" size={13}/>{tr('bus.filter')}
      {count>0 && <span aria-label={tr('bus.activeFilter')}>{count}</span>}</Button>
    {draft && <form id={id} role="dialog" aria-label={tr('bus.filter')} className="project-bus-filter-menu" data-above={above || undefined} onSubmit={event=>{
      event.preventDefault();apply({...draft,words:draft.words.trim()});close();
    }}>
      <label>{tr('bus.searchTerms')}<input autoFocus type="search" value={draft.words}
        placeholder={tr('bus.searchPlaceholder')} title={tr('bus.searchHint')} onChange={event=>setDraft({...draft,words:event.target.value})}/></label>
      <fieldset><legend>{tr('bus.agents')}</legend>{members.map(m=><label key={m.id}>
        <input type="checkbox" checked={draft.agents.includes(m.id)} onChange={event=>setDraft({...draft,agents:event.target.checked?[...draft.agents,m.id]:draft.agents.filter(id=>id!==m.id)})}/>
        {m.name}</label>)}</fieldset>
      <div className="project-actions">
        {canReset && <Button size="compact" type="button" onClick={()=>{apply(emptyFilter);close();}}>{tr('bus.reset')}</Button>}
        <Button size="compact" type="submit" variant="primary">{tr('bus.apply')}</Button></div>
    </form>}
  </div>;
}

export function ProjectBus({active = true,scope,events,throughSequence,historyError,total,members,tasks,language,name,inspect,open,earlier,loading,loadEarlier}:{
  active?:boolean;scope?:BusScope;events:CollaborationEvent[];throughSequence?:number;historyError?:string;total?:number;members:CollaborationMember[];tasks:CollaborationTask[];language:UiLanguage;
  name(id:string):string;inspect(id:string):void;open:RowProps['open'];earlier:boolean;loading:boolean;loadEarlier():void;
}) {
  const tr=projectText(language);
  const readingKey=scope && scope.scopeSessionId+':project-bus';
  const initial={expanded:false,category:'all' as Category,filter:emptyFilter};
  const [view,setView]=useState(()=>{
    const saved=readingKey ? readViewState(readingKey,initial) : initial;
    return {...saved,filter:restoreFilter(saved.filter)};
  });
  const {expanded,category,filter}=view;
  useEffect(()=>{
    if (readingKey) saveViewState(readingKey,view);
  },[readingKey,view]);
  const remote=Boolean(scope && (category!=='all' || filter.words));
  const queryKey=JSON.stringify([scope?.projectId,scope?.scopeSessionId,category,filter.words]);
  const [page,setPage]=useState<{key:string;tail:CollaborationEventsPage}>();
  const [pending,setPending]=useState(false),[error,setError]=useState(''),[retry,setRetry]=useState(0);
  const through=throughSequence ?? events.at(-1)?.sequence ?? 0;
  const terms=searchTerms(filter.words);
  const filters: CollaborationBusFilter = {
    category:category==='all'?undefined:category==='status'?'state':'communication',
    terms:terms.length ? terms : undefined,
  };
  useEffect(()=>{
    if (!active || !expanded || !remote || !scope) return;
    const controller=new AbortController();
    setPending(true);setError('');
    // An exclusive upper cursor asks the Host for the newest matches instead of the first 80.
    void collaboration.busPage(scope.projectId,scope.scopeSessionId,filters,controller.signal,through+1).then(p=>{
      if (controller.signal.aborted) return;
      setPage({key:queryKey,tail:{...p,throughSequence:through}});
      setPending(false);
    },cause=>{if(!controller.signal.aborted){setPending(false);setError(String(cause));}});
    return ()=>controller.abort();
  },[active,expanded,queryKey,remote,through,retry]);
  const currentPage=remote && page?.key===queryKey ? page.tail : null;
  const history=useBusHistory(queryKey, scope, currentPage, active && expanded && remote, filters);
  const source=currentPage ? history.events : events;
  const more=remote ? history.more : earlier;
  const load=remote ? history.loadEarlier : loadEarlier;
  const pageError=remote ? history.error : historyError;
  const shown=expanded ? filterProjectEvents(source,tasks,category,
    currentPage?.termsApplied ? {...filter,words:''} : filter) : [];
  const filtered=category!=='all' || Boolean(filter.agents.length || filter.words);
  const changeFilter=(value:Filter)=>{setView(previous=>({...previous,filter:value}));};
  const bus = <details className="project-panel project-bus" open={expanded} onToggle={event=>{
    if (event.target !== event.currentTarget) return;
    const value=event.currentTarget.open;
    setView(previous=>previous.expanded===value ? previous : {...previous,expanded:value});
  }}>
    <DisclosureSummary className="project-bus-heading">
      <span className="project-bus-heading-copy">
        <strong className="project-section-name">{tr('bus.title')}</strong>
        <small className="project-bus-count">{typeof total==='number' ? tr('bus.total',{n:total}) : tr('bus.loaded',{n:events.length})}</small>
      </span>
    </DisclosureSummary>
    {expanded && <><div className="project-bus-tools"><SegmentedControl aria-label={tr('eventType')}>
      {(['all','communication','status'] as const).map(key=><Button key={key} size="compact" aria-pressed={category===key} onClick={()=>{setView(previous=>({...previous,category:key}));}}>{tr('bus.'+key)}</Button>)}
    </SegmentedControl><FilterMenu members={members} filter={filter} apply={changeFilter} tr={tr}/></div>
    {filtered && source.length>0 && <small className="project-bus-range">{typeof total==='number'
      ? tr('bus.displayedMatches',{n:shown.length,total})
      : tr('bus.loadedMatches',{n:shown.length,loaded:source.length})}</small>}
    {more && source.length>0 && <small className="project-bus-range">{tr('bus.range',{first:source[0]!.sequence,last:source.at(-1)!.sequence})}</small>}
    <ol className="project-events">{shown.map(e=><EventRow key={e.sequence} scope={scope} event={e} members={members}
      task={tasks.find(task=>task.id===e.taskId)} inspect={inspect} name={name} tr={tr} open={open} language={language}/>)}</ol>
    {remote && error && <CollaborationErrorNotice language={language} error={error} onRetry={()=>setRetry(n=>n+1)}/>}
    {remote && pending && <p role="status">{tr('loading')}</p>}
    {!shown.length && !(remote && (pending || error)) && <p>{tr(events.length?'noMatches':'noEvents')}</p>}
    {pageError && <CollaborationErrorNotice language={language} error={pageError} onRetry={load}/>}
    {more && <Button size="compact" disabled={remote ? pending || history.loading : loading} onClick={load}>{tr('loadHistory')}</Button>}
    </>}
  </details>;
  return scope ? <ConversationReadingLinks sessionId={scope.scopeSessionId} language={language} absoluteOnly>{bus}</ConversationReadingLinks> : bus;
}
