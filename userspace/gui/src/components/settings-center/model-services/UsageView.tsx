import { ModelServiceFailure } from './ModelServiceFailure';
import { t } from '../../../i18n';
import { Button, DisclosureSummary, NativeSelect, UiIcon } from '../../../ui-components';
import { useCallback, useEffect, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState, type Ref } from 'react';
import type { ConnectionSummary, UsageQuery, UsageReport, UsageBucket } from '@achbit/protocol';
import { captureFocusReturn, returnInteractionFocus, useInteractionFocus, type FocusReturn } from '../../shared/interactionFocus';
import { queryModelUsage } from '../../../services/apiClient';
import { UiSettingsContributions, useDisplayTheme } from '../../../ui-plugins/UiPlugins';
import { requireServiceData, asServiceError, useModelLanguage } from './modelServiceSettings';
import { useUsageCostDisplay } from '../../../ui-plugins/usageCost';
import { cacheHitRate, formatUsageTokens, periodQuery } from './usageFormatting';
import { UsageCost } from './UsageCost';
import UsageChart, { type UsageMetric } from './UsageChart';
import UsageFilters from './UsageFilters';
import './usageTrends.css';

export async function loadUsageViewReport(query: UsageQuery, signal: AbortSignal, legacyHost: boolean) {
  const { groupBy, ...ungrouped } = query;
  const response = await queryModelUsage(legacyHost ? ungrouped : query, signal);
  // Older Hosts reject unknown query fields through Axum's JSON data rejection.
  if (!signal.aborted && !legacyHost && groupBy && response.error === 'http_error'
    && /^HTTP 422:.*unknown field `groupBy`/s.test(response.message ?? '')) {
    return requireServiceData(await queryModelUsage(ungrouped, signal));
  }
  return requireServiceData(response);
}

export default function UsageView({ connections, initialConnection, backToPeriodRef }: {
  connections: ConnectionSummary[]; initialConnection?: string; backToPeriodRef?: Ref<() => boolean>;
}) {
  const { language } = useModelLanguage();
  const theme = useDisplayTheme();
  const [connectionId, setConnectionId] = useState(initialConnection ?? '');
  const [days, setDays] = useState(30);
  const [periodsBack, setPeriodsBack] = useState(0);
  const [day, setDay] = useState<UsageBucket | null>(null);
  const interaction = useInteractionFocus();
  const view = useRef<HTMLDivElement>(null);
  const pending = useRef<{ start: number; origin: FocusReturn } | null>(null);
  const switchGranularity = useCallback((next: UsageBucket | null) => {
    const source = next ?? day;
    if (!source) return false;
    pending.current = (interaction?.keyboard ?? true) ? { start: source.start, origin: captureFocusReturn() } : null;
    setDay(next);
    return true;
  }, [day, interaction]);
  const backToPeriod = useCallback(() => switchGranularity(null), [switchGranularity]);
  useImperativeHandle(backToPeriodRef, () => backToPeriod, [backToPeriod]);
  const [metric, setMetric] = useState<UsageMetric>('tokens');
  const [groupBy, setGroupBy] = useState<NonNullable<UsageQuery['groupBy']> | 'tokenType'>('requestedModel');
  const legacyHost = useRef(false);
  const [report, setReport] = useState<UsageReport | null>(null);
  const [error, setError] = useState<Error | string>('');
  const [revision, setRevision] = useState(0);
  const isSubscription = connections.find(c => c.id === connectionId)?.billingMode === 'subscription';
  const showTokens = isSubscription || metric === 'tokens';
  const query: UsageQuery = useMemo(() => ({
    ...periodQuery(days, connectionId, new Date(), periodsBack),
    ...(day ? { from: day.start, to: day.end, granularity: 'hour' as const } : {}),
    ...(groupBy !== 'tokenType' ? { groupBy } : {}),
  }), [days, connectionId, day, groupBy, periodsBack, revision]);
  useEffect(() => {
    const controller = new AbortController(); setReport(null); setError('');
    void loadUsageViewReport(query, controller.signal, legacyHost.current).then(data => {
      if (controller.signal.aborted) return;
      if (query.groupBy && !data.series) legacyHost.current = true;
      setReport(data);
    }).catch(e => { if (!controller.signal.aborted) setError(asServiceError(e)); });
    return () => controller.abort();
  }, [query]);
  // Restore the selected date only after its replacement plot is mounted.
  useLayoutEffect(() => {
    if (!pending.current || (!report && !error)) return;
    const { start, origin } = pending.current;
    pending.current = null;
    const point = report?.totals.calls ? view.current?.querySelector<HTMLElement>(`[data-usage-start="${start}"]`) : null;
    const target = point ?? view.current?.querySelector<HTMLElement>('.model-filters .model-push') ?? null;
    returnInteractionFocus({ ...origin, target }, interaction?.keyboard ?? true);
    if (target && document.activeElement === target) target.scrollIntoView({ block: 'nearest' });
  }, [report, error, interaction]);
  const totals = report?.totals;
  const display = useUsageCostDisplay();
  const exact = (n: number) => n.toLocaleString(language);
  return <div ref={view} className="model-usage-view">
    <div className="model-heading usage-title">
      <h2>{t(language, 'settings.usageView.usage')}</h2>
      <Button size="compact" variant="secondary" onClick={() => setRevision(n => n + 1)}>{t(language, 'settings.usageView.refresh')}</Button>
    </div>
    <div className="model-filters">
      <UsageFilters connections={connections} connection={connectionId} setConnection={id => { pending.current = null; setConnectionId(id); setDay(null); }}
        group={groupBy} setGroup={setGroupBy} showGroups={showTokens} report={report} query={query} />
      {day ? <button className="model-push" onClick={backToPeriod}>{t(language, 'settings.usageView.backToDailyUsage')} · {new Date(day.start).toLocaleDateString(language)}</button> : <NativeSelect className="model-push" aria-label={t(language, 'settings.usageView.period')} value={days} onChange={e => { setDays(Number(e.target.value)); setPeriodsBack(0); }}>
        <option value={1}>{periodsBack ? t(language, 'settings.usageView.oneDay') : t(language, 'settings.usageView.today')}</option>
        <option value={7}>{periodsBack ? t(language, 'settings.usageView.7Days') : t(language, 'settings.usageView.last7Days')}</option>
        <option value={30}>{periodsBack ? t(language, 'settings.usageView.30Days') : t(language, 'settings.usageView.last30Days')}</option>
      </NativeSelect>}
      {!day && <div className="model-period-nav">
        <Button size="compact" aria-label={t(language, 'settings.usageView.previousPeriod')} disabled={report != null && query.from <= report.coverageFrom}
          onClick={() => setPeriodsBack(value => value + 1)}><UiIcon name="chevronLeft" /></Button>
        <span>{new Date(query.from).toLocaleDateString(language)}{days > 1 && ` – ${new Date(query.to - 1).toLocaleDateString(language)}`}</span>
        <Button size="compact" aria-label={t(language, 'settings.usageView.nextPeriod')} disabled={periodsBack === 0}
          onClick={() => setPeriodsBack(value => Math.max(0, value - 1))}><UiIcon name="chevronRight" /></Button>
      </div>}
    </div>
    {error ? <ModelServiceFailure error={error} language={language} /> : !report ? <div role="status">{t(language, 'settings.usageView.loading')}</div> : <>
      <div className="model-usage-totals" data-subscription={isSubscription}>
        {!isSubscription && <div><small>{t(language, 'settings.usageView.estimatedAPICost')}</small><strong><UsageCost totals={totals} /></strong></div>}
        <div><small>{t(language, 'settings.usageView.inputTokens')}</small><strong title={totals?.reportedCalls ? exact(totals.inputTokens) : undefined}>{totals?.reportedCalls ? formatUsageTokens(totals.inputTokens) : '—'}</strong></div>
        <div><small>{t(language, 'settings.usageView.outputTokens')}</small><strong title={totals?.reportedCalls ? exact(totals.outputTokens) : undefined}>{totals?.reportedCalls ? formatUsageTokens(totals.outputTokens) : '—'}</strong></div>
        <div><small>{t(language, 'settings.usageView.calls')}</small><strong>{exact(report.totals.calls)}</strong></div>
        <div><small>{t(language, 'settings.usageView.cacheHitRate')}</small><strong>{cacheHitRate(report.totals) ?? '—'}</strong></div>
      </div>
      <details className="usage-method">
        <DisclosureSummary>{t(language, 'settings.usageView.howUsageIsCounted')}</DisclosureSummary>
        <div className="usage-explainer">
          <p>{t(language, 'settings.usageView.callAccounting')}</p>
          {!isSubscription && <p>{t(language, 'settings.usageView.estimationBasis')}
            {display.currency === 'CNY' && t(language, 'settings.usageView.conversionRate', { usdRate: display.usdRate })}</p>}
          <p>{t(language, 'settings.usageView.cacheHitDefinition')}
            {report.totals.cacheReportedCalls > 0 && <span> · {exact(report.totals.cacheReadTokens)} {t(language, 'settings.usageView.cachedTokens')}</span>}</p>
          <p>{t(language, 'settings.usageView.recordsSince')} {new Date(report.coverageFrom).toLocaleString(language)}
            {query.granularity === 'day' && t(language, 'settings.usageView.hourlyHint')}</p>
          {showTokens && query.groupBy && report.series && <p>{t(language, 'settings.usageView.selectANameToToggleIts')}
            {query.groupBy === 'requestedModel' && !query.connectionId && t(language, 'settings.usageView.modelGrouping')}</p>}
        </div>
      </details>
      <div className="model-coverage">
        <span>{t(language, 'settings.usageView.reported')} {exact(report.totals.reportedCalls)} / {exact(report.totals.calls)}</span>
        {!isSubscription && <span>{t(language, 'settings.usageView.fullyPriced')} {exact(report.totals.pricedCalls)}{connectionId ? ` / ${exact(report.totals.calls)}` : t(language, 'settings.usageView.apiCalls')}</span>}
      </div>

      {showTokens && query.groupBy && !report.series && <p role="status">{t(language, 'settings.usageView.tokenTypeOnly')}</p>}
      <UsageChart report={report} metric={isSubscription ? 'tokens' : metric} connections={connections} showCost={!isSubscription} onMetricChange={setMetric} onSelectDay={switchGranularity} />
      <UiSettingsContributions slot="settings.usage.panel" input={{ kind: 'settings.usage', query: report.query, report, locale: language, theme }} />
    </>}
  </div>;
}
