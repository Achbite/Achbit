import {useContext, useLayoutEffect, useRef, useState} from 'react';
import {createPortal} from 'react-dom';
import type {CollaborationSnapshot} from '@achbit/protocol';
import type {UiLanguage} from '../../i18n';
import {Button, CloseButton, NativeSelect, PanelHeader} from '../../ui-components';
import {GraphTarget, SetActiveGraphSession, SideBySide} from './TeamGraphRegion';
import {projectText} from './projectView';
import {Diagram} from './TeamDiagram';
import {teamNodes, teamLinks, changedMember, previewLinks, type LinkDraft, type Layer, type TeamNode} from './teamRelations';
import {reportingCandidates} from './TemplateLibrary';
import {collaboration} from '../../services/collaboration';
import {useInterfaceReloadGuard} from '../../services/interfaceReload';
import {CollaborationErrorNotice} from './CollaborationErrorNotice';
import './teamGraph.css';

type Props={snapshot:CollaborationSnapshot; language:UiLanguage; refresh?():void};
type Tr=ReturnType<typeof projectText>;
type Tab=Layer|'orders';

export function TeamGraphPanel(props:Props & {close():void}) {
  const dock=useContext(GraphTarget);
  const sideBySide=useContext(SideBySide);
  const target=sideBySide && dock?.sessionId===props.snapshot.scopeSessionId ? dock : null;
  const setShown=useContext(SetActiveGraphSession);
  useLayoutEffect(()=>{
    if(!target) return;
    setShown(target.sessionId);
    return ()=>setShown(null);
  },[target,setShown]);
  // Keep the draft mounted when a resize moves the diagram between the rail and main pane.
  return <TeamGraph key={props.snapshot.scopeSessionId} {...props} target={target?.element}/>;
}

function TeamGraph({snapshot,language,close,refresh,target}:Props & {close():void;target?:HTMLDivElement}) {
  const tr=projectText(language);
  const [layer,setLayer]=useState<Tab>('reporting');
  const [selection,setSelection]=useState('');
  const [draft,setDraft]=useState<LinkDraft>();
  const [editing,setEditing]=useState<'manager'|'contacts'>('manager');
  const [busy,setBusy]=useState(false);
  const [error,setError]=useState('');
  const [saved,setSaved]=useState(false);
  const pane=useRef<HTMLElement>(null);
  const nodes=teamNodes(snapshot);
  const focus=nodes.findIndex(n=>n.member.id===selection);
  const selected=nodes[focus];
  const name=(n:TeamNode)=>n.label+' '+n.member.name;
  const reporting=teamLinks(nodes,snapshot,'reporting');
  const links=layer==='orders'?[]:layer==='reporting'?
    draft ? previewLinks(nodes,reporting,draft):reporting : teamLinks(nodes,snapshot,layer);
  const visible=links.filter(edge=>focus<0 || edge.from===focus || edge.to===focus);
  const dense=links.length>Math.max(nodes.length*2,14);
  const drawn=!dense ? links : focus>=0 ? visible : layer==='reporting'
    ? links.filter(e=>!e.contact) : links.filter(e=>e.from===0 || e.to===0);
  const candidates=new Set(reportingCandidates(nodes.map(n=>n.member),selection).map(m=>m.id));
  const dirty=!!draft && (draft.managerId!==draft.base.managerId || draft.contacts.size>0);
  useInterfaceReloadGuard(dirty,tr('graph.edit'),busy);
  useLayoutEffect(()=>{
    pane.current?.focus({preventScroll:true});
    if(target) target.scrollTop=0;
    else pane.current?.scrollIntoView({block:'nearest'});
  },[target]);
  function cancel() {setDraft(undefined);setError('');}
  function begin() {
    if(!selected) return;
    setSaved(false);setLayer('reporting');
    setEditing(focus===0?'contacts':'manager');
    setDraft({base:selected.member,managerId:selected.member.managerId,contacts:new Map()});
  }
  function disabled(i:number) {
    if(!draft) return false;
    const m=nodes[i]!.member;
    return busy || i===focus || (!!m.lifecycle && m.lifecycle!=='active') ||
      (editing==='manager' && (!m.enabled || !candidates.has(m.id)));
  }
  function chosen(i:number) {
    if(!draft) return focus===i;
    const m=nodes[i]!.member;
    return editing==='manager' ? m.id===draft.managerId :
      draft.contacts.get(m.id)?.enabled ?? (draft.base.contacts.includes(m.id) && m.contacts.includes(draft.base.id));
  }
  function select(i:number) {
    setSaved(false);
    const m=nodes[i]!.member;
    if(!draft) {setSelection(i===focus?'':m.id);return;}
    if(disabled(i)) return;
    if(editing==='manager') {setDraft({...draft,managerId:m.id});return;}
    const contacts=new Map(draft.contacts);
    if(contacts.has(m.id)) contacts.delete(m.id);
    else contacts.set(m.id,{enabled:!chosen(i),revision:m.revision});
    setDraft({...draft,contacts});
  }
  async function save() {
    if(!dirty || busy || !selected || !snapshot.scopeSessionId) return;
    setBusy(true);setError('');
    try {
      const updates=Array.from(draft.contacts,([id,{revision}])=>({id,revision}));
      await collaboration.saveMember(snapshot.projectId,changedMember(draft),false,snapshot.scopeSessionId,false,updates);
      setDraft(undefined);setSaved(true);refresh?.();
    } catch(cause) {setError(String(cause));} finally {setBusy(false);}
  }
  const label=layer==='reporting'?'manager':layer==='direct'?'graph.ask':'graph.assign';
  const unpaired=links.some(e=>e.contact && !e.both);
  const ordered=visible.map(edge=>edge.both && edge.from>edge.to ? {...edge,from:edge.to,to:edge.from}:edge)
    .sort((a,b)=>Number(a.contact)-Number(b.contact) || a.from-b.from || a.to-b.to);
  const display=focus<0 ? ordered.slice(0,18) : ordered;
  const graph=<section className="team-graph" tabIndex={-1} ref={pane} aria-label={tr('graph.title')}
    onKeyDown={e=>{if(e.key==='Escape' && !e.nativeEvent.isComposing){
      e.stopPropagation();e.preventDefault();if(!busy) draft?cancel():close();
    }}}>
    <PanelHeader><strong>{tr('teamSize',{count:nodes.length-1})}</strong>
      <CloseButton aria-label={tr('close')} disabled={busy} onClick={draft?cancel:close}/>
    </PanelHeader>
    <small>{tr('graph.stats',{id:snapshot.scopeSessionId?.replace(/^session:/,'').slice(0,8) || '',tasks:snapshot.tasks.length,events:snapshot.busEventCount??snapshot.events.length})}</small>
    <div className="team-graph-tabs">{(['reporting','direct','delegation','orders'] as const).map(tab=>
      <Button key={tab} size="compact" disabled={!!draft} aria-pressed={tab===layer} onClick={()=>{setLayer(tab);setSaved(false)}}>{tr('graph.'+tab)}</Button>)}
    </div>
    {layer==='orders'? <TeamOrders snapshot={snapshot} language={language}/> : <>
      <div className="team-graph-legend">
        <span><b>⟶</b> {tr(label)}</span>
        {layer==='reporting' && <span><b>⤎⤏</b> {tr('mutualContacts')}</span>}
        {unpaired && <span><b>⇢</b> {tr('graph.oneWay')}</span>}
      </div>
      {draft ? <div className="team-graph-toolbar">
        <strong>{tr('graph.editing',{name:selected ? name(selected):draft.base.name})}</strong>
        <div className="team-graph-tabs">
          {focus>0 && <Button size="compact" disabled={busy} aria-pressed={editing==='manager'} onClick={()=>setEditing('manager')}>{tr('manager')}</Button>}
          <Button size="compact" disabled={busy} aria-pressed={editing==='contacts'} onClick={()=>setEditing('contacts')}>{tr('mutualContacts')}</Button>
        </div>
        <Button size="compact" disabled={busy} onClick={cancel}>{tr('cancel')}</Button>
        <Button variant="primary" size="compact" disabled={busy || !dirty || !selected} onClick={()=>void save()}>{tr('save')}</Button>
        <small>{tr(editing==='manager'?'graph.pickManager':'graph.pickContacts')} · {tr('onlySession')}</small>
      </div> : <div className="team-graph-toolbar">
        {selected ? <><strong>{name(selected)}</strong>
          <Button size="compact" onClick={()=>setSelection('')}>{tr('graph.reset')}</Button>
          <Button size="compact" variant="secondary" onClick={begin}>{tr('graph.edit')}</Button></> :
          <small>{tr(!dense ? 'graph.select' : layer==='reporting' ? 'graph.denseReports':'graph.denseRoutes')}</small>}
        {saved && <small role="status">{tr('graph.updated')}</small>}
      </div>}
      {error && <CollaborationErrorNotice error={error} language={language}/>}
      <div className="team-graph-scroll"><Diagram tr={tr} nodes={nodes} links={drawn} reporting={reporting}
        focus={focus} select={select} disabled={disabled} chosen={chosen}/></div>
      {!visible.length && <small>{tr('graph.noEdges')}</small>}
      {([label,'mutualContacts','graph.oneWay'] as const).map((key,i)=>{
        const edges=display.filter(e=>!e.contact?i===0:e.both?i===1:i===2);
        return edges.length>0 && <div className="team-graph-pairs" key={key}>
          <strong>{tr(key)}</strong>
          {edges.map(({from,to,both})=><span key={from+'-'+to} title={name(nodes[from]!)+' / '+name(nodes[to]!)}>
            {nodes[from]!.label} <b>{both?'↔':'→'}</b> {nodes[to]!.label}
          </span>)}
        </div>;
      })}
      {visible.length>display.length && <small>{tr('graph.others',{count:visible.length-display.length})}</small>}
      {layer!=='reporting' && <small>{tr('graph.scope')}</small>}
    </>}
  </section>;
  return target ? createPortal(graph,target) : graph;
}

function TeamOrders({snapshot,language}:Props) {
  const tr=projectText(language);
  const orders=Array.from(new Set(snapshot.tasks.map(t=>t.classic?.orderId??t.id)));
  const [selected,setSelected]=useState('');
  const order=orders.includes(selected) ? selected : orders.at(-1);
  const tasks=snapshot.tasks.filter(t=>(t.classic?.orderId??t.id)===order);
  const taskIds=new Set(tasks.map(t=>t.id));
  const events=snapshot.events.filter(e=>(e.taskId && taskIds.has(e.taskId)) ||
    e.payload.orderId===order || (Array.isArray(e.payload.orderIds) && e.payload.orderIds.includes(order)));
  if(!order) return <p>{tr('noTasks')}</p>;
  return <>
    {orders.length>1 && <NativeSelect aria-label={tr('graph.orders')} value={order} onChange={e=>setSelected(e.target.value)}>
      {orders.map(key=><option key={key} value={key}>{key.slice(0,8)} · {snapshot.tasks.find(t=>t.id===key)?.title.slice(0,54)}</option>)}
    </NativeSelect>}
    {tasks.map(task=><div key={task.id} className="team-graph-pairs">
      <strong>{snapshot.members.find(m=>m.id===task.memberId)?.name ?? task.memberId}</strong>
      {task.classic && <span>{tr('bus.state.'+task.classic.stage)}</span>}
      <span>{tr(task.status)}</span>
      {task.attempts.at(-1)?.review?.status==='accepted' && <span>{tr('graph.signed')}</span>}
    </div>)}
    <small>{tr('graph.recent')}</small>
    <ol className="team-graph-events">{events.map(e=><li key={e.sequence}>
      <small>#{e.sequence} · {new Date(e.createdAt).toLocaleTimeString(language)}</small>
      <span>{tr(e.category==='communication'?'bus.message':'bus.status')}</span>
      <span>{e.type.startsWith('classic.') ? tr('event.'+e.type) : e.messageType || e.type}</span>
    </li>)}</ol>
  </>;
}
