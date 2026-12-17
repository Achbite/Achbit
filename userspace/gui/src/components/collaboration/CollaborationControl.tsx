import {CollaborationErrorNotice} from './CollaborationErrorNotice';
import { TeamSettingsButton } from './TeamSettingsButton';
import { HumanBlockers } from './HumanBlockers';
import { NativeDecisionNotices } from './NativeMemberDecision';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import { useId, useState } from 'react';
import type { UiLanguage } from '../../i18n';
import { Button, RadioSegment, SegmentedControl, UiIcon } from '../../ui-components';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { requestReader } from '../local-agent/readerState';
import { EvidenceRequests } from './ProjectGovernance';
import { projectAttention, projectRoster, projectText, useCollaborationMode, useProject } from './projectView';
import './collaboration.css';

export function CollaborationControl({ language, disabled }: { language: UiLanguage; disabled: boolean }) {
  const tr = projectText(language);
  const { sessionId, projectId, selected, current, pending, child } = useCollaborationMode();
  const identity = useUiOwner('collaboration.mode', undefined, { projectId, sessionId });
  const setRole = useLocalAgentStore(state => state.setCollaborationRole);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const group = useId();
  if (child) return null;
  async function switchMode(role: 'standard' | 'planner') {
    if (role === selected || saving) return;
    setSaving(true); setError('');
    try { await setRole(role); } catch (cause) { setError(String(cause)); } finally { setSaving(false); }
  }
  return <div className="project-collaboration-control">
    <SegmentedControl role="radiogroup" aria-label={tr('mode')} aria-busy={saving}>
      {(['standard', 'planner'] as const).map(role =>
        <RadioSegment key={role} title={tr('modeHint.' + role)} {...identity.action('select', 'click', { role })}
          name={group} value={role} checked={selected === role} disabled={disabled || saving}
          onChange={() => void switchMode(role)}>{tr(role)}</RadioSegment>)}
    </SegmentedControl>
    {pending && <small role="status" title={tr('pending', { current: tr(current) })} aria-label={tr('pending', { current: tr(current) })}>{tr('nextRun')}</small>}
    {error && <CollaborationErrorNotice language={language} error={error}/>}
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
  const { collaborationProjectId: projectId, sessionId } = useCollaborationMode();
  const identity = useUiOwner('collaboration.summary', undefined, { projectId, sessionId });
  const { snapshot, error, refresh } = useProject(projectId, active, sessionId);
  if (!projectId) return null;
  const attention = snapshot ? projectAttention(snapshot) : null;
  const roster = snapshot && projectRoster(snapshot, sessionId);
  return <section className="achbit-gui-task-list-card project-work-summary">
    <header className="project-work-summary__heading">
      <h2>{tr('project')}</h2>
      <TeamSettingsButton language={language} projectId={projectId} sessionId={sessionId} />
      <Button {...identity.action('open', 'click')} id="project-work-open" size="compact" variant="secondary" onClick={() => onOpen(projectId)}>{tr('openProject')}<UiIcon name="chevronRight" size={12}/></Button>
    </header>
    {snapshot && sessionId && <>
      <NativeDecisionNotices snapshot={snapshot} scopeSessionId={sessionId} active={active} language={language} open={attempt=>{
        const task=snapshot.tasks.find(t=>t.id===attempt.taskId);
        if (task) requestReader(sessionId,{kind:'agent',parentSessionId:sessionId,project:{projectId,memberId:task.memberId,attempt}});
      }}/>
      <EvidenceRequests language={language} snapshot={{...snapshot,evidenceRequests:snapshot.evidenceRequests?.filter(r=>r.status==='human')}} refresh={refresh}
        openAttempt={attempt=>{const memberId=snapshot.tasks.find(t=>t.id===attempt.taskId)?.memberId;
          if(memberId) requestReader(sessionId,{kind:'agent',parentSessionId:sessionId,project:{projectId,memberId,attempt}});}}/>
      <HumanBlockers snapshot={snapshot} language={language} open={attempt=>{
        const task=snapshot.tasks.find(t=>t.id===attempt.taskId);
        if (task) requestReader(sessionId,{kind:'agent',parentSessionId:sessionId,project:{projectId,memberId:task.memberId,attempt}});
      }}/>
    </>}
    {snapshot && roster ? <>
      {roster.lead && <p>{tr('mainConversation')} · {roster.lead.name}</p>}
      <p>{tr('summary', { members: roster.members.length,
        running: snapshot.tasks.filter(task => task.status === 'running').length, queued: snapshot.tasks.filter(task => task.status === 'queued').length })}</p>
      {attention && (attention.reviews.length > 0 || attention.waiting.length + attention.memberWaits.length > 0) && <p className="project-summary-status">
        {attention.reviews.length > 0 && <span>{tr('review.pending')} {attention.reviews.length}</span>}
        {attention.waiting.length + attention.memberWaits.length > 0 && <span>{tr('waiting')} {attention.waiting.length + attention.memberWaits.length}</span>}</p>}
      {!roster.members.some(member => member.enabled) && <p>{tr('noEligibleMember')}</p>}
    </> : sessionId && !error && <p role="status">{tr('loading')}</p>}
    {error && <CollaborationErrorNotice language={language} error={error} onRetry={refresh}/>}
  </section>;
}
