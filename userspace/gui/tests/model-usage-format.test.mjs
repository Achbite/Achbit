// TCRs: .task-artifacts/T-024-Usage_UI-20261122/{compact-numbers,anchored-details}/TCR.md
import assert from 'node:assert/strict';
import test from 'node:test';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { installGuiFetch, loadGuiModules } from './gui-projection-contract.mjs';

const feature = '/src/components/settings-center/model-services';

test('usage charts keep compact axes and expose exact cache hit, miss and output counts', async t => {
  const [{ default: UsageChart }, { useSettingsStore }] = await loadGuiModules(t, [`${feature}/UsageChart.tsx`, '/src/state/settingsStore.ts']);
  const initial = useSettingsStore.getInitialState(), previous = initial.effectiveSettings;
  t.after(() => { initial.effectiveSettings = previous; });
  const bucket = { start: 0, end: 3600000, label: '09:00', calls: 3, reportedCalls: 2, pricedCalls: 3, cacheReportedCalls: 2,
    inputTokens: 33491327 + 654587, outputTokens: 189765, cacheReadTokens: 33491327, cacheReportedInputTokens: 33491327 + 654587, estimatedCost: 12.34 };
  const report = { buckets: [bucket], coverageFrom: 0, query: { granularity: 'hour' }, totals: bucket };
  const render = metric => renderToStaticMarkup(createElement(UsageChart, { report, metric, showCost: true, onSelectDay() {}, onMetricChange() {} }));
  for (const language of ['zh-CN', 'en-US']) {
    initial.effectiveSettings = { ...previous, 'workbench.language': language, 'gui.usageWidget.currency': 'USD' };
    const tokens = render('tokens');
    assert.match(tokens, /<span>34\.34M<\/span>/, 'token axis');
    assert.match(tokens, /aria-label="09:00: 34,335,679 tokens"/, 'exact bucket total');
    const labels = language === 'zh-CN' ? ['输入（命中缓存）', '输入（未命中缓存）', '输出'] : ['Input (cache hit)', 'Input (cache miss)', 'Output'];
    assert.ok(tokens.includes(`aria-description="${labels[0]}: 33,491,327 (98.1%) · ${labels[1]}: 654,587 · ${labels[2]}: 189,765"`));
    const cost = render('cost');
    assert.match(cost, /\$12\.34/);
    assert.doesNotMatch(cost, /34\.34M|33\.49M|189\.77K|34,335,679|33,491,327|189,765/);
  }
});

test('only paired input can be a cache miss; unknown input retains its share of the stack', async t => {
  const [{ usageTokenBreakdown }] = await loadGuiModules(t, [`${feature}/usageFormatting.ts`]);
  const mixed = { reportedCalls: 3, cacheReportedCalls: 2, inputTokens: 1_000, cacheReadTokens: 75, cacheReportedInputTokens: 150, outputTokens: 10 };
  assert.deepEqual(usageTokenBreakdown(mixed), { hit: 75, miss: 75, unknown: 850, output: 10 });
  const unpaired = { ...mixed, cacheReportedInputTokens: undefined };
  assert.deepEqual(usageTokenBreakdown(unpaired), { hit: 75, miss: null, unknown: 925, output: 10 });
  assert.deepEqual(usageTokenBreakdown({ ...unpaired, cacheReportedCalls: 0, cacheReadTokens: 0 }), { hit: null, miss: null, unknown: 1_000, output: 10 });
  assert.deepEqual(usageTokenBreakdown({ ...unpaired, cacheReportedCalls: 3, cacheReadTokens: 0 }), { hit: 0, miss: 1_000, unknown: 0, output: 10 });
});

test('model usage keeps small counts exact and promotes rounded totals across decimal units', async t => {
  const [{ formatUsageTokens }] = await loadGuiModules(t, [`${feature}/usageFormatting.ts`]);
  for (const [value, expected] of [[0, '0'], [999, '999'], [1_000, '1K'], [999_999, '1M'], [44_000_000, '44M'],
    [133_396_235, '133.4M'], [3_186_159, '3.19M'], [999_999_999, '1B'], [2_500_000_000, '2.5B']]) {
    assert.equal(formatUsageTokens(value), expected, `tokens: ${value}`);
  }
});

// TCR: .task-artifacts/T-052-Agent_CLI_Research-20261129/实施-TCR.md
test('grouped charts preserve complete model IDs, zeroes and gaps; hidden rows retain their share of all reported tokens', async t => {
  const [{ default: UsageChart }, { usageTrendRows, UsageTrendLegend }] = await loadGuiModules(t, [
    `${feature}/UsageChart.tsx`, `${feature}/UsageTrends.tsx`,
  ]);
  const count = (calls, reportedCalls, inputTokens, outputTokens) => ({
    calls, reportedCalls, inputTokens, outputTokens, cacheReportedCalls: 0, cacheReportedInputTokens: 0,
    cacheReadTokens: 0, pricedCalls: 0, estimatedCost: null,
  });
  const empty = count(0, 0, 0, 0), missing = count(1, 0, 0, 0), knownZero = count(1, 1, 0, 0);
  const a = 'gpt-6.2-astra', b = 'gpt-6-astra';
  const report = { coverageFrom: 1, query: { connectionId: 'test', groupBy: 'requestedModel', granularity: 'day' },
    buckets: [empty, knownZero, missing, count(3, 2, 70, 30)].map((value, i) => ({ ...value, start: i, end: i + 1, label: String(i) })),
    totals: count(5, 3, 70, 30),
    series: [
      { groupBy: 'requestedModel', key: a, totals: count(4, 2, 45, 15), buckets: [empty, knownZero, missing, count(2, 1, 45, 15)] },
      { groupBy: 'requestedModel', key: b, totals: count(1, 1, 25, 15), buckets: [empty, empty, empty, count(1, 1, 25, 15)] },
    ] };
  const rows = usageTrendRows(report, new Map(), 4);
  assert.deepEqual(rows.map(r => r.values), [[null, 0, null, 60], [null, 0, 0, 40]]);
  const withFuture = { ...report, buckets: [...report.buckets, { ...empty, start: 4, end: 5 }],
    series: report.series.map(s => ({ ...s, buckets: [...s.buckets, empty] })) };
  assert.deepEqual(usageTrendRows(withFuture, new Map(), 4).map(r => r.values.at(-1)), [null, null]);
  const markup = renderToStaticMarkup(createElement(UsageChart, { report, metric: 'tokens', showCost: true }));
  assert.ok(markup.includes('aria-description="gpt-6.2-astra: 60 (1/2) · gpt-6-astra: 40"'));
  assert.ok(markup.includes('aria-label="3: 100 tokens"'));
  const legend = renderToStaticMarkup(createElement(UsageTrendLegend, { rows, totals: report.totals, hidden: new Set([a]), groupBy: 'requestedModel' }));
  assert.match(legend, /aria-pressed="false" title="gpt-6\.2-astra"/);
  assert.match(legend, /aria-pressed="true" title="gpt-6-astra"/);
  assert.ok(legend.includes('60%') && legend.includes('40%'));
});

test('paged usage periods are adjacent local calendar windows across daylight saving time', async t => {
  const [{ periodQuery }] = await loadGuiModules(t, [`${feature}/usageFormatting.ts`]);
  const previous = process.env.TZ;
  process.env.TZ = 'America/New_York';
  t.after(() => { if (previous === undefined) delete process.env.TZ; else process.env.TZ = previous; });
  const now = new Date(2026, 2, 9, 14);
  const selected = periodQuery(7, 'team', now), earlier = periodQuery(7, 'team', now, 1);
  assert.equal(selected.connectionId, 'team');
  assert.equal(selected.to - selected.from, (7 * 24 - 1) * 3600000);
  assert.equal(earlier.to, selected.from);
  assert.equal(new Date(earlier.from).getHours(), 0);
  assert.equal(periodQuery(1, undefined, now, 1).granularity, 'hour');
});

test('usage queries fall back on rejection of groupBy only; successful and failed grouped requests issue one read', async t => {
  const [{ loadUsageViewReport }] = await loadGuiModules(t, [`${feature}/UsageView.tsx`]);
  const bodies = [], query = { from: 0, to: 2, timeZone: 'UTC', granularity: 'day', groupBy: 'requestedModel' };
  let reply;
  installGuiFetch(t, (_, init) => {
    const body = JSON.parse(init.body);
    bodies.push(body);
    return body.groupBy ? reply() : Response.json({ ok: true, data: { query: body } });
  });
  const fetchReport = legacy => loadUsageViewReport(query, new AbortController().signal, legacy);
  reply = () => new Response('Failed to deserialize the JSON body: unknown field `groupBy`', { status: 422 });
  assert.equal((await fetchReport(false)).query.groupBy, undefined);
  assert.deepEqual(bodies.map(r => r.groupBy), ['requestedModel', undefined]);
  bodies.length = 0;
  await fetchReport(true);
  assert.deepEqual(bodies.map(r => r.groupBy), [undefined]);
  bodies.length = 0;
  reply = () => Response.json({ ok: true, data: { query, series: [] } });
  assert.deepEqual((await fetchReport(false)).series, []);
  assert.equal(bodies.length, 1);
  bodies.length = 0;
  reply = () => new Response('invalid time zone', { status: 422 });
  await assert.rejects(fetchReport(false), /invalid time zone/);
  assert.equal(bodies.length, 1);
});

// TCR: .task-artifacts/T-052-Agent_CLI_Research-20261129/usage-focus-preview/implementation/TCR.md
test('the time guide uses the full plot height and clamps the first and last time slots', async t => {
  const [{ bucketAtPosition }] = await loadGuiModules(t, [`${feature}/UsageTrendChart.tsx`]);
  const box = { left: 40, right: 340, top: 10, bottom: 210, width: 300, height: 200 };
  for (const y of [10, 15, 111, 205, 210]) {
    assert.deepEqual([40, 49, 50, 284, 339, 340].map(x => bucketAtPosition(x, y, box, 30)), [0, 0, 1, 24, 29, 29]);
    assert.equal(bucketAtPosition(284, y, box, 24), 19);
  }
  for (const [x, y] of [[39, 99], [341, 99], [120, 9], [120, 211]]) assert.equal(bucketAtPosition(x, y, box, 30), null);
  assert.equal(bucketAtPosition(42, 42, box, 0), null);
});
test('per-row input and connection menu amounts preserve reported zero, partial cache and missing usage', async t => {
  const [{ UsageTrendLegend, usageTrendRows }, { connectionAmounts }] = await loadGuiModules(t, [
    `${feature}/UsageTrends.tsx`, `${feature}/UsageFilters.tsx`,
  ]);
  const totals = (inputTokens, outputTokens, reportedCalls) => ({ calls: 2, reportedCalls, inputTokens, outputTokens,
    cacheReportedCalls: reportedCalls ? 1 : 0, cacheReadTokens: 0, cacheReportedInputTokens: Math.min(200, inputTokens) });
  const a = totals(300, 7, 2), b = totals(0, 0, 0), zero = totals(0, 0, 2);
  const report = { totals: a, buckets: [], series: [['a', a], ['b', b], ['c', zero]].map(([key, item]) =>
    ({key, groupBy:'connection', totals:item, buckets:[]})), connections:[
      { ...a, connectionId:'a' }, { ...b, connectionId:'b' }, { ...zero, connectionId:'c' },
    ] };
  assert.deepEqual([...connectionAmounts(report)], [['',307],['a',307],['b',null],['c',0]]);
  const rows = usageTrendRows(report, new Map(), 0);
  const html = renderToStaticMarkup(createElement(UsageTrendLegend,{rows,totals:a,groupBy:'connection',hidden:new Set()}));
  const values = [...html.matchAll(/<td class="usage-input-cell".*?<\/td>/gs)].map(([cell]) =>
    [...cell.matchAll(/<(?:span class="usage-input-total"|dd)>([^<]+)</g)].map(([,v]) => v));
  assert.deepEqual(values, [['300','0','200','100'], ['—'], ['0','0','0']]);
  assert.doesNotMatch(html, /[¥￥$]|预估费用|Estimated cost/);
});
