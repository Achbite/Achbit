import { t } from '../../../i18n';
import { useEffect, useRef, useState } from 'react';
import { Button } from '../../../ui-components';
import { getHostConnectionHeaders, getKernelApiBase } from '../../../services/hostTarget';
import { openExternalUrl } from '../../../services/runtimeAdapter';

interface AccountStatus { account: string | null; pending: boolean; code: string | null; error: string | null; generation: number; connected: boolean }

async function request(resource: 'account' | 'login' | 'link', method = 'GET', signal?: AbortSignal): Promise<AccountStatus> {
  const response = await fetch(`${getKernelApiBase()}/host/plugins/github/${resource}`, { method, signal, headers: getHostConnectionHeaders() });
  const result = await response.json();
  if (!response.ok || !result.ok) throw new Error(result.message ?? `GitHub: ${response.status}`);
  return result.data;
}

export default function GitHubPluginAccount({ chinese, inline = false, onConnected }: {
  chinese: boolean; inline?: boolean; onConnected?: () => void;
}) {
  const language = chinese ? 'zh-CN' : 'en-US';
  const [status, setStatus] = useState<AccountStatus | null>(null);
  const [statusError, setStatusError] = useState('');
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const [refreshKey, setRefreshKey] = useState(0);
  const opened = useRef<string | null>(null);
  // A passive status refresh or a login from another surface must not approve a call.
  const requested = useRef<number | null>(null);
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

  useEffect(() => {
    if (busy || !status || status.pending || requested.current === null) return;
    const own = requested.current === status.generation;
    requested.current = null;
    if (own && status.connected && status.account && !status.error) onConnected?.();
  }, [busy, status, onConnected]);

  const manage = async (resource: 'account' | 'login' | 'link', method: string) => {
    if (busy) return;
    requested.current = null;
    setBusy(true); setError('');
    try {
      const next = await request(resource, method);
      if (method === 'POST' && next.generation > (status?.generation ?? -1)) requested.current = next.generation;
      setStatus(next);
    } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  };
  return <div className={inline ? 'local-agent__github-connection' : 'plugin-manager__service'}>
    {status?.account && <strong>@{status.account}</strong>}
    <p>{t(language, 'settings.gitHubPluginAccount.switchAccount')}</p>
    {inline && <p>{t(language, onConnected ? 'settings.gitHubPluginAccount.resumeRead' : 'settings.gitHubPluginAccount.confirmWrite')}</p>}
    {status?.pending && <p role="status">{status.code ? <>{t(language, 'settings.gitHubPluginAccount.enterThisCodeOnGitHub')}<strong>{status.code}</strong></> : t(language, 'settings.gitHubPluginAccount.waitingForGitHub')}</p>}
    <div className={inline ? 'local-agent__github-actions' : 'settings-actions'}>
      {status && !status.pending && <Button disabled={busy} variant="secondary" onClick={() => void manage('link', 'POST')}>{t(language, 'settings.gitHubPluginAccount.link')}</Button>}
      {!status && statusError && <Button onClick={() => setRefreshKey(value => value + 1)}>{t(language, 'settings.gitHubPluginAccount.retryConnectionStatus')}</Button>}
      {status?.pending ? <>
        {status.code && <Button onClick={() => void openExternalUrl(verifyUrl).catch(e => setError(String(e)))}>{t(language, 'settings.gitHubPluginAccount.openGitHub')}</Button>}
        <Button disabled={busy} onClick={() => void manage('login', 'DELETE')}>{t(language, 'settings.gitHubPluginAccount.cancel')}</Button>
      </> : <Button variant="secondary" disabled={busy || !status} onClick={() => void manage('login', 'POST')}>{status?.account ? t(language, 'settings.gitHubPluginAccount.reconnect') : t(language, 'settings.gitHubPluginAccount.connectGitHub')}</Button>}
      {!inline && status?.account && !status.pending && <>
        <Button onClick={() => void openExternalUrl('https://github.com/settings/applications').catch(e => setError(String(e)))}>{t(language, 'settings.gitHubPluginAccount.githubAuthorization')}</Button>
        <Button disabled={busy} onClick={() => void manage('account', 'DELETE')}>{t(language, 'settings.gitHubPluginAccount.disconnectPlugin')}</Button>
      </>}
    </div>
    {(error || statusError || status?.error) && <p role="alert" className="settings-error">{error || statusError || status?.error}</p>}
  </div>;
}
