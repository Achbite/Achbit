import {CollaborationErrorNotice} from './CollaborationErrorNotice';
import { useState } from 'react';
import type { CollaborationEvidenceRequest, CollaborationReviewRoute, CollaborationSnapshot } from '@achbit/protocol';
import type { UiLanguage } from '../../i18n';
import { Button, DisclosureSummary, NativeSelect, ToggleSwitch, UiIcon } from '../../ui-components';
import { collaboration } from '../../services/collaboration';
import { Editor } from './Editor';
import { TeamDecision } from './TeamDecision';
import { projectText } from './projectView';
import { useRegistrations } from './useRegistrations';

type ProjectProps = { language: UiLanguage; snapshot: CollaborationSnapshot; refresh(): void };

function ReviewRouteEditor({ initial, onClose, snapshot, language, refresh }: ProjectProps & {
  initial: CollaborationReviewRoute; onClose(): void;
}) {
  const tr = projectText(language);
  const [draft, setDraft] = useState(initial);
  const [remember, setRemember] = useState(false);
  const registry = useRegistrations(true);
  const reviewers = snapshot.members.filter(member => member.enabled && registry.entries.some(reg =>
    reg.enabled && reg.kind === 'native' && reg.id === member.registrationId));
  return <Editor language={language} draft={[draft, remember]} onClose={onClose} onSave={() => { onClose(); refresh(); }}
    title={tr(initial.revision ? 'editRoute' : 'newRoute')} submit={() => collaboration.saveReviewRoute(snapshot.projectId, {
      ...draft, messageType: draft.messageType.trim(),
    }, snapshot.scopeSessionId, remember)}>
    <label className="project-check"><ToggleSwitch checked={remember} onChange={e=>setRemember(e.target.checked)} />{tr('rememberTeam')}</label>
    <label>{tr('reviewType')}<input data-editor-focus required readOnly={!!initial.revision} value={draft.messageType}
      placeholder="plan.changed" onChange={e => setDraft({ ...draft, messageType: e.target.value })}/></label>
    <label>{tr('independentReviewer')}<NativeSelect required value={draft.reviewerId}
      onChange={e => setDraft({ ...draft, reviewerId: e.target.value })}>
      <option value="">{tr('choose')}</option>
      {draft.reviewerId && !reviewers.some(m => m.id === draft.reviewerId) && <option value={draft.reviewerId}>
        {snapshot.members.find(m => m.id === draft.reviewerId)?.name ?? draft.reviewerId} · {tr('disabled')}</option>}
      {reviewers.map(m => <option value={m.id} key={m.id}>{m.name}</option>)}
    </NativeSelect></label>
    {registry.loaded && !reviewers.length && <small>{tr('noReviewer')}</small>}
    {registry.error && <CollaborationErrorNotice language={language} error={registry.error} onRetry={registry.refresh}/>}
    <label>{tr('reviewTimeout')}<input type="number" min={1} max={86400} required value={draft.timeoutSeconds ?? ''}
      onChange={e => setDraft({ ...draft, timeoutSeconds: e.target.value ? e.target.valueAsNumber : undefined })}/></label>
    <label className="project-check"><ToggleSwitch checked={draft.enabled}
      onChange={e => setDraft({ ...draft, enabled: e.target.checked })}/>{tr('enabled')}</label>
  </Editor>;
}

export function MessageReviewRules(props: ProjectProps) {
  const { snapshot, language } = props;
  const tr = projectText(language);
  const routes = snapshot.reviewRoutes ?? [];
  const [edit, setEdit] = useState<CollaborationReviewRoute | null>(null);
  const name = (id: string) => snapshot.members.find(member => member.id === id)?.name ?? id;
  return <><details className="project-panel project-event-fold project-review-routes">
    <DisclosureSummary chevronPosition="leading">{tr('reviewRoutes')} <small>{routes.filter(r => r.enabled).length}</small></DisclosureSummary>
    <div className="project-policy-body">
      {routes.map(route => <div key={route.messageType} className="project-governance-row">
        <div><strong>{route.messageType}</strong><small>{name(route.reviewerId)} · {tr(route.enabled ? 'enabled' : 'disabled')}</small></div>
        <Button size="compact" onClick={() => setEdit(route)}>{tr('edit')}</Button></div>)}
      {!routes.length && <p>{tr('routeEmpty')}</p>}
      <Button size="compact" onClick={() => setEdit({ messageType: '', reviewerId: '', enabled: true, revision: 0, timeoutSeconds: 300 })}>
        <UiIcon name="plus" size={13}/>{tr('newRoute')}</Button>
    </div>
  </details>{edit && <ReviewRouteEditor {...props} initial={edit} onClose={() => setEdit(null)}/>}</>;
}

export function MessageReviewHistory({ snapshot, language, openAttempt }: Omit<ProjectProps, 'refresh'> & {
  openAttempt(taskId: string, attemptId: string): void;
}) {
  const tr = projectText(language);
  const history = snapshot.messageReviews ?? [];
  const name = (id: string) => snapshot.members.find(member => member.id === id)?.name ?? id;
  if (!history.length) return null;
  return <details className="project-panel project-event-fold"><DisclosureSummary>{tr('routeHistory')} <small>{history.length}</small></DisclosureSummary>
      {history.map(record => <details key={record.messageId} className="project-governance-item">
        <DisclosureSummary>{record.messageType} · {tr('route.' + record.status)}</DisclosureSummary>
        <p>{name(record.senderId)} → {record.recipientIds.map(name).join('、')}</p>
        <small>{tr('independentReviewer')} · {name(record.reviewerId)}</small>
        {record.reason && <p>{record.reason}</p>}
        {record.taskId && record.reviewAttemptId && <Button size="compact" onClick={() =>
          openAttempt(record.taskId!, record.reviewAttemptId!)}>{tr('attempt')}</Button>}
      </details>)}</details>;
}

function EvidenceRead({ request, projectId, scopeSessionId, language, member, refresh, open }: { projectId:string; scopeSessionId?:string; request: CollaborationEvidenceRequest; language: UiLanguage;
  member: string; refresh(): void; open():void }) {
  const tr = projectText(language);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const decide = async (decision: 'allow' | 'deny') => {
    if (busy) return;
    setBusy(true); setError('');
    try { await collaboration.decideEvidence(projectId, request.id, decision, scopeSessionId); refresh(); }
    catch (cause) { setError(String(cause)); } finally { setBusy(false); }
  };
  const source=<Button size="compact" data-evidence-attempt title={tr('attempt')} onClick={open}>
    {member}<UiIcon name="chevronRight" size={12}/>
  </Button>;
  if (request.status!=='human') return <div className="project-governance-row">
    {source}<small>{tr('read.'+request.status)}</small>
  </div>;
  return <TeamDecision icon="shield" title={tr('read.prompt')} source={source} actions={<>
    <Button size="compact" disabled={busy} onClick={() => void decide('deny')}>{tr('denyRead')}</Button>
    <Button size="compact" variant="primary" className="local-agent__decision-allow"
      disabled={busy} onClick={() => void decide('allow')}>{tr('allowOnce')}</Button>
  </>}>
    {request.reason && <p>{request.reason}</p>}
    <pre className="local-agent__decision-command"><code dir="ltr">{request.method} {request.url}</code></pre>
    {error && <CollaborationErrorNotice language={language} error={error}/>}
  </TeamDecision>;
}

export function EvidenceRequests({ snapshot, language, refresh, openAttempt }: ProjectProps & {openAttempt(target:{taskId:string;attemptId:string}):void}) {
  const requests = snapshot.evidenceRequests ?? [];
  if (!requests.length) return null;
  return <section className="project-network-reads" aria-label={projectText(language)('networkReads')}>
    {requests.map(r => <EvidenceRead key={r.id} projectId={snapshot.projectId} scopeSessionId={snapshot.scopeSessionId} request={r} language={language} refresh={refresh} open={()=>openAttempt({taskId:r.taskId,attemptId:r.attemptId})}
      member={snapshot.members.find(m => m.id === r.memberId)?.name ?? projectText(language)('attempt')}/>)}
  </section>;
}
