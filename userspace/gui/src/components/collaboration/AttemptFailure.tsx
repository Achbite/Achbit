import type { CollaborationAttempt } from '@achbit/protocol';
import type { UiLanguage } from '../../i18n';
import { DisclosureSummary } from '../../ui-components';
import { failureSummary } from './attemptPresentation';

export function AttemptFailure({attempt,language}:{attempt:CollaborationAttempt;language:UiLanguage}) {
  const zh=language==='zh-CN';
  return <section className="project-attempt-failure" data-attempt-anchor="failure" tabIndex={-1}
    aria-label={zh?'此次执行的故障':'Failure in this attempt'}>
    <h4>{zh?'此次执行的故障':'Failure in this attempt'}</h4>
    <p>{failureSummary(attempt.result,language)}</p>
    {attempt.result && <details><DisclosureSummary>{zh?'技术详情':'Technical details'}</DisclosureSummary><pre>{attempt.result}</pre></details>}
  </section>;
}
