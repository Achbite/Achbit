import type {UiLanguage} from '../../i18n';
import {Button, DisclosureSummary} from '../../ui-components';
import {projectText} from './projectView';

type Props = {
  language: UiLanguage;
  error: string;
  onRetry?(): void;
  summary?: string;
  announce?: boolean;
};

function errorKey(error: string) {
  if (/revision conflict|stale revision|revision mismatch/i.test(error)) return 'problem.changed';
  if (/timed? ?out|timeout/i.test(error)) return 'problem.timeout';
  if (/networkerror|failed to fetch|fetch failed|connection refused|connection reset/i.test(error)) return 'problem.connection';
  if (/forbidden|permission denied|access denied|unauthorized|HTTP (401|403)\b/i.test(error)) return 'problem.access';
  if (/not found|not_found|no longer exists/i.test(error)) return 'problem.missing';
  if (/run_mismatch/.test(error)) return 'problem.mismatch';
  return 'problem.action';
}

export function CollaborationErrorNotice({language, error, onRetry, summary, announce = true}: Props) {
  const tr = projectText(language);
  return <div className="project-error-notice">
    <span role={announce ? 'alert' : undefined}>{summary || tr(errorKey(error))}</span>
    {onRetry && <Button size="compact" onClick={onRetry}>{tr('retry')}</Button>}
    <details><DisclosureSummary>{tr('problem.technical')}</DisclosureSummary><pre>{error}</pre></details>
  </div>;
}
