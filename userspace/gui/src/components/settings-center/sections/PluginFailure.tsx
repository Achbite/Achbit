import { t, type UiLanguage } from '../../../i18n';
import { DisclosureSummary } from '../../../ui-components';

export function PluginFailure({ language, summary, detail }: {
  language: UiLanguage;
  summary: string;
  detail?: string;
}) {
  return <div role="alert" className="plugin-market__error settings-error">
    {summary}
    {detail && <details key={detail} className="settings-disclosure">
      <DisclosureSummary>{t(language, 'settings.native.details')}</DisclosureSummary>
      <code>{detail}</code>
    </details>}
  </div>;
}
