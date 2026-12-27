import { t, type UiLanguage } from '../../../i18n';
import { useEffect, useEffectEvent, useRef, useState } from 'react';
import { Button } from '../../../ui-components';
import { getHostConnectionHeaders, getKernelApiBase } from '../../../services/hostTarget';
import { openExternalUrl } from '../../../services/runtimeAdapter';

interface AccountStatus {
  started: boolean;
  account: string | null;
  pending: boolean;
  code: string | null;
  error: string | null;
  generation: number;
  connectionId?: string;
  connected: boolean;
}

// Older Hosts still support explicit sign-in, but cannot check a conditional DELETE.
const loginId = (status: AccountStatus) => status.connectionId ?? status.generation;

async function request(language: UiLanguage, resource: 'account' | 'login' | 'link', options: RequestInit): Promise<AccountStatus> {
  const headers = getHostConnectionHeaders();
  if (options.body) headers['Content-Type'] = 'application/json';
  const response = await fetch(`${getKernelApiBase()}/host/plugins/github/${resource}`, { ...options, headers });
  const result = await response.json();
  if (result.error === 'github_login_conflict') throw new Error(t(language, 'settings.gitHubPluginAccount.conflict'));
  if (!response.ok || !result.ok) throw new Error(result.message ?? `GitHub: ${response.status}`);
  return result.data;
}

export default function GitHubPluginAccount({ chinese, inline = false, deferResume = false, onConnected }: {
  chinese: boolean; inline?: boolean; deferResume?: boolean; onConnected?: () => void;
}) {
  const language = chinese ? 'zh-CN' : 'en-US';
  const [status, setStatus] = useState<AccountStatus | null>(null);
  const [statusError, setStatusError] = useState('');
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const [refreshKey, setRefreshKey] = useState(0);
  const opened = useRef<string | null>(null);
  // A passive status refresh or a login from another surface must not approve a call.
  const requested = useRef<string | number | null>(null);
  const isPending = useEffectEvent(() => status?.pending);
  const verifyUrl = 'https://github.com/login/device';
  // Recheck ownership after another command settles instead of queuing an approval.
  const pauseRefresh = busy || (deferResume && status?.pending === true);
  const finishLogin = useEffectEvent((next: AccountStatus) => {
    if (requested.current === null || deferResume) return;
    const own = requested.current === loginId(next);
    requested.current = null;
    if (own && next.connected && next.account && !next.error) onConnected?.();
  });

  useEffect(() => {
    if (pauseRefresh) return;
    const abort = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    const refresh = async () => {
      try {
        const next = await request(language, 'account', { method: 'GET', signal: abort.signal });
        if (abort.signal.aborted) return;
        setStatus(next);
        setStatusError('');
        if (next.pending) timer = setTimeout(() => void refresh(), 1000);
        else finishLogin(next);
      } catch (e) {
        if (!abort.signal.aborted) {
          setStatusError(e instanceof Error ? e.message : String(e));
          if (isPending()) timer = setTimeout(() => void refresh(), 3000);
        }
      }
    };
    const refocus = () => setRefreshKey(value => value + 1);
    window.addEventListener('focus', refocus);
    void refresh();
    return () => {
      window.removeEventListener('focus', refocus);
      abort.abort();
      clearTimeout(timer);
    };
  }, [pauseRefresh, refreshKey, language]);

  useEffect(() => {
    if (!status?.pending || requested.current !== loginId(status) || !status.code || opened.current === status.code) return;
    opened.current = status.code;
    void openExternalUrl(verifyUrl).catch(e => setError(String(e)));
  }, [status]);

  const manage = async (resource: 'account' | 'login' | 'link', method: 'POST' | 'DELETE') => {
    if (busy || !status) return;
    requested.current = null;
    setBusy(true); setError('');
    try {
      if (method === 'DELETE' && !status.connectionId) throw new Error(t(language, 'settings.gitHubPluginAccount.updateHost'));
      const body = method === 'DELETE' ? JSON.stringify({ connectionId: status.connectionId, account: status.account }) : undefined;
      const next = await request(language, resource, { method, body });
      if (next.started === true) requested.current = loginId(next);
      setStatus(next);
    } catch (e) { setError(e instanceof Error ? e.message : String(e)); }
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
