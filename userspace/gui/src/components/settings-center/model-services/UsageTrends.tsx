import { t } from '../../../i18n';
import { useId, type CSSProperties } from 'react';
import { usageTokenBreakdown } from './usageFormatting';
import type { UsageReport, UsageSeries, UsageTotals } from '@achbit/protocol';
import { Button } from '../../../ui-components';
import { useModelLanguage } from './modelServiceSettings';

// The legend and chart use the same marker shapes and stroke patterns.
const colors = ['var(--ac-usage-cache)', 'var(--ac-usage-output)', 'var(--ac-usage-other-input)', 'var(--ac-accent)'];
const markers = ['M-2 0a2 2 0 1 0 4 0a2 2 0 1 0 -4 0', 'M0 -2L2 0 0 2 -2 0Z', 'M-2 -2h4v4h-4Z', 'M0 -2L2 2h-4Z'];
const dashes = [undefined, '6 3', '2 3', '8 3 2 3'];

export function reportedTokens(totals: UsageTotals) {
  return totals.calls > 0 && !totals.reportedCalls ? null : totals.inputTokens + totals.outputTokens;
}

export function usageTrendRows(report: UsageReport, names: Map<string, string>, asOf: number) {
  return (report.series ?? []).map((series, index) => ({
    ...series,
    name: series.groupBy === 'connection' ? names.get(series.key) ?? series.key : series.key,
    color: colors[index % colors.length],
    markerIndex: index % markers.length,
    dash: dashes[(index + Math.floor(index / colors.length)) % dashes.length],
    values: series.buckets.map((bucket, i) => {
      const period = report.buckets[i];
      return period.end <= report.coverageFrom || (period.start >= asOf && !period.calls) ? null : reportedTokens(bucket);
    }),
  }));
}

type TrendRow = ReturnType<typeof usageTrendRows>[number];

export function UsageTrendLines({ rows, max, activeIndex, keyboardFocus }: {
  rows: TrendRow[]; max: number; activeIndex: number | null; keyboardFocus: boolean;
}) {
  const id = useId();
  return <svg className="model-trend-lines" aria-hidden="true">
    {rows.map(row => {
      const points = row.values.map((value, i) => value === null ? null : {
        x: (i + 0.5) * 100 / row.values.length, y: 100 - 100 * value / max,
      });
      const line = points.map((point, i) => point && `${points[i - 1] ? 'L' : 'M'}${point.x} ${point.y}`).join(' ');
      const markerId = `${id}-marker-${row.markerIndex}`;
      return <g key={row.key} fill={row.color}>
        <svg width="100%" height="100%" viewBox="0 0 100 100" preserveAspectRatio="none" overflow="visible">
          <path d={line} stroke={row.color} fill="none" strokeLinecap="round" strokeWidth="2" strokeDasharray={row.dash} vectorEffect="non-scaling-stroke" />
        </svg>
        {points.map((point, i) => point && <use key={i} href={`#${markerId}`}
          className={i === activeIndex ? (keyboardFocus ? 'point-inspected point-keyboard' : 'point-inspected') : undefined}
          style={i === activeIndex ? { '--point-series': row.color } as CSSProperties : undefined} x={`${point.x}%`} y={`${point.y}%`} />)}
      </g>;
    })}
    <defs>{markers.map((marker, i) => <path key={marker} id={`${id}-marker-${i}`} d={marker} />)}</defs>
  </svg>;
}

export function UsageTrendLegend({ rows, totals, hidden, toggle, groupBy }: {
  rows: TrendRow[]; totals: UsageTotals; hidden: Set<string>; toggle(key: string): void; groupBy: UsageSeries['groupBy'];
}) {
  const { language } = useModelLanguage();
  if (!rows.length) return <p className="model-empty">{t(language, 'settings.usageTrends.noCalls')}</p>;
  const total = reportedTokens(totals);
  const format = (value: number | null) => value === null ? '—' : value.toLocaleString(language);
  const percent = new Intl.NumberFormat(language, { style: 'percent', maximumFractionDigits: 1 });
  return <div className="model-trend-table"><table>
    <thead><tr><th scope="col">{groupBy === 'requestedModel' ? t(language, 'settings.usageTrends.requestedModel') : t(language, 'settings.usageTrends.connection')}</th>
      <th scope="col">{t(language, 'settings.usageTrends.input')}</th><th scope="col">{t(language, 'settings.usageTrends.output')}</th>
      <th scope="col">{t(language, 'settings.usageTrends.share')}</th><th scope="col">{t(language, 'settings.usageTrends.reportedCalls')}</th></tr></thead>
    <tbody>{rows.map(row => {
      const tokens = reportedTokens(row.totals);
      const cache = usageTokenBreakdown(row.totals);
      return <tr key={row.key}><th scope="row"><Button size="compact" aria-pressed={!hidden.has(row.key)}
        title={row.key} onClick={() => toggle(row.key)}>
        <svg width="22" height="10" aria-hidden="true"><path d="M1 5H21" stroke={row.color} strokeWidth="2.5" strokeDasharray={row.dash} />
          <path d={markers[row.markerIndex]} fill={row.color} transform="translate(11 5)" /></svg>
        <span className="trend-name">{row.name}</span></Button></th>
        <td className="usage-input-cell" data-label={t(language, 'settings.usageTrends.input')}>
          <span className="usage-input-total">{tokens === null ? '—' : format(row.totals.inputTokens)}</span>
          {tokens !== null && <dl className="usage-input-cache" aria-label={t(language, 'settings.usageTrends.cacheBreakdown')}>
            <dt>{t(language, 'settings.usageTrends.cacheHit')}</dt><dd>{format(cache.hit)}</dd>
            <dt>{t(language, 'settings.usageTrends.miss')}</dt><dd>{format(cache.miss)}</dd>
            {cache.unknown > 0 && <><dt>{t(language, 'settings.usageTrends.unknown')}</dt><dd>{format(cache.unknown)}</dd></>}
          </dl>}
        </td>
        <td data-label={t(language, 'settings.usageTrends.output')}>{tokens === null ? '—' : row.totals.outputTokens.toLocaleString(language)}</td>
        <td data-label={t(language, 'settings.usageTrends.share')}>{tokens !== null && total ? percent.format(tokens / total) : '—'}</td>
        <td data-label={t(language, 'settings.usageTrends.reportedCalls')}>{row.totals.reportedCalls.toLocaleString(language)} / {row.totals.calls.toLocaleString(language)}</td>
      </tr>;
    })}</tbody>
  </table></div>;
}
