import assert from 'node:assert/strict';
import test from 'node:test';
import { loadGuiModule } from '../gui-projection-contract.mjs';

test('usage revision advances with every provider response inside a run', async (t) => {
  const { usageRevision } = await loadGuiModule(t, '/src/ui-plugins/UsageWidget.tsx');
  assert.equal(usageRevision(undefined), 0);
  assert.equal(usageRevision([]), 0);
  const round = { providerCallCount: 1, inputTokens: 900, outputTokens: 120 };
  const first = usageRevision([round]);
  assert.equal(first, 1021);
  assert.notEqual(usageRevision([{ ...round, outputTokens: 260 }]), first, 'a later response in the same run changes the revision');
  assert.notEqual(usageRevision([{ ...round, providerCallCount: 2 }]), first, 'a completion without usage still changes the revision');
});

test('usage disclosure fits beside the composer or temporarily docks above it', async t => {
  const { usageWidgetLayout } = await loadGuiModule(t, '/src/ui-plugins/UsageWidget.tsx');
  const pane = { height: 839, right: 728 };
  const tight = usageWidgetLayout(pane, { right: 724, height: 156 });
  assert.equal(tight.compact, true);
  assert.ok(tight.height <= 839 - 156);
  assert.equal(usageWidgetLayout(pane, { right: 724, height: 321 }).height, tight.height - 165);
  const composer = { right: 724, top: 683, height: 156 };
  const floating = usageWidgetLayout(pane, composer, { top: 637, height: 46 });
  assert.equal(floating.height, tight.height - 46, 'keep the usage handle above the floating jump button');
  assert.equal(usageWidgetLayout(pane, composer, { top: 595, height: 46 }).height, floating.height - 42,
    'a pet can lift the dock without changing its height');
  assert.equal(usageWidgetLayout(pane, composer, { top: 688, height: 46 }).height, tight.height,
    'accessories already inside the editor need no extra clearance');
  const roomy = usageWidgetLayout(pane, { right: 460, height: 156 });
  assert.equal(roomy.compact, false);
  assert.equal(roomy.height, pane.height);
  assert.ok(roomy.summaryWidth >= 182 && roomy.summaryWidth + 16 < pane.right - 460);
  assert.equal(usageWidgetLayout(pane, { right: 724, height: 0 }).compact, false);
  assert.equal(usageWidgetLayout(pane).height, pane.height);
  assert.equal(usageWidgetLayout({ height: 240, right: 410 }, { right: 404, height: 300 }).height, 0);
});

async function createUsageWidgetHarness(t, savedPositions = new Map()) {
  const { default: plugin } = await import('../../src/ui-plugins/builtinUsage.mjs');
  const { usageWidgetLabels } = await loadGuiModule(t, '/src/ui-plugins/usageWidgetLabels.ts');
  class Element {
    children = []; dataset = {}; hidden = false; attrs = {}; clientWidth = 800; clientHeight = 600;
    listeners = new Map(); captures = new Set();
    style = { setProperty() {} };
    append(...children) { for (const child of children) { child.remove(); child.parentElement = this; this.children.push(child); } }
    replaceChildren() { for (const child of this.children) child.parentElement = null; this.children = []; }
    setAttribute(key, value) { this.attrs[key] = value; }
    addEventListener(type, listener) { this.listeners.set(type, listener); }
    closest(selector) { return selector === '[data-usage-drag]' && 'usageDrag' in this.dataset ? this : this.parentElement?.closest(selector); }
    setPointerCapture(id) { this.captures.add(id); }
    hasPointerCapture(id) { return this.captures.has(id); }
    releasePointerCapture(id) { this.captures.delete(id); }
    contains(target) { return this === target || this.children.some(child => child.contains(target)); }
    querySelectorAll(selector) {
      const classes = selector.split(',').map(value => value.slice(1));
      return this.children.flatMap(child => [...(classes.includes(child.className) ? [child] : []), ...child.querySelectorAll(selector)]);
    }
    getBoundingClientRect() {
      const collapsed = this.children.some(child => child.className === 'ac-usage__handle');
      return { left: parseFloat(this.style.left) || 0, top: parseFloat(this.style.top) || 0, width: collapsed ? 18 : 200, height: collapsed ? 28 : 80 };
    }
    remove() { if (this.parentElement) this.parentElement.children = this.parentElement.children.filter(child => child !== this); this.parentElement = null; }
  }
  const listeners = new Map();
  let view, disposed = false;
  const old = { document: globalThis.document, window: globalThis.window, ResizeObserver: globalThis.ResizeObserver };
  globalThis.document = {
    createElement: () => new Element(),
    addEventListener(type, listener, capture = false) { listeners.set(type, { listener, capture }); },
    removeEventListener(type, listener, capture = false) {
      assert.deepEqual(listeners.get(type), { listener, capture }); listeners.delete(type);
    },
  };
  globalThis.window = { addEventListener() {}, removeEventListener() {},
    localStorage: { getItem: key => savedPositions.get(key) ?? null, setItem: (key, value) => savedPositions.set(key, value) } };
  globalThis.ResizeObserver = class { observe() {} disconnect() {} };
  t.after(() => {
    try { if (view && !disposed) view.dispose(); }
    finally { for (const [key, value] of Object.entries(old)) { if (value === undefined) delete globalThis[key]; else globalThis[key] = value; } }
  });
  let renderer;
  plugin.apply({ addStyle() {}, register(slot, render) { assert.equal(slot, 'usage.widget'); renderer = render; } });
  const container = new Element();
  return {
    Element, listeners, container, usageWidgetLabels,
    mount(input, scope) { view = renderer(container, input, scope); return view; },
    dispose() { view.dispose(); disposed = true; },
  };
}

test('usage widget preserves outside dismissal and docks collapsed dragging to the nearest edge', async (t) => {
  const { Element, listeners, container, usageWidgetLabels, mount, dispose } = await createUsageWidgetHarness(t);
  const changes = [];
  let view;
  let input = { visibility: 'summary', expanded: true, locale: 'zh-CN', revision: 0, modelId: 'codex',
    labels: usageWidgetLabels('zh-CN'), costDisplay: { currency: 'USD', usdRate: 1 },
    connection: { id: 'connection:quota', name: 'Codex', billingMode: 'subscription', credentialKind: 'oauth' } };
  let reads = 0;
  const actions = {
    setExpanded(value) { changes.push(value); input = { ...input, expanded: value }; view.update(input); },
    setUsageVisibility() { assert.fail('outside dismissal must not hide the summary or change its preference'); },
  };
  view = mount(input, { signal: new AbortController().signal,
    quota: { async read() { reads++; return { windows: [{ label: 'Codex', usedPercent: 21, windowDurationSeconds: 300 }] }; } },
    actions,
  });
  await Promise.resolve();
  const root = container.children[0];
  const pointer = target => listeners.get('pointerdown').listener({ target });
  assert.equal(listeners.get('pointerdown').capture, true, 'dismissal also observes outside controls that stop bubbling');
  assert.equal(root.querySelectorAll('.ac-usage__details').length, 1);
  let detail = root.querySelectorAll('.ac-usage__details')[0];
  pointer(detail);
  assert.deepEqual(changes, [], 'inside details are not an outside click');
  assert.equal(detail.children.some(child => child.textContent === '刷新'), false, 'the details no longer offer a manual refresh');
  input = { ...input, locale: 'en-US', labels: usageWidgetLabels('en-US') }; view.update(input);
  assert.ok(root.querySelectorAll('.ac-usage__details')[0].children.some(child => child.textContent === usageWidgetLabels('en-US').remaining));
  assert.equal(root.querySelectorAll('.ac-usage__details')[0].children.some(child => child.textContent === usageWidgetLabels('zh-CN').remaining), false);
  assert.equal(reads, 1, 'language changes redraw without another quota request');
  input = { ...input, revision: 1 }; view.update(input);
  assert.equal(reads, 2, 'every provider response refreshes usage without a manual action');
  await Promise.resolve();
  pointer(new Element());
  assert.deepEqual(changes, [false]);
  assert.equal(root.querySelectorAll('.ac-usage__details').length, 0);
  assert.equal(root.querySelectorAll('.ac-usage__summary').length, 1, 'outside click restores the summary card');
  pointer(new Element());
  assert.deepEqual(changes, [false], 'collapsed details do not emit repeated updates');
  root.querySelectorAll('.ac-usage__body')[0].onclick();
  assert.equal(reads, 3, 'reopening the details fetches current usage');
  assert.equal(root.querySelectorAll('.ac-usage__details').length, 1, 'the card can be reopened');
  root.oncontextmenu({ preventDefault() {} });
  assert.equal(root.querySelectorAll('.ac-usage__menu').length, 1);
  pointer(new Element());
  assert.equal(root.querySelectorAll('.ac-usage__menu').length, 0);
  assert.equal(root.querySelectorAll('.ac-usage__details').length, 0, 'closing an outside menu does not expose stale expanded details');
  root.querySelectorAll('.ac-usage__body')[0].onclick();
  listeners.get('keydown').listener({ key: 'Escape' });
  assert.equal(root.querySelectorAll('.ac-usage__details').length, 0);

  const visibilityChanges = [];
  actions.setUsageVisibility = visibility => {
    visibilityChanges.push(visibility); input = { ...input, visibility }; view.update(input);
  };
  input = { ...input, visibility: 'collapsed' }; view.update(input);
  let handle = root.querySelectorAll('.ac-usage__handle')[0];
  const before = root.getBoundingClientRect();
  const down = (x, y) => root.listeners.get('pointerdown')({ target: handle, button: 0, isPrimary: true, pointerId: 1, clientX: x, clientY: y });
  down(before.left + 9, before.top + 14);
  listeners.get('pointermove').listener({ pointerId: 1, clientX: before.left - 591, clientY: before.top - 86, preventDefault() {} });
  assert.equal(parseFloat(root.style.left), before.left - 600, 'collapsed handle follows the pointer before release');
  listeners.get('pointerup').listener({ pointerId: 1 });
  assert.equal(parseFloat(root.style.left), 0, 'release near the left edge docks left');
  assert.equal(parseFloat(root.style.top), before.top - 100, 'collapsed handle moves vertically');
  assert.equal(handle.textContent, '›', 'left-docked handle points into the panel');
  assert.equal(root.captures.size, 0, 'ending a drag releases pointer capture');
  let blocked = false;
  root.listeners.get('click')({ detail: 1, preventDefault() { blocked = true; }, stopPropagation() {} });
  if (!blocked) handle.onclick();
  assert.equal(blocked, true, 'drag completion must not expand the handle');
  assert.deepEqual(visibilityChanges, []);

  const moved = root.getBoundingClientRect();
  down(moved.left + 9, moved.top + 14);
  blocked = false;
  root.listeners.get('click')({ detail: 1, preventDefault() { blocked = true; }, stopPropagation() {} });
  if (!blocked) handle.onclick();
  assert.deepEqual(visibilityChanges, ['summary'], 'a subsequent ordinary click still expands');
  assert.equal(parseFloat(root.style.left), 8, 'left-docked form expands inside the panel');
  input = { ...input, visibility: 'collapsed' }; view.update(input);
  handle = root.querySelectorAll('.ac-usage__handle')[0];
  assert.equal(parseFloat(root.style.left), 0, 'collapsing keeps the chosen edge');
  root.listeners.get('keydown')({ target: handle, key: 'ArrowRight', preventDefault() {} });
  assert.equal(parseFloat(root.style.left), 782, 'keyboard movement can select the right edge');
  root.listeners.get('keydown')({ target: handle, key: 'ArrowUp', preventDefault() {} });
  assert.equal(parseFloat(root.style.top), moved.top - 10, 'keyboard vertical movement keeps the edge');
  const right = root.getBoundingClientRect();
  down(right.left + 9, right.top + 14);
  listeners.get('pointermove').listener({ pointerId: 1, clientX: right.left - 191, clientY: right.top + 54, preventDefault() {} });
  listeners.get('pointerup').listener({ pointerId: 1 });
  assert.equal(parseFloat(root.style.left), 782, 'release near the right edge docks right');
  assert.equal(parseFloat(root.style.top), right.top + 40, 'docking preserves the chosen height');
  assert.equal(handle.textContent, '‹', 'right-docked handle points into the panel');
  down(0, 0);
  listeners.get('pointermove').listener({ pointerId: 1, clientX: -2000, clientY: -2000, preventDefault() {} });
  listeners.get('pointercancel').listener({ pointerId: 1 });
  assert.equal(parseFloat(root.style.left), 0);
  assert.equal(parseFloat(root.style.top), 8, 'movement stays inside the existing boundary');
  assert.equal(root.captures.size, 0, 'cancelling a drag releases pointer capture');
  dispose();
  assert.equal(listeners.size, 0, 'capture listeners and existing drag listeners are all removed');
  assert.equal(container.children.length, 0);
});

test('usage updates preserve controls, coalesce in-flight reads, and keep the last confirmed snapshot', async t => {
  const { container, usageWidgetLabels, mount } = await createUsageWidgetHarness(t);
  const requests = [];
  let input = { visibility: 'summary', expanded: false, locale: 'en-US', revision: 0, modelId: 'test',
    labels: usageWidgetLabels('en-US'), costDisplay: { currency: 'USD', usdRate: 1 },
    connection: { id: 'connection:usage', name: 'Usage', billingMode: 'metered' } };
  const view = mount(input, { signal: new AbortController().signal,
    usage: { query: (_query, signal) => new Promise(resolve => requests.push({ resolve, signal })) },
    actions: { setExpanded(expanded) { input = { ...input, expanded }; view.update(input); } },
  });
  const result = value => ({ totals: { estimatedCost: value, calls: 1, pricedCalls: 1, inputTokens: 10, outputTokens: 2, cacheReadTokens: 0 },
    coverageFrom: 0, query: { from: 0 }, buckets: [] });
  requests[0].resolve(result(1)); await Promise.resolve();
  const root = container.children[0], body = root.querySelectorAll('.ac-usage__body')[0];
  const contents = element => [element.textContent ?? '', ...element.children.map(contents)].join(' ');
  root.listeners.get('pointerdown')({ target: body, button: 0, isPrimary: true, pointerId: 1, clientX: 610, clientY: 520 });
  view.update({ ...input });
  assert.equal(root.querySelectorAll('.ac-usage__body')[0], body, 'unrelated stream renders cannot detach the click target');
  input = { ...input, revision: 1 }; view.update(input);
  input = { ...input, revision: 2 }; view.update(input);
  assert.equal(root.querySelectorAll('.ac-usage__body')[0], body, 'starting a usage read also preserves the button');
  body.onclick();
  assert.equal(input.expanded, true);
  assert.equal(requests.length, 2, 'opening and repeated responses share the in-flight read');
  assert.equal(requests[1].signal.aborted, false);
  assert.ok(contents(root).includes('$1.00'), 'the last confirmed amount remains visible during the read');
  const detail = root.querySelectorAll('.ac-usage__details')[0];
  detail.scrollTop = 17;
  requests[1].resolve(result(2)); await Promise.resolve();
  assert.equal(requests.length, 3, 'one follow-up read covers the newest response revision');
  assert.equal(root.querySelectorAll('.ac-usage__details')[0], detail);
  assert.equal(detail.scrollTop, 17);
  requests[2].resolve(result(3)); await Promise.resolve();
  assert.ok(contents(root).includes('$3.00'));
  assert.equal(root.querySelectorAll('.ac-usage__body')[0], body);
  body.onclick(); assert.equal(input.expanded, false, 'the same button remains interactive after completion');
});

test('usage widget remembers a moved position across remounts without saving temporary layout constraints', async t => {
  const saved = new Map();
  const { container, usageWidgetLabels, mount, dispose } = await createUsageWidgetHarness(t, saved);
  const input = { visibility: 'summary', expanded: false, locale: 'en-US', revision: 0, modelId: 'codex',
    labels: usageWidgetLabels('en-US'), costDisplay: { currency: 'USD', usdRate: 1 },
    connection: { id: 'connection:quota', name: 'Codex', billingMode: 'subscription', credentialKind: 'oauth' } };
  const scope = { signal: new AbortController().signal, quota: { async read() { return { windows: [] }; } }, actions: {} };
  const view = mount(input, scope); await Promise.resolve();
  const root = container.children[0];
  root.listeners.get('keydown')({ target: root.querySelectorAll('.ac-usage__body')[0], key: 'ArrowLeft', shiftKey: true, preventDefault() {} });
  const moved = root.getBoundingClientRect();
  assert.equal(saved.size, 1);
  const stored = [...saved.values()][0];
  container.clientWidth = 360;
  view.update({ ...input, visibility: 'collapsed' });
  assert.equal([...saved.values()][0], stored);
  dispose(); container.clientWidth = 800;
  const restored = mount(input, scope); await Promise.resolve();
  assert.equal(container.children[0].getBoundingClientRect().left, moved.left);
  assert.equal(container.children[0].getBoundingClientRect().top, moved.top);
  restored.dispose();
});

test('output overview remains compact while the sidebar page shows all deliveries', async t => {
  const { ConversationOutputs } = await loadGuiModule(t, '/src/achbit-gui/layout/AchbitTaskPanel.tsx');
  const React = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const artifacts = Array.from({ length: 5 }, (_, index) => ({ artifactId: `artifact:${index}`, sessionId: 'session:outputs',
    label: `Report ${index + 1}`, contentType: 'text/plain', contentMode: 'live', workspaceId: 'workspace:outputs', logicalPath: `report-${index + 1}.md` }));
  const before = structuredClone(artifacts);
  const props = { artifacts, language: 'en-US', onExpandedChange() {}, onOpen: async () => {} };
  const overview = renderToStaticMarkup(React.createElement(ConversationOutputs, { ...props, expanded: false }));
  const page = renderToStaticMarkup(React.createElement(ConversationOutputs, { ...props, expanded: true }));
  assert.equal((overview.match(/document-artifacts__item/g) ?? []).length, 3);
  assert.match(overview, /View all|Show all/);
  assert.doesNotMatch(overview, /Report 4/);
  assert.equal((page.match(/document-artifacts__item/g) ?? []).length, 5);
  assert.match(page, /Back to overview/);
  assert.match(page, /achbit-gui-output-page/);
  assert.doesNotMatch(page, /achbit-gui-output-more/);
  assert.deepEqual(artifacts, before);
});

test('usage widget restores the summary position after temporary Reader docking', async (t) => {
  const { container, usageWidgetLabels, mount, dispose } = await createUsageWidgetHarness(t);
  let input = { visibility: 'summary', expanded: false, locale: 'en-US', revision: 0, modelId: 'codex',
    labels: usageWidgetLabels('en-US'), costDisplay: { currency: 'USD', usdRate: 1 },
    connection: { id: 'connection:quota', name: 'Codex', billingMode: 'subscription', credentialKind: 'oauth' } };
  const view = mount(input, { signal: new AbortController().signal,
    quota: { async read() { return { windows: [] }; } }, actions: {},
  });
  await Promise.resolve();
  const root = container.children[0];
  const original = root.getBoundingClientRect();
  const toggleReader = () => {
    input = { ...input, visibility: 'collapsed' }; view.update(input);
    container.clientWidth = 360; view.update(input);
    assert.equal(parseFloat(root.style.left), 342, 'the handle docks at the narrower conversation edge');
    // Visibility and ResizeObserver layout notifications can arrive separately.
    input = { ...input, visibility: 'summary' }; view.update(input);
    container.clientWidth = 800; view.update(input);
  };
  toggleReader();
  assert.equal(parseFloat(root.style.left), original.left, 'default summary returns to the right edge');
  assert.equal(parseFloat(root.style.top), original.top, 'temporary docking preserves its height');

  root.listeners.get('keydown')({ target: root.querySelectorAll('.ac-usage__body')[0],
    key: 'ArrowLeft', shiftKey: true, preventDefault() {} });
  const moved = root.getBoundingClientRect();
  assert.equal(moved.left, original.left - 40);
  toggleReader();
  assert.equal(parseFloat(root.style.left), moved.left, 'layout constraints do not overwrite a user-chosen position');
  assert.equal(parseFloat(root.style.top), moved.top);
  dispose();
});

test('usage widget mounted with Reader open expands at the full boundary right edge', async (t) => {
  const { container, usageWidgetLabels, mount, dispose } = await createUsageWidgetHarness(t);
  container.clientWidth = 360;
  const input = { visibility: 'collapsed', expanded: false, locale: 'en-US', revision: 0, modelId: 'codex',
    labels: usageWidgetLabels('en-US'), costDisplay: { currency: 'USD', usdRate: 1 },
    connection: { id: 'connection:quota', name: 'Codex', billingMode: 'subscription', credentialKind: 'oauth' } };
  const view = mount(input, { signal: new AbortController().signal,
    quota: { async read() { return { windows: [] }; } }, actions: {},
  });
  await Promise.resolve();
  assert.equal(parseFloat(container.children[0].style.left), 342);
  container.clientWidth = 800;
  view.update({ ...input, visibility: 'summary' });
  assert.equal(parseFloat(container.children[0].style.left), 584, 'initial compact geometry is not a saved summary position');
  dispose();
});

test('API-key plans show recorded usage without requesting OAuth quota or estimating subscription cost', async t => {
  const { container, usageWidgetLabels, mount, dispose } = await createUsageWidgetHarness(t);
  let reads = 0;
  mount({ visibility: 'summary', expanded: true, locale: 'en-US', revision: 0, modelId: 'plan-model',
    labels: usageWidgetLabels('en-US'), costDisplay: { currency: 'USD', usdRate: 1 },
    connection: { id: 'connection:plan', name: 'Coding Plan', billingMode: 'subscription', credentialKind: 'apiKey' },
  }, { signal: new AbortController().signal, actions: {},
    quota: { read() { assert.fail('API-key plans do not use the OAuth quota endpoint'); } },
    usage: { async query(query) {
      reads++;
      assert.equal(query.connectionId, 'connection:plan');
      return { totals: { inputTokens: 120, outputTokens: 30, cacheReadTokens: 20, calls: 1, reportedCalls: 1,
        pricedCalls: 1, estimatedCost: 99 }, query, coverageFrom: query.from, buckets: [] };
    } },
  });
  await Promise.resolve();
  const text = element => [element.textContent ?? '', ...element.children.map(text)].join(' ');
  const rendered = text(container.children[0]);
  assert.equal(reads, 1);
  assert.match(rendered, /Coding Plan/);
  assert.match(rendered, /120 \/ 30/);
  assert.doesNotMatch(rendered, /\$99|99\.00/);
  assert.equal(rendered.includes(usageWidgetLabels('en-US').remaining), false);
  dispose();
});

for (const billingMode of ['subscription', 'metered']) {
  test(`usage widget preserves ${billingMode} read failures until a reopened request succeeds`, async (t) => {
    const { container, usageWidgetLabels, mount, dispose, listeners } = await createUsageWidgetHarness(t);
    const requests = [];
    const read = signal => new Promise((resolve, reject) => requests.push({ resolve, reject, signal }));
    let input = { visibility: 'summary', expanded: true, locale: 'en-US', revision: 0, modelId: 'test-model',
      labels: usageWidgetLabels('en-US'), costDisplay: { currency: 'USD', usdRate: 1 },
      connection: { id: 'connection:usage', name: 'Usage', billingMode, credentialKind: billingMode === 'subscription' ? 'oauth' : 'apiKey' } };
    const view = mount(input, { signal: new AbortController().signal, actions: {},
      quota: { read }, usage: { query: (_query, signal) => read(signal) } });
    const root = container.children[0];
    const text = element => [element.textContent ?? '', ...element.children.map(text)].join(' ');
    const update = patch => { input = { ...input, ...patch }; view.update(input); };
    const response = value => billingMode === 'subscription'
      ? { windows: [{ label: 'Quota', usedPercent: 100 - value, windowDurationSeconds: 300 }] }
      : { totals: { estimatedCost: value / 100, inputTokens: 10, outputTokens: 1, cacheReadTokens: 0, calls: 1, pricedCalls: 1 },
          coverageFrom: 0, query: { from: 0 }, buckets: [] };
    const oldValue = billingMode === 'subscription' ? '79%' : '$0.79';
    const newValue = billingMode === 'subscription' ? '42%' : '$0.42';

    requests[0].resolve(response(79));
    await Promise.resolve();
    assert.ok(text(root).includes(oldValue));
    update({ expanded: false });
    update({ expanded: true });
    assert.equal(requests.length, 2);
    requests[1].reject(new Error('original_usage_read_failure'));
    await Promise.resolve();
    assert.equal(root.querySelectorAll('.ac-usage__error')[0]?.textContent, 'original_usage_read_failure');
    assert.equal(text(root).includes(oldValue), false);

    update({ expanded: false });
    update({ expanded: true });
    assert.equal(requests.length, 3);
    assert.equal(root.querySelectorAll('.ac-usage__error')[0]?.textContent, 'original_usage_read_failure',
      'reopening must not erase the failure while the new request is pending');
    assert.equal(text(root).includes(oldValue), false, 'a pending request cannot reinstate the old successful value');
    if (billingMode === 'metered') assert.ok(text(root).includes(input.labels.unavailable));
    requests[2].resolve(response(42));
    await Promise.resolve();
    assert.equal(root.querySelectorAll('.ac-usage__error').length, 0, 'only a successful result clears the failure');
    assert.ok(text(root).includes(newValue));

    update({ expanded: false });
    update({ expanded: true });
    assert.equal(text(root).includes(newValue), true, 'same-query background refresh keeps the last confirmed value until a result arrives');
    requests[3].reject(new Error('previous_connection_failure'));
    await Promise.resolve();
    update({ connection: { ...input.connection, id: 'connection:other' } });
    assert.equal(root.querySelectorAll('.ac-usage__error').length, 0, 'a different query must not inherit the previous connection failure');
    assert.equal(text(root).includes(newValue), false);
    dispose();
    assert.equal(requests.at(-1).signal.aborted, true);
    assert.equal(listeners.size, 0);
    assert.equal(container.children.length, 0);
  });
}

test('built-in session usage labels follow the UI language for old and current manifests', async t => {
  const { uiPluginText } = await loadGuiModule(t, '/src/pluginLocalization.ts');
  const original = { id: 'achbit.session-usage', name: 'Session 用量', description: '按会话查看已记录的模型用量。' };
  const current = { ...original, name: 'Session usage', description: 'View recorded model usage by session.' };
  for (const manifest of [original, current]) {
    for (const field of ['name', 'description']) {
      assert.equal(uiPluginText('en-US', manifest, field), current[field]);
      assert.equal(uiPluginText('zh-CN', manifest, field), original[field]);
    }
  }
  assert.equal(uiPluginText('zh-CN', { ...current, name: 'My fork' }, 'name'), 'My fork');
  assert.equal(uiPluginText('zh-CN', { ...current, id: 'third.party' }, 'name'), current.name);
});
