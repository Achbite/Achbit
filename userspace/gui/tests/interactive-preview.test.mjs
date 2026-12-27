import test from 'node:test';
import assert from 'node:assert/strict';
import { createElement } from 'react';
import vm from 'node:vm';
import { renderToStaticMarkup } from 'react-dom/server';
import { loadGuiModules, loadGuiModule } from './gui-projection-contract.mjs';

test('explicit preview references resolve archived HTML while code and ordinary links remain literal', async t => {
  const [{ MarkdownContent }, { PreviewArtifactsScope }, { previewArtifactId }, { readerTargetKey }] = await loadGuiModules(t, [
    '/src/components/local-agent/BufferedMarkdown.tsx', '/src/components/local-agent/InteractivePreview.tsx',
    '/src/components/local-agent/interactivePreviewFrame.ts', '/src/components/local-agent/readerState.ts',
  ]);
  const uri = 'artifact://artifact:sample';
  assert.equal(previewArtifactId(`  ${uri}\n`), 'artifact:sample');
  for (const source of ['', '/tmp/demo.html', 'https://example.com', `${uri}\n${uri}`, `${uri}?live=true`]) assert.equal(previewArtifactId(source), null);
  const artifact = { artifactId: 'artifact:sample', label: 'Counter demo', contentMode: 'fixed', contentType: 'text/html' };
  const scope = { sessionId: 'session:preview', artifacts: [artifact] };
  const preview = '```achbit-preview\n' + uri + '\n```';
  const render = (text, value = scope, streaming = false) => renderToStaticMarkup(createElement(PreviewArtifactsScope.Provider, { value }, createElement(MarkdownContent, { streaming }, text)));
  const markup = render('Before\n\n' + preview + '\n\nAfter');
  assert.match(markup, /Before/); assert.match(markup, /After/); assert.match(markup, /data-preview-artifact="artifact:sample"/);
  assert.match(markup, /class="interactive-preview__name"[^>]*>Counter demo<\/strong>/);
  assert.match(markup, /data-ui-part="more".*data-ui-part="open-reader"/s);
  assert.match(markup, /Counter demo/); assert.doesNotMatch(markup, /artifact:\/\//);
  assert.doesNotMatch(render('[HTML](' + uri + ')\n\n```html\n<button>Try</button>\n```'), /data-preview-artifact/);
  assert.doesNotMatch(render(preview, null), /data-preview-artifact/, 'document quotations do not opt into conversation previews');
  assert.match(render(preview, { ...scope, artifacts: [] }), /role="alert"/);
  for (const change of [{ contentMode: 'live' }, { contentType: 'text/markdown' }]) {
    assert.match(render(preview, { ...scope, artifacts: [{ ...artifact, ...change }] }), /role="alert"/);
  }
  const original = { kind: 'artifact', artifact };
  assert.notEqual(readerTargetKey(original), readerTargetKey({ ...original, interactive: true }), 'interactive and document views retain distinct tabs');
});

test('the shipped frame bridge measures flow but does not mistake a viewport shell for its natural height', async t => {
  const { interactivePreviewDocument } = await loadGuiModule(t, '/src/components/local-agent/interactivePreviewFrame.ts');
  let script, measured, scheduled, height = 84, extent = 0, overflowY = 'visible';
  const original = globalThis.DOMParser;
  globalThis.DOMParser = class { parseFromString() { return { querySelector: () => null, createElement: () => ({}), head: { prepend: node => { script = node.textContent; } }, documentElement: { outerHTML: '' } }; } };
  t.after(() => { if (original) globalThis.DOMParser = original; else delete globalThis.DOMParser; });
  interactivePreviewDocument('<main>Fixture</main>');
  const messages = [];
  let onScroll, probes = 0;
  const root = {
    style: { getPropertyValue: () => '', getPropertyPriority: () => '', setProperty() { probes++; }, removeProperty() {} },
    clientWidth: 700, getBoundingClientRect: () => ({ width: 200 }),
    get scrollHeight() { return Math.max(extent, 420); },
  };
  const page = { readyState: 'complete', documentElement: root, addEventListener() {}, body: {
    getBoundingClientRect: () => ({ height }), get scrollHeight() { return Math.max(height, extent); } } };
  const context = { document: page, parent: { postMessage(value) { messages.push(value); } }, innerWidth: 700, innerHeight: 420,
    scrollX: 0, scrollY: 0, addEventListener(name, fn) { if (name === 'scroll') onScroll = fn; },
    getComputedStyle: () => ({ marginTop: '0px', marginBottom: '0px', overflowY }),
    requestAnimationFrame(fn) { scheduled = fn; return 1; }, ResizeObserver: class { constructor(f) { measured = f; } observe() {} } };
  context.MutationObserver = class { observe() {} }; context.window = context;
  vm.runInNewContext(script, context); scheduled();
  assert.equal(messages.at(-1).preferredWidth, 200, 'the Reader receives the intrinsic width for centering flow content');
  assert.equal(messages.at(-1).height, 84, 'short content does not inherit the document viewport floor');
  extent = 980; measured(); scheduled(); assert.equal(messages.at(-1).height, 980);
  const beforeScroll = probes;
  context.scrollY = 510; extent = 1060; measured(); scheduled();
  assert.deepEqual([messages.at(-1).height, messages.at(-1).preferredWidth, messages.at(-1).minimumWidth], [1060, 200, 200]);
  assert.equal(probes, beforeScroll, 'height changes must not temporarily reshape a scrolled page');
  scheduled = undefined;
  context.scrollY = 0; onScroll(); scheduled();
  assert.ok(probes > beforeScroll, 'returning to the origin reconciles the deferred width');
  height = 420; extent = 420; overflowY = 'hidden'; measured(); scheduled();
  assert.equal(messages.at(-1).viewport, true, 'body-sized app with an internal scroller delegates geometry to the host pane');
  const count = messages.length; context.innerHeight = height = 800; measured(); scheduled();
  assert.equal(messages.length, count, 'fitting the app canvas does not feed its new viewport back into host layout');
  overflowY = 'visible'; height = 96; extent = 0; measured(); scheduled();
  assert.equal(messages.at(-1).viewport, false); assert.equal(messages.at(-1).height, 96);
  // Fitting calc(100vh - 3px) back as intrinsic height otherwise eats 3px on each frame.
  context.innerHeight = 500; height = 497; measured(); scheduled();
  context.innerHeight = 497; height = 494; measured(); scheduled();
  assert.equal(messages.at(-1).useRoomHeight, true, 'viewport-derived height is bounded by the host, not fed back');
  context.innerHeight = 500; height = 497; measured(); scheduled();
  const stable = messages.length; measured(); scheduled(); assert.equal(messages.length, stable);
  height = 75; measured(); scheduled(); assert.equal(messages.at(-1).useRoomHeight, false, 'a real content-height change is not pinned to the room');
  assert.equal(messages.at(-1).height, 75);

  // A classic scrollbar wraps the last line. Fitting that line removes the gutter.
  context.innerHeight = 500; root.clientWidth = 690; height = 524; measured(); scheduled();
  assert.equal(messages.at(-1).height, 524);
  const fitted = messages.length;
  context.innerHeight = 524; root.clientWidth = 700; height = 500;
  measured(); scheduled(); measured(); scheduled();
  assert.equal(messages.length, fitted, 'do not alternate between the clipped and fitted sizes');
  root.getBoundingClientRect = () => ({ width: 320 });
  measured(); scheduled();
  assert.deepEqual([messages.at(-1).preferredWidth, messages.at(-1).height], [320, 524], 'width changes still reach the host');
  height = 548; measured(); scheduled();
  assert.equal(messages.at(-1).height, 548);
  assert.equal(messages.at(-1).useRoomHeight, false, 'growth after fitting is a content change, not a viewport echo');
  height = 430; measured(); scheduled();
  assert.equal(messages.at(-1).height, 430, 'shorter content can shrink the frame again');
});

test('inline geometry distinguishes natural, wrappable and viewport-relative widths without a resize loop', async t => {
  const { interactivePreviewDocument } = await loadGuiModule(t, '/src/components/local-agent/interactivePreviewFrame.ts');
  let script, scheduled, observer, declaration = 'auto', priority = '', ideal = 368, min = 120;
  const original = globalThis.DOMParser;
  const parentListeners = [];
  globalThis.DOMParser = class { parseFromString() { return { querySelector: () => null, createElement: () => ({}), head: { prepend: node => { script = node.textContent; } }, documentElement: { outerHTML: '' } }; } };
  t.after(() => { if (original) globalThis.DOMParser = original; else delete globalThis.DOMParser; });
  interactivePreviewDocument('<main>Intrinsic size fixture</main>', true);
  const messages = [];
  const root = { style: { getPropertyValue: () => declaration, getPropertyPriority: () => priority,
    setProperty(_, v, p) { declaration = v; priority = p; }, removeProperty() { declaration = ''; } },
    get clientWidth() { return env.innerWidth; }, get scrollHeight() { return env.innerHeight; },
    getBoundingClientRect: () => ({ width: declaration === 'max-content' ? ideal : declaration === 'min-content' ? min : env.innerWidth }) };
  let centered = false;
  const env = { innerWidth: 840, innerHeight: 360, scrollX: 0, scrollY: 0, parent: { postMessage(v) { messages.push(v); } },
    document: { readyState: 'complete', documentElement: root, addEventListener() {}, body: {
      scrollHeight: 96, childNodes: [],
      getBoundingClientRect() {
        const width = centered ? env.innerWidth / 2 : env.innerWidth;
        return { height: 96, width, left: (env.innerWidth - width) / 2, right: (env.innerWidth + width) / 2 };
      }
    } },
    addEventListener(name, listener) { if (name === 'message') parentListeners.push(listener); },
    getComputedStyle: () => ({ marginTop: '0px', marginBottom: '0px', overflowY: 'visible',
      maxWidth: centered ? env.innerWidth / 2 + 'px' : 'none', boxSizing: 'border-box' }),
    requestAnimationFrame(f) { scheduled = f; return 1; }, ResizeObserver: class { constructor(f) { observer = f; } observe() {} } };
  env.MutationObserver = class { observe() {} }; env.window = env; vm.runInNewContext(script, env); scheduled();
  const sample = () => { observer(); scheduled(); return messages.at(-1); };
  const space = (width, source = env.parent) => parentListeners.forEach(f => f({source, data:{type:'achbit:preview-space',width}}));
  space(840);
  assert.deepEqual([sample().preferredWidth, sample().minimumWidth, sample().height], [368, 120, 96]);
  const n = messages.length; env.innerWidth = ideal; sample(); assert.equal(messages.length, n, 'fitting is not another size request');
  env.innerWidth = 280; assert.equal(sample().preferredWidth, 368, 'a narrower pane does not become the new natural width');
  min = ideal; assert.equal(sample().minimumWidth, 368, 'only intrinsically wide content asks for a larger minimum canvas');
  ideal = min = 224; sample(); env.innerWidth = 224; ideal = min = 180;
  assert.equal(sample().preferredWidth, 0, 'viewport-dependent lengths release the cap instead of shrinking recursively');
  // The grid can request another resize after the host widens it.
  env.innerWidth = 840; ideal = 526; min = 255; sample();
  for (const late of [529, 522, 526, 531]) {
    ideal = late;
    assert.equal(sample().preferredWidth, 0, 'a late grid measurement must not restart the fit loop');
  }
  space(840); ideal = 533; assert.equal(sample().preferredWidth, 0, 'same allocation must remain settled');
  space(333, {}); ideal = 519; assert.equal(sample().preferredWidth, 0, 'another frame cannot reset this fit');
  space(0); ideal = 523; assert.equal(sample().preferredWidth, 0, 'a hidden slot is not a new constraint');
  space(560); env.innerWidth = 560; ideal = 380; min = 110;
  assert.equal(sample().preferredWidth, 380, 'a real change of outer space can fit a wrappable component again');
  env.innerWidth = 380; sample(); ideal = min = 300;
  assert.equal(sample().preferredWidth, 0, 'verify an ambiguous late size at the real outer space');
  env.innerWidth = 560; sample(); assert.equal(sample().preferredWidth, 300, 'a real change remains measurable even at the outer width');
  env.innerWidth = 300; sample(); ideal = min = 4096; sample(); env.innerWidth = 560; sample(); const large = sample();
  assert.deepEqual([large.preferredWidth, large.minimumWidth], [4096,4096], 'a new fixed canvas retains its minimum');
  space(900); env.innerWidth = 4096; assert.equal(sample().preferredWidth, 0, 'new outer space is not measured through the old fitted canvas');
  env.innerWidth = 900; ideal = 410; min = 115;
  assert.equal(sample().preferredWidth, 410, 'measure at the new independent constraint');
  env.innerWidth = 410; sample(); ideal = 350; assert.equal(sample().preferredWidth, 0, 'late responsive change verifies at the outer width');
  env.innerWidth = 900; ideal = 419; sample(); ideal = 422;
  assert.equal(sample().preferredWidth, 0, 'different intrinsic width on recheck follows the slot, not another cap');
  // A late, fixed-width grid can still report its narrow size just as the outer pane reopens.
  space(1002); env.innerWidth = 1002; ideal = min = 335;
  assert.equal(sample().preferredWidth, 0, 'wait for the responsive layout at its new width');
  ideal = min = 529;
  assert.equal(sample().preferredWidth, 0, 'a resize-dependent canvas follows the new pane');
  centered = true;
  assert.equal(sample().preferredWidth, 501, 'a centered component can cap its width at the outer slot');
  env.innerWidth = 501;
  assert.equal(sample().preferredWidth, 501, 'a viewport-relative max-width must not halve the frame recursively');
  assert.equal(declaration, 'auto'); assert.equal(priority, '', 'the author declaration and priority are restored');
});

test('an unfinished preview waits while a stable streaming block keeps its identity through settlement', async t => {
  const [{ MarkdownContent }, { PreviewArtifactsScope }, { StreamingMarkdownParser }] = await loadGuiModules(t, [
    '/src/components/local-agent/BufferedMarkdown.tsx', '/src/components/local-agent/InteractivePreview.tsx', '/src/components/local-agent/streamingMarkdown.ts',
  ]);
  const scope = { sessionId: 'session:preview', artifacts: [{ artifactId: 'artifact:sample', label: 'Sample', contentMode: 'fixed', contentType: 'text/html' }] };
  const source = '```achbit-preview\nartifact://artifact:sample';
  const render = (text, streaming) => renderToStaticMarkup(createElement(PreviewArtifactsScope.Provider, { value: scope }, createElement(MarkdownContent, { streaming }, text)));
  assert.match(render(source, true), /interactive-preview--pending/);
  assert.doesNotMatch(render(source, true), /data-preview-artifact/);
  const complete = source + '\n```\n\nFirst paragraph.\n\nSecond paragraph.';
  assert.match(render(complete, true), /data-preview-artifact="artifact:sample"/);
  const parser = new StreamingMarkdownParser();
  const live = parser.update(complete, true);
  assert.equal(live[0].streaming, false);
  const settled = parser.update(complete, false);
  assert.equal(settled[0].key, live[0].key);
  assert.deepEqual(settled[0].tree, live[0].tree);
});

test('recent preview rows survive ordinary virtualization and release least recently used rows within a bound', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const { ConversationLayoutCache, ConversationVirtualizer } = await loadGuiModule(t, '/src/components/local-agent/conversationVirtualizer.ts');
  const previousIntersection = globalThis.IntersectionObserver, previousResize = globalThis.ResizeObserver;
  let intersect;
  globalThis.IntersectionObserver = class { constructor(callback) { intersect = callback; } observe() {} unobserve() {} disconnect() {} };
  globalThis.ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
  t.after(() => { globalThis.IntersectionObserver = previousIntersection; globalThis.ResizeObserver = previousResize; });
  const document = { activeElement: null, getSelection: () => null, addEventListener() {}, removeEventListener() {} };
  const virtual = new ConversationVirtualizer(new ConversationLayoutCache().session('preview'), () => {});
  const nodes = new Map(), events = new Map();
  const release = [];
  for (const key of ['plain', 'a', 'b', 'c', 'd', 'e']) {
    const node = { hidden: false, dataset: { conversationAnchor: key, virtualRendered: 'true' }, ownerDocument: document,
      contains: () => false, getBoundingClientRect: () => ({ height: 400 }) };
    nodes.set(key, node); events.set(key, []);
    release.push(virtual.register(key, node, visible => { events.get(key).push(visible); node.dataset.virtualRendered = String(visible); }));
  }
  virtual.connect({ ...document, ownerDocument: document });
  intersect([...nodes.values()].map(target => ({ target, isIntersecting: false })));
  for (const key of ['a', 'b', 'c', 'd']) virtual.retainPreview(key);
  t.mock.timers.tick(30_000);
  assert.deepEqual(events.get('plain'), [false], 'ordinary rows still use the existing release policy');
  for (const key of ['a', 'b', 'c', 'd']) assert.deepEqual(events.get(key), [], 'preview remains mounted with its live frame');
  intersect([{ target: nodes.get('e'), isIntersecting: true }]);
  virtual.retainPreview('a'); virtual.retainPreview('e');
  t.mock.timers.tick(30_000);
  assert.deepEqual(events.get('b'), [false], 'fifth preview evicts the least recently used row');
  assert.deepEqual(events.get('a'), [], 'interaction refreshes retention');
  virtual.disconnect(); release.forEach(dispose => dispose());
  const snapshot = JSON.stringify([...events]);
  t.mock.timers.tick(60_000);
  assert.equal(JSON.stringify([...events]), snapshot, 'released views have no delayed work');
});


test('preview actions distinguish repeated inline blocks and the Reader of the same artifact', async t => {
  const [{ MarkdownContent }, { PreviewArtifactsScope, ArtifactInteractivePreview }, { RichContentScope }] = await loadGuiModules(t, [
    '/src/components/local-agent/BufferedMarkdown.tsx', '/src/components/local-agent/InteractivePreview.tsx',
    '/src/components/local-agent/RichContentIdentity.tsx',
  ]);
  const artifact = { artifactId: 'artifact:repeated', label: 'Repeated', contentMode: 'fixed', contentType: 'text/html' };
  const scope = { sessionId: 'session:repeated', artifacts: [artifact] };
  const preview = '```achbit-preview\nartifact://artifact:repeated\n```';
  const html = renderToStaticMarkup(createElement(PreviewArtifactsScope.Provider, { value: scope },
    createElement(RichContentScope.Provider, { value: { sessionId: scope.sessionId, rowKey: 'stream:repeated', contentKey: 'body' } },
      createElement(MarkdownContent, null, preview + '\n\n' + preview)),
    createElement(ArtifactInteractivePreview, { sessionId: scope.sessionId, artifact })));
  const actions = [...html.matchAll(/<button\b[^>]*data-ui-action="conversation.preview.([^"]+)"[^>]*>/g)]
    .map(([tag, action]) => ({ action, target: JSON.parse(/data-ui-target="([^"]+)"/.exec(tag)[1].replaceAll('&quot;', '"')) }));
  const saveActions = actions.filter(item => item.action === 'save');
  assert.equal(saveActions.length, 3);
  assert.equal(new Set(saveActions.map(item => JSON.stringify(item))).size, 3);
  assert.ok(saveActions.every(item => item.target.artifactId === artifact.artifactId && item.target.sessionId === scope.sessionId));
  const moreActions = actions.filter(item => item.action === 'more');
  assert.equal(moreActions.length, 2);
  assert.ok(moreActions.every(item => item.target.location === 'inline'));
  assert.equal(new Set(moreActions.map(item => JSON.stringify(item.target))).size, 2);
  const originalActions = actions.filter(item => item.action !== 'save' && item.action !== 'more');
  assert.equal(originalActions.length, 8);
  assert.equal(new Set(originalActions.map(item => JSON.stringify(item))).size, 8);
  assert.equal(originalActions.filter(item => item.target.location === 'inline').length, 6);
  assert.equal(originalActions.filter(item => item.target.location === 'reader').length, 2);
  assert.ok(actions.every(item => item.target.artifactId === artifact.artifactId && item.target.sessionId === scope.sessionId));
});

test('preview measurements accept bounded counts only and distinguish clipping from obstruction', async t => {
  const { readPreviewCheck, previewCheckState, previewControlLimit } = await loadGuiModule(t, '/src/components/local-agent/previewChecks.ts');
  const report = { width: 740, height: 580, checked: 8, outside: 7, obstructed: 0, partial: false };
  assert.deepEqual(readPreviewCheck({ ...report, content: 'private draft', url: 'local' }), report);
  assert.equal(previewCheckState(report), 'outside');
  assert.equal(previewCheckState({ ...report, outside: 0 }), 'measured');
  assert.equal(previewCheckState({ ...report, partial: true }), 'partial');
  assert.equal(previewCheckState({ ...report, obstructed: 1, partial: true }), 'obstructed');
  for (const invalid of [
    { width: 0 }, { height: Infinity }, { partial: 'false' }, { checked: -1 }, { outside: 1.1 },
    { checked: '8' }, { obstructed: 9 }, { outside: previewControlLimit }, { width: Number.MAX_SAFE_INTEGER + 1 },
  ]) assert.equal(readPreviewCheck({ ...report, ...invalid }), null);
});
