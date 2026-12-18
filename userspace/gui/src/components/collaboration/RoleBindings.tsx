import type { ReactNode } from 'react';
import type { CollaborationMember, CollaborationRegistration, CollaborationTemplateMember, RoleBinding } from '@achbit/protocol';
import { DisclosureSummary, NativeSelect } from '../../ui-components';
import { useLocalAgentStore } from '../../state/localAgentStore';
import type { projectText } from './projectView';

type Tr = ReturnType<typeof projectText>;
export type RoleRow = RoleBinding & {
  name: string;
  inheritedModel?: string;
  member?: CollaborationMember;
  identity?: ReactNode;
  remove?: ReactNode;
  center?: boolean;
};
export type BindingChanges = Record<string,Partial<Omit<RoleBinding,'id'>>>;

export function templateRows(roles:CollaborationTemplateMember[]):RoleRow[] {
  return roles.map(({id,name,registrationId,roleDescription,model,effort})=>
    ({id,name,registrationId:registrationId ?? '',roleDescription,model,effort}));
}

// A copy keeps the selected roles and their own permissions. Runtime IDs,
// model overrides and private executors belong to the current installation.
export function classicStructure(rows:RoleRow[], changes:BindingChanges, failureReviewerId?:string) {
  const selected=rows.filter(row=>!row.center);
  const basic=rows.every(row=>!row.member && !row.center);
  const roleByMember=new Map(selected.flatMap(row=>row.member ? [[row.member.id,row.id] as const] : []));
  const members=selected.map(({id,name,roleDescription,member}):CollaborationTemplateMember=>{
    const contacts=basic
      ? selected.filter(row=>row.id!==id).map(row=>row.id)
      : (member?.contacts ?? []).flatMap(key=>roleByMember.get(key) ?? []);
    return {
      id, name:member?.name ?? name, contacts,
      managerId:member?.managerId ? roleByMember.get(member.managerId) : undefined,
      roleDescription:changes[id]?.roleDescription ?? roleDescription,
      canDelegate:member?.canDelegate, canBroadcast:member?.canBroadcast,
      sendTypes:member?.sendTypes?.slice(), receiveTypes:member?.receiveTypes?.slice(),
      subscriptions:member?.subscriptions.slice(),
    };
  });
  return {members,failureReviewerRoleId:failureReviewerId ? roleByMember.get(failureReviewerId) : undefined};
}

export function changeExecutor(row:RoleRow, registrationId:string) {
  return row.registrationId===registrationId ? {registrationId} : {registrationId,model:'',effort:''};
}

// Send only explicit changes. An unchanged template model remains inherited.
export function selectedBindings(rows:RoleRow[], changes:BindingChanges) {
  const bindings:RoleBinding[]=[];
  for (const row of rows) {
    const change=changes[row.id];
    if (change && !row.center) bindings.push({id:row.id,registrationId:row.registrationId,...change});
  }
  return bindings.length ? bindings : undefined;
}

export function BindingTable({tr, rows, entries, changes, onChange, children, automatic}:{
  tr:Tr; rows:RoleRow[]; entries:CollaborationRegistration[]; changes:BindingChanges;
  onChange(changes:BindingChanges):void; children?:ReactNode; automatic?:boolean;
}) {
  const profiles=useLocalAgentStore(state=>state.profiles);
  const available=(entry:CollaborationRegistration)=>entry.enabled && !entry.pendingRemoval && (!automatic || entry.launchMode!=='manual');
  const shared=entries.filter(available);
  function update(id:string, values:BindingChanges[string]) {
    onChange({...changes,[id]:{...changes[id],...values}});
  }
  const editable=rows.filter(row=>!row.center);
  return <>
    <div className="classic-slot classic-head" data-role-assignment={automatic || undefined}>
      <small>{tr('slotRole')}</small>
      {automatic && <small>{tr('slotMember')}</small>}
      <small>{tr('executorName')}</small>
      <small>{tr('slotModel')}</small>
    </div>
    {children}
    {rows.map(row=>{
      const {id,name}=row;
      const binding={...row,...changes[id]};
      // A session executor is available only to its existing member.
      const own=row.member?.registrationDefaults;
      const choices=own && available(own) && !entries.some(r=>r.id===own.id) ? [own,...shared] : shared;
      const entry=choices.find(r=>r.id===binding.registrationId);
      const inherited=(binding.registrationId===row.registrationId && row.inheritedModel) || entry?.model;
      const defaultName=profiles.find(p=>p.id===inherited)?.name || inherited || tr('runtimeDefault');
      const model=binding.model ?? '';
      const identity=<><strong title={name}>{name}</strong>{row.identity}</>;
      if(row.center) return <div className="classic-slot" key={id}>{identity}<small className="classic-inherit">{tr('useCenterModel')}</small></div>;
      const label=name+' · '+tr('model');
      const controlled=entry?.kind==='custom' && entry.transport==='oneshot-stdio' && !entry.args?.some(a=>a.includes('{model}'));
      return <div className="classic-slot" key={id}>
        {identity}
        <NativeSelect aria-label={name+' · '+tr('executorName')} required value={entry?.id ?? ''}
          onChange={e=>update(id,changeExecutor(binding,e.target.value))}>
          <option value="" disabled>{tr('choose')}</option>
          {choices.map(reg=><option key={reg.id} value={reg.id}>{reg.name}</option>)}
        </NativeSelect>
        {controlled ? <small>{tr('modelManagedByCommand')}</small> :
          entry?.kind==='native' || binding.registrationId==='native' ?
          <NativeSelect aria-label={label} value={model} onChange={e=>update(id,{model:e.target.value})}>
            <option value="">{defaultName}</option>
            {profiles.filter(p=>(p.enabled && p.id!==inherited) || p.id===model).map(p=>
              <option key={p.id} value={p.id} disabled={!p.enabled}>{p.name || p.id}</option>)}
            {model && !profiles.some(p=>p.id===model) && <option value={model}>{model}</option>}
          </NativeSelect> :
          <input aria-label={label} disabled={!entry} value={model} placeholder={defaultName}
            onChange={e=>update(id,{model:e.target.value})}/>}
        {row.remove}
      </div>;
    })}
    <details className="project-member-section">
      <DisclosureSummary>{tr('rolePrompt')}</DisclosureSummary>
      <div className="project-member-fields">
        {editable.map(row=><label key={row.id}>{row.name}
          <textarea rows={2} value={changes[row.id]?.roleDescription ?? row.roleDescription ?? ''}
            onChange={e=>update(row.id,{roleDescription:e.target.value})}/>
        </label>)}
      </div>
    </details>
  </>;
}
