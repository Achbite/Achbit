import { useState } from 'react';
import type { ConversationCatalog } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import { Button, DisclosureSummary } from '../../ui-components';

type Failures = NonNullable<ConversationCatalog['deletionFailures']>;

export function CleanupFailures({ failures, language, busy, retry }: {
  failures: Failures;
  language: UiLanguage;
  busy: boolean;
  retry(id: string): Promise<void>;
}) {
  const [error, setError] = useState<{ id: string; message: string }>();
  const retryCleanup = async (id: string) => {
    setError(undefined);
    try { await retry(id); }
    catch (reason) { setError({ id, message: reason instanceof Error ? reason.message : String(reason) }); }
  };
  return <div className="achbit-gui-cleanup-failures">
    {failures.map(({ sessionId, title, message }) => <div key={sessionId} role="alert" className="local-agent__error">
      <details>
        <DisclosureSummary>{t(language, 'achbitGui.session.cleanupFailed', { title })}</DisclosureSummary>
        {message}
      </details>
      {error?.id === sessionId && <div>{error.message}</div>}
      <Button size="compact" disabled={busy} onClick={() => void retryCleanup(sessionId)}>
        {t(language, 'achbitGui.session.retryDelete')}
      </Button>
    </div>)}
  </div>;
}
