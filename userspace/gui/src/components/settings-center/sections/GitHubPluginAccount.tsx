import { t } from '../../../i18n';
import { useEffect, useRef, useState } from 'react';
import { Button } from '../../../ui-components';
import { getHostConnectionHeaders, getKernelApiBase } from '../../../services/hostTarget';
import { openExternalUrl } from '../../../services/runtimeAdapter';

interface AccountStatus { account: string | null; pending: boolean; code: string | null; error: string | null }

async function request(resource: 'account' | 'login', method = 'GET', signal?: AbortSignal): Promise<AccountStatus> {
  const response = await fetch(`${getKernelApiBase()}/host/plugins/github/${resource}`, { method, signal, headers: getHostConnectionHeaders() });
  const result = await response.json();
  if (!response.ok || !result.ok) throw new Error(result.message ?? `GitHub: ${response.status}`);
  return result.data;
}

export default function GitHubPluginAccount({ chinese }: { chinese: boolean }) {
  const language = chinese ? 'zh-CN' : 'en-US';
  const [status, setStatus] = useState<AccountStatus | null>(null);
  const [statusError, setStatusError] = useState('');
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const [refreshKey, setRefreshKey] = useState(0);
  const opened = useRef<string | null>(null);
  const pending = status?.pending ?? false;
  const verifyUrl = 'https://github.com/login/device';

  useEffect(() => {
    if (busy) return;
    const abort = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    const refresh = async () => {
      try {
        const next = await request('account', 'GET', abort.signal);
        if (abort.signal.aborted) return;
        setStatus(next);
        setStatusError('');
        if (next.pending) timer = setTimeout(() => void refresh(), 1000);
      } catch (e) {
        if (!abort.signal.aborted) {
          setStatusError(String(e));
          if (pending) timer = setTimeout(() => void refresh(), 3000);
        }
      }
    };
    void refresh();
    return () => { abort.abort(); clearTimeout(timer); };
  }, [busy, pending, refreshKey]);

  useEffect(() => {
    if (!status?.pending || !status.code || opened.current === status.code) return;
    opened.current = status.code;
    void openExternalUrl(verifyUrl).catch(e => setError(String(e)));
  }, [status?.pending, status?.code]);

  const manage = async (resource: 'account' | 'login', method: string) => {
    if (busy) return;
    setBusy(true); setError('');
    try { setStatus(await request(resource, method)); } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  };
  return <div className="plugin-manager__service">
    {status?.account && <strong>@{status.account}</strong>}
    <p>{t(language, 'settings.gitHubPluginAccount.switchAccount')}</p>
    {status?.pending && <p role="status">{status.code ? <>{t(language, 'settings.gitHubPluginAccount.enterThisCodeOnGitHub')}<strong>{status.code}</strong></> : t(language, 'settings.gitHubPluginAccount.waitingForGitHub')}</p>}
    <div className="settings-actions">
      {!status && statusError && <Button onClick={() => setRefreshKey(value => value + 1)}>{t(language, 'settings.gitHubPluginAccount.retryConnectionStatus')}</Button>}
      {status?.pending ? <>
        {status.code && <Button onClick={() => void openExternalUrl(verifyUrl).catch(e => setError(String(e)))}>{t(language, 'settings.gitHubPluginAccount.openGitHub')}</Button>}
        <Button disabled={busy} onClick={() => void manage('login', 'DELETE')}>{t(language, 'settings.gitHubPluginAccount.cancel')}</Button>
      </> : <Button variant="secondary" disabled={busy || !status} onClick={() => void manage('login', 'POST')}>{status?.account ? t(language, 'settings.gitHubPluginAccount.reconnect') : t(language, 'settings.gitHubPluginAccount.connectGitHub')}</Button>}
      {status?.account && !status.pending && <>
        <Button onClick={() => void openExternalUrl('https://github.com/settings/applications').catch(e => setError(String(e)))}>{t(language, 'settings.gitHubPluginAccount.githubAuthorization')}</Button>
        <Button disabled={busy} onClick={() => void manage('account', 'DELETE')}>{t(language, 'settings.gitHubPluginAccount.disconnectPlugin')}</Button>
      </>}
    </div>
    {(error || statusError || status?.error) && <p role="alert" className="settings-error">{error || statusError || status?.error}</p>}
  </div>;
}
