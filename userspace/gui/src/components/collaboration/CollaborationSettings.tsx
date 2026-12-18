import { useId, useRef, useState } from 'react';
import type { CollaborationRule } from '@achbit/protocol';
import type { UiLanguage } from '../../i18n';
import { collaboration } from '../../services/collaboration';
import { useInterfaceReloadGuard } from '../../services/interfaceReload';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { Button, DisclosureSummary, NativeSelect, ToggleSwitch, UiIcon } from '../../ui-components';
import { CollaborationErrorNotice } from './CollaborationErrorNotice';
import { ClassicTeamEditor } from './ClassicTeamEditor';
import { DutyEditor } from './ProjectEditors';
import { MessageReviewRules } from './ProjectGovernance';
import type { TeamSettingsTarget } from './TeamSettingsButton';
import { projectText, useProject } from './projectView';
import './collaboration.css';

function emptyRule(): CollaborationRule {
  return { id: crypto.randomUUID(), name: '', source: 'event', targetId: '', enabled: false, eventType: '', tag: '', revision: 0 };
}

type SettingsProps = { team: TeamSettingsTarget | null; language: UiLanguage; active: boolean; onBack(): void };

export function CollaborationSettings(props: SettingsProps) {
  return <TeamSettings key={JSON.stringify([props.team?.projectId, props.team?.scopeSessionId])} {...props}/>;
}

function TeamSettings({ team, language, active, onBack }: SettingsProps) {
  const tr = projectText(language);
  const scopeId = useId();
  const permissionHintId = useId();
  const { snapshot, error, refresh } = useProject(team?.projectId ?? null, active, team?.scopeSessionId ?? null);
  const title = useLocalAgentStore(state => state.catalog.sessions.find(s => s.id === team?.scopeSessionId)?.title);
  const [rule, setRule] = useState<CollaborationRule | null>(null);
  const [classic, setClassic] = useState(false);
  const [busy, setBusy] = useState(false);
  const preview = useRef(0);
  const [result, setResult] = useState<{ field: string; message: string; error?: boolean } | null>(null);
  useInterfaceReloadGuard(false, tr('settings'), busy);
  const coordinator = snapshot?.members.find(m => m.plannerMandate && m.sessionId === team?.scopeSessionId);
  const reviewers = snapshot?.members.filter(m => snapshot.failureReviewerCandidates?.includes(m.id)) ?? [];
  const name = (id: string) => snapshot?.members.find(m => m.id === id)?.name ?? id;
  const feedback = (field: string) => result?.field === field && (result.error
    ? <CollaborationErrorNotice language={language} error={result.message}/>
    : <p className="project-policy-feedback" role="status">{result.message}</p>);
  async function save(field: string, operation: () => Promise<string>) {
    if (busy) return;
    const id = preview.current;
    const current = () => !field.startsWith('rule:') || preview.current === id;
    setBusy(true); setResult(null);
    try {
      const message = await operation();
      if (!current()) return;
      setResult({ field, message });
      refresh();
    } catch (cause) {
      if (current()) setResult({ field, message: String(cause), error: true });
    } finally { setBusy(false); }
  }

  return <section className="collaboration-settings">
    <Button className="project-settings-back" size="compact" aria-label={tr('backRegistry')} onClick={onBack}>
      <UiIcon name="chevronLeft" size={14}/>{tr('registry')}
    </Button>
    <h2 className="settings-title" id="setting-team-settings" tabIndex={-1}>{tr('settings')}</h2>
    {team ? <p id={scopeId} className="settings-field__description">{tr('settingsScope', { name: title || tr('untitledSession') })}</p>
      : <p className="settings-field__description">{tr('settingsRequireSession')}</p>}
    {error && <CollaborationErrorNotice language={language} error={error} onRetry={refresh}/>}
    {team && !snapshot && !error && <p role="status">{tr('loading')}</p>}
    {team && snapshot && <>
      <section className="settings-group">
        {coordinator && <div className="settings-field settings-field--compact">
          <span><strong>{tr('classicSource')}</strong><small className="settings-field__description">
            {coordinator.classicTeam ? tr('classicTeam') : tr('customTeam')}
          </small></span>
          <Button size="compact" disabled={busy} onClick={() => setClassic(true)}>{tr('classicSetup')}</Button>
        </div>}
        {classic && <ClassicTeamEditor language={language} snapshot={snapshot}
          onClose={()=>setClassic(false)} onSave={()=>{setClassic(false);refresh();}}/>}
        <label className="settings-field settings-field--compact">
          <span><strong>{tr('fullConfiguration')}</strong><small id={permissionHintId} className="settings-field__description">{tr('allowCustomMembers')}</small></span>
          <ToggleSwitch aria-label={tr('fullConfiguration')} aria-describedby={`${scopeId} ${permissionHintId}`} disabled={busy} checked={snapshot.allowCustomMembers === true}
            onChange={event => {
              const enabled = event.currentTarget.checked;
              void save('customization', async () => {
                await collaboration.setCustomizationPolicy(team.projectId, team.scopeSessionId, enabled);
                return tr('customMembersSaved');
              });
            }} />
        </label>
        {feedback('customization')}
        {coordinator && snapshot.failureReviewerCandidates && <label className="settings-field settings-field--compact">
          <span>{tr('problem.reviewer')}</span>
          <NativeSelect className="settings-field__select" disabled={busy}
            value={coordinator.failureReviewerSource === 'coordinator' ? '' : coordinator.failureReviewerId ?? ''}
            onChange={event => {
              const id = event.currentTarget.value;
              void save('reviewer', async () => {
                await collaboration.setFailureReviewer(team.projectId, team.scopeSessionId, id || null);
                return tr('problem.reviewerSaved');
              });
            }}>
            <option value="">{tr('problem.automaticReviewer')}{coordinator.failureReviewerSource === 'coordinator' && coordinator.failureReviewerId && ' · ' + name(coordinator.failureReviewerId)}</option>
            {reviewers.map(m => <option key={m.id} value={m.id}>{m.name}</option>)}
          </NativeSelect>
        </label>}
        {feedback('reviewer')}
      </section>
      <MessageReviewRules language={language} snapshot={snapshot} refresh={refresh}/>
      <details className="project-panel project-event-fold project-duty"><DisclosureSummary chevronPosition="leading">{tr('dutySources')} <small>{snapshot.rules.length}</small></DisclosureSummary>
        <div className="project-policy-body">
          <Button size="compact" onClick={() => setRule(emptyRule())}><UiIcon name="plus" size={13}/>{tr('addRule')}</Button>
          {!snapshot.rules.length && <p>{tr('noRules')}</p>}
          {snapshot.rules.map(rule => <div className="project-item" key={rule.id}>
            <strong>{rule.name}</strong> · {tr(rule.enabled ? 'enabled' : 'disabled')}<small>{tr(rule.source)} · {rule.source === 'event' ? [rule.eventType ? tr('event.'+rule.eventType) : undefined, rule.tag].filter(Boolean).join(' / ') : tr('seconds', { n: rule.intervalSeconds ?? 0 })} → {name(rule.targetId)}</small>
            {rule.lastSequence != null && <small>{tr('sequence', { n: rule.lastSequence })}</small>}
            <div className="project-actions"><Button size="compact" onClick={() => {
                preview.current++; setResult(value => value?.field.startsWith('rule:') ? null : value); setRule(rule);
              }}>{tr('edit')}</Button>
              <Button size="compact" disabled={busy} onClick={() => void save(`rule:${rule.id}:${rule.revision}`, async () => {
                const observed = await collaboration.previewRule(snapshot.projectId, rule.id, snapshot.scopeSessionId);
                return [tr('preview'), name(observed.targetId), tr(observed.eligible ? 'eligible' : 'ineligible')].join(' · ');
              })}>{tr('preview')}</Button></div>
            {feedback(`rule:${rule.id}:${rule.revision}`)}
          </div>)}
        </div>
      </details>
      {rule && <DutyEditor language={language} snapshot={snapshot} initial={rule} onClose={() => setRule(null)}
        onSave={() => { setResult(null); setRule(null); refresh(); }} />}
    </>}
  </section>;
}
