import {CollaborationErrorNotice} from './CollaborationErrorNotice';
import { useEffect, useState } from 'react';
import type { CollaborationSnapshot, CollaborationTemplate } from '@achbit/protocol';
import type { UiLanguage } from '../../i18n';
import { TemplateGraph } from './TemplateGraph';
import { Button, DisclosureSummary, NativeSelect, PanelHeader, ToggleSwitch } from '../../ui-components';
import { collaboration } from '../../services/collaboration';
import { projectRoster, projectText } from './projectView';
import { useRegistrations, useRegistryChoice } from './useRegistrations';
import { Editor } from './Editor';

type TemplateRole = CollaborationTemplate['members'][number];
export const blankRole = (): TemplateRole => ({ id: crypto.randomUUID(), name: '', contacts: [], subscriptions: [] });

export function useTemplates(active: boolean) {
  const [templates, setTemplates] = useState<CollaborationTemplate[]>([]);
  const [error, setError] = useState('');
  const [loading, setLoading] = useState(true);
  const [version, setVersion] = useState(0);
  useEffect(() => {
    if (!active) return;
    const controller = new AbortController();
    setError(''); setLoading(true);
    void collaboration.templates(controller.signal).then(value => { if (!controller.signal.aborted) setTemplates(value.templates); })
      .catch(cause => { if (!controller.signal.aborted) setError(String(cause)); })
      .finally(() => { if (!controller.signal.aborted) setLoading(false); });
    return () => controller.abort();
  }, [active, version]);
  return { templates, error, loading, refresh: () => setVersion(v => v + 1) };
}

export function TemplateLibrary({ language, active, adding, endAdding, initialSelection = '' }: {
  language: UiLanguage; active: boolean; adding: boolean; endAdding(): void; initialSelection?: string;
}) {
  const tr = projectText(language);
  const { templates, error, loading, refresh } = useTemplates(active);
  const [selected, setSelected] = useState(initialSelection);
  const [removing,setRemoving] = useState('');
  const [removalError,setRemovalError] = useState('');
  const [removalBusy,setRemovalBusy] = useState(false);
  const [editing, setEditing] = useState<CollaborationTemplate | null>(null);
  const current = selected ? templates.find(t => t.id === selected) : templates[0];
  const choice = useRegistryChoice(active, current?.id);
  useEffect(() => {
    if (adding) setEditing({ id: crypto.randomUUID(), name: '', members: [blankRole()], revision: 0 });
  }, [adding]);
  const close = () => { endAdding(); setEditing(null); };
  return <>
    {error && <CollaborationErrorNotice language={language} error={error} onRetry={refresh}/>}
    <div className="project-registry-layout">
      {templates.length > 0 ? <div className="project-registry-list" role="group" aria-label={tr('templates')}>
        {templates.map(t => <Button key={t.id} className="project-member-choice"
          ref={t.id === current?.id ? choice : undefined} aria-pressed={t.id === current?.id} onClick={() => setSelected(t.id)}>
          <strong>{t.name}</strong><small>{tr('memberCount', { n: t.members.length })}</small>
        </Button>)}
      </div> : !error && <table className="project-registry-table" aria-label={tr('templates')}>
        <thead><tr><th scope="col">{tr('templateName')}</th><th scope="col">{tr('bus.agents')}</th></tr></thead>
        <tbody><tr><td colSpan={2} className="project-registry-empty">
          <span role="status">{tr(loading ? 'loading' : selected ? 'removal.templateMissing' : 'empty.templates')}</span>
        </td></tr></tbody>
      </table>}
      {current ? <section className="project-panel"><PanelHeader><h3>{current.name}</h3></PanelHeader>
        <p className="project-hint">{tr('templateScope')}</p>
        {current.members.map(m => <div key={m.id} className="project-item"><strong>{m.name}</strong>
          {m.roleDescription && <small>{m.roleDescription}</small>}<small>{m.registrationId ? [m.registrationId,m.model,m.effort].filter(Boolean).join(' · ') : tr('bindLater')}</small></div>)}
        <div className="project-actions"><Button size="compact" onClick={() => setEditing(current)}>{tr('edit')}</Button>
          <Button size="compact" onClick={() => setEditing({ ...current, id: crypto.randomUUID(), name: tr('copyName',{ name: current.name }), revision: 0 })}>{tr('duplicate')}</Button>
          <Button size="compact" disabled={removalBusy} onClick={()=>{setRemovalError('');setRemoving(current.id);}}>{tr('removeTemplate')}</Button></div>
        {removing===current.id && <div className="project-panel"><p>{tr('removeTemplateHint')}</p>
          <Button size="compact" disabled={removalBusy} onClick={()=>{setRemovalBusy(true);void collaboration.deleteTemplate(current, 'remove-'+current.id+'-'+current.revision).then(()=>{setSelected('');setRemoving('');refresh();}).catch(e=>setRemovalError(String(e))).finally(()=>setRemovalBusy(false));}}>{tr('removeTemplate')}</Button>
          <Button size="compact" disabled={removalBusy} onClick={()=>setRemoving('')}>{tr('cancel')}</Button>
          {removalError && <CollaborationErrorNotice language={language} error={removalError}/>}</div>}
      </section> : !error && !loading && templates.length > 0 && <p role="status">{tr('removal.templateMissing')}</p>}
    </div>
    {editing && <TemplateEditor language={language} initial={editing} onClose={close} onSave={() => { close(); setSelected(editing.id); refresh(); }} />}
  </>;
}

// Receiving reports does not confer authority to delegate work.
export function reportingCandidates<T extends { id: string; managerId?: string }>(members: T[], currentId?: string) {
  if (!currentId) return members;
  const children = new Map<string, string[]>();
  for (const row of members) {
    if (!row.managerId) continue;
    if (!children.has(row.managerId)) children.set(row.managerId, []);
    children.get(row.managerId)!.push(row.id);
  }
  const excluded = new Set([currentId]);
  for (const parent of excluded) for (const child of children.get(parent) ?? []) excluded.add(child);
  return members.filter(row => !excluded.has(row.id));
}

function parseTags(text:string) {
  return [...new Set(text.split(/[,，]/).map(tag=>tag.trim()).filter(Boolean))];
}

export function TemplateEditor({ initial, language, onClose, onSave, onCreated, showGraph }: {
  initial: CollaborationTemplate; language: UiLanguage; onClose(): void; onSave(): void;
  onCreated?(saved:CollaborationTemplate):void; showGraph?:boolean;
}) {
  const tr = projectText(language);
  const registry = useRegistrations(true);
  const [draft, setDraft] = useState(initial);
  const [roleId, setRoleId] = useState(initial.members[0]?.id ?? '');
  const member = draft.members.find(r => r.id === roleId);
  const others = draft.members.filter(r => r.id !== roleId);
  const managers = reportingCandidates(others, roleId);
  const reviewers = draft.members.filter(role=>!role.registrationId || registry.entries.some(registration=>
    registration.id===role.registrationId && registration.enabled && !registration.pendingRemoval &&
    registration.launchMode!=='manual' && ['native','pi','dsh','codex'].includes(registration.kind)));
  const [types, setTypes] = useState<Record<string,string>>({});
  const [subscriptions, setSubscriptions] = useState<Record<string,string>>({});
  function edit(patch: Partial<TemplateRole>) {
    setDraft({ ...draft, members: draft.members.map(m => m.id === roleId ? { ...m, ...patch } : m) });
  }
  function connect(peer:string, enabled:boolean) {
    setDraft({...draft, members:draft.members.map(role=>{
      const other=role.id===roleId ? peer : role.id===peer ? roleId : undefined;
      if(!other) return role;
      const contacts=(role.contacts ?? []).filter(id=>id!==other);
      return {...role, contacts:enabled ? [...contacts,other] : contacts};
    })});
  }
  function add() {
    const item = blankRole();
    setDraft({ ...draft, members: [...draft.members, item] }); setRoleId(item.id);
  }
  function remove() {
    const members = others.map(m => ({ ...m, managerId: m.managerId === roleId ? undefined : m.managerId,
      contacts: m.contacts?.filter(id => id !== roleId) }));
    setDraft({ ...draft, members, failureReviewerRoleId:draft.failureReviewerRoleId===roleId ? undefined : draft.failureReviewerRoleId }); setRoleId(members[0]?.id ?? '');
  }
  const roleInputs = draft.members.map(role => [
    types[role.id + ':sendTypes'] ?? role.sendTypes?.join(', ') ?? '',
    types[role.id + ':receiveTypes'] ?? role.receiveTypes?.join(', ') ?? '',
    subscriptions[role.id] ?? role.subscriptions?.join(', ') ?? '',
  ]);
  return <Editor draft={[draft, roleInputs]} title={tr(showGraph ? 'customTeam' : 'template')} language={language} onClose={onClose} onSave={onSave} submitLabel={tr('saveStructure')} submit={async () => {
    if (draft.members.some(role=>!role.name.trim())) throw new Error(tr('missingRoleName'));
    const saved = await collaboration.saveTemplate(draft);
    onCreated?.(saved);
  }}>
    <label>{tr('templateName')}<input data-editor-focus required value={draft.name} onChange={e => setDraft({ ...draft, name: e.target.value })} /></label>
    <PanelHeader><h3>{tr('roles')}</h3><Button size="compact" onClick={add}>{tr('addMember')}</Button></PanelHeader>
    <NativeSelect aria-label={tr('roles')} value={roleId} onChange={e => setRoleId(e.target.value)}>
      {draft.members.map((m, i) => <option key={m.id} value={m.id}>{m.name || tr('newRole',{ n: i + 1 })}</option>)}</NativeSelect>
    {member && <details className="project-member-section" open={showGraph}>
      <DisclosureSummary>{tr('graph.title')}</DisclosureSummary>
      <TemplateGraph roles={draft.members} selected={member} managers={managers} tr={tr} select={setRoleId}
        reportTo={managerId=>edit({managerId})} connect={connect}/>
    </details>}
    {member && <>
      <div className="project-pair">
        <label>{tr('name')}<input value={member.name} required onChange={e => edit({ name: e.target.value })} /></label>
        <label>{tr('reportsTo')}<NativeSelect value={member.managerId ?? ''} onChange={e => edit({managerId:e.target.value || undefined})}>
          <option value="">{tr('graph.lead')}</option>{managers.map(r=><option key={r.id} value={r.id}>{r.name}</option>)}
        </NativeSelect></label>
      </div>
      <label>{tr('rolePrompt')}<textarea value={member.roleDescription ?? ''} onChange={e => edit({ roleDescription: e.target.value })} /></label>
      <details className="project-member-section">
        <DisclosureSummary>{tr('bindingDefault')}<small>{member.registrationId || tr('bindLater')}</small></DisclosureSummary>
        <div className="project-member-fields">
          <label>{tr('executorName')}<NativeSelect value={member.registrationId ?? ''}
            onChange={e=>edit({registrationId:e.target.value || undefined,model:undefined,effort:undefined})}>
            <option value="">{tr('bindLater')}</option>
            {registry.entries.filter(r=>r.enabled && !r.pendingRemoval).map(r=><option key={r.id} value={r.id}>{r.name}</option>)}
          </NativeSelect></label>
          {member.registrationId && <div className="project-pair">{(['model','effort'] as const).map(key => <label key={key}>{tr(key)}<input value={member[key] ?? ''}
            placeholder={registry.entries.find(r => r.id === member.registrationId)?.[key] || tr('runtimeDefault')} onChange={e => edit({ [key]: e.target.value })}/></label>)}</div>}
          {registry.error && <CollaborationErrorNotice language={language} error={registry.error} onRetry={registry.refresh}/>}
        </div>
      </details>
      <details className="project-member-section">
        <DisclosureSummary>{tr('memberCoordination')}</DisclosureSummary>
        <div className="project-member-fields">
          <label>{tr('problem.reviewer')}
            <NativeSelect value={draft.failureReviewerRoleId ?? ''}
              onChange={e=>setDraft({...draft,failureReviewerRoleId:e.target.value || undefined})}>
              <option value="">{tr('problem.automaticReviewer')}</option>
              {reviewers.map(role=><option key={role.id} value={role.id}>{role.name}</option>)}
            </NativeSelect>
          </label>
          {others.length > 0 && <fieldset className="project-choice-set">
            <legend>{tr('mutualContacts')}</legend>
            {others.map(peer=><label className="project-check" key={peer.id}>
              <input type="checkbox" checked={!!member.contacts?.includes(peer.id) && !!peer.contacts?.includes(member.id)}
                onChange={e=>connect(peer.id,e.target.checked)}/>
              {peer.name}
            </label>)}
          </fieldset>}
          <div className="project-pair">
            {(['sendTypes','receiveTypes'] as const).map(key=>{
              const textKey = member.id + ':' + key;
              return <label key={key}>{tr(key)}
                <input placeholder={tr('allTypes')} value={types[textKey] ?? member[key]?.join(', ') ?? ''}
                  onChange={e=>{
                    const text = e.target.value;
                    setTypes({...types, [textKey]:text});
                    edit({[key]:text.trim() ? parseTags(text) : undefined});
                  }}/>
              </label>;
            })}
          </div>
          <label>{tr('subscriptions')}
            <input value={subscriptions[member.id] ?? member.subscriptions?.join(', ') ?? ''}
              onChange={e=>{
                setSubscriptions({...subscriptions, [member.id]:e.target.value});
                edit({subscriptions:parseTags(e.target.value)});
              }}/>
          </label>
          {(['canDelegate','canBroadcast'] as const).map(key=><label className="project-check" key={key}>
            <ToggleSwitch checked={member[key] ?? false} onChange={e=>edit({[key]:e.target.checked})}/>{tr(key)}
          </label>)}
        </div>
      </details>
      {others.length > 0 && <Button size="compact" onClick={remove}>{tr('removeRole')}</Button>}
    </>}
  </Editor>;
}

export function ManagerSelect({ snapshot, language, memberId, value, onChange, label }: {
  snapshot: CollaborationSnapshot; language: UiLanguage; memberId?: string; value?: string; label?: string;
  onChange(value?: string): void;
}) {
  const { lead, members } = projectRoster(snapshot);
  if (lead && memberId === lead.id) return null;
  const tr = projectText(language);
  const managers = reportingCandidates(members, memberId).filter(m => m.id === value || (m.enabled && (!m.lifecycle || m.lifecycle === 'active')));
  return <label>{label ?? tr('reportsTo')}
    <NativeSelect value={value || lead?.id || ''} onChange={event => onChange(event.target.value || undefined)}>
      <option value={lead?.id ?? ''}>{lead?.name ?? tr('mainConversation')}</option>
      {managers.map(m => <option key={m.id} value={m.id}>{m.name}</option>)}
    </NativeSelect>
  </label>;
}

export function TeamPreview({template, snapshot, language, managerId, onManagerChange}: {
  template:CollaborationTemplate; snapshot:CollaborationSnapshot; language:UiLanguage;
  managerId:string; onManagerChange(id?:string):void;
}) {
  const tr=projectText(language);
  const {lead}=projectRoster(snapshot);
  const parent=snapshot.members.find(m=>m.id===managerId) ?? lead;
  return <>
    <ManagerSelect snapshot={snapshot} language={language} label={tr('topReportsTo')} value={managerId} onChange={onManagerChange}/>
    <ul className="project-team-preview">
      {template.members.map(role=>{
        const existing=snapshot.members.some(m=>m.templateId===template.id && m.templateMemberKey===role.id);
        const manager=template.members.find(m=>m.id===role.managerId) ?? parent;
        return <li key={role.id}>
          <strong>{role.name}</strong>
          <small>{tr('reportsToName',{name:manager?.name ?? tr('graph.lead')})}</small>
          <small>{tr(existing?'teamUpdate':'teamInsert')}</small>
        </li>;
      })}
    </ul>
    <small>{tr('teamLinksHint')}</small>
  </>;
}
