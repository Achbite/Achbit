import type { CollaborationAttempt } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import { DisclosureSummary, UiIcon } from '../../ui-components';
import { failureSummary } from './attemptPresentation';

const commandLabels = {
  failed: 'collaboration.failed', declined: 'agent.approval.record.denied', completed: 'agent.activity.completed',
};

type Props = { attempt: CollaborationAttempt; language: UiLanguage };

export function attemptFailureSummary(attempt: CollaborationAttempt, language: UiLanguage) {
  const brief = attempt.outcomePreview?.trim();
  return brief && brief.length <= 160 && !brief.includes('\n') && !/request_id|\bHTTP\b/i.test(brief)
    ? brief : failureSummary(attempt.result ?? brief, language);
}

export function AttemptFailureDetails({attempt, language}: Props) {
  const evidence = attempt.commandEvidence ?? [];
  const original = attempt.result !== attemptFailureSummary(attempt, language) ? attempt.result : undefined;
  if (!original && !evidence.length) return null;
  return <details>
    <DisclosureSummary>{t(language, 'collaboration.attemptFailure.technicalDetails')}</DisclosureSummary>
    <div className="local-agent__continuity-details">
      {original && <pre>{original}</pre>}
      {evidence.map(command => <p key={command.itemId}>
        <code>{command.itemId}</code> · {t(language, commandLabels[command.status])}
        {command.exitCode != null && <> · {t(language, 'collaboration.memberToolRow.exitCode')} {command.exitCode}</>}
        {command.reportedDiagnostic && <> · <code>{command.reportedDiagnostic}</code></>}
      </p>)}
    </div>
  </details>;
}

export function AttemptFailure({ attempt, language }: Props) {
  return <section className="project-attempt-failure local-agent__run-note" data-outcome="failed"
    data-source-item={attempt.deliveryItemId} data-attempt-anchor="failure" tabIndex={-1}
    aria-label={t(language, 'collaboration.attemptFailure.failureInThisAttempt')}>
    <div className="local-agent__continuity-line">
      <UiIcon name="warning" size={15} />
      <span>{attemptFailureSummary(attempt, language)}</span>
      <AttemptFailureDetails attempt={attempt} language={language}/>
    </div>
  </section>;
}
