import { Button, NativeSelect, UiIcon } from '../../../ui-components';
import { useCallback, useEffect, useImperativeHandle, useMemo, useRef, useState, type Ref } from 'react';
import type { ConnectionSummary, UsageQuery, UsageReport, UsageBucket } from '@achbit/protocol';
import { queryModelUsage } from '../../../services/apiClient';
import { UiSettingsContributions, useDisplayTheme } from '../../../ui-plugins/UiPlugins';
import { requireServiceData, serviceErrorMessage, useModelLanguage } from './modelServiceSettings';
import { ModelSettingsHelp } from './ModelSettingsHelp';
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
  const backToPeriod = useCallback(() => {
    if (!day) return false;
    setDay(null);
    return true;
  }, [day]);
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
  const totals = report?.totals;
  return <div className="model-usage-view">
    <div className="model-heading"><h2>{text('用量统计', 'Usage')}</h2><button onClick={() => setRevision(n => n + 1)}>{text('刷新', 'Refresh')}</button></div>
    <div className="model-filters">
      <UsageFilters connections={connections} connection={connectionId} setConnection={id => { setConnectionId(id); setDay(null); }}
        group={groupBy} setGroup={setGroupBy} showGroups={showTokens} report={report} query={query} />
      {day ? <button className="model-push" onClick={backToPeriod}>{text('返回按日统计', 'Back to daily usage')} · {new Date(day.start).toLocaleDateString(language)}</button> : <NativeSelect className="model-push" aria-label={text('统计周期', 'Period')} value={days} onChange={e => { setDays(Number(e.target.value)); setPeriodsBack(0); }}>
        <option value={1}>{periodsBack ? text('单日', 'One day') : text('今日', 'Today')}</option>
        <option value={7}>{periodsBack ? text('7 天', '7 days') : text('近 7 天', 'Last 7 days')}</option>
        <option value={30}>{periodsBack ? text('30 天', '30 days') : text('近 30 天', 'Last 30 days')}</option>
      </NativeSelect>}
    </div>
    {!day && <div className="model-period-nav">
      <Button size="compact" aria-label={text('上一周期', 'Previous period')} disabled={report != null && query.from <= report.coverageFrom}
        onClick={() => setPeriodsBack(value => value + 1)}><UiIcon name="chevronLeft" /></Button>
      <span>{new Date(query.from).toLocaleDateString(language)}{days > 1 && ` – ${new Date(query.to - 1).toLocaleDateString(language)}`}</span>
      <Button size="compact" aria-label={text('下一周期', 'Next period')} disabled={periodsBack === 0}
        onClick={() => setPeriodsBack(value => Math.max(0, value - 1))}><UiIcon name="chevronRight" /></Button>
    </div>}
    {error ? <div className="settings-error" role="alert">{error}</div> : !report ? <div role="status">{text('正在读取…', 'Loading…')}</div> : <>
      <div className="model-usage-totals">
        {!isSubscription && <div><small>{text('API 费用估算', 'Estimated API cost')}<ModelSettingsHelp>{text('按调用时的官方价格及实际返回用量计算；不包含套餐订阅费或服务方额外工具费。缺失部分不计作零。', 'Calculated from reported usage and the official price snapshot for each call. Plan fees and provider tool charges are excluded. Missing data is not zero.')}</ModelSettingsHelp></small><strong><UsageCost totals={totals} /></strong></div>}
        <div><small>{text('输入 / 输出 tokens', 'Input / output tokens')}</small><strong title={totals?.reportedCalls ? `${totals.inputTokens.toLocaleString(language)} / ${totals.outputTokens.toLocaleString(language)}` : undefined}>{totals?.reportedCalls ? `${formatUsageTokens(totals.inputTokens)} / ${formatUsageTokens(totals.outputTokens)}` : '—'}</strong></div>
        <div><small>{text('调用', 'Calls')}</small><strong>{totals?.calls}</strong></div>
        <div><small>{text('缓存命中', 'Cache hit')}</small><strong>{cacheHitRate(report.totals) ?? '—'}</strong></div>
      </div>
      {showTokens && query.groupBy && !report.series && <p role="status">{text('当前 Host 仅支持按 Token 类型显示用量。', 'This Host supports the token-type breakdown only.')}</p>}
      <UsageChart report={report} metric={isSubscription ? 'tokens' : metric} connections={connections} showCost={!isSubscription} onMetricChange={setMetric} onSelectDay={setDay} />
      <UiSettingsContributions slot="settings.usage.panel" input={{ kind: 'settings.usage', query: report.query, report, locale: language, theme }} />
      <div className="model-coverage"><ModelSettingsHelp label={text('统计范围', 'Coverage')}>{text('已报告用量', 'Reported usage')}: {totals?.reportedCalls}/{totals?.calls} · {text('完整计价', 'Fully priced')}: {totals?.pricedCalls}/{totals?.calls}</ModelSettingsHelp></div>
    </>}
  </div>;
}
