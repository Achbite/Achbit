import assert from 'node:assert/strict';
import test from 'node:test';
import { InMemoryCommandJournal } from '../../../session-core/tests/support/memoryJournal.mjs';
import { decodeGuiProjection, loadGuiModule, loadGuiModules } from '../gui-projection-contract.mjs';
import {
  workspaceBinding,
  actorWith,
  fakeRunPreparation,
  emptyKernel,
  providerEvent,
  messageCommand,
  createSession,
  waitForProjection,
} from '../../../session-core/tests/local-agent-fixtures.mjs';

test('GUI consumes Session citation display, keeps original facts, and settles on displayed text', async (t) => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:gui-citations';
  await createSession(journal, sessionId, [workspaceBinding]);
  const raw = '网页来源。\uE200cite\uE202turn0search0\uE201 本地 [源码](/workspace/src/main.rs:42)。';
  const native = { type: 'message', id: 'native:citations', role: 'assistant', phase: 'final_answer', status: 'completed',
    content: [{ type: 'output_text', text: raw, annotations: [{ type: 'url_citation',
      title: '真实网页', url: 'https://example.test/article', start_index: 5, end_index: raw.indexOf(' 本地') }] }] };
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    yield providerEvent(request.requestId, 'text.delta', { outputIndex: 0, text: raw });
    yield providerEvent(request.requestId, 'output.item.completed', { outputIndex: 0, item: native });
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel(), fakeRunPreparation({ apiSurface: 'responses' }).port, 'gui-citations');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:citations', 'Explain with sources.'));
  const projection = await decodeGuiProjection(await waitForProjection(actor, value => value.run?.status === 'completed'));
  const message = projection.messages.find(value => value.role === 'assistant');
  assert.equal(message.content, raw);
  const { projectCommittedText } = await loadGuiModule(t, '/src/presentation/projectCommittedText.ts');
  const text = projectCommittedText(projection).get(`message:${message.messageId}:content`).text;
  assert.equal(text, message.displayContent);
  assert.match(text, /\[真实网页\]\(<https:\/\/example.test\/article>\)/u);
  assert.match(text, /\[源码\]\(\/workspace\/src\/main.rs:42\)/u);
  assert.doesNotMatch(text, /turn0search0|\uE200/u);
  const [{ MarkdownContent }, { conversationDisplay }] = await loadGuiModules(t, [
    '/src/components/local-agent/BufferedMarkdown.tsx', '/src/components/local-agent/conversationDisplay.ts',
  ]);
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const html = renderToStaticMarkup(createElement(MarkdownContent, null, text));
  assert.match(html, /href="https:\/\/example.test\/article"/u);
  const stream = projection.timeline.find(value => value.kind === 'message' && value.messageId === message.messageId).streamId;
  const live = new Set([message.runId]);
  assert.equal(conversationDisplay(projection, live, new Map([[stream, raw]])).displaySettledRunIds.has(message.runId), false);
  assert.equal(conversationDisplay(projection, live, new Map([[stream, text]])).displaySettledRunIds.has(message.runId), true);
});

test('workbench control examples use region data and Host actions while retaining Reader content', async t => {
  const { default: plugin } = await import('../../../../ui-plugins/workbench-controls/index.mjs');
  class Element {
    children = []; style = {}; attributes = {}; dataset = {};
    get isConnected() { return !!this.parentElement; }
    focus() { document.activeElement = this; }
    removeAttribute(name) { delete this.attributes[name]; }
    insertBefore(child, next) {
      if (child.parentElement) child.remove();
      const index = next ? this.children.indexOf(next) : this.children.length;
      this.children.splice(index, 0, child); child.parentElement = this;
    }
    append(...children) { for (const child of children) { child.parentElement = this; this.children.push(child); } }
    replaceChildren(...children) { this.children = []; this.append(...children); }
    setAttribute(name, value) { this.attributes[name] = value; }
    remove() {
      this.parentElement.children = this.parentElement.children.filter(child => child !== this);
      this.parentElement = null;
      if (document.activeElement === this) document.activeElement = document.body;
    }
  }
  const oldDocument = globalThis.document;
  globalThis.document = { body: new Element(), activeElement: null, createElement() { return new Element(); } };
  const views = [], mounts = new Map(), calls = [];
  t.after(() => {
    for (const view of views) view.dispose();
    if (oldDocument === undefined) delete globalThis.document; else globalThis.document = oldDocument;
  });
  plugin.apply({ addStyle() {}, register(slot, mount) { mounts.set(slot, mount); } });
  const input = data => ({ kind: 'region', data, locale: 'en-US' });
  const readerContent = new Element();
  const header = new Element();
  views.push(mounts.get('conversation.header')(header, input({ kind: 'conversationHeader', title: 'Current conversation',
    project: { id: 'project:one', title: 'Project' }, reader: { canOpen: true, visible: false } }), {
    regions: { mount(name, target) { assert.equal(name, 'reader'); target.append(readerContent); } },
    actions: { toggleReader() { calls.push('reader'); } },
  }));
  assert.equal(header.children[0].children[0].textContent, 'Current conversation');
  header.children[0].children[1].onclick();
  assert.equal(header.children[1], readerContent);
  views[0].update(input({ kind: 'conversationHeader', title: 'Renamed', project: null, reader: { canOpen: false, visible: true } }));
  assert.equal(header.children[0].children[0].textContent, 'Renamed');
  assert.equal(header.children[0].children[1].disabled, true);
  assert.equal(header.children[1], readerContent, 'updates retain the existing Reader portal target');

  const navigation = new Element();
  const navigationData = { kind: 'settingsNavigation', pages: [{ id: 'gui', label: 'Appearance' }, { id: 'agent', label: 'Agent' }], activePage: 'gui', searchQuery: '' };
  views.push(mounts.get('settings.navigation')(navigation, input(navigationData), { actions: {
    selectSettingsPage(id) { calls.push(['page', id]); }, setSettingsSearch(query) { calls.push(['search', query]); },
  } }));
  const [search, pages] = navigation.children[0].children;
  const focusedPage = pages.children[1]; focusedPage.focus();
  pages.children[1].onclick(); search.value = 'model'; search.oninput();
  views[1].update(input({ ...navigationData, searchQuery: 'model' }));
  assert.equal(navigation.children[0].children[0], search, 'search keeps its input node through owner updates');
  assert.equal(pages.children[0].attributes['aria-current'], undefined);
  assert.equal(pages.children[1], focusedPage);
  assert.equal(document.activeElement, focusedPage);
  views[1].update(input({ ...navigationData, pages: [navigationData.pages[0]] }));
  assert.equal(document.activeElement, pages.children[0]);

  const tree = new Element();
  views.push(mounts.get('reader.tree')(tree, input({ kind: 'resourceTree', filter: '', showRuntime: false, watchError: 'Original watch failure', items: [
    { id: 'directory:one', name: 'src', kind: 'directory', depth: 0, expanded: false, selected: false },
    { id: 'file:one', name: 'app.ts', kind: 'file', depth: 1, expanded: false, selected: true },
    { id: 'unavailable:one', name: 'Unavailable', kind: 'unavailable', depth: 1, error: 'Original read failure' },
  ] }), { actions: {
    setTreeFilter(value) { calls.push(['filter', value]); }, setTreeRuntimeVisible(value) { calls.push(['runtime', value]); },
    setTreeItemExpanded(id, value) { calls.push(['expand', id, value]); }, openTreeItem(id) { calls.push(['open', id]); },
    openTreeItemMenu(id) { calls.push(['menu', id]); },
  } }));
  const [filter, error, items, runtimeLabel] = tree.children[0].children;
  assert.equal(error.textContent, 'Original watch failure');
  items.children[0].onclick(); items.children[1].onclick();
  items.children[1].focus = () => calls.push(['focus', 'file:one']);
  items.children[1].oncontextmenu({ preventDefault() {}, stopPropagation() {} });
  assert.equal(items.children[2].disabled, true);
  assert.equal(items.children[2].title, 'Original read failure');
  filter.value = 'app'; filter.oninput();
  runtimeLabel.children[0].checked = true; runtimeLabel.children[0].onchange();
  assert.deepEqual(calls, ['reader', ['page', 'agent'], ['search', 'model'], ['expand', 'directory:one', true],
    ['open', 'file:one'], ['focus', 'file:one'], ['menu', 'file:one'], ['filter', 'app'], ['runtime', true]]);
  for (const view of views.splice(0)) view.dispose();
  assert.deepEqual(header.children, [readerContent], 'scope owns the preserved Reader region');
  assert.equal(navigation.children.length, 0); assert.equal(tree.children.length, 0);
});

test('the context indicator renders shared Agent usage on each fresh mount', async (t) => {
  const { ContextUsageControl } = await loadGuiModule(t, '/src/components/local-agent/ContextUsageControl.tsx');
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const props = { language: 'zh-CN', contextUsage: {
    providerRequestId: 'provider-request:agent', providerRuntimeRef: 'provider-runtime:main',
    runId: 'run:one', sequence: 1, updatedAt: '2026-09-23T00:00:00.000Z',
    inputTokens: 156863, outputTokens: 40, contextWindowTokens: 1000000,
  }, contextCompositions: [], contextOpen: false, setContextOpen() {}, rootRef: { current: null }, onToggle() {} };
  const first = renderToStaticMarkup(createElement(ContextUsageControl, props));
  assert.match(first, /16%/);
  assert.match(first, /role="tooltip"[^>]*>16% · 156,903 \/ 1,000,000 Token</);
  assert.doesNotMatch(first, / title=/, 'one anchored tooltip, no second native tooltip');
  for (const [inputTokens, threshold] of [[1, '&lt;1%'], [999999, '&gt;99%']]) {
    const html = renderToStaticMarkup(createElement(ContextUsageControl, {
      ...props, contextUsage: { ...props.contextUsage, inputTokens, outputTokens: 0 },
    }));
    assert.ok(html.includes(threshold), 'only exact empty and full readings display 0% or 100% on the trigger');
  }
  assert.equal(renderToStaticMarkup(createElement(ContextUsageControl, props)), first);
  const unavailable = renderToStaticMarkup(createElement(ContextUsageControl, { ...props, contextUsage: null }));
  assert.doesNotMatch(unavailable, /16%/);
  for (const [language, name] of [['zh-CN', '上下文窗口'], ['en-US', 'Context window']]) {
    const empty = renderToStaticMarkup(createElement(ContextUsageControl, { ...props, language, contextUsage: null }));
    assert.match(empty, / disabled=""/);
    assert.ok(empty.includes(`aria-label="${name}"`));
    assert.doesNotMatch(empty, / title=/, 'an empty ring has no unavailable tooltip');
    assert.equal(empty.replace(/<[^>]+>/g, ''), '', 'no usage facts leaves the ring visually empty');
  }
  const zero = renderToStaticMarkup(createElement(ContextUsageControl, {
    ...props, contextUsage: { ...props.contextUsage, inputTokens: 0, outputTokens: 0 },
  }));
  assert.match(zero, />0%</, 'an observed zero remains visible');
});

test('usage costs follow the saved display currency while unpriced usage stays unknown', async (t) => {
  const [{ UsageCost }, { useSettingsStore }] = await loadGuiModules(t, [
    '/src/components/settings-center/model-services/UsageCost.tsx', '/src/state/settingsStore.ts',
  ]);
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const previous = { ...useSettingsStore.getInitialState() };
  t.after(() => { Object.assign(useSettingsStore.getInitialState(), previous); useSettingsStore.setState(previous, true); });
  const totals = { calls: 1, pricedCalls: 1, estimatedCost: 2 };
  const render = () => renderToStaticMarkup(createElement(UsageCost, { totals }));
  const setCurrency = currency => {
    const effectiveSettings = { ...previous.effectiveSettings, 'workbench.language': 'en-US', 'gui.usageWidget.currency': currency };
    Object.assign(useSettingsStore.getInitialState(), { effectiveSettings });
    useSettingsStore.setState({ effectiveSettings });
  };
  setCurrency('USD'); assert.ok(render().includes('$2.00'));
  setCurrency('CNY'); assert.ok(render().includes('14.00'));
  assert.equal(totals.estimatedCost, 2, 'currency selection cannot rewrite recorded USD cost');
  const unknown = renderToStaticMarkup(createElement(UsageCost, { totals: { calls: 1, pricedCalls: 0, estimatedCost: null } }));
  assert.ok(unknown.includes('—')); assert.equal(unknown.includes('0.00'), false);
});

test('approval operation details include file access while automated review is pending', async (t) => {
  const { ApprovalOperationDetails } = await loadGuiModule(t, '/src/components/local-agent/ApprovalOperationDetails.tsx');
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const html = renderToStaticMarkup(createElement(ApprovalOperationDetails, { language: 'en-US', preview: {
    summary: 'Inspect container availability', approvalReviewer: 'agent', effects: ['shell'], logicalTargets: ['host'],
    operation: { toolName: 'bash', workspaceRoot: '/workspace', executionScope: 'host', arguments: { command: 'docker ps' } },
    fileAccess: { read: ['/Applications/Achbit.app'], write: [] },
  } }));
  for (const fact of ['docker ps', '/workspace', 'host', '/Applications/Achbit.app']) assert.ok(html.includes(fact));
  assert.equal(html.includes('<button'), false, 'facts alone cannot approve an operation');
});


test('completed permissions stay with their ordinary tools; real child events get their own disclosure before visible text', async t => {
  const { projectionItems } = await loadGuiModule(t, '/src/components/local-agent/conversationItems.ts');
  const { emptySessionState, projectSession } = await import('../../../session-core/dist/index.js');
  const projection = projectSession(emptySessionState('session:actions'));
  projection.narratives = [1, 6].map(sequence => ({ narrativeId: `text:${sequence}`, runId: 'run:one', content: `Output ${sequence}`, sequence }));
  projection.activities = ['tool', 'approval', 'tool', 'agent', 'tool'].map((kind, index) => ({
    activityId: `action:${index}`, kind, status: 'completed', label: kind, runId: 'run:one', sequence: index + 2,
    ...(kind === 'agent' ? { agent: { phase: 'updated', agentSessionId: 'session:worker' } } : {}),
  }));
  projection.timeline = [
    { kind: 'narrative', narrativeId: 'text:1', streamId: 'stream:1', sequence: 1 },
    { kind: 'toolGroup', timelineId: 'group:1', activityIds: ['action:0'], sequence: 2 },
    { kind: 'toolGroup', timelineId: 'group:2', activityIds: ['action:1', 'action:2'], sequence: 3 },
    { kind: 'toolGroup', timelineId: 'group:3', activityIds: ['action:3'], sequence: 5 },
    { kind: 'narrative', narrativeId: 'text:6', streamId: 'stream:6', sequence: 6 },
    { kind: 'toolGroup', timelineId: 'group:4', activityIds: ['action:4'], sequence: 7 },
  ];
  const original = structuredClone(projection);
  const items = projectionItems(projection);
  assert.deepEqual(items.map(item => item.type), ['narrative', 'toolGroup', 'toolGroup', 'narrative', 'toolGroup']);
  assert.deepEqual(items[1].values.map(activity => [activity.activityId,activity.kind]), [['action:0','tool'], ['action:1','approval'], ['action:2','tool']]);
  assert.deepEqual(items[2].values.map(activity => [activity.activityId,activity.agent]), [['action:3',{phase:'updated',agentSessionId:'session:worker'}]]);
  assert.deepEqual(items[4].values.map(activity => activity.activityId), ['action:4']);
  assert.deepEqual(projection, original);
});
