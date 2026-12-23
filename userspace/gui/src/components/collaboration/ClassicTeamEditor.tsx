import { useState } from 'react';
import { connectedModelReasoningEfforts, type CollaborationSnapshot, type CollaborationTemplate, type LlmReasoningEffort } from '@achbit/protocol';
import type { UiLanguage } from '../../i18n';
import { Button, NativeSelect, ToggleSwitch, UiIcon } from '../../ui-components';
import { collaboration } from '../../services/collaboration';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { blankRole, TemplateEditor, useTemplates } from './TemplateLibrary';
import { BindingTable, classicStructure, selectedBindings, templateRows, type BindingChanges, type RoleRow } from './RoleBindings';
import { useRegistrations } from './useRegistrations';
import { CollaborationErrorNotice } from './CollaborationErrorNotice';
import { Editor } from './Editor';
import { projectRoster, projectText } from './projectView';

const NEW = '@new';
type Tr = ReturnType<typeof projectText>;

function basicRoles(tr:Tr) {
  return [
    {id:'planner', name:tr('classicPlanner'), roleDescription:tr('plannerPrompt')},
    {id:'worker', name:tr('classicWorkers'), roleDescription:tr('workerPrompt')},
    {id:'reviewer', name:tr('classicReviewer'), roleDescription:tr('reviewerPrompt')},
  ];
}

export function ClassicTeamEditor({snapshot, language, onClose, onSave}:{
  snapshot:CollaborationSnapshot; language:UiLanguage; onClose():void; onSave():void;
}) {
  const tr=projectText(language);
  const {lead,members}=projectRoster(snapshot);
  const current=lead?.classicTeam;
  const library=useTemplates(true);
  const registry=useRegistrations(true);
  const profiles=useLocalAgentStore(s=>s.profiles);
  const connections=useLocalAgentStore(s=>s.connections);
  const activeProfile=useLocalAgentStore(s=>s.selectedProfileId);
  const activeEffort=useLocalAgentStore(s=>s.reasoningEffortOverride);
  const [center,setCenter]=useState({profileId:activeProfile, effort:activeEffort});
  const profile=profiles.find(p=>p.id===center.profileId);
  const efforts=profile && profile.thinking!=='disabled' ? connectedModelReasoningEfforts(profile,connections) : [];
  const [enabled,setEnabled]=useState(true);
  const [template,setTemplate]=useState<CollaborationTemplate>();
  const [editing,setEditing]=useState<CollaborationTemplate>();
  const [changes,setChanges]=useState<BindingChanges>({});
  const [assist,setAssist]=useState<string>();
  const [requests]=useState(()=>new Map<string,string>());
  const options=members.filter(m=>m.enabled && (!m.lifecycle || m.lifecycle==='active') &&
    m.registrationDefaults?.enabled!==false && !m.registrationDefaults?.pendingRemoval &&
    m.registrationDefaults?.launchMode!=='manual' &&
    (snapshot.teamRoutes ? snapshot.teamRoutes.some(r=>r.from===lead?.id && r.to===m.id && r.delegate)
      : m.managerId===lead?.id || (lead && lead.contacts.includes(m.id) && m.contacts.includes(lead.id))));
  const [ids,setIds]=useState<string[]>(()=>{
    if(current) return [current.plannerId,...current.workerIds,current.reviewerId];
    const match=(keys:string[],name:string)=>{
      const found=options.filter(m=>keys.includes(m.templateMemberKey ?? '') || m.name===name);
      return found.length===1 ? found[0]!.id : NEW;
    };
    return [match(['planner'],'方案策划者'),match(['worker','executor'],'执行者'),match(['reviewer'],'Reviewer')];
  });
  const unused=options.filter(m=>!ids.includes(m.id));
  const defaults=basicRoles(tr);
  const templates=library.templates.filter(t=>t.members.length>1 || t.members.some(m=>!m.registrationId));
  if(template && !templates.some(t=>t.id===template.id)) templates.push(template);

  function selectTemplate(next?:CollaborationTemplate) {
    setChanges({});
    setTemplate(next);
    setEnabled(true);
  }
  function customize(copy:boolean) {
    const draft={id:crypto.randomUUID(),revision:0,name:''};
    if(!copy) {
      setEditing({...draft,members:[blankRole()]});
    } else if(template) {
      const members=template.members.map(role=>({...role,
        roleDescription:changes[role.id]?.roleDescription ?? role.roleDescription}));
      setEditing({...draft,members,failureReviewerRoleId:template.failureReviewerRoleId});
    } else {
      setEditing({...draft,...classicStructure(rows,changes,lead?.failureReviewerId)});
    }
  }
  function choose(index:number,value:string) {
    const next=[...ids];
    const other=value===NEW ? -1 : next.indexOf(value);
    if(other>=0) next[other]=ids[index]!;
    next[index]=value;
    const updated={...changes};
    const slot=rows[index]!.id;
    delete updated[slot];
    if(other>=0) {
      const previous=rows[other]!.id;
      delete updated[previous];
      if(changes[previous]) updated[slot]=changes[previous];
      if(changes[slot]) updated[previous]=changes[slot];
    }
    setChanges(updated);
    setIds(next);
  }
  function removeWorker(index:number) {
    const updated={...changes};
    for(let i=index;i<ids.length-1;i++) {
      const key=rows[i]!.id;
      const replacement=i<ids.length-2 ? changes[rows[i+1]!.id] : undefined;
      if(replacement) updated[key]=replacement;
      else delete updated[key];
    }
    setChanges(updated);
    setIds(ids.filter((_,i)=>index!==i));
  }
  function classicRow(id:string,index:number):RoleRow {
    const worker=index>0 && index<ids.length-1;
    const role=defaults[index===0?0:worker?1:2]!;
    const title=role.name+(worker && ids.length>3 ? ' '+index : '');
    const member=options.find(m=>m.id===id);
    const center=id===lead?.id;
    const newName = tr(worker ? 'newWorker' : index===0 ? 'newPlanner' : 'newReviewer');
    const identity=<NativeSelect aria-label={title} required value={id} onChange={e=>choose(index,e.target.value)}>
      {index===0 && lead && <option value={lead.id}>{lead.name}</option>}
      {options.map(m=>{
        const swaps=ids.includes(m.id) && id!==m.id;
        const reg=m.registrationDefaults ?? registry.entries.find(r=>r.id===m.registrationId);
        return <option key={m.id} title={reg ? m.name+' · '+reg.name : m.name} value={m.id}
          disabled={swaps && (center || (id===NEW && ids.indexOf(m.id)>0 && ids.indexOf(m.id)<ids.length-1 && ids.length>3))}>
          {m.name}
        </option>;
      })}
      {!current && (!worker || ids.length===3) && <option value={NEW}>{tr('createRole',{name:newName})}</option>}
      {!center && !member && id!==NEW && <option value={id} disabled>{tr('classicUnavailable')}</option>}
    </NativeSelect>;
    return {
      id:worker && index>1 ? 'worker-'+index : role.id, name:title,identity,center,
      registrationId:member?.registrationId ?? 'native', model:member?.model,
      member,
      inheritedModel:member?.templateModel || member?.registrationDefaults?.model,
      roleDescription:member ? member.roleDescription : role.roleDescription,
      remove:worker && ids.length>3 && <Button size="compact" aria-label={tr('removeWorker',{n:index})}
        onClick={()=>removeWorker(index)}><UiIcon name="close" size={12}/></Button>,
    };
  }
  const rows=template ? templateRows(template.members) : ids.map(classicRow);
  // Save the prompt actually shown in this language, including an explicit clear.
  const reviewer=rows.at(-1);
  const bindings=selectedBindings(rows,!template && reviewer && ids.at(-1)===NEW
    ? {...changes,reviewer:{roleDescription:reviewer.roleDescription,...changes.reviewer}}
    : changes);
  const draft=enabled ? {enabled,bindings,plannerId:ids[0]===NEW ? undefined:ids[0],
    workerIds:ids.slice(1,-1).filter(k=>k!==NEW),reviewerId:ids.at(-1)===NEW ? undefined:ids.at(-1)} : {enabled};
  const scope=snapshot.scopeSessionId;
  if(editing) return <TemplateEditor initial={editing} language={language} showGraph onClose={()=>setEditing(undefined)}
    onCreated={selectTemplate} onSave={()=>{setEditing(undefined);library.refresh();}}/>;
  if(assist!==undefined) return <Editor language={language} step="assist" title={tr('teamAssist')} draft={assist}
    onClose={()=>setAssist(undefined)} onSave={onSave} submitLabel={tr('sendTeamRequest')} submit={async()=>{
      const state=useLocalAgentStore.getState();
      if(!scope || state.sessionId!==scope || !assist.trim()) throw new Error(tr('settingsRequireSession'));
      const reply=await state.sendMessage(assist);
      if(reply.status==='rejected') throw new Error(reply.error?.message ?? tr('classicConflict'));
    }}>
    <label>{tr('teamRequest')}<textarea rows={6} required data-editor-focus value={assist} onChange={e=>setAssist(e.target.value)}/></label>
  </Editor>;
  const submitLabel=template ? 'applyHere' : !enabled ? 'classicStop' : current ? 'save':'classicEnable';
  return <Editor language={language} title={tr('classicSetup')} draft={[draft,template,center]} onClose={onClose} onSave={onSave}
    submitLabel={tr(submitLabel)} submit={async()=>{
      if(!lead || !scope) throw new Error(tr('settingsRequireSession'));
      const key=JSON.stringify([draft,template?.id,template?.revision]);
      const request=requests.get(key) ?? crypto.randomUUID();
      requests.set(key,request);
      if(template) {
        await collaboration.applyTemplate(snapshot.projectId,template.id,template.revision,request,undefined,scope,false,bindings);
      } else {
        const assigned=ids.filter(k=>k!==NEW);
        if(enabled && (assigned.some(k=>!k || (k!==lead.id && !options.some(m=>m.id===k))) ||
          new Set(assigned).size!==assigned.length)) throw new Error(tr('classicConflict'));
        await collaboration.setClassic(snapshot.projectId,scope,request,draft);
      }
      if(enabled && center.profileId && (center.profileId!==activeProfile || center.effort!==activeEffort)) {
        const saved=await useLocalAgentStore.getState().selectModel(center.profileId,center.effort,{sessionId:scope});
        if(!saved) throw new Error(tr('centerSaveFailed'));
      }
    }}>
    <div className="classic-switch"><strong>{tr('classicSource')}</strong><small>{tr('onlySession')}</small></div>
    <div className="team-source">
      <NativeSelect data-editor-focus aria-label={tr('classicSource')} value={template ? 'saved:'+template.id : 'classic'} onChange={e=>{
        const key=e.target.value;
        if(key==='custom') customize(false);
        else selectTemplate(templates.find(t=>'saved:'+t.id===key));
      }}>
        <option value="classic">{tr('classicTeam')}</option>
        <option value="custom">{tr('customTeam')}</option>
        {!!templates.length && <optgroup label={tr('myTeams')}>
          {templates.map(t=><option key={t.id} value={'saved:'+t.id}>{t.name}</option>)}
        </optgroup>}
      </NativeSelect>
      <Button size="compact" disabled={!template && ids.some((id,index)=>id!==NEW && !rows[index]?.center && !rows[index]?.member)}
        onClick={()=>customize(true)}>{tr('copyStructure')}</Button>
      <Button size="compact" onClick={()=>setAssist(tr('teamRequestDraft',{name:template?.name ?? tr('classicTeam')}))}>{tr('teamAssist')}</Button>
    </div>
    {library.error && <CollaborationErrorNotice language={language} error={library.error} onRetry={library.refresh}/>}
    {registry.error && <CollaborationErrorNotice language={language} error={registry.error} onRetry={registry.refresh}/>}
    {template ? <small>{tr('applyHereHint',{n:template.members.length})}</small> : current &&
      <label className="project-check"><ToggleSwitch checked={enabled} onChange={e=>setEnabled(e.target.checked)}/>{tr('classicActive')}</label>}
    {enabled ? <>
      <BindingTable rows={rows} entries={registry.entries} changes={changes} onChange={setChanges} tr={tr} automatic={!template}>
        <div className="classic-slot"><strong>{tr('graph.lead')}</strong><span>{tr('mainConversation')}</span>
          {!template && <span>—</span>}
          <NativeSelect aria-label={tr('graph.lead')+' · '+tr('model')} value={center.profileId ?? ''} required={profiles.length>0}
            onChange={e=>setCenter({profileId:e.target.value,effort:null})}>
            {!profile && <option disabled value={center.profileId ?? ''}>{tr('runtimeDefault')}</option>}
            {profiles.filter(p=>p.enabled || p===profile).map(p=><option key={p.id} value={p.id} disabled={!p.enabled}>{p.name || p.id}</option>)}
          </NativeSelect>
        </div>
        {efforts.length>0 && <label className="classic-effort">{tr('effort')}
          <NativeSelect value={center.effort ?? profile?.reasoningEffort ?? ''} required
            onChange={e=>setCenter({...center,effort:e.target.value as LlmReasoningEffort})}>
            <option value="" disabled>{tr('choose')}</option>
            {efforts.map(e=><option key={e}>{e}</option>)}
          </NativeSelect>
        </label>}
      </BindingTable>
      {!template && !!unused.length && !ids.includes(NEW) &&
        <Button size="compact" className="classic-more" onClick={()=>setIds([...ids.slice(0,-1),unused[0]!.id,ids.at(-1)!])}>
          <UiIcon name="plus" size={12}/>{tr('addWorker')}
        </Button>}
      {!template && <small>{tr('classicFlow')}</small>}
    </> : <p>{tr('classicStopHint')}</p>}
  </Editor>;
}
