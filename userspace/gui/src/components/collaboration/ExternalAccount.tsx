import React, { useCallback, useEffect, useRef, useState } from 'react';
import type { CollaborationRegistration, ExternalMemberAccountTarget, ExternalAccountAction, ExternalAccountReceipt } from '@achbit/protocol';
import type { UiLanguage } from '../../i18n';
import { collaboration } from '../../services/collaboration';
import { isRemoteHost } from '../../services/hostTarget';
import { openExternalUrl } from '../../services/runtimeAdapter';
import { Button, DisclosureSummary } from '../../ui-components';
import { projectText } from './projectView';

const states = {
  signedIn: 'accountSignedIn', signedOut: 'accountSignedOut', pending: 'accountPending',
  cancelled: 'accountCancelled', expired: 'accountExpired', failed: 'accountFailed', unknown: 'accountUnknown',
} as const;

const accountErrors:Record<string,string> = {
  codex_account_sqlite_open:'accountError.storageOpen',
  codex_account_sqlite_readonly:'accountError.storageReadOnly',
  codex_account_sqlite_busy:'accountError.storageBusy',
  codex_account_sqlite_initialization:'accountError.storageInitialization',
  codex_account_access_denied:'accountError.denied',
  codex_account_rpc_timeout:'accountError.timeout',
  codex_account_auth_required:'accountError.login',
  codex_account_login_callback_failed:'accountError.callbackFailed',
  codex_account_login_transport_failed:'accountError.loginTransport',
  codex_account_login_failed:'accountError.loginFailed',
};

export function accountErrorKey(code?:string) {
  return code ? accountErrors[code] ?? 'accountReadError' : '';
}

export function OfficialUsage({usage,language}:{usage:NonNullable<ExternalAccountReceipt['usage']>; language:UiLanguage}) {
  const tr=projectText(language);
  function duration(minutes:number) {
    const unit=minutes%1440===0?'day':minutes%60===0?'hour':'minute';
    const divisor=unit==='day'?1440:unit==='hour'?60:1;
    return new Intl.NumberFormat(language,{style:'unit',unit,unitDisplay:'long'}).format(minutes/divisor);
  }
  const windows=usage.windows ?? [], credits=usage.credits ?? [], balances=usage.balances ?? [];
  if (!windows.length && !credits.length && !balances.length) return <p>{tr('noUsage')}</p>;
  return <dl className="project-account-usage">
    {windows.map((w,i)=><React.Fragment key={i}><dt>{w.label}
      {w.windowMinutes!=null && w.windowMinutes>0 && ' · '+duration(w.windowMinutes)}</dt>
      <dd>{tr('usageWindow',{n:w.usedPercent})}
        {w.usedPercent>=0 && w.usedPercent<=100 && ' · '+tr('usageRemaining',{n:Number((100-w.usedPercent).toFixed(4))})}
        {w.resetsAt != null && <small>{tr('timeReset',{t:new Date(w.resetsAt*1000).toLocaleString(language)})}</small>}
      </dd></React.Fragment>)}
    {credits.map((c,i)=><React.Fragment key={i}><dt>{c.label} · {tr('credits')}</dt>
      <dd>{c.unlimited?tr('unlimited'):c.balance ?? (c.hasCredits===false?tr('noCredits'):tr('accountUnreported'))}</dd></React.Fragment>)}
    {balances.map((w,i)=><React.Fragment key={i}><dt>{tr(w.wallet==='bonus'?'walletBonus':'walletRecharge')}</dt><dd>{w.total} {w.currency}</dd></React.Fragment>)}
  </dl>;
}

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

interface AccountProps {
  entry: CollaborationRegistration;
  language: UiLanguage;
  target?: ExternalMemberAccountTarget;
}

export function ExternalAccount(props: AccountProps) {
  const { entry, target } = props;
  const identity = JSON.stringify([entry.id, entry.instanceId, entry.kind, entry.executable,
    target ? 'member' : entry.accountProfile ?? 'managed', entry.accountHome,
    target?.scopeSessionId, target?.memberId, target?.instanceId]);
  return <AccountDisclosure key={identity} {...props} />;
}

function AccountDisclosure({ entry, language, target }: AccountProps) {
  const [expanded, setExpanded] = useState(false);
  const tr = projectText(language);
  const [receipt, setReceipt] = useState<ExternalAccountReceipt>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [confirm, setConfirm] = useState(false);
  const [copied, setCopied] = useState(false);
  const active = useRef<AbortController | null>(null);
  useEffect(() => () => active.current?.abort(), []);
  const logoutTarget = receipt?.logoutTarget;
  const run = useCallback(async (action: ExternalAccountAction, attemptId?: string) => {
    active.current?.abort();
    const request = new AbortController();
    active.current = request;
    setBusy(true);
    setError('');
    setConfirm(false);
    try {
      const next = await collaboration.account(entry.id, action, request.signal, attemptId, target,
        action === 'logout' ? logoutTarget : undefined);
      if (request.signal.aborted) return;
      if (next.registrationId !== entry.id || next.provider !== entry.kind || !Object.hasOwn(states, next.state)) throw new Error();
      setReceipt(previous => next.state === 'pending' && !next.login && previous?.state === 'pending'
        ? { ...next, login: previous.login } : next);
      setError(accountErrorKey(next.error));
    } catch (cause) {
      if (!request.signal.aborted) {
        setReceipt(previous => previous?.state==='pending' ? previous : undefined);
        setError(cause instanceof Error && cause.message.endsWith(':external_account_registration_mismatch')
          ? 'problem.changed' : 'accountReadError');
      }
    } finally {
      if (!request.signal.aborted) setBusy(false);
    }
  }, [entry.id, entry.kind, target, logoutTarget]);
  const attempt = receipt?.login?.attemptId;
  useEffect(() => {
    if (!expanded || receipt?.state !== 'pending' || busy || error) return;
    const timeout = window.setTimeout(() => void run('status', attempt), 3000);
    return () => window.clearTimeout(timeout);
  }, [expanded, receipt, attempt, run, busy, error]);
  const link = safeLogin(entry.kind, receipt?.login?.url);
  const remote = isRemoteHost();
  const usage = receipt?.usage;
  const account = receipt?.account;
  const identity = [account?.label, account?.plan ?? account?.type].filter(Boolean).join(' · ');
  const cliName=entry.kind==='codex'?'Codex CLI':'DSH CLI';
  const source = target && receipt?.sharedLogin ? 'sharedCliLogin' : target ? 'memberAccountProfile' : (receipt?.accountProfile ?? entry.accountProfile) === 'official' ? 'officialProfile' : 'managedProfile';
  const open = async () => {
    if (!link) return;
    try {
      if (remote) { await navigator.clipboard.writeText(link); setCopied(true); }
      else await openExternalUrl(link);
    } catch { setError('accountReadError'); }
  };
  return <details className="project-account" onToggle={event => {
    const open = event.currentTarget.open;
    setExpanded(open);
    if (open) void run('status', receipt?.state === 'pending' ? attempt : undefined);
  }}>
    <DisclosureSummary chevronPosition="leading">
      {tr(target ? 'memberAccountProfile' : 'cliAccount')}
      {receipt && <small role="status">{tr(states[receipt.state])}</small>}
    </DisclosureSummary>
    <p>{[tr(source,{name:cliName}), identity].filter(Boolean).join(' · ')}</p>
    {receipt?.state==='signedIn' && target && !receipt.sharedLogin && receipt.executionBinding==='member' && <p>{tr('memberAccountBound')}</p>}
    {receipt?.state === 'signedIn' && receipt.executionBinding === 'unavailable' && <p>{tr('accountBindingUnavailable')}</p>}
    {receipt?.state === 'signedIn' && usage && <OfficialUsage usage={usage} language={language}/>}
    {receipt?.state === 'pending' && link && remote && <p>{tr('remoteLogin')}</p>}
    {error && <p role="alert">{tr(error)}</p>}
    {confirm && <p>{tr(target ? 'memberAccountLogout' : source === 'officialProfile' ? 'officialLogout' : 'managedLogout',{name:cliName})}</p>}
    <div className="project-actions">
      <Button size="compact" disabled={busy} onClick={() => void run('status', attempt)}>{tr(busy ? 'accountWorking' : error ? 'retry' : 'accountStatus')}</Button>
      {receipt?.state === 'pending' ? <>
        {link && <Button size="compact" variant="secondary" onClick={() => void open()}>{tr(remote ? (copied ? 'linkCopied' : 'copySignIn') : 'openSignIn')}</Button>}
        {attempt && <Button size="compact" disabled={busy} onClick={() => void run('cancel', attempt)}>{tr('accountCancel')}</Button>}
      </> : !error && receipt?.state === 'signedIn' ? <>
        <Button size="compact" variant="secondary" disabled={busy} onClick={() => void run('usage')}>{tr(entry.kind === 'codex' ? 'accountUsage' : 'accountWallet')}</Button>
        {receipt.canSignOut !== false && !logoutTarget && <small>{tr('accountUpdateHost')}</small>}
        {receipt.canSignOut !== false && logoutTarget && <Button size="compact" disabled={busy} onClick={() => confirm ? void run('logout') : setConfirm(true)}>{tr(confirm ? 'confirmLogout' : 'accountLogout')}</Button>}
        {confirm && <Button size="compact" onClick={() => setConfirm(false)}>{tr('cancel')}</Button>}
      </> : !error && receipt?.state === 'signedOut' && <Button size="compact" variant="secondary" disabled={busy} onClick={() => { setCopied(false); void run('login'); }}>{tr('accountLogin')}</Button>}
    </div>
  </details>;
}
