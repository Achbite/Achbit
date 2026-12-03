import { useUiOwner } from '../../ui-ownership/useUiOwner';
import React, { useId, useState } from 'react';
import type { UiLanguage } from '../../i18n';
import { Button, UiIcon } from '../../ui-components';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { requestReader } from '../local-agent/readerState';
import { projectAttention, projectText, roleView, useProject, useProjectId } from './projectView';
import './collaboration.css';

function useCollaborationMode() {
  const projection = useLocalAgentStore(state => state.projection);
  const draft = useLocalAgentStore(state => state.draftCollaborationRole);
  const sessionId = useLocalAgentStore(state => state.sessionId);
  const projectId = useProjectId();
  const child = Boolean(projection?.agentContext);
  return { ...roleView(projection, draft), sessionId, projectId, child };
}

export function CollaborationControl({ language, disabled }: { language: UiLanguage; disabled: boolean }) {
  const tr = projectText(language);
  const { sessionId, projectId, selected, current, pending, child } = useCollaborationMode();
  const identity = useUiOwner('collaboration.mode', undefined, { projectId, sessionId });
  const setRole = useLocalAgentStore(state => state.setCollaborationRole);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const group = useId();
  if (!projectId || child) return null;
  async function switchMode(role: 'standard' | 'planner') {
    if (role === selected || saving) return;
    setSaving(true); setError('');
    try { await setRole(role); } catch (cause) { setError(String(cause)); } finally { setSaving(false); }
  }
  return <div className="project-collaboration-control">
    <div className="project-mode-options" role="radiogroup" aria-label={tr('mode')} aria-busy={saving}>
      {(['standard', 'planner'] as const).map(role =>
        <label key={role} title={tr('modeHint.' + role)}>
          <input {...identity.action('select', 'click', { role })} type="radio" name={group} value={role}
            checked={selected === role} disabled={disabled || saving} onChange={() => void switchMode(role)} />
          <span>{tr(role)}</span>
        </label>)}
    </div>
    {pending && <small role="status" title={tr('pending', { current: tr(current) })} aria-label={tr('pending', { current: tr(current) })}>{tr('nextRun')}</small>}
    {error && <small role="alert">{error}</small>}
  </div>;
}

export function ProjectWorkMenuItem({ language, onOpen }: { language: UiLanguage; onOpen(): void }) {
  const { sessionId, projectId, selected, current } = useCollaborationMode();
  const identity = useUiOwner('collaboration.menu', undefined, { sessionId, projectId });
  const tr = projectText(language);
  if (!sessionId || !projectId || (selected !== 'planner' && current !== 'planner')) return null;
  return <button type="button" role="menuitem" {...identity.action('open', 'click')} onClick={() => {
    onOpen(); requestReader(sessionId, { kind: 'agent', parentSessionId: sessionId, project: { projectId } });
  }}><UiIcon name="subagents" /><span><b>{tr('project')}</b></span></button>;
}

export function ProjectWorkSummary({ active, language, onOpen }: { active: boolean; language: UiLanguage; onOpen(projectId: string): void }) {
  const tr = projectText(language);
  const { projectId, sessionId, selected, current } = useCollaborationMode();
  const identity = useUiOwner('collaboration.summary', undefined, { projectId, sessionId });
  const visible = Boolean(sessionId && projectId && (selected === 'planner' || current === 'planner'));
  const { snapshot, error, refresh } = useProject(projectId, active && visible, sessionId);
  if (!visible || !sessionId || !projectId) return null;
  const attention = snapshot ? projectAttention(snapshot) : null;
  return <section className="achbit-gui-task-list-card project-work-summary">
    <header className="project-work-summary__heading">
      <h2>{tr('project')}</h2>
      <Button {...identity.action('open', 'click')} id="project-work-open" size="compact" variant="secondary" onClick={() => onOpen(projectId)}>{tr('openProject')}<UiIcon name="chevronRight" size={12}/></Button>
    </header>
    {snapshot ? <>
      <p>{tr('summary', { members: snapshot.members.filter(member => member.enabled).length,
        running: snapshot.tasks.filter(task => task.status === 'running').length, queued: snapshot.tasks.filter(task => task.status === 'queued').length })}</p>
      {attention && (attention.incidents.length > 0 || attention.reviews.length > 0 || attention.waiting.length + attention.memberWaits.length > 0) && <p className="project-summary-status">
        {attention.incidents.length > 0 && <span>{tr('supervision')} {attention.incidents.length}</span>}
        {attention.reviews.length > 0 && <span>{tr('review.pending')} {attention.reviews.length}</span>}
        {attention.waiting.length + attention.memberWaits.length > 0 && <span>{tr('waiting')} {attention.waiting.length + attention.memberWaits.length}</span>}</p>}
      {!snapshot.members.some(member => member.enabled) && <p>{tr('noEligibleMember')}</p>}
    </> : !error && <p role="status">{tr('loading')}</p>}
    {error && <div role="alert">{error} <Button size="compact" onClick={refresh}>{tr('retry')}</Button></div>}
  </section>;
}
