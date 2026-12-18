import { localizedError, t, type UiLanguage } from '../../../i18n';
import { DisclosureSummary } from '../../../ui-components';
import { ModelServiceError, serviceErrorMessage } from './modelServiceSettings';

export function ModelServiceFailure({ error, language, fallback = 'model.service.failure', wide }: {
  error: unknown; language: UiLanguage; fallback?: string; wide?: boolean;
}) {
  const detail = serviceErrorMessage(error);
  // A local validation message is already suitable for display. Server detail stays verbatim.
  const summary = error instanceof ModelServiceError && error.code
    ? localizedError(language, '', error.code) || t(language, fallback)
    : typeof error === 'string' && error ? error : t(language, fallback);
  return <div className={wide ? 'settings-error model-wide' : 'settings-error'} role="alert">
    {summary}
    {detail && detail !== summary && <details>
      <DisclosureSummary>{t(language, 'model.auth.diagnostics')}</DisclosureSummary>
      {detail}
    </details>}
  </div>;
}
