import React, { useState } from 'react';
import type { LocalAgentError, ProviderActivityProjection, ProviderAttemptFact, TranscriptRun } from '@achbit/protocol';
import { providerNeedsContinuation, runFailureKind } from '@achbit/protocol';
import { localizedError, t, type UiLanguage } from '../../i18n';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { Button, DisclosureSummary, UiIcon } from '../../ui-components';

function ErrorDetails({ error, language }: { error: LocalAgentError; language: UiLanguage }) {
  const d = error.diagnostics;
  return <details className="local-agent__error-details">
    <DisclosureSummary>{t(language, 'conversation.runFailureDetails.diagnostics')}</DisclosureSummary>
    <code>{error.code}</code>
    <p>{error.message}</p>
    {d && <>
      <p>{d.source} · {d.phase} · {d.category}</p>
      <dl>{(['isConnect', 'isTimeout', 'isBody'] as const).map((key) => d[key] === undefined ? null : <React.Fragment key={key}><dt>{key}</dt><dd>{String(d[key])}</dd></React.Fragment>)}</dl>
      {d.stopReason && <p>{d.stopReason}</p>}
      {d.providerError && <dl>{(['httpStatus', 'code', 'type', 'status', 'retryDirective'] as const).map(key => d.providerError?.[key]
        ? <React.Fragment key={key}><dt>{key}</dt><dd><code>{d.providerError[key]}</code></dd></React.Fragment> : null)}</dl>}
      {d.causes.length > 0 && <ol>{d.causes.map((cause, index) => <li key={index}>{cause.message}{cause.kind && ` (${cause.kind})`}{cause.osCode !== undefined && ` [OS ${cause.osCode}]`}</li>)}</ol>}
      {d.archivePath && <p>{d.archivePath}</p>}
      {d.secondary?.map((secondary, index) => <p key={index}>{secondary.code}: {secondary.message}</p>)}
    </>}
  </details>;
}

function failureLabel(error: LocalAgentError | undefined, language: UiLanguage) {
  const labels = {
    overloaded: 'conversation.runFailureDetails.modelServiceOverloaded',
    unavailable: 'conversation.runFailureDetails.serviceOverloaded',
    timeout: 'conversation.runFailureDetails.modelRequestTimedOut',
    connection: 'conversation.runFailureDetails.modelConnectionFailed',
    rateLimit: 'conversation.runFailureDetails.modelRateLimitReached',
    quota: 'conversation.runFailureDetails.quotaExhausted',
    authentication: 'conversation.runFailureDetails.authenticationFailed',
    permission: 'conversation.runFailureDetails.accessDenied',
    providerInternal: 'conversation.runFailureDetails.serviceError',
    providerProtocol: 'conversation.runFailureDetails.invalidModelResponse',
    providerIncomplete: 'conversation.runFailureDetails.modelResponseIncomplete',
    providerRejected: 'conversation.runFailureDetails.requestRejected',
    providerFailure: 'conversation.runFailureDetails.modelRequestFailed',
    contextLimit: 'conversation.runFailureDetails.contextBudgetExceeded',
    loop: 'conversation.runFailureDetails.loopFailed',
    unclassified: 'conversation.runFailureDetails.taskIncomplete',
  };
  return t(language, labels[runFailureKind(error)]);
}

export function providerRetryAttempt(projection: TranscriptRun, activity?: ProviderActivityProjection) {
  const attempt = projection.providerAttempts?.at(-1);
  if (projection.run?.status !== 'running' || !attempt || attempt.runId !== projection.run.runId) return null;
  if (attempt.phase === 'retryWaiting') return attempt.attempt + 1;
  if (attempt.phase === 'started' && attempt.attempt > 1 && (!activity || activity.phase === 'waitingResponse')) return attempt.attempt;
  return null;
}

export function ProviderRetryStatus({ projection, language, activity }: {
  projection: TranscriptRun; language: UiLanguage; activity?: ProviderActivityProjection;
}) {
  const attempt = providerRetryAttempt(projection, activity);
  if (attempt === null) return null;
  const waiting = projection.providerAttempts?.at(-1);
  const deadline = waiting?.phase === 'retryWaiting' && waiting.error?.diagnostics?.category === 'provider'
    ? waiting.error.diagnostics.providerError?.retryAt : undefined;
  const label = deadline !== undefined
    ? `${failureLabel(waiting?.error, language)} · ${t(language, 'agent.retryAfter', { time: new Date(deadline).toLocaleTimeString(language) })}`
    : t(language, 'conversation.runFailureDetails.reconnectingAttempt', { attempt });
  return <aside className="local-agent__retry-status" role="status">
    <p><UiIcon name="network" size={16} />{label}</p>
  </aside>;
}

export function groupProviderAttempts(attempts: readonly ProviderAttemptFact[]) {
  const groups = new Map<string, { providerRequestId: string; purpose: ProviderAttemptFact['purpose']; attempts: ProviderAttemptFact[] }>();
  for (const attempt of attempts) {
    let group = groups.get(attempt.providerRequestId);
    if (!group) {
      group = { providerRequestId: attempt.providerRequestId, purpose: attempt.purpose, attempts: [] };
      groups.set(attempt.providerRequestId, group);
    }
    group.attempts.push(attempt);
  }
  return Array.from(groups.values()).map(group => ({ ...group, retries: Math.max(0, group.attempts.length - 1) }));
}

function providerPurposeLabel(purpose: ProviderAttemptFact['purpose'], language: UiLanguage) {
  return purpose === 'approvalReview' ? (t(language, 'conversation.runFailureDetails.permissionReview'))
    : purpose === 'contextCompaction' ? (t(language, 'conversation.runFailureDetails.contextCompaction')) : (t(language, 'conversation.runFailureDetails.taskModel'));
}

export function StoppedRunStatus({ projection, language, onError }: {
  projection: TranscriptRun; language: UiLanguage; onError(message: string | null): void;
}) {
  const busy = useLocalAgentStore(state => state.submitting);
  const run = projection.run;
  if (run?.status !== 'cancelled' || projection.terminalError || projection.failureSnapshot?.error) return null;
  return <aside className="local-agent__continuity-line local-agent__stopped-status local-agent__run-note" role="status">
    <UiIcon name="stop" size={15} /><span>{t(language, 'conversation.runFailureDetails.stopped')}</span>
    {run.approvalRecovery !== 'retry' && <Button size="compact" variant="outline" className="local-agent__recovery" disabled={busy} onClick={() => {
      const store = useLocalAgentStore.getState();
      if (store.sessionId !== projection.sessionId) return;
      void store.continueRun(projection.sessionId, run.runId, t(language, 'agent.continue.input'))
        .then(() => onError(null), error => onError(String(error)));
    }}>{t(language, 'conversation.runFailureDetails.continue')}</Button>}
  </aside>;
}

export function RunFailureDetails({ projection, language, onError }: {
  projection: TranscriptRun; language: UiLanguage; onError: (message: string | null) => void;
}) {
  const [busy, setBusy] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const run = projection.run;
  const snapshot = terminalSnapshot(projection);
  const error = projection.terminalError ?? snapshot?.error;
  if (run?.status === 'cancelled' && !error) return null;
  const scheduled = run?.continuation;
  if (scheduled && run.status === 'running' && !projection.providerAttempts?.some(item => item.runId === run.runId)) {
    const time = new Date(scheduled.retryAt).toLocaleTimeString(language);
    if (scheduled.retryAt > Date.now()) return <aside className="local-agent__continuity-line" role="status">
      <UiIcon name="network" size={15} />{t(language, 'conversation.runFailureDetails.resumeAfter', { time })}
    </aside>;
  }
  const handoff = projection.contextHandoff;
  const reading = handoff?.status === 'reading';
  const switching = reading && run?.status === 'running';
  const finishing = run?.status === 'releasing' || run?.status === 'releaseFailed';
  // A completed handoff is published as a transient notice; it is not a state this panel keeps.
  if (!run || (!error && !switching && !finishing && !['failed', 'indeterminate'].includes(run.status))) return null;
  const canContinue = run.approvalRecovery !== 'retry' && Boolean(error) && ['failed', 'cancelled'].includes(run.status);
  const label = switching ? (t(language, 'conversation.runFailureDetails.readingPreviousWork'))
    : run.status === 'releasing' ? (t(language, 'conversation.runFailureDetails.finishingTheRun'))
    : run.status === 'releaseFailed' ? (t(language, 'conversation.runFailureDetails.resourceReleaseFailed'))
    : run.status === 'indeterminate' ? (t(language, 'conversation.runFailureDetails.outcomeNeedsVerification'))
    : run.status === 'cancelled' ? (t(language, 'conversation.runFailureDetails.stopped'))
    : failureLabel(error, language);
  const summary = error && localizedError(language, error.message, error.code);
  const providerContinuation = run.status === 'failed' && providerNeedsContinuation(error)
    && !snapshot?.pendingCallIds.length && projection.providerAttempts?.some(attempt => attempt.purpose !== 'approvalReview'
      && attempt.providerRequestId === snapshot?.providerRequestId && snapshot?.providerAttemptIds.includes(attempt.providerAttemptId));
  const deadline = error?.diagnostics?.providerError?.retryAt;
  const scheduledLabel = providerContinuation && deadline && deadline > Date.now()
    ? (t(language, 'conversation.runFailureDetails.continueAt', { value: new Date(deadline).toLocaleTimeString(language) })) : null;
  const continueTask = async (inNewSession: boolean) => {
    setBusy(true);
    try {
      const store = useLocalAgentStore.getState();
      if (store.sessionId !== projection.sessionId) return;
      if (!inNewSession && providerContinuation) {
        await store.continueProvider(projection.sessionId, run.runId);
        onError(null);
        return;
      }
      if (inNewSession) {
        const projectId = store.catalog.sessions.find((item) => item.id === projection.sessionId)?.projectId;
        store.startNewSession(projectId ?? null);
        await useLocalAgentStore.getState().sendMessage(t(language, 'agent.handoff.input', { sessionId: projection.sessionId }));
      } else {
        await store.continueRun(projection.sessionId, run.runId, t(language, 'agent.continue.input'));
      }
      onError(null);
    } catch (cause) { onError(cause instanceof Error ? cause.message : String(cause)); }
    finally { setBusy(false); }
  };
  const actionLabel = scheduledLabel || (providerContinuation ? t(language, 'achbitGui.statusAction.retry')
    : t(language, reading ? 'conversation.runFailureDetails.retryHandoff' : 'conversation.runFailureDetails.continue'));
  return <article className="local-agent__terminal-error local-agent__run-note" data-outcome={run.status}>
    <div className="local-agent__continuity-line">
      <UiIcon name={switching || run.status === 'releasing' ? 'network' : run.status === 'cancelled' ? 'stop' : 'warning'} size={15} />
      <span className="local-agent__failure-reason" role="status" data-expanded={expanded || undefined}
        title={error?.message}>
        <span>{label}</span>
        {summary && summary !== label && <span>{summary}</span>}
      </span>
      <div className="local-agent__continuity-actions">
        {(error || snapshot) && <Button size="compact" aria-expanded={expanded} onClick={() => setExpanded(value => !value)}>
          {t(language, 'conversation.runFailureDetails.details')}<UiIcon name="chevronDown" size={12} />
        </Button>}
        {canContinue && <Button size="compact" variant="outline" className="local-agent__recovery" disabled={busy}
          onClick={() => void continueTask(false)}>{actionLabel}</Button>}
        {(switching || finishing) && <Button size="compact" variant="outline" className="local-agent__recovery" disabled={busy} onClick={async () => {
          setBusy(true);
          try {
            await useLocalAgentStore.getState().cancelRun(projection.sessionId, run.runId);
            onError(null);
          } catch (cause) { onError(cause instanceof Error ? cause.message : String(cause)); }
          finally { setBusy(false); }
        }}>{t(language, finishing ? 'conversation.runFailureDetails.retryCleanup' : 'conversation.runFailureDetails.stop')}</Button>}
      </div>
    </div>
    {expanded && <div className="local-agent__continuity-details">
      <RunFailureDiagnostics projection={projection} language={language} />
      {canContinue && <Button size="compact" disabled={busy} onClick={() => void continueTask(true)}>{t(language, 'conversation.runFailureDetails.continueInANewSession')}</Button>}
    </div>}
  </article>;
}

function terminalSnapshot(projection: TranscriptRun) {
  const status = projection.run?.status;
  return status && ['failed', 'cancelled', 'indeterminate', 'releaseFailed'].includes(status) ? projection.failureSnapshot : undefined;
}

export function RunFailureDiagnostics({ projection, language }: { projection: TranscriptRun; language: UiLanguage }) {
  const snapshot = terminalSnapshot(projection);
  const error = projection.terminalError ?? snapshot?.error;
  const requests = groupProviderAttempts((projection.providerAttempts ?? []).filter(attempt => snapshot?.providerAttemptIds.includes(attempt.providerAttemptId)));
  return <>
    {error && <ErrorDetails error={error} language={language} />}
    {snapshot && <details><DisclosureSummary>{t(language, 'conversation.runFailureDetails.stateAtFailure')}</DisclosureSummary>
      <p>{t(language, 'conversation.runFailureDetails.sessionRevision', { revision: snapshot.revision, phase: snapshot.phase })}</p>
      <p>{t(language, 'conversation.runFailureDetails.recordCounts', { requests: requests.length, attempts: snapshot.providerAttemptIds.length, tools: snapshot.toolRecordIds.length, pending: snapshot.pendingCallIds.length })}</p>
      {snapshot.providerRequestId && <code>{snapshot.providerRequestId}</code>}
      {requests.map(request => <details key={request.providerRequestId}><DisclosureSummary>{providerPurposeLabel(request.purpose, language)} · {t(language, 'conversation.runFailureDetails.sendsRetries', { length: request.attempts.length, retries: request.retries })}{request.providerRequestId === snapshot.providerRequestId && ` · ${t(language, 'conversation.runFailureDetails.failedRequest')}`}</DisclosureSummary>
        <code>{request.providerRequestId}</code>
        {request.attempts.map(attempt => <details key={attempt.providerAttemptId}><DisclosureSummary>{t(language, 'conversation.runFailureDetails.send', { attempt: attempt.attempt })} · {attempt.phase}</DisclosureSummary><code>{attempt.providerAttemptId}</code>{attempt.error && <ErrorDetails error={attempt.error} language={language} />}</details>)}
      </details>)}
    </details>}
  </>;
}
