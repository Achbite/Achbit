import { useEffect, useState } from 'react';
import type { CollaborationSnapshot, ConversationProject, ConversationSessionSummary } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import { collaboration, isAttemptActive } from '../../services/collaboration';
import { useSessionStatuses } from '../../state/useSessionStatuses';
import { Button, CloseButton, DisclosureSummary, ModalDialog, PanelHeader } from '../../ui-components';

type Impact={linked:boolean; members:number; tasks:number};
export function sessionMoveImpact(view:CollaborationSnapshot, projectId:string, sessionId:string):Impact {
  if(view.projectId!==projectId || view.scopeSessionId!==sessionId) throw new Error('collaboration_session_view_mismatch');
  const members=[...view.members,...(view.retiredMembers ?? [])];
  return {linked:members.length>0 || view.tasks.length>0 || view.events.length>0,
    members:members.filter(m=>m.sessionId!==sessionId).length,tasks:view.tasks.length};
}

export function useOwnedCollaboration(session:ConversationSessionSummary) {
  const [view,setView]=useState<CollaborationSnapshot|null>(null),[readError,setReadError]=useState('');
  const [revision,setRevision]=useState(0);
  useEffect(()=>{
    const projectId=session.projectId ?? session.id, controller=new AbortController();
    setReadError('');setView(null);
    void collaboration.snapshot(projectId,controller.signal,session.id).then(data=>{
      if(controller.signal.aborted) return;
      if(data.projectId!==projectId || data.scopeSessionId!==session.id) throw new Error('collaboration_session_view_mismatch');
      setView(data);
    }).catch(error=>{if(!controller.signal.aborted)setReadError(String(error));});
    return ()=>controller.abort();
  },[session.projectId,session.id,revision]);
  const current=view?.scopeSessionId===session.id && view.projectId===(session.projectId ?? session.id) ? view : null;
  return {view:current,readError,reload:()=>setRevision(value=>value+1)};
}

export function deletionScope(view:CollaborationSnapshot,root:string) {
  const members=[...view.members,...(view.retiredMembers ?? [])].filter(m=>m.sessionId!==root);
  const attempts=view.tasks.flatMap(task=>task.attempts.filter(a=>isAttemptActive(a.status))
    .map(a=>({taskId:task.id,title:task.title,memberId:task.memberId,attempt:a})));
  return {members,attempts};
}

export function SessionDeleteImpact({session,language}:{session:ConversationSessionSummary;language:UiLanguage}) {
  const {view,readError,reload}=useOwnedCollaboration(session);
  const statuses=useSessionStatuses();
  if(readError) return <div role="alert">{readError} <Button size="compact" onClick={reload}>{t(language,'collaboration.retry')}</Button></div>;
  if(!view) return <p role="status">{t(language,'achbitGui.session.readImpact')}</p>;
  const {members,attempts}=deletionScope(view,session.id);
  const sources=[{id:session.id,name:session.title || t(language,'agent.session.newTitle')},...members.flatMap(m=>m.sessionId?[{id:m.sessionId,name:m.name}]:[])];
  const runs=sources.flatMap(s=>{
    const run=statuses[s.id]?.run;
    return run && ['running','waiting','releasing','releaseFailed'].includes(run.status)?[{...s,run}]:[];
  });
  const related = members.length > 0 || attempts.length > 0;
  if (!related && !runs.length) return null;
  const counts = { members: members.length, attempts: attempts.length };
  const summary = members.length && attempts.length ? 'achbitGui.session.deleteImpact'
    : members.length ? 'achbitGui.session.deleteMembers' : 'achbitGui.session.deleteAttempts';
  return <section className="achbit-gui-delete-impact">
    {related && <details><DisclosureSummary><span>{t(language, summary, counts)}</span></DisclosureSummary>
      {members.length>0 && <p><span>{t(language, 'collaboration.slotMember')}</span> {members.map(m=>m.name).join(language==='zh-CN'?'、':', ')}</p>}
      {attempts.length>0 && <ul>{attempts.map(({title,memberId,attempt})=><li key={attempt.id}><span>{title} · {members.find(m=>m.id===memberId)?.name ?? memberId}</span>
        <span>{t(language,'collaboration.'+attempt.status)}</span></li>)}</ul>}
    </details>}
    {runs.map(({id,name,run})=><p className="achbit-gui-delete-run" key={id}><span>{name}</span><span>{t(language,'agent.run.status.'+run.status)}</span></p>)}
  </section>;
}

export function SessionProjectChoices({projects, source, value, change, language, disabled, query=''}:{
  projects:ConversationProject[]; query?:string; source:string; value:string; change(value:string):void; language:UiLanguage; disabled:boolean;
}) {
  const needle=query.trim().toLocaleLowerCase();
  const choices=projects.filter(p=>p.id===value || p.title.toLocaleLowerCase().includes(needle));
  return <label>{t(language,'achbitGui.session.destination')}<select size={Math.min(projects.length+1,6)} value={value}
    disabled={disabled} onChange={event=>change(event.currentTarget.value)}>
    <option value="" disabled={source===''}>{t(language,'achbitGui.session.independent')}</option>
    {choices.map(project=><option key={project.id} value={project.id} disabled={project.id===source}>{project.title}</option>)}
  </select></label>;
}

export function SessionMoveDialog({session,projects,language,close,move,initialDestination}:{
  session:ConversationSessionSummary; projects:ConversationProject[]; initialDestination?:string; language:UiLanguage; close():void; move(projectId:string|null):Promise<void>;
}) {
  const source=session.projectId ?? '';
  const [destination,setDestination]=useState(initialDestination ?? source),[query,setQuery]=useState('');
  const {view,readError,reload}=useOwnedCollaboration(session);
  const impact=view ? sessionMoveImpact(view,session.projectId ?? session.id,session.id) : null;
  const [saving,setSaving]=useState(false),[moveError,setMoveError]=useState('');
  const selectionExists=destination==='' || projects.some(project=>project.id===destination);
  const submit=async()=>{
    if(saving || destination===source || !selectionExists) return;
    setSaving(true);setMoveError('');
    try {await move(destination || null);close();}
    catch(error){setMoveError(String(error));setSaving(false);}
  };
  const projectName=projects.find(project=>project.id===source)?.title ?? (source || t(language,'achbitGui.session.independent'));
  return <ModalDialog className="achbit-gui-text-dialog-backdrop" aria-labelledby="achbit-session-move-heading" busy={saving} onClose={close}>
    <div className="achbit-gui-text-dialog achbit-gui-session-move">
      <PanelHeader><h2 id="achbit-session-move-heading">{t(language,'achbitGui.session.move')}</h2>
        <CloseButton aria-label={t(language,'agent.session.cancel')} disabled={saving} onClick={close}/></PanelHeader>
      <p className="achbit-gui-text-dialog__message">{t(language,'achbitGui.session.moveSource',{
        name:session.title || t(language,'agent.session.newTitle'),project:projectName})}</p>
      {projects.length>6 && <label>{t(language,'achbitGui.session.searchProjects')}<input type="search" value={query}
        onChange={event=>setQuery(event.currentTarget.value)}/></label>}
      <SessionProjectChoices projects={projects} query={query} source={source} value={destination} change={setDestination} language={language} disabled={saving}/>
      {!impact && !readError && <p role="status">{t(language,'achbitGui.session.readImpact')}</p>}
      {impact?.linked ? <p role="status">{t(language,'achbitGui.session.linkedImpact',{members:impact.members,tasks:impact.tasks})}</p>
        : impact && <p>{t(language,'achbitGui.session.singleImpact')}</p>}
      {readError && <div role="alert"><p>{t(language,'achbitGui.session.unknownImpact')}{' '}{readError}</p>
        <Button size="compact" disabled={saving} onClick={reload}>{t(language,'collaboration.retry')}</Button></div>}
      {moveError && <p role="alert">{moveError}</p>}
      <footer><Button disabled={saving} onClick={close}>{t(language,'agent.session.cancel')}</Button>
        <Button variant="primary" disabled={saving || destination===source || !selectionExists || Boolean(!impact && !readError)}
          onClick={()=>void submit()}>{t(language,'achbitGui.session.moveConfirm')}</Button></footer>
    </div>
  </ModalDialog>;
}
