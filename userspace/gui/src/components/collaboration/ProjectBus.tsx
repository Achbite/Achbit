import {useId, useRef, useState} from 'react';
import type {CollaborationEvent, CollaborationMember, CollaborationTask} from '@achbit/protocol';
import type {UiLanguage} from '../../i18n';
import {Button, DisclosureSummary, UiIcon} from '../../ui-components';
import {useDismissibleLayer} from '../shared/useDismissibleLayer';
import {projectText} from './projectView';

type Filter = {agents: string[]; words: string};
type Category = 'all' | 'communication' | 'status';
type Tr = ReturnType<typeof projectText>;
const emptyFilter: Filter = {agents:[],words:''};

const busPhases: Record<string,string> = {
  'task.created':'dispatch', 'attempt.queued':'dispatch', 'task.cancel.requested':'execution',
  'attempt.running':'execution', 'attempt.waiting':'execution', 'member.waiting':'execution', 'member.resumed':'execution',
  'task.result':'delivery', 'attempt.succeeded':'delivery', 'attempt.cancelled':'closure', 'attempt.failed':'closure',
  'attempt.opinion.requested':'review', 'attempt.opinion.returned':'review', 'attempt.review.assigned':'review',
  'attempt.reviewed':'review', 'message.review.submitted':'review', 'message.review.decided':'review',
  'message.acknowledged':'receipt', 'message.undeliverable':'receipt',
};

function eventFacts(e: CollaborationEvent) {
  const p = e.payload;
  const fact = (key:string) => typeof p[key] === 'string' ? p[key] as string : '';
  const nested = p.message && typeof p.message === 'object' && !Array.isArray(p.message) ? p.message as Record<string,unknown> : {};
  const fallback = fact('to') || fact('targetId') || (e.type === 'task.created' || e.type === 'message.acknowledged' ? e.memberId : '');
  return {
    category:e.toStatus || /^(attempt\.(queued|running|waiting|failed|succeeded|cancelled)|member\.(waiting|resumed))$/.test(e.type) ? 'status' : 'communication',
    sender:e.senderId || fact('from') || fact('requestedBy'),
    recipients:e.recipientIds ?? (Array.isArray(p.to) ? p.to.filter((id):id is string=>typeof id==='string') : fallback ? [fallback] : []),
    title:fact('subject') || fact('title') || (typeof nested.title==='string' ? nested.title : ''),
    body:fact('text') || fact('note') || (typeof nested.text==='string' ? nested.text : ''),
    stage:fact('stage'), type:e.messageType || fact('messageType') || fact('type') || e.type, reply:fact('replyTo'),
  };
}

export function filterProjectEvents(events: CollaborationEvent[], tasks: CollaborationTask[], category: Category, filter: Filter) {
  const titles = new Map(tasks.map(t=>[t.id,t.title]));
  const words=filter.words.trim().toLocaleLowerCase().split(/\s+/).filter(Boolean);
  return events.filter(e => {
    const f=eventFacts(e), people=[e.memberId,f.sender,...f.recipients];
    const text = [f.title,f.body,e.taskId && titles.get(e.taskId)].filter(Boolean).join(' ').toLocaleLowerCase();
    return (category==='all' || f.category===category) && (!filter.agents.length || filter.agents.some(id=>people.includes(id))) &&
      words.every(word=>text.includes(word));
  }).slice().reverse();
}

type RowProps = {event:CollaborationEvent; members:CollaborationMember[]; task?: CollaborationTask; inspect(id:string):void; tr:Tr; name(id:string):string;
  open(a:{taskId:string;attemptId:string}):void; language?:UiLanguage};
export function EventRow({event,members,task,inspect,tr,name,open,language}:RowProps) {
  const f=eventFacts(event), state=f.category==='status';
  const phaseKey=busPhases[f.type] ?? busPhases[event.type];
  const stage=f.stage || (phaseKey ? tr('bus.phase.'+phaseKey) : '');
  const label=state?'status':event.type==='task.created'?'assigned':f.type==='task.result'?'delivery':
    phaseKey==='review'?'review':f.reply?'reply':event.payload.expectsReply===true || /(?:^|\.)(request|question)$/.test(f.type)?'question':'message';
  const statusName=(value:string)=>{const translated=tr(value);return translated.startsWith('collaboration.')?value:translated;};
  const targets=f.recipients.map(name);
  const route=state ? [event.memberId && name(event.memberId),[event.fromStatus,event.toStatus].filter((x):x is string=>!!x).map(statusName).join(' → ')].filter(Boolean).join(' · ') :
    [f.sender && name(f.sender), targets.length>1? tr('bus.andOthers',{name:targets[0]!,n:targets.length}):targets[0]].filter(Boolean).join(' → ');
  const stamp=new Date(event.createdAt);
  // A task creation refers to its first attempt even after retries. Never redirect an old event to the latest run.
  const attemptId=event.attemptId || (event.type==='task.created' || task?.attempts.length===1 ? task?.attempts[0]?.id : undefined);
  const objects=state ? (event.memberId ? [{role:'subject',id:event.memberId}] : []) :
    [...(f.sender?[{role:'sender',id:f.sender}]:[]),...f.recipients.map(id=>({role:'recipient',id}))];
  return <li><details className="project-bus-event"><DisclosureSummary><span className="project-event-summary">
    <span className="project-bus-line"><span className="project-bus-type" data-tone={label}>{tr('bus.'+label)}</span>
      {stage && <small>{stage}</small>}<time dateTime={event.createdAt}>{stamp.toLocaleTimeString(language,{hour:'2-digit',minute:'2-digit'})}</time></span>
    <span className="project-bus-route">{route}</span></span></DisclosureSummary>
    <div className="project-bus-body">
      {(f.title || task?.title) && <strong>{f.title || task?.title}</strong>}
      {event.taskId && attemptId ? <Button size="compact" className="project-bus-session-link" onClick={()=>open({taskId:event.taskId!,attemptId})}>
        <UiIcon name="activity" size={13}/>{tr('bus.openExecution')}</Button> : task &&
        <Button size="compact" onClick={()=>inspect(task.memberId)}>{tr('memberHistory.open',{name:name(task.memberId)})}</Button>}
      <small>{f.type} · {stamp.toLocaleString(language)} · #{event.sequence}</small>
      {f.body && <details><DisclosureSummary>{tr('messageBody')}</DisclosureSummary><p>{f.body}</p></details>}
      {objects.map(({role,id})=>{
        const member=members.find(m=>m.id===id);
        return <details key={role+':'+id}><DisclosureSummary><small>{tr('bus.'+role)}</small><strong>{name(id)}</strong></DisclosureSummary>
          {member?.roleDescription && <p>{member.roleDescription}</p>}
          <code>{id}</code>{member && <Button size="compact" data-history-member={id} onClick={()=>inspect(id)}>{tr('memberHistory.open',{name:member.name})}</Button>}
        </details>;
      })}
      {f.reply && <p>{tr('replyTo')} · {f.reply}</p>}
    </div>
  </details></li>;
}

function FilterMenu({members, filter, apply, tr}:{members:CollaborationMember[];filter:Filter;apply(value:Filter):void;tr:Tr}) {
  const [draft,setDraft]=useState<Filter|null>(null);
  const [above,setAbove]=useState(false);
  const trigger=useRef<HTMLButtonElement>(null), root=useRef<HTMLDivElement>(null);
  const id=useId();
  const close=()=>{setDraft(null);trigger.current?.focus({preventScroll:true});};
  useDismissibleLayer({open:!!draft,roots:[root],trigger,escapeCapture:true,onDismiss:()=>setDraft(null)});
  return <div className="project-bus-filter" ref={root}>
    <Button ref={trigger} size="compact" aria-expanded={!!draft} aria-haspopup="dialog" aria-controls={id}
      onClick={()=>{const rect=trigger.current?.getBoundingClientRect();
        setAbove(!!rect && window.innerHeight-rect.bottom<300 && rect.top>window.innerHeight-rect.bottom);
        setDraft(draft?null:{...filter,agents:[...filter.agents]});
      }}><UiIcon name="adjustments" size={13}/>{tr('bus.filter')}
      {!!(filter.agents.length || filter.words) && <span aria-label={tr('bus.activeFilter')}>{filter.agents.length+Number(Boolean(filter.words))}</span>}</Button>
    {draft && <form id={id} role="dialog" aria-label={tr('bus.filter')} className="project-bus-filter-menu" data-above={above || undefined} onSubmit={event=>{
      event.preventDefault();apply({...draft,words:draft.words.trim()});close();
    }}>
      <label>{tr('bus.keywords')}<input autoFocus type="search" value={draft.words} onChange={event=>setDraft({...draft,words:event.target.value})}/></label>
      <fieldset><legend>{tr('bus.agents')}</legend>{members.map(m=><label key={m.id}>
        <input type="checkbox" checked={draft.agents.includes(m.id)} onChange={event=>setDraft({...draft,agents:event.target.checked?[...draft.agents,m.id]:draft.agents.filter(id=>id!==m.id)})}/>
        {m.name}</label>)}</fieldset>
      <div className="project-actions"><Button size="compact" type="button" onClick={()=>{apply(emptyFilter);close();}}>{tr('bus.reset')}</Button>
        <Button size="compact" type="submit" variant="primary">{tr('bus.apply')}</Button></div>
    </form>}
  </div>;
}

export function ProjectBus({events,members,tasks,language,name,inspect,open,earlier,loading,loadEarlier}:{
  events:CollaborationEvent[];members:CollaborationMember[];tasks:CollaborationTask[];language:UiLanguage;
  name(id:string):string;inspect(id:string):void;open:RowProps['open'];earlier:boolean;loading:boolean;loadEarlier():void;
}) {
  const tr=projectText(language);
  const [category,setCategory]=useState<Category>('all'), [filter,setFilter]=useState(emptyFilter);
  const shown=filterProjectEvents(events,tasks,category,filter);
  return <section className="project-panel project-bus">
    <header className="project-bus-heading"><h3>{tr('bus.title')}</h3>
      <small className="project-bus-count" role="status" title={events.length ? tr('bus.range',{first:events[0]!.sequence,last:events.at(-1)!.sequence}) : undefined}>
        {tr(category==='all' && !filter.agents.length && !filter.words ? 'bus.total' : 'bus.count',{n:shown.length,total:events.length})}
      </small></header>
    <div className="project-bus-tools"><div className="project-bus-segment" role="group" aria-label={tr('eventType')}>
      {(['all','communication','status'] as const).map(key=><Button key={key} size="compact" aria-pressed={category===key} onClick={()=>setCategory(key)}>{tr('bus.'+key)}</Button>)}
    </div><FilterMenu members={members} filter={filter} apply={setFilter} tr={tr}/></div>
    {earlier && events.length>0 && <small className="project-bus-range">{tr('bus.range',{first:events[0]!.sequence,last:events.at(-1)!.sequence})}</small>}
    <ol className="project-events">{shown.map(e=><EventRow key={e.sequence} event={e} members={members}
      task={tasks.find(task=>task.id===e.taskId)} inspect={inspect} name={name} tr={tr} open={open} language={language}/>)}</ol>
    {!shown.length && <p>{tr(events.length?'noMatches':'noEvents')}</p>}
    {earlier && <Button size="compact" disabled={loading} onClick={loadEarlier}>{tr('loadHistory')}</Button>}
  </section>;
}
