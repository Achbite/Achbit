import {CollaborationErrorNotice} from './CollaborationErrorNotice';
import { useMemo, useState, type Ref } from 'react';
import type { CollaborationMember, CollaborationSnapshot } from '@achbit/protocol';
import type { UiLanguage } from '../../i18n';
import { activeTaskAttempt, collaboration } from '../../services/collaboration';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { ExternalAccount } from './ExternalAccount';
import { Button, NativeSelect, UiIcon } from '../../ui-components';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import { effectiveAttemptModel, projectText } from './projectView';
import { useRegistrations } from './useRegistrations';
import './memberModelControl.css';

export function MemberModelControl({ member, snapshot, language, onSave, summary }: {
  summary?: { manager?: string; contacts: string; open: boolean; toggle(): void; trigger: Ref<HTMLButtonElement> };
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
  const memberTarget=useMemo(()=>snapshot.scopeSessionId ? {accountTarget:'member' as const,projectId:snapshot.projectId,
    scopeSessionId:snapshot.scopeSessionId,memberId:member.id,instanceId:binding?.instanceId ?? 'legacy'} : undefined,
    [snapshot.projectId,snapshot.scopeSessionId,member.id,binding?.instanceId]);
  const native = binding?.kind === 'native';
  const modelName = (id?: string) => (native ? profiles.find(profile => profile.id === id)?.name : undefined) || id || tr('runtimeDefault');
  const inheritedEffort = member.templateEffort || binding?.effort;
  const inherited = member.templateModel || binding?.model;
  if (summary) {
    const effort = member.effort || inheritedEffort;
    const model = binding?.kind === 'custom' ? tr('modelManagedByCommand') : modelName(member.model || inherited);
    return <dl className="project-member-facts">
      <dt>{tr('executorName')}</dt><dd>{binding?.name || tr(registry.loaded || registry.error ? 'bindingUnavailable' : 'loading')}</dd>
      <dt>{tr('newTaskModel')}</dt><dd>
        <Button className="project-model-quick" size="compact" ref={summary.trigger} aria-expanded={summary.open}
          onClick={summary.toggle}><span>{model}{effort && ' · ' + effort}</span>
          <UiIcon name={summary.open ? 'chevronDown' : 'chevronRight'} size={12}/>
        </Button>
      </dd>
      {summary.manager && <><dt>{tr('reportsTo')}</dt><dd>{summary.manager}</dd></>}
      {summary.contacts && <><dt>{tr('canContact')}</dt><dd>{summary.contacts}</dd></>}
    </dl>;
  }
  const source = member.model ? 'member' : member.templateModel ? 'template' : binding?.model ? 'registration' : 'runtime';
  const tasks = snapshot.tasks.filter(task => task.memberId === member.id);
  const attempts = tasks.flatMap(task => task.attempts);
  const assignedModels = [...new Set(tasks.map(task => activeTaskAttempt(task)).filter(a => a !== undefined).map(a =>
    a.registration.kind === 'native' ? profiles.find(profile => profile.id === a.registration.model)?.name || a.registration.model
      : effectiveAttemptModel(a)).filter(Boolean))];
  const options = native ? profiles.filter(profile => profile.enabled).map(profile => ({ id: profile.id, name: profile.name || profile.id })) :
    [...new Set([binding?.model, member.templateModel, member.model, ...attempts.filter(a => a.registration.id === member.registrationId)
      .map(effectiveAttemptModel)].filter((id): id is string => !!id))].map(id => ({ id, name: id }));

  async function save(model: string, base = member, effort = base.effort) {
    if (busy) return;
    setBusy(true); setError('');
    try {
      await collaboration.saveMember(snapshot.projectId, { ...base, model: model || undefined, effort: effort || undefined }, false, snapshot.scopeSessionId, false);
      setEditing(null); onSave();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
      onSave();
    } finally { setBusy(false); }
  }

  return <><div className="project-member-model" {...identity.part('root')}>
    {binding && <small>{tr('binding')} · {binding.name}</small>}
    <label>
      <span className="project-member-model__label">{tr('dispatchModel')}{binding && <small>{tr('from.' + source)}</small>}</span>
      {!binding ? <small>{tr(registry.error || registry.loaded ? 'bindingUnavailable' : 'loading')}</small> :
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
    {binding?.kind === 'codex' ? <label>
      <span className="project-member-model__label">{tr('effort')}</span>
      <NativeSelect disabled={busy || !!editing} value={member.effort || ''}
        onChange={event => void save(member.model || '', member, event.target.value)}>
        <option value="">{tr('inheritModel', { name: inheritedEffort || tr('runtimeDefault') })}</option>
        {[...new Set(['low', 'medium', 'high', 'xhigh', 'max', ...(member.effort ? [member.effort] : [])])].map(effort =>
          <option key={effort} value={effort}>{effort}</option>)}
      </NativeSelect>
    </label> : binding && binding.kind !== 'custom' && <small>{tr('effort')} · {member.effort || inheritedEffort || tr('runtimeDefault')}</small>}
    {registry.error && !binding && <CollaborationErrorNotice language={language} error={registry.error} onRetry={registry.refresh}/>}
    {!binding && !member.registrationDefaults && registry.loaded && !registry.error &&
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
    {error && <CollaborationErrorNotice language={language} error={error}/>}
  </div>
  {memberTarget && binding?.enabled && member.enabled && (!member.lifecycle || member.lifecycle==='active')
    && binding.executionMode !== 'vendor' && (binding.kind==='codex' || binding.kind==='dsh') &&
      <ExternalAccount entry={binding} target={memberTarget} language={language}/>}</>;
}
