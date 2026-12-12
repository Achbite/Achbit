import {presentAssignment} from './attemptPresentation';
import {CollaborationErrorNotice} from './CollaborationErrorNotice';
import React, { useState } from 'react';
import type { CollaborationMember, CollaborationRule, CollaborationSnapshot } from '@achbit/protocol';
import type { UiLanguage } from '../../i18n';
import { Button, NativeSelect, ToggleSwitch } from '../../ui-components';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { collaboration } from '../../services/collaboration';
import { Editor } from './Editor';
import { projectText } from './projectView';
import { runnerNames, useRegistrations } from './useRegistrations';

type Props = { language: UiLanguage; snapshot: CollaborationSnapshot; onClose(): void; onSave(): void };

export function MemberEditor({ initial, ...props }: Props & { initial: CollaborationMember }) {
  const { language, snapshot } = props;
  const [draft, setDraft] = useState(initial);
  const [remember, setRemember] = useState(false);
  const [adoptRegistration, setAdoptRegistration] = useState(false);
  const [types, setTypes] = useState({ sendTypes: (initial.sendTypes ?? []).join(', '), receiveTypes: (initial.receiveTypes ?? []).join(', ') });
  const [subscriptions, setSubscriptions] = useState(initial.subscriptions.join(', '));
  const { entries, error, loaded, refresh } = useRegistrations(true);
  const otherMembers = snapshot.members.filter(member => member.id !== draft.id);
  const binding = entries.find(entry => entry.id === draft.registrationId);
  const effectiveBinding = draft.registrationId === initial.registrationId && !adoptRegistration ? initial.registrationDefaults ?? binding : binding;
  const sessions = useLocalAgentStore(state => state.catalog.sessions);
  const currentProject=snapshot.projectId===snapshot.scopeSessionId ? undefined : snapshot.projectId;
  const available = sessions.filter(session => session.projectId === currentProject && !otherMembers.some(m => m.sessionId === session.id));
  const tr = projectText(language);
  return <Editor {...props} draft={[draft, remember, adoptRegistration, types, subscriptions]} title={tr(initial.revision ? 'editMember' : 'addMember')} submit={() => collaboration.saveMember(snapshot.projectId,
    { ...draft, subscriptions: [...new Set(subscriptions.split(/[,，]/).map(value => value.trim()).filter(Boolean))] }, adoptRegistration, snapshot.scopeSessionId, remember)}>
    <label className="project-check"><ToggleSwitch checked={remember} onChange={e=>setRemember(e.target.checked)} />{tr('rememberTeam')}</label>
    <label>{tr('name')}<input data-editor-focus required value={draft.name} onChange={e => setDraft({ ...draft, name: e.target.value })} /></label>
    <label>{tr('roleDescription')}<textarea value={draft.roleDescription ?? ''} onChange={e => setDraft({ ...draft, roleDescription: e.target.value })} /></label>
    <fieldset className="project-editor-group"><legend>{tr('memberExecution')}</legend>
      <label>{tr('binding')}<NativeSelect required value={draft.registrationId} onChange={e => setDraft({ ...draft, registrationId: e.target.value, sessionId: undefined })}>
        <option value="">{tr('choose')}</option>
        {entries.map(entry => <option key={entry.id} value={entry.id}>{entry.name} · {runnerNames[entry.kind]}{entry.enabled ? '' : ' · ' + tr('disabled')}</option>)}
      </NativeSelect></label>
      {error && <CollaborationErrorNotice language={language} error={error} onRetry={refresh}/>}
      {loaded && !entries.length && <p>{tr('registerFirst')}</p>}
      {initial.templateId && <small>{tr('template')} · {initial.templateId}</small>}
      {initial.registrationRevision && binding && initial.registrationId === binding.id && initial.registrationRevision !== binding.revision &&
        <label className="project-check"><ToggleSwitch checked={adoptRegistration} onChange={e => setAdoptRegistration(e.target.checked)} />
          {tr('adoptDefaults')}</label>}
      <div className="project-pair">{(['model', 'effort'] as const).map(key => {
        const templateValue = key === 'model' ? initial.templateModel : initial.templateEffort;
        const inherited = templateValue || effectiveBinding?.[key];
        return <label key={key}>{tr(key)}<input value={draft[key] ?? ''} placeholder={inherited || tr('runtimeDefault')}
          onChange={e => setDraft({ ...draft, [key]: e.target.value })} />
          <small>{tr('from.' + (draft[key] ? 'member' : templateValue ? 'template' : inherited ? 'registration' : 'runtime'))}</small></label>;
      })}</div>
      {binding?.kind === 'native' && <label>{tr('sessionId')}<NativeSelect value={draft.sessionId ?? ''} onChange={e =>
        setDraft({ ...draft, sessionId: e.target.value || undefined })}>
          <option value="">{tr('unbound')}</option>
          {draft.sessionId && !available.some(s => s.id === draft.sessionId) && <option>{draft.sessionId}</option>}
          {available.map(s => <option key={s.id} value={s.id}>{s.title}</option>)}
        </NativeSelect></label>}
    </fieldset>
    <fieldset className="project-editor-group"><legend>{tr('memberCoordination')}</legend>
      <label>{tr('manager')}<NativeSelect value={draft.managerId ?? ''} onChange={e => setDraft({ ...draft, managerId: e.target.value || undefined })}>
        <option value="">{tr('lead')}</option>{otherMembers.filter(m => m.canDelegate).map(m => <option key={m.id} value={m.id}>{m.name}</option>)}</NativeSelect></label>
      <fieldset className="project-choice-set"><legend>{tr('contacts')}</legend>
        {otherMembers.length ? otherMembers.map(member => <label className="project-check" key={member.id}><input type="checkbox"
          checked={draft.contacts.includes(member.id)} onChange={e => setDraft({ ...draft, contacts: e.target.checked
            ? [...draft.contacts, member.id] : draft.contacts.filter(id => id !== member.id) })} />{member.name}</label>) : <small>{tr('empty')}</small>}</fieldset>
      <div className="project-pair">{(['sendTypes','receiveTypes'] as const).map(key => <label key={key}>{tr(key)}
        <input value={types[key]} placeholder={tr('allTypes')} onChange={e => {
          const text = e.target.value; setTypes({ ...types, [key]: text });
          setDraft({ ...draft, [key]: text.trim() ? [...new Set(text.split(/[,，]/).map(s => s.trim()).filter(Boolean))] : undefined });
        }} /></label>)}</div>
      <label>{tr('subscriptions')}<input value={subscriptions} onChange={e => setSubscriptions(e.target.value)} /></label>
      <div className="project-editor-switches">{(['canDelegate', 'canBroadcast'] as const).map(key =>
        <label className="project-check" key={key}><ToggleSwitch checked={draft[key]}
          onChange={e => setDraft({ ...draft, [key]: e.target.checked })} />{tr(key)}</label>)}</div>
    </fieldset>
    <label className="project-check"><ToggleSwitch checked={draft.enabled}
      onChange={e => setDraft({ ...draft, enabled: e.target.checked })} />{tr('enabled')}</label>
  </Editor>;
}

export function DutyEditor({ initial, ...props }: Props & { initial: CollaborationRule }) {
  const [draft, setDraft] = useState(initial);
  const [remember, setRemember] = useState(false);
  const tr = projectText(props.language);
  return <Editor {...props} draft={[draft, remember]} title={tr('duty')}
    submit={() => collaboration.saveRule(props.snapshot.projectId, draft, props.snapshot.scopeSessionId, remember)}>
    <label className="project-check"><ToggleSwitch checked={remember} onChange={e=>setRemember(e.target.checked)} />{tr('rememberTeam')}</label>
    <label>{tr('name')}<input data-editor-focus required value={draft.name} onChange={e => setDraft({ ...draft, name: e.target.value })} /></label>
    <label>{tr('target')}<NativeSelect value={draft.targetId} required onChange={e => setDraft({ ...draft, targetId: e.target.value })}>
      <option value="">{tr('choose')}</option>{props.snapshot.members.map(m => <option key={m.id} value={m.id}>{m.name}</option>)}</NativeSelect></label>
    <div className="project-pair"><label>{tr('source')}<NativeSelect value={draft.source} onChange={e => setDraft({ ...draft, source: e.target.value === 'timer' ? 'timer' : 'event' })}>
      <option value="event">{tr('event')}</option><option value="timer">{tr('timer')}</option></NativeSelect></label>
      {draft.source === 'timer' ? <label>{tr('interval')}<input type="number" required min="1" value={draft.intervalSeconds ?? ''} onChange={e =>
        setDraft({ ...draft, intervalSeconds: e.target.valueAsNumber || undefined })} /></label>
        : <label>{tr('eventType')}<NativeSelect required value={draft.eventType} onChange={e => setDraft({ ...draft, eventType: e.target.value })}>
          <option value="">{tr('choose')}</option>{['message.sent', 'run.settled', 'agent.task.completed', 'source.received'].map(type => <option key={type} value={type}>{tr('event.'+type)}</option>)}</NativeSelect></label>}</div>
    <label>{tr('tag')}<input value={draft.tag} onChange={e => setDraft({ ...draft, tag: e.target.value })} /></label>
    <label className="project-check"><ToggleSwitch checked={draft.enabled} onChange={e => setDraft({ ...draft, enabled: e.target.checked })} />{tr('dutyEnabled')}</label>
  </Editor>;
}

export function DispatchEditor(props: Props & { scopeSessionId?: string }) {
  const tr = projectText(props.language);
  const [memberId, setMember] = useState('');
  const [title, setTitle] = useState('');
  const [dependsOn, setDependsOn] = useState<string[]>([]);
  const [request, setRequest] = useState({ input: '', id: crypto.randomUUID() });
  return <Editor {...props} draft={[memberId, title, dependsOn]} title={tr('dispatch')} submit={() => {
    const input = JSON.stringify([memberId, title, dependsOn]);
    const id = input === request.input ? request.id : crypto.randomUUID();
    setRequest({ input, id });
    return collaboration.dispatch(props.snapshot.projectId, memberId, title, dependsOn, id, props.scopeSessionId);
  }}>
    <label>{tr('target')}<NativeSelect required value={memberId} onChange={e => setMember(e.target.value)}>
      <option value="">{tr('choose')}</option>{props.snapshot.members.filter(m => m.enabled).map(m => <option key={m.id} value={m.id}>{m.name}</option>)}</NativeSelect></label>
    <label>{tr('task')}<textarea data-editor-focus required value={title} onChange={e => setTitle(e.target.value)} /></label>
    {!!props.snapshot.tasks.length && <fieldset className="project-choice-set"><legend>{tr('dependsOn')}</legend>
      {props.snapshot.tasks.map(task => <label className="project-check" key={task.id}><input type="checkbox" checked={dependsOn.includes(task.id)}
        onChange={e => setDependsOn(e.target.checked ? [...dependsOn, task.id] : dependsOn.filter(id => id !== task.id))} />{presentAssignment(task,props.language).heading}</label>)}</fieldset>}
  </Editor>;
}
