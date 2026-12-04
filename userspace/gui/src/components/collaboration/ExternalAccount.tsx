import React, { useCallback, useEffect, useRef, useState } from 'react';
import type { CollaborationRegistration, ExternalAccountAction, ExternalAccountReceipt } from '@achbit/protocol';
import type { UiLanguage } from '../../i18n';
import { collaboration } from '../../services/collaboration';
import { isRemoteHost } from '../../services/hostTarget';
import { openExternalUrl } from '../../services/runtimeAdapter';
import { Button } from '../../ui-components';
import { projectText } from './projectView';

const states = {
  signedIn: 'accountSignedIn', signedOut: 'accountSignedOut', pending: 'accountPending',
  cancelled: 'accountCancelled', expired: 'accountExpired', failed: 'accountFailed', unknown: 'accountUnknown',
} as const;

function safeLogin(provider: string, value?: string) {
  if (!value) return undefined;
  try {
    const url = new URL(value);
    if (url.protocol !== 'https:' || url.username || url.password || url.port || url.hash) return undefined;
    if (provider === 'codex' && ['auth.openai.com', 'auth0.openai.com'].includes(url.hostname)) return url.href;
    if (provider === 'dsh' && url.hostname === 'platform.deepseek.com' && url.pathname === '/dsh/authorize') return url.href;
  } catch { /* Malformed CLI response. */ }
  return undefined;
}

export function ExternalAccount({ entry, language }: { entry: CollaborationRegistration; language: UiLanguage }) {
  const tr = projectText(language);
  const [receipt, setReceipt] = useState<ExternalAccountReceipt>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const [copied, setCopied] = useState(false);
  const active = useRef<AbortController | null>(null);
  useEffect(() => () => active.current?.abort(), []);
  const run = useCallback(async (action: ExternalAccountAction, attemptId?: string) => {
    active.current?.abort();
    const request = new AbortController();
    active.current = request;
    setBusy(true);
    setError(false);
    setConfirm(false);
    try {
      const next = await collaboration.account(entry.id, action, request.signal, attemptId);
      if (request.signal.aborted) return;
      if (next.registrationId !== entry.id || next.provider !== entry.kind || !Object.hasOwn(states, next.state)) throw new Error();
      setReceipt(previous => next.state === 'pending' && !next.login && previous?.state === 'pending'
        ? { ...next, login: previous.login } : next);
      setError(Boolean(next.error));
    } catch {
      if (!request.signal.aborted) setError(true);
    } finally {
      if (!request.signal.aborted) setBusy(false);
    }
  }, [entry.id, entry.kind]);
  const attempt = receipt?.login?.attemptId;
  useEffect(() => {
    if (receipt?.state !== 'pending' || busy || error) return;
    const timeout = window.setTimeout(() => void run('status', attempt), 3000);
    return () => window.clearTimeout(timeout);
  }, [receipt, attempt, run, busy, error]);
  const link = safeLogin(entry.kind, receipt?.login?.url);
  const remote = isRemoteHost();
  const usage = receipt?.usage;
  const account = receipt?.account;
  const identity = [account?.label, account?.plan ?? account?.type].filter(Boolean).join(' · ');
  const source = entry.kind === 'codex' && entry.accountProfile === 'official' ? 'officialProfile' : 'managedProfile';
  const open = async () => {
    if (!link) return;
    try {
      if (remote) { await navigator.clipboard.writeText(link); setCopied(true); }
      else await openExternalUrl(link);
    } catch { setError(true); }
  };
  return <section className="project-account" aria-label={tr('cliAccount')}>
    <header><strong>{tr('cliAccount')}</strong>{receipt && <span role="status">{tr(states[receipt.state])}</span>}</header>
    <p>{[tr(source), identity].filter(Boolean).join(' · ')}</p>
    {receipt?.state === 'signedIn' && receipt.executionBinding === 'unavailable' && <p>{tr('accountBindingUnavailable')}</p>}
    {usage && <dl className="project-account-usage">
      {usage.windows?.map((w, i) => <React.Fragment key={i}><dt>{w.label}</dt><dd>{tr('usageWindow', { n: w.usedPercent })}
        {w.resetsAt != null && <small>{tr('timeReset', { t: new Date(w.resetsAt * 1000).toLocaleString(language) })}</small>}</dd></React.Fragment>)}
      {usage.credits?.map((c, i) => <React.Fragment key={i}><dt>{c.label} · {tr('credits')}</dt><dd>{c.unlimited ? tr('unlimited') : c.balance ?? tr('accountUnreported')}</dd></React.Fragment>)}
      {usage.balances?.map((w, i) => <React.Fragment key={i}><dt>{tr(w.wallet === 'bonus' ? 'walletBonus' : 'walletRecharge')}</dt><dd>{w.total} {w.currency}</dd></React.Fragment>)}
    </dl>}
    {usage && !usage.windows?.length && !usage.credits?.length && !usage.balances?.length && <p>{tr('noUsage')}</p>}
    {link && remote && <p>{tr('remoteLogin')}</p>}
    {error && <p role="status">{tr('accountReadError')}</p>}
    {confirm && <p>{tr(source === 'officialProfile' ? 'officialLogout' : 'managedLogout')}</p>}
    <div className="project-actions">
      <Button size="compact" disabled={busy} onClick={() => void run('status', attempt)}>{tr(busy ? 'accountWorking' : 'accountStatus')}</Button>
      {receipt?.state === 'pending' ? <>
        {link && <Button size="compact" variant="secondary" onClick={() => void open()}>{tr(remote ? (copied ? 'linkCopied' : 'copySignIn') : 'openSignIn')}</Button>}
        {attempt && <Button size="compact" disabled={busy} onClick={() => void run('cancel', attempt)}>{tr('accountCancel')}</Button>}
      </> : (receipt?.state === 'signedIn' || receipt?.canSignOut) ? <>
        {receipt.state === 'signedIn' && <Button size="compact" variant="secondary" disabled={busy} onClick={() => void run('usage')}>{tr(entry.kind === 'codex' ? 'accountUsage' : 'accountWallet')}</Button>}
        <Button size="compact" disabled={busy} onClick={() => confirm ? void run('logout') : setConfirm(true)}>{tr(confirm ? 'confirmLogout' : 'accountLogout')}</Button>
        {confirm && <Button size="compact" onClick={() => setConfirm(false)}>{tr('cancel')}</Button>}
      </> : <Button size="compact" variant="secondary" disabled={busy} onClick={() => { setCopied(false); void run('login'); }}>{tr('accountLogin')}</Button>}
    </div>
  </section>;
}
