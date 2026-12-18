import { t } from '../../../i18n';
import { useId, useMemo, useRef, useState, type MouseEvent } from 'react';
import type { ConnectionSummary, UsageBucket, UsageReport } from '@achbit/protocol';
import { Button, SegmentedControl } from '../../../ui-components';
import { useUsageNavigation } from './useUsageNavigation';
import { useModelLanguage } from './modelServiceSettings';
import { cacheHitRate, formatUsageTokens, usageTokenBreakdown } from './usageFormatting';
import { useMoneyFormatter } from './UsageCost';
import UsageChartTooltip, { type UsageAnchor } from './UsageChartTooltip';
import { UsageTrendChart } from './UsageTrendChart';

export type UsageMetric = 'tokens' | 'cost';

const tokenSeries = [
  { id: 'hit', labelKey: 'settings.usageChart.inputCacheHit' },
  { id: 'miss', labelKey: 'settings.usageChart.inputCacheMiss' },
  { id: 'unknown', labelKey: 'settings.usageChart.inputCacheStatusUnknown' },
  { id: 'output', labelKey: 'settings.usageChart.output' },
] as const;

export default function UsageChart({ report, connections, metric, showCost, onMetricChange, onSelectDay }: {
  report: UsageReport; metric: UsageMetric; showCost: boolean;
  connections?: ConnectionSummary[];
  onMetricChange(metric: UsageMetric): void; onSelectDay(bucket: UsageBucket): void;
}) {
  const { language } = useModelLanguage();
  const money = useMoneyFormatter();
  const exact = useMemo(() => new Intl.NumberFormat(language).format, [language]);
  const plot = useRef<HTMLDivElement>(null);
  const tooltipId = useId();
  const [hovered, setHovered] = useState<UsageAnchor | null>(null);
  const [focused, setFocused] = useState<UsageAnchor | null>(null);
  const point = useUsageNavigation(report, (index, bar) => {
    setHovered(null); setFocused({ index, bar });
  });
  const active = hovered ?? focused;
  const { buckets, coverageFrom, query } = report;
  const isTokens = metric === 'tokens', isDaily = query.granularity === 'day';
  const grouping = isTokens && report.series ? query.groupBy : undefined;
  const asOf = useMemo(() => Date.now(), [report]);
  const values = buckets.map(b => isTokens ? b.inputTokens + b.outputTokens : b.estimatedCost ?? 0);
  const highest = Math.max(0, ...values);
  const max = highest || 1;
  const peak = highest > 0 ? buckets[values.indexOf(highest)] : undefined;
  const breakdowns = buckets.map(usageTokenBreakdown);
  const series = tokenSeries.filter(s => s.id !== 'unknown' || breakdowns.some(b => b.unknown > 0));
  const selected = active && buckets[active.index];
  const unavailableReason = (bucket: UsageBucket) => bucket.end <= coverageFrom ? t(language, 'settings.usageChart.notYetRecorded')
    : bucket.start >= asOf && !bucket.calls ? t(language, 'settings.usageChart.upcoming') : undefined;
  const rowsFor = (bucket: UsageBucket, index: number) => series.flatMap(s => {
    const count = breakdowns[index][s.id];
    if (s.id === 'unknown' && !count) return [];
    const rate = s.id === 'hit' ? cacheHitRate(bucket) : null;
    return [{ ...s, label: t(language, s.labelKey), value: count === null ? '—' : `${exact(count)}${rate ? ` (${rate})` : ''}` }];
  });
  const hover = (index: number, event: MouseEvent<HTMLButtonElement>) => {
    if (hovered?.bar !== event.currentTarget) setHovered({ index, bar: event.currentTarget, pointerY: event.clientY });
  };

  return <>
    <div className="model-chart-heading">
      <SegmentedControl aria-label={t(language, 'settings.usageChart.usageMetric')}>
        <Button size="compact" aria-pressed={isTokens} onClick={() => onMetricChange('tokens')}>Tokens</Button>
        {showCost && <Button size="compact" aria-pressed={!isTokens} onClick={() => onMetricChange('cost')}>{t(language, 'settings.usageChart.cost')}</Button>}
      </SegmentedControl>
      {isTokens && !grouping && <div className="model-chart-legend">{series.map(s => <span key={s.id} data-series={s.id}><i className="model-chart-swatch" aria-hidden="true" />{t(language, s.labelKey)}</span>)}</div>}
      {peak && <span className="usage-peak">{t(language, 'settings.usageChart.totalPeak')} · {peak.label} <b>{isTokens ? exact(highest) + ' tokens' : money(highest)}</b></span>}
      {!peak && !report.totals.calls && <span className="usage-peak">{t(language, 'settings.usageChart.noCallsInThisPeriod')}</span>}
      {!peak && report.totals.calls > 0 && (isTokens ? !report.totals.reportedCalls : report.totals.estimatedCost === null) &&
        <span className="usage-peak">{isTokens ? t(language, 'settings.usageChart.usageWasNotReported') : t(language, 'settings.usageChart.noEstimates')}</span>}
    </div>
    {grouping ? <UsageTrendChart report={report} groupBy={grouping} connections={connections} asOf={asOf} onSelectDay={onSelectDay} />
      : <div className="model-chart-region">
      <div ref={plot} className="model-chart" role="group" aria-label={t(language, 'settings.usageChart.chartKeyboardHelp')}>
        <div className="model-chart-grid" aria-hidden="true"><span>{isTokens ? formatUsageTokens(max) : money(max)}</span><span>0</span></div>
        <div className="model-bars">
          {buckets.map((bucket, index) => {
          const unrecorded = unavailableReason(bucket);
          const valueLabel = unrecorded ?? (!isTokens ? money(bucket.estimatedCost)
            : bucket.calls > 0 && !bucket.reportedCalls ? t(language, 'settings.usageChart.usageNotReported')
            : `${exact(values[index])} tokens`);
          const description = isTokens && !unrecorded && bucket.reportedCalls > 0 ? rowsFor(bucket, index).map(r => `${r.label}: ${r.value}`).join(' · ') : undefined;
          return <button key={bucket.start} className={`model-bar${unrecorded ? ' model-bar--unrecorded' : ''}`} aria-label={`${bucket.label}: ${valueLabel}`}
            aria-description={description} aria-describedby={active?.index === index ? tooltipId : undefined}
            {...point(index)} onBlur={() => setFocused(null)}
            onMouseEnter={e => hover(index, e)} onMouseMove={e => hover(index, e)} onMouseLeave={() => setHovered(null)}
            onClick={e => { if (isDaily) onSelectDay(e.detail === 0 && hovered ? buckets[hovered.index] : bucket); else if (e.detail) hover(index, e); else setFocused({ index, bar: e.currentTarget }); }}>
            <span className="model-bar-fill" aria-hidden="true" style={{ height: `${values[index] / max * 100}%`, minHeight: values[index] > 0 ? 3 : 0 }}>
              {isTokens && series.map(s => {
                const count = breakdowns[index][s.id];
                return count !== null && count > 0 ? <span key={s.id} data-series={s.id} style={{ flexGrow: count }} /> : null;
              })}
            </span>
            <small>{buckets.length <= 7 || index % 5 === 0 || index === buckets.length - 1 ? bucket.label : ''}</small>
          </button>;
        })}</div>
      </div>
      {active && selected && <UsageChartTooltip anchor={active} plotRef={plot} id={tooltipId}>
        <strong>{isDaily ? new Date(selected.start).toLocaleDateString(language) : new Date(selected.start).toLocaleString(language)}</strong>
        {unavailableReason(selected) ? <span>{unavailableReason(selected)}</span> : <>
          <span>{exact(selected.calls)} {t(language, 'settings.usageChart.calls')} · {selected.calls > 0 && !selected.reportedCalls ? t(language, 'settings.usageChart.usageNotReported') : `${exact(selected.inputTokens + selected.outputTokens)} tokens`}</span>
          {isTokens && selected.reportedCalls > 0 && <dl className="model-chart-breakdown">{rowsFor(selected, active.index).map(r =>
            <div key={r.id} data-series={r.id}><dt><i className="model-chart-swatch" aria-hidden="true" />{r.label}</dt><dd>{r.value}</dd></div>
          )}</dl>}
          {!isTokens && showCost && <span>{money(selected.estimatedCost)}{query.connectionId && selected.estimatedCost !== null && selected.pricedCalls < selected.calls && ` · ${t(language, 'settings.usageChart.partiallyPriced')}`}</span>}
        </>}
      </UsageChartTooltip>}
    </div>}
  </>;
}
