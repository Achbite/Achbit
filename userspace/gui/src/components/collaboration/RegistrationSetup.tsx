import {CollaborationErrorNotice} from './CollaborationErrorNotice';
import React, { useContext, useId, useRef, useState } from 'react';
import type { CollaborationRegistration } from '@achbit/protocol';
import type { UiLanguage } from '../../i18n';
import { Button, IconButton, PanelHeader, UiIcon } from '../../ui-components';
import { collaboration } from '../../services/collaboration';
import ProjectFolderDialog from '../workspace-open-dialog/ProjectFolderDialog';
import { AgentSetupConversationContext } from './agentSetupConversation';
import { PresetRow, RegistrationHelp } from './RegistrationPicker';
import { projectText } from './projectView';

type Route = 'program' | 'source' | 'official';
const routeIcons = { program: 'terminal', source: 'folder', official: 'download' } as const;

export function absoluteHostPath(value: string) {
  return /^(?:\/|[a-z]:[\\/]|\\\\[^\\]+\\[^\\]+)/i.test(value.trim());
}

export function registrationMessage(language: UiLanguage, name: string, route: 'source' | 'official', repo: string, target: string) {
  const tr = projectText(language);
  return [
    tr('setup.request', { name }), route === 'source' ? tr('setup.useSource', { path: repo }) : tr('setup.useOfficial'),
    target ? tr('setup.useTarget', { path: target }) : tr('setup.askTarget'), tr('setup.verifyRequest'),
  ].join('\n');
}

interface SetupProps {
  initial: CollaborationRegistration;
  language: UiLanguage;
  onBack(): void;
  onReload(): void;
  onClose(): void;
  onRegistered(entry: CollaborationRegistration): void;
}

export function RegistrationSetup({ initial, language, onBack, onClose, onReload, onRegistered }: SetupProps) {
  const tr = projectText(language);
  const conversations = useContext(AgentSetupConversationContext);
  const repair = initial.revision > 0;
  const [route, setRoute] = useState<Route | null>(repair ? 'program' : null);
  const [name, setName] = useState(initial.name);
  const [program, setProgram] = useState(initial.executable);
  const [repo, setRepo] = useState('');
  const [target, setTarget] = useState('');
  const [args, setArgs] = useState(initial.args?.join('\n') ?? '');
  const [choosing, setChoosing] = useState<'program' | 'repo' | 'target' | null>(null);
  const [draft, setDraft] = useState<{ source: string; text: string; id: string } | null>(null);
  const [reviewing, setReviewing] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const submitting = useRef(false);
  const formId = useId();
  const source = JSON.stringify([name.trim(), route, repo.trim(), target.trim()]);
  const validName = Boolean(name.trim());
  const back = () => {
    setError('');
    if (reviewing) setReviewing(false);
    else if (repair || !route) onBack();
    else setRoute(null);
  };
  const submit = async () => {
    if (submitting.current || !route || !validName) return;
    setError('');
    if (!reviewing && route !== 'program') {
      if ((route === 'source' && !absoluteHostPath(repo)) || (target.trim() && !absoluteHostPath(target))) return;
      if (source !== draft?.source) setDraft({
        source, id: crypto.randomUUID(), text: registrationMessage(language, name.trim(), route, repo.trim(), target.trim()),
      });
      setReviewing(true);
      return;
    }
    submitting.current = true;
    setBusy(true);
    try {
      if (route === 'program') {
        if (!absoluteHostPath(program)) return;
        const entity = { ...initial, name: name.trim(), executable: program.trim() };
        if (entity.kind === 'custom') {
          entity.transport ??= 'oneshot-stdio';
          entity.launchMode = 'managed';
          entity.args = args ? args.split(/\r?\n/) : [];
        }
        onRegistered(await collaboration.saveRegistration(entity));
      } else if (draft?.text.trim() && conversations) {
        await conversations.start({ requestId: draft.id, agentName: name.trim(), message: draft.text });
        onClose();
      }
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      submitting.current = false;
      setBusy(false);
    }
  };
  const pathField = (key: 'program' | 'repo' | 'target', value: string, change: (v: string) => void) => {
    const file = key === 'program';
    const label = file ? tr(initial.kind === 'custom' ? 'setup.adapter' : 'executable') : tr('setup.' + key);
    return <div className="project-setup-field"><div className="project-registration-heading">
      <label htmlFor={formId + key}>{label}</label>
      {key === 'target' && <small>{tr('setup.optional')}</small>}
      {file && initial.kind === 'custom' && <RegistrationHelp label={tr('setupHelp')} description={initial.transport === 'antigravity-headless' ? tr('protocolHint', { protocol: 'Antigravity stream-json' }) : tr('oneShotSetupHint', { name: name || tr('customRunner') })} />}
    </div>
    <div className="project-setup-path"><input id={formId + key} value={value}
      placeholder={tr(key === 'target' ? 'setup.askTargetHint' : 'setup.absolutePath')}
      onChange={e => change(e.target.value)} /><Button onClick={() => setChoosing(key)}>
      <UiIcon name="folderOpen" size={16} />{tr(file ? 'setup.chooseFile' : 'setup.chooseFolder')}</Button></div>
    {value.trim() && !absoluteHostPath(value) && <small>{tr('setup.absolutePath')}</small>}</div>;
  };
  const title = reviewing ? tr('setup.review') : route ? tr('setup.' + route) : initial.name || tr('customRunner');
  return <section className="project-registration-picker project-registration-setup" aria-label={title}>
    <PanelHeader><div className="project-registration-heading">
      <IconButton icon="chevronLeft" disabled={busy} aria-label={tr('setup.back')} onClick={back} />
      <h2 className="settings-title">{title}</h2></div><Button disabled={busy} onClick={onClose}>{tr('cancel')}</Button></PanelHeader>
    {!route ? <div className="project-preset-list">{(['program', 'source', 'official'] as const).map(key =>
      <PresetRow key={key} name={tr('setup.' + key)} description={tr('setup.' + key + 'Hint')} icon={routeIcons[key]}
        onChoose={() => { setRoute(key); setError(''); }} />)}</div> :
    <form className="project-form project-setup-form" onSubmit={event => { event.preventDefault(); void submit(); }}>
      <fieldset disabled={busy}>
        {reviewing && draft ? <label>{tr('setup.draft')}<textarea autoFocus rows={6} value={draft.text}
          onChange={event => { setError(''); setDraft({ ...draft, text: event.target.value, id: crypto.randomUUID() }); }} /></label> : <>
          {!!initial.name && <strong className="project-registration-heading"><UiIcon name={routeIcons[route]} size={16} />{initial.name}</strong>}
          {(route === 'program' || !initial.name) && <label>{tr('name')}<input autoFocus={!initial.name} required value={name} onChange={e => setName(e.target.value)} /></label>}
          {route === 'program' ? <>
            {pathField('program', program, setProgram)}
            {initial.kind === 'custom' && <label>{tr('arguments')}<textarea value={args} rows={2} onChange={e => setArgs(e.target.value)} /></label>}
          </> : <>
            {route === 'source' && pathField('repo', repo, setRepo)}
            {pathField('target', target, setTarget)}
            {draft && source !== draft.source && <small>{tr('setup.changed')}</small>}
          </>}
        </>}
        {error && <div><CollaborationErrorNotice language={language} error={error}/>
          {route === 'program' && <Button onClick={onReload}>{tr('setup.reload')}</Button>}</div>}
        {reviewing && !conversations && <p role="status">{tr('setup.noChat')}</p>}
        <div className="project-actions">
          {reviewing && <Button variant="secondary" onClick={back}>{tr('setup.adjust')}</Button>}
          <Button variant="primary" type="submit" disabled={busy || !validName || (reviewing ? !draft?.text.trim() || !conversations :
            route === 'program' ? !absoluteHostPath(program) : (route === 'source' && !absoluteHostPath(repo)) || (!!target.trim() && !absoluteHostPath(target)))}>
            {tr(reviewing ? 'setup.send' : route === 'program' ? 'setup.saveProbe' : 'setup.review')}</Button>
        </div>
      </fieldset>
    </form>}
    {choosing && <ProjectFolderDialog language={language} selectionMode={choosing === 'program' ? 'file' : 'directory'}
      title={tr(choosing === 'program' ? 'setup.chooseFile' : 'setup.chooseFolder')} onCancel={() => setChoosing(null)}
      onSelect={path => { ({ program: setProgram, repo: setRepo, target: setTarget })[choosing](path); setChoosing(null); }} />}
  </section>;
}
