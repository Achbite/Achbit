import assert from 'node:assert/strict';
import test from 'node:test';
import { loadGuiModule, loadGuiModules } from '../gui-projection-contract.mjs';

test('continuous conversation keeps every message anchor while mounting nearby content', async (t) => {
  const { conversationNavigation } = await loadGuiModule(t, '/src/components/local-agent/conversationWindow.ts');
  const rows = Array.from({ length: 75 }, (_, index) => ({
    key: `row:${index}`,
    item: { type: 'message', value: { role: index === 0 || index === 65 ? 'user' : 'assistant', content: `Message ${index}`, filesystemReferences: [] } },
  }));
  const rounds = [{ key: 'run:long', runId: 'run:long', rows }];
  const navigation = conversationNavigation(rounds);
  assert.deepEqual(navigation.map((entry) => entry.key), ['row:0', 'row:65']);
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const { ConversationNavigation } = await loadGuiModule(t, '/src/components/local-agent/ConversationNavigation.tsx');
  const html = renderToStaticMarkup(createElement(ConversationNavigation, { entries: navigation, viewport: { bodyRef: { current: null } }, onNavigate() {}, language: 'zh-CN' }));
  assert.match(html, /aria-label="对话导航"/);
  assert.match(html, /跳至消息 1: Message 0/);
  assert.equal((html.match(/<button/g) ?? []).length, 2);

  const previousSelf = globalThis.self;
  globalThis.self = {};
  t.after(() => { if (previousSelf === undefined) delete globalThis.self; else globalThis.self = previousSelf; });
  const [{ ConversationTranscript }, { ConversationLayoutCache }, { ConversationSessionScope }] = await loadGuiModules(t, [
    '/src/components/local-agent/ConversationTranscript.tsx', '/src/components/local-agent/conversationVirtualizer.ts', '/src/components/local-agent/ConversationSessionScope.tsx',
  ]);
  const props = {
    layoutCache: new ConversationLayoutCache(),
    language: 'zh-CN', loading: false, displaySettledRunIds: new Set(), artifacts: [], onDisplayed() {},
    projection: { sessionId: 'session:long', run: null, plans: [], activities: [], fileChangeRounds: [], artifacts:[], queuedInputs: [] },
    hasConversationContent: true, draftItems: [],
    conversationItems: rows.map((row, index) => ({ ...row.item, sequence: index, streamId: `stream:${index}`, value: { ...row.item.value, messageId: row.key, runId: 'run:long' } })),
    presentation: { content: (id) => id },
    viewport: { bodyRef: { current: null }, transcriptRef: { current: null }, messageEndRef: { current: null }, followingLatest: true, setLatestFollowMode() {}, preserveReadingPosition() {}, scrollToAnchor() {} },
    openWorkspaceResource() {}, setUiActionError() {},
  };
  const transcript = renderToStaticMarkup(createElement(ConversationTranscript, props));
  const anchors = [...transcript.matchAll(/data-conversation-anchor="([^"]+)"/g)].map((match) => match[1]);
  assert.deepEqual(anchors, rows.map((_, index) => `stream:${index}`), 'all earlier anchors remain in the continuous scroll surface in original order');
  assert.equal(transcript.includes('查看较早的内容'), false);
  assert.equal(transcript.includes('查看较新的内容'), false);
  assert.equal((transcript.match(/data-virtual-rendered="true"/g) ?? []).length, rows.length, 'every committed message occupies its true position');
  assert.ok((transcript.match(/data-virtual-rendered="true"/g) ?? []).length > 0, 'the recent tail is mounted immediately');
  const withChanges = renderToStaticMarkup(createElement(ConversationSessionScope.Provider, {value: props.projection.sessionId}, createElement(ConversationTranscript, { ...props,
    displaySettledRunIds: new Set(['run:long']), projection: { ...props.projection,
      fileChangeRounds: [{ runId: 'run:long', recordIds: ['record:old'] }],
      activities: [{ tool: { recordId: 'record:old', fileChanges: [{ workspaceId: 'workspace:session', path: 'old-history.txt',
        kind: 'create', before: { exists: false }, after: { exists: true, sizeBytes: 5 } }] } }],
    } })));
  assert.match(withChanges, /data-conversation-anchor="run:long:file-changes"[^>]*data-virtual-rendered="true"/);
  assert.ok(withChanges.includes('old-history.txt'), 'the public file name is available before change details are read');
  const withMembers = renderToStaticMarkup(createElement(ConversationTranscript, { ...props,
    displaySettledRunIds: new Set(['run:long']), projection: { ...props.projection,
      agentTasks: [{ taskId: 'task:old', agentSessionId: 'session:child', displayName: 'History member', parentRunId: 'run:long', status: 'completed' }],
    } }));
  assert.equal((withMembers.match(/data-conversation-anchor=/g) ?? []).length, rows.length, 'members do not add a duplicate round footer');
  assert.doesNotMatch(withMembers, /History member/);
  const starting = renderToStaticMarkup(createElement(ConversationTranscript, { ...props, conversationItems: [], projection: { ...props.projection, run: { runId: 'run:starting', status: 'running' } } }));
  assert.match(starting, /data-conversation-anchor="run:starting:provider-status"/, 'a starting run retains its live status slot');
});

test('virtual rows preserve measured height, reading layout and per-session presentation state', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const { ConversationLayoutCache, ConversationVirtualizer } = await loadGuiModule(t, '/src/components/local-agent/conversationVirtualizer.ts');
  const previousIntersection = globalThis.IntersectionObserver;
  const previousResize = globalThis.ResizeObserver;
  let intersections; let resizes;
  class Observer {
    observed = new Set();
    observe(node) { this.observed.add(node); }
    unobserve(node) { this.observed.delete(node); }
    disconnect() { this.observed.clear(); }
  }
  globalThis.IntersectionObserver = class extends Observer { constructor(callback, options) { super(); this.callback = callback; this.options = options; intersections = this; } };
  globalThis.ResizeObserver = class extends Observer { constructor(callback) { super(); this.callback = callback; resizes = this; } };
  t.after(() => { globalThis.IntersectionObserver = previousIntersection; globalThis.ResizeObserver = previousResize; });
  const cache = new ConversationLayoutCache();
  let corrections = 0;
  const virtual = new ConversationVirtualizer(cache.session('one'), () => corrections++);
  const listeners = new Map();
  const root = { addEventListener: (name, fn) => listeners.set(name, fn), removeEventListener: (name) => listeners.delete(name) };
  root.ownerDocument = root;
  let height = 285;
  const node = { dataset: { conversationAnchor: 'row:old', virtualRendered: 'true' }, hidden: false, getBoundingClientRect: () => ({ height }), contains: () => false, ownerDocument: { activeElement: null, getSelection: () => null } };
  const visibility = [];
  const unregister = virtual.register('row:old', node, (value) => visibility.push(value));
  virtual.connect(root);
  assert.equal(intersections.options.root, root);
  assert.ok(intersections.observed.has(node));
  assert.equal(virtual.layout('row:old').height, 285);
  intersections.callback([{ target: node, isIntersecting: false }]);
  assert.deepEqual(visibility, [], 'leaving the viewport retains recently read content');
  t.mock.timers.tick(30_000);
  assert.deepEqual(visibility, [false]);
  node.dataset.virtualRendered = 'false'; height = 120;
  resizes.callback([{ target: node }]);
  assert.equal(virtual.layout('row:old').height, 285, 'placeholder estimates never overwrite measured content height');
  intersections.callback([{ target: node, isIntersecting: true }]);
  assert.deepEqual(visibility, [false, true], 'scrolling back mounts history without a button');
  node.dataset.virtualRendered = 'true'; height = 410;
  resizes.callback([{ target: node }]);
  assert.equal(virtual.layout('row:old').height, 410);
  assert.equal(corrections, 2, 'initial measurement and later media layout notify the existing anchor owner');
  virtual.layout('row:old').state.set('expanded', true);
  unregister(); virtual.disconnect();
  assert.equal(intersections.observed.size, 0); assert.equal(resizes.observed.size, 0);
  assert.equal(listeners.size, 0);
  intersections.callback([{ target: node, isIntersecting: true }]);
  assert.equal(visibility.length, 2, 'late observer results cannot affect an unmounted session');
  const other = new ConversationVirtualizer(cache.session('two'), () => {});
  assert.equal(other.layout('row:old').state.has('expanded'), false);
  const revisit = new ConversationVirtualizer(cache.session('one'), () => {});
  assert.equal(revisit.layout('row:old').height, 410);
  assert.equal(revisit.layout('row:old').state.get('expanded'), true);
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const { ConversationVirtualRow, useConversationRowState } = await loadGuiModule(t, '/src/components/local-agent/ConversationVirtualRow.tsx');
  const Disclosure = () => {
    const [expanded] = useConversationRowState('expanded', false);
    return createElement('span', null, expanded ? 'still open' : 'closed');
  };
  const markup = (owner) => renderToStaticMarkup(createElement(ConversationVirtualRow, {
    rowKey: 'row:old', virtualizer: owner, eager: true, children: () => createElement(Disclosure),
  }));
  assert.match(markup(revisit), /still open/, 'the remounted component consumes its saved disclosure state');
  assert.match(markup(other), /closed/, 'another session never inherits it');
});

test('recent virtual rows cancel release on return and keep focus until interaction ends', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const { ConversationLayoutCache, ConversationVirtualizer } = await loadGuiModule(t, '/src/components/local-agent/conversationVirtualizer.ts');
  const previousIntersection = globalThis.IntersectionObserver, previousResize = globalThis.ResizeObserver;
  let intersection;
  globalThis.IntersectionObserver = class {
    constructor(callback) { intersection = callback; }
    observe() {} unobserve() {} disconnect() {}
  };
  globalThis.ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
  t.after(() => { globalThis.IntersectionObserver = previousIntersection; globalThis.ResizeObserver = previousResize; });
  const listeners = new Map();
  const document = { activeElement: null, getSelection: () => null,
    addEventListener: (name, fn) => listeners.set(name, fn), removeEventListener: name => listeners.delete(name) };
  const root = { ...document, ownerDocument: document };
  const node = { dataset: { conversationAnchor: 'recent', virtualRendered: 'true' }, hidden: false,
    ownerDocument: document, contains: target => target === node, getBoundingClientRect: () => ({ height: 240 }) };
  const virtual = new ConversationVirtualizer(new ConversationLayoutCache().session('recent'), () => {});
  const visibility = [];
  const unregister = virtual.register('recent', node, visible => visibility.push(visible));
  virtual.connect(root);
  const leave = () => intersection([{ target: node, isIntersecting: false }]);
  const enter = () => intersection([{ target: node, isIntersecting: true }]);
  leave(); t.mock.timers.tick(29_000);
  assert.deepEqual(visibility, [], 'content is still mounted during the retention window');
  enter(); t.mock.timers.tick(2_000);
  assert.deepEqual(visibility, [true], 'returning cancels the old release deadline');
  leave(); t.mock.timers.tick(29_999);
  assert.deepEqual(visibility, [true]);
  t.mock.timers.tick(1);
  assert.deepEqual(visibility, [true, false], 'a subsequent departure gets a fresh retention window');
  enter(); leave();
  document.activeElement = node;
  t.mock.timers.tick(30_000);
  assert.deepEqual(visibility, [true, false, true], 'focused offscreen content stays mounted after expiry');
  document.activeElement = null;
  listeners.get('focusout')(); await Promise.resolve();
  t.mock.timers.tick(30_000);
  assert.deepEqual(visibility, [true, false, true, false]);
  enter(); leave();
  document.getSelection = () => ({ isCollapsed: false, anchorNode: node, focusNode: node });
  t.mock.timers.tick(30_000);
  assert.equal(visibility.at(-1), true, 'selected offscreen content also stays mounted');
  document.getSelection = () => null;
  enter(); leave();
  document.getSelection = () => ({
    isCollapsed: false, anchorNode: {}, focusNode: {}, containsNode: target => target === node,
  });
  t.mock.timers.tick(30_000);
  assert.equal(visibility.at(-1), true, 'a selection spanning the entire row keeps its interior text mounted');
  document.getSelection = () => null;
  listeners.get('selectionchange')(); await Promise.resolve();
  unregister(); t.mock.timers.tick(30_000);
  assert.equal(visibility.at(-1), true, 'unregister cancels pending row release');
  const unmount = virtual.register('recent', node, visible => visibility.push(visible));
  leave(); virtual.disconnect(); t.mock.timers.tick(30_000);
  assert.equal(visibility.at(-1), true, 'disconnect cancels pending releases without changing unmounted rows');
  assert.equal(listeners.size, 0);
  unmount();
});

test('Markdown keeps archived artifact links and image sources in streaming and final answers', async (t) => {
  const { StreamingMarkdownParser } = await loadGuiModule(t, '/src/components/local-agent/streamingMarkdown.ts');
  const artifact = 'artifact://artifact:session:review:attempt:final';
  const source = `[Report](${artifact})\n\n![Review image](${artifact})\n\n[Unsafe](javascript:alert)\n\n![Workspace image](workspace://workspace:review/review.png)`;
  const parser = new StreamingMarkdownParser();
  for (const streaming of [true, false]) {
    const references = [];
    const visit = node => {
      if (node.type === 'element' && ['a', 'img'].includes(node.tagName)) references.push([node.tagName, node.properties.href ?? node.properties.src]);
      node.children?.forEach(visit);
    };
    parser.update(source, streaming).forEach(block => visit(block.tree));
    assert.deepEqual(references, [['a', artifact], ['img', artifact], ['a', ''], ['img', 'workspace://workspace:review/review.png']]);
  }
});

test('Markdown body file and folder links retain navigable paths and source positions', async t => {
  const [{ StreamingMarkdownParser }, { parseLocalTarget, bindLocalTarget }] = await loadGuiModules(t, [
    '/src/components/local-agent/streamingMarkdown.ts', '/src/components/local-agent/resourceLinks.ts',
  ]);
  const source = '[位置](file:///project/%E4%B8%AD%E6%96%87%20A/main.rs#L12C3) ' +
    '[文件夹](<C:/Work/中文 目录/>) [相对位置](README.md:20:2) [网页](https://example.com/) ' +
    '[不支持](javascript:alert) [远程文件](file://remote/path) ![本地来源](file:///project/a.png)';
  const parser = new StreamingMarkdownParser();
  for (const streaming of [true, false]) {
    const links = [], images = [];
    const visit = node => {
      if (node.tagName === 'a') links.push(node.properties.href);
      if (node.tagName === 'img') images.push(node.properties.src);
      node.children?.forEach(visit);
    };
    parser.update(source, streaming).forEach(block => visit(block.tree));
    assert.deepEqual(parseLocalTarget(links[0]), { path: '/project/中文 A/main.rs', absolute: true, line: 12, column: 3 });
    assert.deepEqual(parseLocalTarget(links[1]), { path: 'C:/Work/中文 目录/', absolute: true });
    assert.equal(bindLocalTarget(parseLocalTarget(links[2]), [{ workspaceId: 'w', root: '/work' }]).logicalPath, 'README.md');
    assert.deepEqual([parseLocalTarget(links[2]).line, parseLocalTarget(links[2]).column], [20, 2]);
    assert.deepEqual(links.slice(3), ['https://example.com/', '', '']);
    assert.deepEqual(images, ['']);
  }
  const target = parseLocalTarget('C:/Work/中文%20目录/README.md#L12');
  assert.equal(bindLocalTarget(target, [{ workspaceId: 'win', root: '\\\\?\\C:\\Work' }]).logicalPath, '中文 目录/README.md');
  const canonical = parseLocalTarget('\\\\?\\C:\\Work\\x\\README.md#L3');
  assert.equal(canonical.absolute, true);
  assert.deepEqual(bindLocalTarget(canonical, [{ workspaceId: 'parent', root: '\\\\?\\C:\\Work' }, { workspaceId: 'nested', root: 'C:\\Work\\x' }]),
    { workspaceId: 'nested', logicalPath: 'README.md', line: 3, column: 1 });
});

test('completed Markdown is reused across remounts while changed and streaming text stay current', async (t) => {
  const { StreamingMarkdownParser } = await loadGuiModule(t, '/src/components/local-agent/streamingMarkdown.ts');
  const text = '# Cached answer\n\nA **completed** paragraph.';
  const first = new StreamingMarkdownParser().update(text, false);
  assert.equal(new StreamingMarkdownParser().update(text, false), first);
  const changed = new StreamingMarkdownParser().update(text + '\n\nNew evidence.', false);
  assert.notEqual(changed, first);
  assert.ok(JSON.stringify(changed).includes('New evidence.'));
  const live = new StreamingMarkdownParser();
  assert.ok(live.update(text, true).some((block) => block.streaming));
  assert.equal(live.update(text, false), first);
});
