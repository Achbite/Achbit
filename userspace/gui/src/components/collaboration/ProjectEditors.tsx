import {presentAssignment} from './attemptPresentation';
import {CollaborationErrorNotice} from './CollaborationErrorNotice';
import { useState } from 'react';
import type { CollaborationMember, CollaborationRule, CollaborationSnapshot, CollaborationTemplateMember } from '@achbit/protocol';
import type { UiLanguage } from '../../i18n';
import { DisclosureSummary, NativeSelect, ToggleSwitch } from '../../ui-components';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { collaboration } from '../../services/collaboration';
import { RetireMember } from './RetireMember';
import { Editor } from './Editor';
import { BindingTable, selectedBindings, templateRows, type BindingChanges } from './RoleBindings';
import { ManagerSelect, TeamPreview, useTemplates } from './TemplateLibrary';
import { projectRoster, projectText } from './projectView';
import { runnerNames, useRegistrations } from './useRegistrations';

type Props = { language: UiLanguage; snapshot: CollaborationSnapshot; onClose(): void; onSave(): void };

// A template role is a starting point for one new member. Its IDs and links are local to the template.
export function memberFromRole(id: string, role: CollaborationTemplateMember, managerId?: string): CollaborationMember {
  return {
    id, revision: 0, enabled: true, name: role.name, registrationId: role.registrationId ?? '',
    roleDescription: role.roleDescription, firstWork: role.firstWork, model: role.model, effort: role.effort,
    managerId, contacts: [], subscriptions: [...(role.subscriptions ?? [])],
    canDelegate: !!role.canDelegate, canBroadcast: !!role.canBroadcast,
    sendTypes: role.sendTypes?.slice(), receiveTypes: role.receiveTypes?.slice(),
  };
}

function memberFields(member: CollaborationMember) {
  return {
    member,
    sendTypes: member.sendTypes?.join(', ') ?? '',
    receiveTypes: member.receiveTypes?.join(', ') ?? '',
    subscriptions: member.subscriptions.join(', '),
  };
}

export function MemberEditor({ initial, ...props }: Props & { initial: CollaborationMember }) {
  const { language, snapshot } = props;
  const tr = projectText(language);
  const { lead } = projectRoster(snapshot);
  const creating = !initial.revision;
  const library = useTemplates(creating);
  const roles = library.templates.flatMap(template => template.members.map(role => ({
    key: JSON.stringify([template.id, role.id]), role,
    label: template.name === role.name ? template.name : template.name + ' · ' + role.name,
    hasTeam: template.members.length > 1,
  })));
  const [choice, setChoice] = useState('');
  const [drafts, setDrafts] = useState<Record<string, ReturnType<typeof memberFields>>>(() => ({
    '': memberFields(creating ? { ...initial, managerId: initial.managerId ?? lead?.id } : initial),
  }));
  const teams = library.templates.filter(t => t.members.length > 1);
  const team = teams.find(t => 'team:' + t.id === choice);
  const [teamManager, setTeamManager] = useState('');
  const [changes,setChanges]=useState<BindingChanges>({});
  const rows=templateRows(team?.members ?? []);
  const [request] = useState(() => new Map<string,string>());
  const fields = drafts[choice] ?? drafts[''];
  const draft = fields.member;
  const update = (patch: Partial<CollaborationMember>, text?: Partial<Omit<typeof fields,'member'>>) =>
    setDrafts({ ...drafts, [choice]: { ...fields, ...text, member: { ...draft, ...patch } } });
  function chooseTemplate(key: string) {
    const selected = roles.find(option => option.key === key);
    if (selected && !drafts[key]) {
      setDrafts({ ...drafts, [key]: memberFields(memberFromRole(initial.id, selected.role, lead?.id)) });
    }
    if (!!team !== key.startsWith('team:')) setRemember(false);
    setChanges({});
    setChoice(key);
  }
  const [remember, setRemember] = useState(false);
  const [adoptRegistration, setAdoptRegistration] = useState(false);
  const { entries, error, loaded, refresh } = useRegistrations(true);
  const otherMembers = snapshot.members.filter(member => member.id !== draft.id);
  const binding = entries.find(entry => entry.id === draft.registrationId);
  const effectiveBinding = draft.registrationId === initial.registrationId && !adoptRegistration ? initial.registrationDefaults ?? binding : binding;
  const sessions = useLocalAgentStore(state => state.catalog.sessions);
  const currentProject = snapshot.projectId === snapshot.scopeSessionId ? undefined : snapshot.projectId;
  const available = sessions.filter(session => session.projectId === currentProject && !otherMembers.some(m => m.sessionId === session.id));
  const coordinator = lead?.id === draft.id;
  const manager = otherMembers.find(member => member.id === draft.managerId) ?? lead;
  const model = draft.templateModel || effectiveBinding?.model;
  const effort = draft.templateEffort || effectiveBinding?.effort;
  const modelSummary = [draft.model || model, draft.effort || effort].filter(Boolean).join(' · ');
  const title = tr(coordinator ? 'centerSettings' : creating ? 'addMember' : 'editMember');
  const submit = () => {
    if (!team) {
      if (choice && !drafts[choice]) throw new Error(tr('classicConflict'));
      return collaboration.saveMember(snapshot.projectId, draft, adoptRegistration, snapshot.scopeSessionId, remember);
    }
    const bindings=selectedBindings(rows,changes);
    const key = JSON.stringify([team.id, team.revision, teamManager, remember, bindings]);
    const requestId = request.get(key) ?? crypto.randomUUID();
    request.set(key, requestId);
    return collaboration.applyTemplate(snapshot.projectId, team.id, team.revision, requestId,
      teamManager || undefined, snapshot.scopeSessionId, remember, bindings);
  };
  return <Editor {...props} title={title} submitLabel={team ? tr('addTeamCount',{count:team.members.length}) : creating ? title : tr('save')}
    draft={[drafts, choice, remember, adoptRegistration, teamManager, changes]} submit={submit}>
    {creating && <label>{tr('memberTemplate')}
      <NativeSelect data-editor-focus value={choice} onChange={event => chooseTemplate(event.target.value)}>
        <option value="">{tr('customMember')}</option>
        {!!teams.length && <optgroup label={tr('teamTemplates')}>
          {teams.map(t => <option key={t.id} value={'team:' + t.id}>{t.name} · {tr('memberCount',{n:t.members.length})}</option>)}
        </optgroup>}
        {!!roles.length && <optgroup label={tr('singleRole')}>
          {roles.map(({key, label}) => <option key={key} value={key}>{label}</option>)}
        </optgroup>}
      </NativeSelect>
      {choice && !team && <small>{tr(roles.find(row => row.key === choice)?.hasTeam ? 'roleCopyHint' : 'templateCopyHint')}</small>}
    </label>}
    {library.error && <CollaborationErrorNotice language={language} error={library.error} onRetry={library.refresh}/>}
    {team ? <><TeamPreview template={team} snapshot={snapshot} language={language} managerId={teamManager}
      onManagerChange={id=>setTeamManager(id ?? '')}/>
      <BindingTable tr={tr} rows={rows} entries={entries} changes={changes} onChange={setChanges}/></> : <>
    <div className={coordinator ? 'project-member-fields':'project-pair'}>
      <label>{tr('name')}<input data-editor-focus required value={draft.name} placeholder={tr(coordinator ? 'graph.lead' : 'nameExample')}
        onChange={e => update({ name: e.target.value })}/></label>
      {!coordinator && <label>{tr('executorName')}<NativeSelect required value={draft.registrationId}
        onChange={e => update({ registrationId: e.target.value, sessionId: undefined })}>
        <option value="">{tr('chooseExecutor')}</option>
        {entries.map(entry => {
          const kind = runnerNames[entry.kind];
          return <option key={entry.id} value={entry.id}>{entry.name}{entry.name !== kind && ' · ' + kind}{!entry.enabled && ' · ' + tr('disabled')}</option>;
        })}
      </NativeSelect></label>}
    </div>
    {!coordinator && error && <CollaborationErrorNotice language={language} error={error} onRetry={refresh}/>}
    {!coordinator && loaded && !entries.length && <p>{tr('registerFirst')}</p>}
    {!coordinator && loaded && entries.length > 0 && draft.registrationId && !binding && <small role="alert">{tr('bindingUnavailable')}</small>}
    <label>{tr('roleDescription')}<textarea rows={2} value={draft.roleDescription ?? ''} placeholder={tr(coordinator ? 'coordinatorRole' : 'roleExample')}
      onChange={e => update({ roleDescription: e.target.value })}/></label>
    {!coordinator && <details className="project-member-section">
      <DisclosureSummary>{tr('modelOptions')}<small>{modelSummary || tr('runtimeDefault')}</small></DisclosureSummary>
      <div className="project-member-fields">
        {initial.templateId && <small>{tr('template')} · {initial.templateId}</small>}
        {initial.registrationRevision && binding && initial.registrationId === binding.id && initial.registrationRevision !== binding.revision &&
          <label className="project-check"><ToggleSwitch checked={adoptRegistration} onChange={e=>setAdoptRegistration(e.target.checked)} />
            {tr('adoptDefaults')}</label>}
        <div className="project-pair">
          <label>{tr('model')}<input value={draft.model ?? ''} placeholder={model || tr('runtimeDefault')}
            onChange={e => update({ model: e.target.value || undefined })}/></label>
          <label>{tr('effort')}{binding?.kind === 'codex'
            ? <NativeSelect value={draft.effort ?? ''} onChange={e => update({ effort: e.target.value || undefined })}>
                <option value="">{effort ? tr('inheritModel', { name:effort }) : tr('runtimeDefault')}</option>
                {[...new Set(['low','medium','high','xhigh','max', ...(draft.effort ? [draft.effort] : [])])].map(value =>
                  <option key={value} value={value}>{value}</option>)}
              </NativeSelect>
            : <input value={draft.effort ?? ''} placeholder={effort || tr('runtimeDefault')}
                onChange={e => update({ effort: e.target.value || undefined })}/>}</label>
        </div>
        {!coordinator && binding?.kind === 'native' && <label>{tr('sessionId')}<NativeSelect value={draft.sessionId ?? ''}
          onChange={e => update({ sessionId: e.target.value || undefined })}>
          <option value="">{tr('unbound')}</option>
          {draft.sessionId && !available.some(s => s.id === draft.sessionId) && <option>{draft.sessionId}</option>}
          {available.map(s => <option key={s.id} value={s.id}>{s.title}</option>)}
        </NativeSelect></label>}
      </div>
    </details>}
    <details className="project-member-section">
      <DisclosureSummary>{tr('memberCoordination')}
        <small>{coordinator ? tr('mainConversation') : tr('reportsToName',{ name: manager?.name ?? tr('mainConversation') })}</small>
      </DisclosureSummary>
      <div className="project-member-fields">
        <ManagerSelect snapshot={snapshot} language={language} memberId={draft.id} value={draft.managerId}
          onChange={managerId => update({ managerId })}/>
        {!!otherMembers.length && <fieldset className="project-member-contacts"><legend>{tr('canContact')}</legend>
          {otherMembers.map(member => <label className="project-check" key={member.id}><input type="checkbox"
            checked={draft.contacts.includes(member.id)} onChange={e => update({ contacts: e.target.checked
              ? [...draft.contacts, member.id] : draft.contacts.filter(id => id !== member.id) })}/>{member.name}</label>)}
        </fieldset>}
        <div className="project-editor-switches">{(['canDelegate', 'canBroadcast'] as const).map(key =>
          <label className="project-check" key={key}><ToggleSwitch checked={draft[key]}
            onChange={e => update({ [key]: e.target.checked })}/>{tr(key)}</label>)}</div>
        <details className="project-member-section">
          <DisclosureSummary>{tr('messageFilters')}</DisclosureSummary>
          <div className="project-member-fields">
            {(['sendTypes','receiveTypes','subscriptions'] as const).map(key => <label key={key}>{tr(key)}
              <input value={fields[key]} placeholder={key === 'subscriptions' ? '' : tr('allTypes')} onChange={e => {
                const text = e.target.value;
                const values = [...new Set(text.split(/[,，]/).map(value => value.trim()).filter(Boolean))];
                update({ [key]: key === 'subscriptions' || text.trim() ? values : undefined }, { [key]: text });
              }}/>
            </label>)}
          </div>
        </details>
      </div>
    </details>
    </>}
    <div className="project-member-scope">
      <label>{tr('saveScope')}
        <NativeSelect value={remember ? 'project' : 'session'} onChange={event => setRemember(event.target.value === 'project')}>
          <option value="session">{tr('onlySession')}</option>
          <option value="project">{tr('rememberTeam')}</option>
        </NativeSelect>
      </label>
      {!team && !coordinator && <label className="project-check"><ToggleSwitch checked={draft.enabled}
        onChange={e => update({ enabled: e.target.checked })}/>{tr('enableMember')}</label>}
    </div>
    {remember && <small>{tr('defaultTeamHint')}</small>}
    {!creating && !coordinator && <RetireMember member={initial} snapshot={snapshot} language={language} refresh={props.onSave}/>}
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

export function dispatchTargets(snapshot: CollaborationSnapshot, sessionId?: string) {
  return snapshot.members.filter(member => member.enabled && !member.plannerMandate &&
    (!sessionId || member.sessionId !== sessionId) && (!member.lifecycle || member.lifecycle === 'active'));
}

export function deliveryTargets(snapshot:CollaborationSnapshot, sender:string) {
  const routes=new Set(snapshot.teamRoutes?.filter(r=>r.from===sender && r.message).map(r=>r.to));
  return dispatchTargets(snapshot,snapshot.scopeSessionId).filter(m=>m.id!==sender && routes.has(m.id));
}

export function DispatchEditor(props: Props & { scopeSessionId?: string; initialMemberId?: string }) {
  const tr = projectText(props.language);
  const [memberId, setMember] = useState(props.initialMemberId ?? '');
  const targets = dispatchTargets(props.snapshot, props.scopeSessionId);
  const target = targets.find(m => m.id === memberId);
  const [deliverTo,setDeliverTo]=useState('');
  const recipients=deliveryTargets(props.snapshot,memberId);
  const missingRecipient=!!deliverTo && !recipients.some(m=>m.id===deliverTo);
  const binding = target?.registrationDefaults;
  const [title, setTitle] = useState('');
  const [dependsOn, setDependsOn] = useState<string[]>([]);
  const [request, setRequest] = useState({ input: '', id: crypto.randomUUID() });
  const draft=[memberId,title,dependsOn,deliverTo];
  return <Editor {...props} draft={draft} title={tr('dispatch')} submitLabel={tr('dispatch')} submit={() => {
    if (!target || missingRecipient) throw new Error(tr('targetUnavailable'));
    if (!title.trim()) throw new Error(tr('taskRequired'));
    const input = JSON.stringify(draft);
    const id = input === request.input ? request.id : crypto.randomUUID();
    setRequest({ input, id });
    return collaboration.dispatch(props.snapshot.projectId, memberId, title, dependsOn, id, props.scopeSessionId,deliverTo || undefined);
  }}>
    <label>{tr('target')}<NativeSelect required value={target ? memberId : ''} onChange={e => {setMember(e.target.value);setDeliverTo('');}}>
      <option value="">{tr('choose')}</option>{targets.map(m => <option key={m.id} value={m.id}>{m.name}</option>)}</NativeSelect></label>
    {memberId && !target && <small role="alert">{tr('targetUnavailable')}</small>}
    {target && <small>{[binding?.name, target.model || target.templateModel || binding?.model,
      target.effort || target.templateEffort || binding?.effort].filter(Boolean).join(' · ')}</small>}
    <label>{tr('task')}<textarea data-editor-focus required value={title} onChange={e => setTitle(e.target.value)} /></label>
    {props.scopeSessionId && target && <label>{tr('deliverTo')}
      <NativeSelect value={deliverTo} disabled={!recipients.length && !deliverTo} onChange={e=>setDeliverTo(e.target.value)}>
        <option value="">{tr(recipients.length ? 'noForward':'noRecipients')}</option>
        {missingRecipient && <option value={deliverTo} disabled>{tr('targetUnavailable')}</option>}
        {recipients.map(m=><option key={m.id} value={m.id}>
          {m.name} · {m.registrationDefaults?.name || m.registrationId}
          {recipients.some(other=>other.name===m.name && other.id!==m.id) && ' · '+m.id}
        </option>)}
      </NativeSelect>
      {deliverTo && <small>{tr(missingRecipient ? 'targetUnavailable':'directDeliveryHint')}</small>}
    </label>}
    {!!props.snapshot.tasks.length && <fieldset className="project-choice-set"><legend>{tr('dependsOn')}</legend>
      {props.snapshot.tasks.map(task => <label className="project-check" key={task.id}><input type="checkbox" checked={dependsOn.includes(task.id)}
        onChange={e => setDependsOn(e.target.checked ? [...dependsOn, task.id] : dependsOn.filter(id => id !== task.id))} />{presentAssignment(task,props.language).heading}</label>)}</fieldset>}
  </Editor>;
}
