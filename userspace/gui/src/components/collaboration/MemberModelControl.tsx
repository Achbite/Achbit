import React, { useState } from 'react';
import type { CollaborationMember, CollaborationSnapshot } from '@achbit/protocol';
import type { UiLanguage } from '../../i18n';
import { collaboration } from '../../services/collaboration';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { Button, NativeSelect } from '../../ui-components';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import { projectText } from './projectView';
import { useRegistrations } from './useRegistrations';
import './memberModelControl.css';

export function MemberModelControl({ member, snapshot, language, onSave }: {
  member: CollaborationMember; snapshot: CollaborationSnapshot; language: UiLanguage; onSave(): void;
}) {
  const tr = projectText(language);
  const identity = useUiOwner('collaboration.memberModel', undefined, { projectId: snapshot.projectId, memberId: member.id });
  const profiles = useLocalAgentStore(state => state.profiles);
  const registry = useRegistrations(!member.registrationDefaults);
  const binding = member.registrationDefaults ?? registry.entries.find(entry => entry.id === member.registrationId);
  const [editing, setEditing] = useState<{ base: CollaborationMember; text: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const native = binding?.kind === 'native';
  const modelName = (id?: string) => (native ? profiles.find(profile => profile.id === id)?.name : undefined) || id || tr('runtimeDefault');
  const inherited = member.templateModel || binding?.model;
  const source = member.model ? 'member' : member.templateModel ? 'template' : binding?.model ? 'registration' : 'runtime';
  const attempts = snapshot.tasks.filter(task => task.memberId === member.id).flatMap(task => task.attempts);
  const assignedModels = [...new Set(attempts.filter(a => ['queued', 'running', 'waiting'].includes(a.status)).map(a =>
    a.registration.kind === 'native' ? profiles.find(profile => profile.id === a.registration.model)?.name || a.registration.model || tr('runtimeDefault')
      : a.registration.model || tr('runtimeDefault')))];
  const options = native ? profiles.filter(profile => profile.enabled).map(profile => ({ id: profile.id, name: profile.name || profile.id })) :
    [...new Set([binding?.model, member.templateModel, member.model, ...attempts.filter(a => a.registration.id === member.registrationId)
      .map(a => a.registration.model)].filter((id): id is string => !!id))].map(id => ({ id, name: id }));

  async function save(model: string, base = member) {
    if (busy) return;
    setBusy(true); setError('');
    try {
      await collaboration.saveMember(snapshot.projectId, { ...base, model: model || undefined }, false, snapshot.scopeSessionId);
      setEditing(null); onSave();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
      onSave();
    } finally { setBusy(false); }
  }

  return <div className="project-member-model" {...identity.part('root')}>
    <label>
      <span className="project-member-model__label">{tr('dispatchModel')}{binding && <small>{tr('from.' + source)}</small>}</span>
      {!binding ? <small>{registry.error || tr(registry.loaded ? 'bindingUnavailable' : 'loading')}</small> :
        binding.kind === 'custom' ? <small>{tr('modelManagedByCommand')}</small> :
        <NativeSelect {...identity.action('select', 'select')} disabled={busy}
          value={editing ? 'other' : member.model ? 'model:' + member.model : ''}
          onChange={event => {
            const value = event.target.value;
            setError('');
            if (value === 'other') setEditing({ base: member, text: member.model ?? '' });
            else { setEditing(null); void save(value.slice(6)); }
          }}>
          <option value="">{tr('inheritModel', { name: modelName(inherited) })}</option>
          {member.model && !options.some(option => option.id === member.model) &&
            <option value={'model:' + member.model} disabled>{modelName(member.model)}</option>}
          {options.map(option => <option key={option.id} value={'model:' + option.id}>{option.name}</option>)}
          {!native && <option value="other">{tr('enterModelId')}</option>}
        </NativeSelect>}
    </label>
    {!binding && !member.registrationDefaults && (registry.loaded || registry.error) &&
      <Button size="compact" onClick={registry.refresh}>{tr('retry')}</Button>}
    {editing && binding && !native && binding.kind !== 'custom' && <form className="project-member-model__entry" onSubmit={event => {
      event.preventDefault();
      if (editing.text.trim()) void save(editing.text.trim(), member);
    }}>
      <input {...identity.action('modelId', 'type')} aria-label={tr('enterModelId')} autoFocus required disabled={busy}
        value={editing.text} onChange={event => setEditing({ ...editing, text: event.target.value })}/>
      <Button size="compact" type="submit" disabled={busy || !editing.text.trim()}>{tr('save')}</Button>
      <Button size="compact" disabled={busy} onClick={() => { setError(''); setEditing(null); }}>{tr('cancel')}</Button>
      {editing.base.revision !== member.revision && <small>{tr('modelChanged', { name: modelName(member.model || inherited) })}</small>}
    </form>}
    {!!assignedModels.length && <small>{tr('assignedModels', { models: assignedModels.join(' · ') })}</small>}
    {error && <span role="alert">{error}</span>}
  </div>;
}
