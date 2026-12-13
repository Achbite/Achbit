import {CollaborationErrorNotice} from './CollaborationErrorNotice';
import React, { useEffect, useState } from 'react';
import type { CollaborationSnapshot, CollaborationTemplate } from '@achbit/protocol';
import type { UiLanguage } from '../../i18n';
import { Button, NativeSelect, PanelHeader, ToggleSwitch } from '../../ui-components';
import { collaboration } from '../../services/collaboration';
import { projectText } from './projectView';
import { useRegistrations, useRegistryChoice } from './useRegistrations';
import { Editor } from './Editor';

type TemplateRole = CollaborationTemplate['members'][number];
const blankRole = (): TemplateRole => ({ id: crypto.randomUUID(), name: '', registrationId: 'native', contacts: [], subscriptions: [] });

function useTemplates(active: boolean) {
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
          {m.roleDescription && <small>{m.roleDescription}</small>}<small>{m.registrationId} · {m.model || tr('runtimeDefault')} · {m.effort || tr('runtimeDefault')}</small></div>)}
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

function TemplateEditor({ initial, language, onClose, onSave }: {
  initial: CollaborationTemplate; language: UiLanguage; onClose(): void; onSave(): void;
}) {
  const tr = projectText(language);
  const registry = useRegistrations(true);
  const [draft, setDraft] = useState(initial);
  const [roleId, setRoleId] = useState(initial.members[0]?.id ?? '');
  const member = draft.members.find(r => r.id === roleId);
  const others = draft.members.filter(r => r.id !== roleId);
  const [types, setTypes] = useState<Record<string,string>>({});
  const [subscriptions, setSubscriptions] = useState<Record<string,string>>({});
  function edit(patch: Partial<TemplateRole>) {
    setDraft({ ...draft, members: draft.members.map(m => m.id === roleId ? { ...m, ...patch } : m) });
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
  return <Editor draft={[draft, roleInputs]} title={tr('template')} language={language} onClose={onClose} onSave={onSave} submit={() => collaboration.saveTemplate(draft)}>
    <label>{tr('templateName')}<input data-editor-focus required value={draft.name} onChange={e => setDraft({ ...draft, name: e.target.value })} /></label>
    <PanelHeader><h3>{tr('roles')}</h3><Button size="compact" onClick={add}>{tr('addMember')}</Button></PanelHeader>
    <NativeSelect aria-label={tr('roles')} value={roleId} onChange={e => setRoleId(e.target.value)}>
      {draft.members.map((m, i) => <option key={m.id} value={m.id}>{m.name || tr('newRole',{ n: i + 1 })}</option>)}</NativeSelect>
    <label>{tr('problem.reviewer')}<NativeSelect value={draft.failureReviewerRoleId ?? ''} onChange={e=>setDraft({...draft,failureReviewerRoleId:e.target.value||undefined})}>
      <option value="">{tr('problem.automaticReviewer')}</option>
      {draft.members.filter(role=>registry.entries.some(r=>r.id===role.registrationId && r.enabled && !r.pendingRemoval && r.launchMode!=='manual' && ['native','pi','dsh','codex'].includes(r.kind))).map(role=><option key={role.id} value={role.id}>{role.name}</option>)}
    </NativeSelect></label>
    {member && <>
      <label>{tr('name')}<input value={member.name} required onChange={e => edit({ name: e.target.value })} /></label>
      <label>{tr('roleDescription')}<textarea value={member.roleDescription ?? ''} onChange={e => edit({ roleDescription: e.target.value })} /></label>
      <label>{tr('binding')}<NativeSelect required value={member.registrationId} onChange={e => edit({ registrationId: e.target.value })}>
        {registry.entries.map(r => <option key={r.id} value={r.id}>{r.name}</option>)}</NativeSelect></label>
      {registry.error && <CollaborationErrorNotice language={language} error={registry.error} onRetry={registry.refresh}/>}
      <div className="project-pair">{(['model','effort'] as const).map(key => <label key={key}>{tr(key)}<input value={member[key] ?? ''}
        placeholder={registry.entries.find(r => r.id === member.registrationId)?.[key] || tr('runtimeDefault')} onChange={e => edit({ [key]: e.target.value })}/></label>)}</div>
      <label>{tr('manager')}<NativeSelect value={member.managerId ?? ''} onChange={e => edit({ managerId: e.target.value || undefined })}>
        <option value="">{tr('lead')}</option>{others.filter(r => r.canDelegate).map(r => <option key={r.id} value={r.id}>{r.name}</option>)}</NativeSelect></label>
      {others.length > 0 && <fieldset className="project-choice-set"><legend>{tr('contacts')}</legend>{others.map(r => <label className="project-check" key={r.id}><input type="checkbox"
        checked={member.contacts?.includes(r.id) ?? false} onChange={e => edit({ contacts: e.target.checked ? [...member.contacts ?? [],r.id] : member.contacts?.filter(id => id !== r.id) })} />{r.name}</label>)}</fieldset>}
      <div className="project-pair">{(['sendTypes','receiveTypes'] as const).map(key => {
        const textKey = member.id + ':' + key;
        return <label key={key}>{tr(key)}<input placeholder={tr('allTypes')} value={types[textKey] ?? member[key]?.join(', ') ?? ''}
          onChange={e => { const text = e.target.value; setTypes({ ...types, [textKey]: text });
            edit({ [key]: text.trim() ? [...new Set(text.split(/[,，]/).map(s => s.trim()).filter(Boolean))] : undefined }); }}/></label>;
      })}</div>
      <label>{tr('subscriptions')}<input value={subscriptions[member.id] ?? member.subscriptions?.join(', ') ?? ''} onChange={e => {
        setSubscriptions({ ...subscriptions, [member.id]: e.target.value }); edit({ subscriptions: [...new Set(e.target.value.split(/[,，]/).map(v => v.trim()).filter(Boolean))] });
      }} /></label>
      {(['canDelegate','canBroadcast'] as const).map(key => <label className="project-check" key={key}><ToggleSwitch checked={member[key] ?? false}
        onChange={e => edit({ [key]: e.target.checked })} />{tr(key)}</label>)}
      {others.length > 0 && <Button size="compact" onClick={remove}>{tr('removeRole')}</Button>}
    </>}
  </Editor>;
}

export function ApplyTemplate({ language, snapshot, onClose, onSave }: { language: UiLanguage; snapshot: CollaborationSnapshot; onClose(): void; onSave(): void }) {
  const tr = projectText(language);
  const library = useTemplates(true);
  const [templateId, setTemplateId] = useState('');
  const [managerId, setManagerId] = useState('');
  const [request, setRequest] = useState({ key: '', id: crypto.randomUUID() });
  const template = library.templates.find(t => t.id === templateId);
  return <Editor draft={[templateId, managerId]} title={tr('applyTemplate')} language={language} onClose={onClose} onSave={onSave} submit={() => {
    if (!template) throw new Error(tr('choose'));
    const key = JSON.stringify([template.id, template.revision, managerId]);
    const id = request.key === key ? request.id : crypto.randomUUID(); setRequest({ key, id });
    return collaboration.applyTemplate(snapshot.projectId, template.id, template.revision, id, managerId || undefined, snapshot.scopeSessionId);
  }}>
    <label>{tr('template')}<NativeSelect data-editor-focus value={templateId} required onChange={e => setTemplateId(e.target.value)}>
      <option value="">{tr('choose')}</option>{library.templates.map(t => <option key={t.id} value={t.id}>{t.name}</option>)}</NativeSelect></label>
    {library.error && <CollaborationErrorNotice language={language} error={library.error} onRetry={library.refresh}/>}
    {template && <p>{template.members.map(m => m.name).join(', ')}</p>}
    <label>{tr('manager')}<NativeSelect value={managerId} onChange={e => setManagerId(e.target.value)}><option value="">{tr('lead')}</option>
      {snapshot.members.filter(m => m.enabled && m.canDelegate).map(m => <option key={m.id} value={m.id}>{m.name}</option>)}</NativeSelect></label>
    <p className="project-hint">{tr('templateScope')}</p>
  </Editor>;
}
