import { t } from '../../../i18n';
import { useEffect, useId, useMemo, useRef, useState, type PointerEvent } from 'react';
import type { ConnectionSummary, UsageBucket, UsageReport, UsageSeries } from '@achbit/protocol';
import { Button } from '../../../ui-components';
import { useUsageNavigation } from './useUsageNavigation';
import { useModelLanguage } from './modelServiceSettings';
import { formatUsageTokens } from './usageFormatting';
import { reportedTokens, usageTrendRows, UsageTrendLegend, UsageTrendLines } from './UsageTrends';

export function bucketAtPosition(x: number, y: number, box: DOMRectReadOnly, count: number) {
  if (!count || box.width <= 0 || box.height <= 0 ||
    x < box.left || x > box.right || y < box.top || y > box.bottom) return null;
  return Math.min(count - 1, Math.floor((x - box.left) * count / box.width));
}

export function UsageTrendChart({ report, groupBy, connections, asOf, onSelectDay }: {
  report: UsageReport; groupBy: UsageSeries['groupBy']; connections?: ConnectionSummary[]; asOf: number;
  onSelectDay(bucket: UsageBucket): void;
}) {
  const { language } = useModelLanguage();
  const exact = useMemo(() => new Intl.NumberFormat(language).format, [language]);
  const day = useMemo(() => new Intl.DateTimeFormat(language, { timeZone: report.query.timeZone }), [language, report.query.timeZone]);
  const shortDay = useMemo(() => new Intl.DateTimeFormat(language, { month:'numeric', day:'numeric', timeZone:report.query.timeZone }), [language, report.query.timeZone]);
  const hour = useMemo(() => new Intl.DateTimeFormat(language, { hour:'2-digit', minute:'2-digit', hourCycle:'h23', timeZone:report.query.timeZone }), [language, report.query.timeZone]);
  const { buckets, totals, query } = report;
  const daily = query.granularity === 'day';
  const rows = useMemo(() => usageTrendRows(report, new Map(connections?.map(c => [c.id, c.name])), asOf), [report, connections, asOf]);
  const max = useMemo(() => Math.max(1, ...buckets.map(bucket => reportedTokens(bucket) ?? 0)), [buckets]);
  const [hidden, setHidden] = useState(new Set<string>());
  const visible = useMemo(() => rows.filter(row => !hidden.has(row.key)), [rows, hidden]);
  const [hovered, setHovered] = useState<number | null>(null);
  const [focused, setFocused] = useState<number | null>(null);
  const [pinned, setPinned] = useState<number | null>(null);
  const area = useRef<HTMLDivElement>(null), plot = useRef<HTMLDivElement>(null);
  const point = useUsageNavigation(report, i => {
    setFocused(i); setHovered(null); setPinned(null);
  });
  const press = useRef<{id: number; x: number; y: number; axis?: 'x' | 'y'} | null>(null);
  const detailId = useId();
  const active = hovered ?? focused ?? pinned;
  const index = active !== null && buckets[active] ? active : null;
  const bucket = index === null ? null : buckets[index];
  const selected = bucket ?? totals;
  const tokens = reportedTokens(selected);
  const displayedRows = index === null ? rows : rows.map(row => ({ ...row, totals: row.buckets[index] }));
  const availability = (b: UsageBucket) => b.end <= report.coverageFrom ? t(language, 'settings.usageTrendChart.notYetRecorded')
    : b.start >= asOf && !b.calls ? t(language, 'settings.usageTrendChart.upcoming') : '';
  const unavailable = bucket && availability(bucket);
  const missing = t(language, 'settings.usageTrendChart.usageNotReported');
  const date = bucket
    ? daily ? day.format(bucket.start) : `${shortDay.format(bucket.start)} ${hour.format(bucket.start)}–${hour.format(bucket.end)}`
    : daily ? `${shortDay.format(buckets[0]?.start ?? query.from)} – ${shortDay.format((buckets.at(-1)?.end ?? query.to) - 1)}` : day.format(buckets[0]?.start ?? query.from);
  function reset() { setHovered(null); setFocused(null); setPinned(null); }
  function toggle(key: string) {
    reset();
    setHidden(current => { const next = new Set(current); if (next.has(key)) next.delete(key); else next.add(key); return next; });
  }
  useEffect(() => {
    if (pinned === null) return;
    const outside = (e: globalThis.PointerEvent) => { if (!area.current?.contains(e.target as Node)) setPinned(null); };
    document.addEventListener('pointerdown', outside);
    return () => document.removeEventListener('pointerdown', outside);
  }, [pinned]);
  function locate(e: PointerEvent) {
    return plot.current ? bucketAtPosition(e.clientX, e.clientY, plot.current.getBoundingClientRect(), buckets.length) : null;
  }
  function move(e: PointerEvent) {
    if (e.pointerType !== 'touch') {
      setPinned(null); setHovered(locate(e)); return;
    }
    const start = press.current;
    if (start?.id !== e.pointerId) return;
    const dx = Math.abs(e.clientX - start.x), dy = Math.abs(e.clientY - start.y);
    if (!start.axis && Math.max(dx, dy) > 7) start.axis = dx > dy ? 'x' : 'y';
    if (start.axis === 'x') { setHovered(null); setPinned(locate(e)); }
  }
  function begin(e: PointerEvent) {
    if (e.button !== 0 || !e.isPrimary || locate(e) === null) return;
    press.current = {id:e.pointerId, x:e.clientX, y:e.clientY}; setFocused(null);
  }
  function end(e: PointerEvent) {
    const start = press.current;
    if (start?.id !== e.pointerId) return;
    press.current = null;
    if (start.axis || Math.hypot(e.clientX - start.x, e.clientY - start.y) > 10) return;
    const i = locate(e);
    if (i === null) return;
    if (daily && (e.pointerType === 'mouse' || pinned === i)) { reset(); onSelectDay(buckets[i]); }
    else if (e.pointerType !== 'mouse') { setHovered(null); setFocused(null); setPinned(i); }
  }
  return <div className="focus-plot" ref={area}>
    <div className="model-chart-region focus-graph" onPointerMove={move} onPointerLeave={() => setHovered(null)}
      onPointerDown={begin} onPointerUp={end} onPointerCancel={() => { press.current = null; setHovered(null); }}>
      <div className="model-chart" role="group" aria-label={t(language, 'settings.usageTrendChart.trendKeyboardHelp')}>
        <div className="model-chart-grid" aria-hidden="true"><span>{formatUsageTokens(max)}</span><span>0</span></div>
        <div className="model-bars model-bars--trend" ref={plot}>
          {index !== null && <div className="usage-time-guide" aria-hidden="true" style={{left: `${(index + .5) * 100 / buckets.length}%`}} />}
          <UsageTrendLines rows={visible} max={max} activeIndex={index} keyboardFocus={focused !== null && hovered === null} />
          {buckets.map((b, i) => <span className="model-bar tick-slot" key={b.start} aria-hidden="true">
            {(buckets.length <= 7 || i % 5 === 0 || i === buckets.length - 1) && <small>{b.label}</small>}
          </span>)}
          {buckets.map((b, i) => {
            const mark = visible.find(row => row.values[i] != null)?.values[i];
            const count = reportedTokens(b);
            const status = availability(b);
            const description = status ? undefined : visible.map(row => {
              const value = row.values[i], entry = row.buckets[i];
              const coverage = entry.calls > entry.reportedCalls ? ` (${entry.reportedCalls}/${entry.calls})` : '';
              return `${row.name}: ${value === null ? missing : exact(value) + coverage}`;
            }).join(' · ');
            return <button key={b.start} type="button" className="focus-day" data-has-mark={mark != null || undefined}
              {...point(i)} style={{ left: `${(i + .5) * 100 / buckets.length}%`, top: `${mark == null ? 100 : 100 - 100 * mark / max}%` }}
              aria-controls={detailId} aria-description={description}
              aria-label={`${b.label}: ${status || (count === null ? missing : exact(count) + ' tokens')}`}
              onBlur={() => setFocused(null)}
              onClick={e => { if (e.detail === 0 && daily) onSelectDay(buckets[hovered ?? i]); }} />;
          })}
        </div>
      </div>
    </div>
    <section id={detailId} className="focus-details" aria-label={t(language, 'settings.usageTrendChart.tokenUsageDetails')} data-scope={bucket ? 'point' : 'range'}>
      <div className="focus-caption"><div>
        <strong>{bucket ? daily ? t(language, 'settings.usageTrendChart.dailyDetails') : t(language, 'settings.usageTrendChart.hourlyDetails') : t(language, 'settings.usageTrendChart.periodOverview')}</strong>
        <span className="focus-date" data-keyboard={focused !== null && hovered === null || undefined}>{date}</span>
      </div><div className="focus-values"><b>{unavailable || (tokens === null ? missing : exact(tokens) + ' tokens')}</b>
        {!unavailable && <span>{exact(selected.calls)} {t(language, 'settings.usageTrendChart.calls')}</span>}</div></div>
      {unavailable ? <p className="unavailable-note">{unavailable}</p>
        : <UsageTrendLegend rows={displayedRows} totals={selected} hidden={hidden} toggle={toggle} groupBy={groupBy} />}
      {daily && pinned !== null && <div className="focus-hour-action"><Button size="compact" onClick={() => onSelectDay(buckets[pinned])}>
        {t(language, 'settings.usageTrendChart.viewHours')}</Button></div>}
    </section>
  </div>;
}
