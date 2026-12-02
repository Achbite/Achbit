import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent, type PointerEvent } from 'react';
import type { ConnectionSummary, UsageBucket, UsageReport, UsageSeries } from '@achbit/protocol';
import { Button } from '../../../ui-components';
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
  const { language, text } = useModelLanguage();
  const exact = useMemo(() => new Intl.NumberFormat(language).format, [language]);
  const day = useMemo(() => new Intl.DateTimeFormat(language, { timeZone: report.query.timeZone }), [language, report.query.timeZone]);
  const shortDay = useMemo(() => new Intl.DateTimeFormat(language, { month:'numeric', day:'numeric', timeZone:report.query.timeZone }), [language, report.query.timeZone]);
  const hour = useMemo(() => new Intl.DateTimeFormat(language, { hour:'2-digit', minute:'2-digit', hourCycle:'h23', timeZone:report.query.timeZone }), [language, report.query.timeZone]);
  const { buckets, totals, query } = report;
  const daily = query.granularity === 'day';
  const rows = useMemo(() => usageTrendRows(report, new Map(connections?.map(c => [c.id, c.name])), asOf), [report, connections, asOf]);
  const max = useMemo(() => rows.reduce((highest, row) => Math.max(highest, ...row.values.map(v => v ?? 0)), 1), [rows]);
  const [hidden, setHidden] = useState(new Set<string>());
  const visible = useMemo(() => rows.filter(row => !hidden.has(row.key)), [rows, hidden]);
  const [hovered, setHovered] = useState<number | null>(null);
  const [focused, setFocused] = useState<number | null>(null);
  const [pinned, setPinned] = useState<number | null>(null);
  const area = useRef<HTMLDivElement>(null), plot = useRef<HTMLDivElement>(null);
  const buttons = useRef<(HTMLButtonElement | null)[]>([]);
  const press = useRef<{id: number; x: number; y: number; axis?: 'x' | 'y'} | null>(null);
  const detailId = useId();
  const active = hovered ?? focused ?? pinned;
  const index = active !== null && buckets[active] ? active : null;
  const bucket = index === null ? null : buckets[index];
  const selected = bucket ?? totals;
  const tokens = reportedTokens(selected);
  const displayedRows = index === null ? rows : rows.map(row => ({ ...row, totals: row.buckets[index] }));
  const availability = (b: UsageBucket) => b.end <= report.coverageFrom ? text('未开始记录', 'Not yet recorded')
    : b.start >= asOf && !b.calls ? text('尚未发生', 'Upcoming') : '';
  const unavailable = bucket && availability(bucket);
  const missing = text('用量未报告', 'Usage not reported');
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
      setFocused(null); setPinned(null); setHovered(locate(e)); return;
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
  function navigate(e: KeyboardEvent<HTMLButtonElement>, i: number) {
    if (e.key === 'Escape') { e.preventDefault(); reset(); e.currentTarget.blur(); return; }
    const next = { ArrowLeft: Math.max(0, i - 1), ArrowRight: Math.min(buckets.length - 1, i + 1), Home: 0, End: buckets.length - 1 }[e.key];
    if (next === undefined) return;
    e.preventDefault(); buttons.current[next]?.focus({preventScroll:true});
    setFocused(next); setHovered(null); setPinned(null);
  }
  return <div className="focus-plot" ref={area}>
    <div className="model-chart-region focus-graph" onPointerMove={move} onPointerLeave={() => setHovered(null)}
      onPointerDown={begin} onPointerUp={end} onPointerCancel={() => { press.current = null; setHovered(null); }}>
      <div className="model-chart" role="group" aria-label={text('Token 用量趋势，方向键切换时间点', 'Token usage trend. Use the arrow keys to change the time point.')}>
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
              ref={el => { buttons.current[i] = el; }} style={{ left: `${(i + .5) * 100 / buckets.length}%`, top: `${mark == null ? 100 : 100 - 100 * mark / max}%` }}
              aria-controls={detailId} aria-description={description}
              aria-label={`${b.label}: ${status || (count === null ? missing : exact(count) + ' tokens')}`}
              onFocus={e => { if (e.currentTarget.matches(':focus-visible')) { setFocused(i); setHovered(null); setPinned(null); } }}
              onBlur={() => setFocused(null)} onKeyDown={e => navigate(e, i)}
              onClick={e => { if (e.detail === 0 && daily) onSelectDay(b); }} />;
          })}
        </div>
      </div>
    </div>
    <section id={detailId} className="focus-details" aria-label={text('Token 消耗详情', 'Token usage details')} data-scope={bucket ? 'point' : 'range'}>
      <div className="focus-caption"><div>
        <strong>{bucket ? daily ? text('当日明细','Daily details') : text('小时明细','Hourly details') : text('周期总览','Period overview')}</strong>
        <span className="focus-date" data-keyboard={focused !== null && hovered === null || undefined}>{date}</span>
      </div><div className="focus-values"><b>{unavailable || (tokens === null ? missing : exact(tokens) + ' tokens')}</b>
        {!unavailable && <span>{exact(selected.calls)} {text('次调用','calls')}</span>}</div></div>
      {unavailable ? <p className="unavailable-note">{unavailable}</p>
        : <UsageTrendLegend rows={displayedRows} totals={selected} hidden={hidden} toggle={toggle} groupBy={groupBy} />}
      {daily && pinned !== null && <div className="focus-hour-action"><Button size="compact" onClick={() => onSelectDay(buckets[pinned])}>
        {text('查看小时','View hours')}</Button></div>}
    </section>
  </div>;
}
