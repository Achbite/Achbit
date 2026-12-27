import { useEffect, useRef, useState } from 'react';
import type { AuthFlow, ConnectionSummary, QuotaSnapshot } from '@achbit/protocol';
import { cancelModelAuth, getModelAuth, getModelConnections, getModelQuota, logoutModelConnection, startModelAuth } from '../../../services/apiClient';
import { openExternalUrl } from '../../../services/runtimeAdapter';
import { Button } from '../../../ui-components';
import { t, type UiLanguage } from '../../../i18n';
import { requireServiceData, useModelLanguage } from './modelServiceSettings';
import { ModelServiceFailure } from './ModelServiceFailure';
import { ModelSettingsHelp } from './ModelSettingsHelp';

export function subscriptionLoginLabel(connection: ConnectionSummary, language: UiLanguage) {
  if (connection.authStatus === 'needsLogin' && connection.credentialRef) return t(language, 'model.auth.again');
  if (connection.authStatus !== 'ready') return t(language, 'model.auth.out');
  return connection.account?.label || t(language, 'model.auth.configured');
}

export default function SubscriptionAuth({ connection, onChanged }: { connection: ConnectionSummary; onChanged(): Promise<void> }) {
  const { language } = useModelLanguage();
  const [flow, setFlow] = useState<AuthFlow | null>(null);
  const [quota, setQuota] = useState<QuotaSnapshot | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [quotaError, setQuotaError] = useState<unknown>(null);
  const [loading, setLoading] = useState(false);
  const [quotaRevision, setQuotaRevision] = useState(0);
  const pending = useRef<string | null>(null);
  const alive = useRef(true);
  const onChangedRef = useRef(onChanged); onChangedRef.current = onChanged;
  useEffect(() => { alive.current = true; return () => { alive.current = false; if (pending.current) void cancelModelAuth(pending.current); }; }, []);
  useEffect(() => {
    setQuota(null); setQuotaError(null);
    if (connection.authStatus !== 'ready') return;
    const controller = new AbortController();
    void getModelQuota(connection.id, controller.signal).then(async result => {
      if (controller.signal.aborted) return;
      try {
        setQuota(requireServiceData(result));
        return;
      } catch (failure) {
        setQuotaError(failure);
      }
      // Quota can be the first request to discover a rejected refresh grant.
      const catalog = await getModelConnections(controller.signal);
      if (!controller.signal.aborted && catalog.data?.connections.some(c => c.id === connection.id && c.authStatus === 'needsLogin')) {
        await onChangedRef.current();
      }
    }).catch(e => { if (!controller.signal.aborted) setQuotaError(e); });
    return () => controller.abort();
  }, [connection.id, connection.authStatus, connection.subscriptionBinding, connection.account?.label, quotaRevision]);
  useEffect(() => {
    if (!flow || flow.status !== 'pending') return;
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    const poll = async () => {
      try {
        const result = requireServiceData(await getModelAuth(flow.id, controller.signal));
        if (controller.signal.aborted) return;
        setFlow(result);
        if (result.status === 'pending') timer = setTimeout(poll, 1500);
        else {
          pending.current = null;
          if (result.status === 'complete') await onChangedRef.current();
          if (result.status === 'failed') setError(new Error(result.error ?? ''));
        }
      } catch (e) { if (!controller.signal.aborted) setError(e); }
    };
    timer = setTimeout(poll, 1500);
    return () => { clearTimeout(timer); controller.abort(); };
  }, [flow?.id, flow?.status]);
  const login = async (method: 'browser' | 'deviceCode') => {
    setLoading(true); setError(null);
    try {
      const next = requireServiceData(await startModelAuth(connection.id, method));
      if (!alive.current) { await cancelModelAuth(next.id); return; }
      pending.current = next.id; setFlow(next);
      if (method === 'browser' && next.verificationUrl) await openExternalUrl(next.verificationUrl);
    } catch (e) { if (alive.current) setError(e); }
    finally { if (alive.current) setLoading(false); }
  };
  const logout = async () => {
    setError(null);
    try {
      const response = await logoutModelConnection(connection);
      if (response.error === 'subscription_binding_changed') await onChanged();
      requireServiceData(response);
      setFlow(null);
      pending.current = null;
      await onChanged();
    } catch (failure) { setError(failure); }
  };
  const cancel = async () => {
    if (!flow) return;
    try {
      setFlow(requireServiceData(await cancelModelAuth(flow.id)));
      pending.current = null;
    } catch (failure) { setError(failure); }
  };
  return <section className="model-subscription">
    <div className="model-heading">
      <h3>{t(language, 'model.auth.account')}</h3>
      {(connection.authStatus === 'ready' || connection.credentialRef) && flow?.status !== 'pending'
        && <Button onClick={logout}>{t(language, 'model.auth.signOut')}</Button>}
    </div>
    {connection.authStatus === 'needsLogin' && connection.credentialRef && flow?.status !== 'pending' &&
      <small role="status">{t(language, 'model.auth.expired')}</small>}
    {connection.authStatus === 'ready'
      ? <div className="model-account"><strong>{subscriptionLoginLabel(connection, language)}</strong><span>{connection.account?.plan}</span></div>
      : flow?.status === 'pending' ? <div className="model-auth-pending">
        <span>{t(language, 'model.auth.waiting')}</span>
        {flow.userCode && <code>{flow.userCode}</code>}
        <div className="model-actions">
          <Button onClick={() => flow.verificationUrl && void openExternalUrl(flow.verificationUrl).catch(reason => setError(reason))}>{t(language, 'model.auth.open')}</Button>
          <Button onClick={cancel}>{t(language, 'model.auth.cancel')}</Button>
        </div>
      </div> : <div className="model-actions">
        <Button variant="primary" disabled={loading} onClick={() => void login('browser')}>{t(language, 'model.auth.browser')}</Button>
        <Button variant="secondary" disabled={loading} onClick={() => void login('deviceCode')}>{t(language, 'model.auth.device')}</Button>
        <ModelSettingsHelp>{t(language, 'model.auth.help')}</ModelSettingsHelp>
      </div>}
    {error != null && <ModelServiceFailure error={error} language={language} fallback="model.auth.failure" />}
    {connection.authStatus === 'ready' && <>
      <div className="model-heading">
        <h3>{t(language, 'model.auth.limits')}</h3>
        <Button onClick={() => setQuotaRevision(n => n + 1)}>{t(language, 'model.auth.refresh')}</Button>
      </div>
      {quotaError != null ? <ModelServiceFailure error={quotaError} language={language} fallback="error.quota_read_failed" />
        : quota ? <div className="model-quota-grid">
          {quota.windows.map(window => <div key={window.id} className="model-quota">
            <div>
              <strong>{window.label}</strong>
              <ModelSettingsHelp>{t(language, 'model.auth.window', {
                hours: window.windowDurationSeconds / 3600, time: new Date(quota.capturedAt).toLocaleString(language),
              })}</ModelSettingsHelp>
              <span className="model-push">{t(language, 'model.auth.remaining', { percent: (100 - window.usedPercent).toFixed(0) })}</span>
            </div>
            <meter min={0} max={100} value={100 - window.usedPercent} aria-label={window.label} />
            {window.resetsAt && <small>{t(language, 'model.auth.resets', { time: new Date(window.resetsAt).toLocaleString(language) })}</small>}
          </div>)}
          {quota.credits && <div>{quota.credits.unlimited ? t(language, 'model.auth.unlimited')
            : t(language, 'model.auth.extra', { balance: quota.credits.balance ?? '—' })}</div>}
        </div> : <div role="status">{t(language, 'model.auth.loading')}</div>}
    </>}
  </section>;
}
