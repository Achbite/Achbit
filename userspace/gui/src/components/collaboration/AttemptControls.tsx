import { useRef, useState } from 'react';
import type { CollaborationAttempt, CollaborationSnapshot, CollaborationTask } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import { Button, DisclosureSummary, PanelHeader, UiIcon } from '../../ui-components';
import { collaboration } from '../../services/collaboration';
import type { ProjectWorkTarget } from '../local-agent/readerState';
import { EscalationReport } from './EscalationReport';
import { PairingControl } from './PairingControl';
import { failureSummary, presentAssignment, reviewLabel, supervisionReason } from './attemptPresentation';
import { projectText, supervisionStage } from './projectView';
import { runnerNames } from './useRegistrations';

type AttemptTarget = NonNullable<ProjectWorkTarget['attempt']>;

export function AttemptControls({projectId, scopeSessionId, language, task, attempt, snapshot, active, open, refresh}: {
  projectId:string; scopeSessionId:string; language:UiLanguage; task:CollaborationTask; attempt:CollaborationAttempt; snapshot:CollaborationSnapshot|null;
  active:boolean; open(target:AttemptTarget):void; refresh():void;
}) {
  const tr = projectText(language);
  const [reviewNote, setReviewNote] = useState('');
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState('');
  const requestKeys = useRef(new Map<string, string>());
  const target = { taskId: task.id, attemptId: attempt.id };
  async function runAttemptAction(requestKey: string, action: (id: string) => Promise<unknown>) {
    if (busy) return;
    setBusy(true); setNotice('');
    const requestId = requestKeys.current.get(requestKey) ?? crypto.randomUUID();
    requestKeys.current.set(requestKey, requestId);
    try { await action(requestId); setNotice(tr('saved')); refresh(); }
    catch (error) { setNotice(String(error)); }
    finally { setBusy(false); }
  }
  const changeTask = (action:'retry'|'cancel') => void runAttemptAction(action + attempt.id, id => collaboration.changeTask(action,projectId,task.id,id,scopeSessionId,attempt.id));
  const latest = task.attempts.at(-1)?.id === attempt.id;
  const supervision = attempt.supervision;
  const triage = supervision?.triageTaskId ? snapshot?.tasks.find(t => t.id === supervision.triageTaskId) : undefined;
  const source = task.supervises ?? snapshot?.tasks.flatMap(t => t.attempts).find(row => row.supervision?.triageTaskId === target.taskId)?.supervision;
  const memberName = (id: string) => snapshot?.members.find(m => m.id === id)?.name ?? id;
  const report = attempt.review?.classicReport;
  const opinions = attempt.review ? snapshot?.tasks.filter(task =>
    task.id !== report?.taskId && task.opinionFor?.taskId === target.taskId && task.opinionFor.attemptId === target.attemptId
    && task.opinionFor.decisionId === attempt.review?.decisionId) ?? [] : [];
  function review(decision:'accept'|'revise') {
    const decisionId = attempt.review?.decisionId;
    if (!decisionId || attempt.review?.status!=='pending') return;
    void runAttemptAction(JSON.stringify([decisionId,decision,reviewNote]), id =>
      collaboration.review({projectId,...target,scopeSessionId,memberId:task.memberId},decisionId,decision,reviewNote,id));
  }
  return <details className="project-attempt-controls"><DisclosureSummary>{tr('taskManagement')}</DisclosureSummary>
    <div className="project-attempt-options">
      {latest && (task.status === 'failed' || task.status === 'cancelled') &&
        <Button size="compact" disabled={busy} onClick={() => changeTask('retry')}>{tr('retryTask')}</Button>}
      {latest && ['queued','running','waiting'].includes(task.status) && <Button size="compact" disabled={busy || task.cancelRequested}
        onClick={() => changeTask('cancel')}>{tr(task.cancelRequested ? 'cancelling' : 'cancelTask')}</Button>}
      {task.dependsOn.length > 0 && <p>{tr('dependsOn')} · {task.dependsOn.map(id => {
        const dependency = snapshot?.tasks.find(row=>row.id===id);
        return dependency ? presentAssignment(dependency,language).heading : id;
      }).join(', ')}</p>}
      {supervision && <section className="project-panel project-supervision" data-attempt-anchor="supervision" tabIndex={-1}><h3>{tr('supervision')}</h3>
        <p>{tr('supervision.' + supervisionStage(supervision, triage))} · {memberName(task.memberId)}
          {supervision.ownerId && <> → {memberName(supervision.ownerId)}</>}</p>
        <p>{supervisionReason(supervision.reason,language) ?? tr('supervision.'+supervisionStage(supervision,triage))}</p>
        {supervision.escalationMessageId && supervision.escalationDeliveryId && supervision.coordinatorId && <EscalationReport
          projectId={projectId} scopeSessionId={scopeSessionId} supervision={supervision} language={language}/>}
        {supervision.inspectedBy && <p>{tr('supervision.inspected')} · {memberName(supervision.inspectedBy)}</p>}
        {triage?.attempts.at(-1) && <Button size="compact" onClick={() => open({taskId: triage.id, attemptId: triage.attempts.at(-1)!.id})}>{tr('supervision.work')}</Button>}
        {(supervision.messageId || supervision.deliveryId) && <details><DisclosureSummary>{tr('supervision.notification')}</DisclosureSummary>
          <dl className="project-fields">{supervision.messageId && <><dt>{tr('supervision.messageId')}</dt><dd>{supervision.messageId}</dd></>}
          {supervision.deliveryId && <><dt>{tr('supervision.deliveryId')}</dt><dd>{supervision.deliveryId}</dd></>}</dl></details>}
      </section>}
      {source && <Button size="compact" onClick={() => open({taskId:source.taskId,attemptId:source.attemptId,anchor:'failure'})}>{tr('supervision.source')}</Button>}
      {active && attempt.registration.launchMode === 'manual' && ['queued','running'].includes(attempt.status) && <PairingControl language={language} scopeSessionId={scopeSessionId}
        projectId={projectId} memberId={task.memberId} taskId={target.taskId} attemptId={target.attemptId} />}
      {attempt.review && <section className="project-panel project-delivery-review" data-attempt-anchor="review" tabIndex={-1}>
        <PanelHeader><h3>{tr('review')}</h3><small>{tr(reviewLabel(task, attempt.review))}</small></PanelHeader>
        {report && <Button size="compact" onClick={() => open({taskId:report.taskId,attemptId:report.attemptId})}>
          {tr('classicReport')} · {memberName(report.reviewerId)}<UiIcon name="chevronRight" size={12}/>
        </Button>}
        {attempt.review.ownerId && <p>{tr('review.owner')} · {memberName(attempt.review.ownerId)}</p>}
        {attempt.review.recovery && <div>
          <p>{t(language, 'collaboration.attemptControls.reviewFailed')} {failureSummary(attempt.review.recovery.reason ?? undefined,language)}</p>
          <Button size="compact" onClick={()=>open({taskId:attempt.review!.recovery!.failedWakeTaskId,attemptId:attempt.review!.recovery!.failedWakeAttemptId,anchor:'failure'})}>
            {tr('supervision.source')}</Button>
        </div>}
        {attempt.review.decidedBy && <p>{tr('review.decidedBy')} · {attempt.review.decidedBy === '@user' ? tr('review.user') : memberName(attempt.review.decidedBy)}</p>}
        {opinions.map(task => {
          const opinionAttempt = task.attempts.at(-1);
          return opinionAttempt && <Button key={task.id} size="compact" onClick={() => open({taskId:task.id, attemptId:opinionAttempt.id})}>
            {tr('review.opinion')} · {memberName(task.memberId)} · {tr(opinionAttempt.status)}<UiIcon name="chevronRight" size={12}/>
          </Button>;
        })}
        {attempt.review.opinionStatus && <div role={attempt.review.opinionStatus==='blocked'?'alert':'status'}>{tr('review.opinion.'+attempt.review.opinionStatus)}
          {attempt.review.opinionReason && <details><DisclosureSummary>{t(language, 'collaboration.attemptControls.technicalDetails')}</DisclosureSummary><pre>{attempt.review.opinionReason}</pre></details>}</div>}
        {attempt.review.status === 'pending' && !attempt.review.classicWaiting ? <details key={attempt.review.decisionId} className="project-manual-review">
          <DisclosureSummary>{tr('review.manual')}</DisclosureSummary>
          <label>{tr('review.note')}<textarea value={reviewNote} onChange={e => setReviewNote(e.target.value)} /></label>
          <div className="project-actions">{(['accept','revise'] as const).map(decision => <Button key={decision} size="compact" disabled={busy || (decision === 'accept' && attempt.review?.classicHandoffFailed)}
            onClick={() => void review(decision)}>{tr('review.' + decision)}</Button>)}</div>
        </details> : attempt.review.note && <p>{attempt.review.note}</p>}
      </section>}
      <details><DisclosureSummary>{tr('binding')}</DisclosureSummary><dl className="project-fields">
        <dt>{tr('binding')}</dt><dd>{attempt.registration.name}</dd>
        <dt>{tr('runner')}</dt><dd>{runnerNames[attempt.registration.kind]}</dd>
        <dt>{tr('model')}</dt><dd>{attempt.registration.model || tr('runtimeDefault')}{attempt.sources && ' · ' + tr('from.' + attempt.sources.model)}</dd>
        <dt>{tr('effort')}</dt><dd>{attempt.registration.effort || tr('runtimeDefault')}{attempt.sources && ' · ' + tr('from.' + attempt.sources.effort)}</dd>
        {attempt.sources?.templateId && <><dt>{tr('template')}</dt><dd>{attempt.sources.templateId}</dd></>}
      </dl></details>
      <details><DisclosureSummary>{tr('references')}</DisclosureSummary><dl className="project-fields">
        <dt>{tr('task')}</dt><dd>{target.taskId}</dd>
        <dt>{tr('attempt')}</dt><dd>{target.attemptId}</dd>
        {attempt.replyTo && <><dt>{tr('waiting')}</dt><dd>{attempt.replyTo}</dd></>}
        {attempt.sessionId && <><dt>{tr('sessionId')}</dt><dd>{attempt.sessionId}</dd></>}
        {attempt.runId && <><dt>{t(language, 'collaboration.attempt.runId')}</dt><dd>{attempt.runId}</dd></>}
      </dl></details>
      {notice && <p role="status">{notice}</p>}
    </div>
  </details>;
}
