import type { CollaborationAttempt } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import { DisclosureSummary, UiIcon } from '../../ui-components';
import { failureSummary } from './attemptPresentation';

const commandLabels = {
  failed: 'collaboration.failed', declined: 'agent.approval.record.denied', completed: 'agent.activity.completed',
};

export function AttemptFailure({ attempt, language }: { attempt: CollaborationAttempt; language: UiLanguage }) {
  const brief = attempt.outcomePreview?.trim();
  const summary = brief && brief.length <= 160 && !brief.includes('\n')
    ? brief : failureSummary(attempt.result, language);
  const evidence = attempt.commandEvidence ?? [];
  const original = attempt.result !== summary ? attempt.result : undefined;
  return <section className="project-attempt-failure local-agent__run-note" data-outcome="failed"
    data-source-item={attempt.deliveryItemId} data-attempt-anchor="failure" tabIndex={-1}
    aria-label={t(language, 'collaboration.attemptFailure.failureInThisAttempt')}>
    <div className="local-agent__continuity-line">
      <UiIcon name="warning" size={15} />
      <span>{summary}</span>
      {(original || evidence.length > 0) && <details>
        <DisclosureSummary>{t(language, 'collaboration.attemptFailure.technicalDetails')}</DisclosureSummary>
        <div className="local-agent__continuity-details">
          {original && <pre>{original}</pre>}
          {evidence.map(command => <p key={command.itemId}>
            <code>{command.itemId}</code> · {t(language, commandLabels[command.status])}
            {command.exitCode != null && <> · {t(language, 'collaboration.memberToolRow.exitCode')} {command.exitCode}</>}
            {command.reportedDiagnostic && <> · <code>{command.reportedDiagnostic}</code></>}
          </p>)}
        </div>
      </details>}
    </div>
  </section>;
}
