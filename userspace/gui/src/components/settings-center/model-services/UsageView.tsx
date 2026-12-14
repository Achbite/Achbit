import { Button, DisclosureSummary, NativeSelect, UiIcon } from '../../../ui-components';
import { useCallback, useEffect, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState, type Ref } from 'react';
import type { ConnectionSummary, UsageQuery, UsageReport, UsageBucket } from '@achbit/protocol';
import { captureFocusReturn, returnInteractionFocus, useInteractionFocus, type FocusReturn } from '../../shared/interactionFocus';
import { queryModelUsage } from '../../../services/apiClient';
import { UiSettingsContributions, useDisplayTheme } from '../../../ui-plugins/UiPlugins';
import { requireServiceData, serviceErrorMessage, useModelLanguage } from './modelServiceSettings';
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
  const { text, language } = useModelLanguage();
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
  const [error, setError] = useState('');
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
    }).catch(e => { if (!controller.signal.aborted) setError(serviceErrorMessage(e)); });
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
      <h2>{text('用量统计', 'Usage')}</h2>
      <Button size="compact" variant="secondary" onClick={() => setRevision(n => n + 1)}>{text('刷新', 'Refresh')}</Button>
    </div>
    <div className="model-filters">
      <UsageFilters connections={connections} connection={connectionId} setConnection={id => { pending.current = null; setConnectionId(id); setDay(null); }}
        group={groupBy} setGroup={setGroupBy} showGroups={showTokens} report={report} query={query} />
      {day ? <button className="model-push" onClick={backToPeriod}>{text('返回按日统计', 'Back to daily usage')} · {new Date(day.start).toLocaleDateString(language)}</button> : <NativeSelect className="model-push" aria-label={text('统计周期', 'Period')} value={days} onChange={e => { setDays(Number(e.target.value)); setPeriodsBack(0); }}>
        <option value={1}>{periodsBack ? text('单日', 'One day') : text('今日', 'Today')}</option>
        <option value={7}>{periodsBack ? text('7 天', '7 days') : text('近 7 天', 'Last 7 days')}</option>
        <option value={30}>{periodsBack ? text('30 天', '30 days') : text('近 30 天', 'Last 30 days')}</option>
      </NativeSelect>}
      {!day && <div className="model-period-nav">
        <Button size="compact" aria-label={text('上一周期', 'Previous period')} disabled={report != null && query.from <= report.coverageFrom}
          onClick={() => setPeriodsBack(value => value + 1)}><UiIcon name="chevronLeft" /></Button>
        <span>{new Date(query.from).toLocaleDateString(language)}{days > 1 && ` – ${new Date(query.to - 1).toLocaleDateString(language)}`}</span>
        <Button size="compact" aria-label={text('下一周期', 'Next period')} disabled={periodsBack === 0}
          onClick={() => setPeriodsBack(value => Math.max(0, value - 1))}><UiIcon name="chevronRight" /></Button>
      </div>}
    </div>
    {error ? <div className="settings-error" role="alert">{error}</div> : !report ? <div role="status">{text('正在读取…', 'Loading…')}</div> : <>
      <div className="model-usage-totals" data-subscription={isSubscription}>
        {!isSubscription && <div><small>{text('API 费用估算', 'Estimated API cost')}</small><strong><UsageCost totals={totals} /></strong></div>}
        <div><small>{text('输入 tokens', 'Input tokens')}</small><strong title={totals?.reportedCalls ? exact(totals.inputTokens) : undefined}>{totals?.reportedCalls ? formatUsageTokens(totals.inputTokens) : '—'}</strong></div>
        <div><small>{text('输出 tokens', 'Output tokens')}</small><strong title={totals?.reportedCalls ? exact(totals.outputTokens) : undefined}>{totals?.reportedCalls ? formatUsageTokens(totals.outputTokens) : '—'}</strong></div>
        <div><small>{text('调用次数', 'Calls')}</small><strong>{exact(report.totals.calls)}</strong></div>
        <div><small>{text('缓存命中率', 'Cache hit rate')}</small><strong>{cacheHitRate(report.totals) ?? '—'}</strong></div>
      </div>
      <details className="usage-method">
        <DisclosureSummary>{text('统计口径', 'How usage is counted')}</DisclosureSummary>
        <div className="usage-explainer">
          <p>{text('每次请求（含重试）分别计数，Token 仅包含已报告的用量', 'Each request counts, including retries. Token totals include reported usage only')}</p>
          {!isSubscription && <p>{text('按请求时的 API 单价估算，可能仅计入部分费用，不含订阅费和额外工具费，金额以服务商账单为准','Estimates use available API rates at request time and may be partial. Plan and extra tool fees are excluded. Refer to your provider for the final bill')}
            {display.currency === 'CNY' && text(` · 1 美元按 ${display.usdRate} 元换算`, ` · CNY uses a fixed rate of ${display.usdRate} per USD`)}</p>}
          <p>{text('缓存命中率取命中量与输入量的比值，仅计报告了缓存用量的请求', 'Cache hit rate is cached input divided by total input for requests reporting cache usage')}
            {report.totals.cacheReportedCalls > 0 && <span> · {exact(report.totals.cacheReadTokens)} {text('个命中 tokens','cached tokens')}</span>}</p>
          <p>{text('记录始于', 'Records since')} {new Date(report.coverageFrom).toLocaleString(language)}
            {query.granularity === 'day' && text(' · 点击某天可查看小时分布', ' · Select a day for hourly usage')}</p>
          {showTokens && query.groupBy && report.series && <p>{text('点击表中名称可隐藏或显示曲线，占比按全部已报告的 Token 计算', 'Select a name to toggle its line. Shares include all reported tokens')}
            {query.groupBy === 'requestedModel' && !query.connectionId && text(' · 同名请求模型跨连接合并', ' · Identical requested model IDs are combined across connections')}</p>}
        </div>
      </details>
      <div className="model-coverage">
        <span>{text('已报告用量', 'Reported')} {exact(report.totals.reportedCalls)} / {exact(report.totals.calls)}</span>
        {!isSubscription && <span>{text('完整计价', 'Fully priced')} {exact(report.totals.pricedCalls)}{connectionId ? ` / ${exact(report.totals.calls)}` : text(' 次 API 调用', ' API calls')}</span>}
      </div>

      {showTokens && query.groupBy && !report.series && <p role="status">{text('当前 Host 仅支持按 Token 类型显示用量', 'This Host supports the token-type breakdown only')}</p>}
      <UsageChart report={report} metric={isSubscription ? 'tokens' : metric} connections={connections} showCost={!isSubscription} onMetricChange={setMetric} onSelectDay={switchGranularity} />
      <UiSettingsContributions slot="settings.usage.panel" input={{ kind: 'settings.usage', query: report.query, report, locale: language, theme }} />
    </>}
  </div>;
}
