import type { CollaborationAttempt } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import { DisclosureSummary } from '../../ui-components';
import { failureSummary } from './attemptPresentation';

export function AttemptFailure({attempt,language}:{attempt:CollaborationAttempt;language:UiLanguage}) {
  return <section className="project-attempt-failure" data-attempt-anchor="failure" tabIndex={-1}
    aria-label={t(language, 'collaboration.attemptFailure.failureInThisAttempt')}>
    <h4>{t(language, 'collaboration.attemptFailure.failureInThisAttempt')}</h4>
    <p>{failureSummary(attempt.result,language)}</p>
    {attempt.result && <details><DisclosureSummary>{t(language, 'collaboration.attemptFailure.technicalDetails')}</DisclosureSummary><pre>{attempt.result}</pre></details>}
  </section>;
}
