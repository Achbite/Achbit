import test from 'node:test';
import assert from 'node:assert/strict';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { installGuiFetch, loadGuiModule, loadGuiModules } from './gui-projection-contract.mjs';

const tick = () => new Promise(resolve => setImmediate(resolve));

test('scoped Markdown and ordinary chat open the same full working directory, including spaces', async t => {
  const oldSelf = globalThis.self;
  globalThis.self = {};
  t.after(() => { if (oldSelf === undefined) delete globalThis.self; else globalThis.self = oldSelf; });
  const [{ ReadingMarkdown, MarkdownContent }, { ConversationReadingLinks }, { readableResourceLinks }] = await loadGuiModules(t, [
    '/src/components/local-agent/BufferedMarkdown.tsx', '/src/components/local-agent/useConversationBodyLinks.tsx',
    '/src/components/local-agent/resourceLinks.ts',
  ]);
  const dir = '/Users/test/Library/Application Support/Achbit-Debug-Experiments/T052/external-agent-sessions/abcd0123/work';
  const source = '目录 ' + dir + '，接着查看 /tmp/another/work。';
  const h = createElement;
  for (const content of [h(ReadingMarkdown, { text: source }), h(MarkdownContent, null, source)]) {
    const html = renderToStaticMarkup(h(ConversationReadingLinks, {sessionId:'child', language:'zh-CN'}, content));
    assert.ok(html.includes('href="' + dir + '"'));
    assert.ok(html.includes('href="/tmp/another/work"'));
    assert.equal([...html.matchAll(/<a\b/gu)].length, 2);
  }
  assert.doesNotMatch(renderToStaticMarkup(h(ReadingMarkdown, {text:source})), /<a\b/u);
  const quoted = 'Open “/tmp/A Folder” or /tmp/Base and /elsewhere/p.';
  const tree = readableResourceLinks({type:'root', children:[{type:'text',value:quoted}]});
  assert.deepEqual(tree.children.filter(n=>n.tagName==='a').map(n=>n.properties.href),
    ['/tmp/A Folder','/tmp/Base','/elsewhere/p']);
  for (const ending of ['」', '。', '）', '”']) {
    const sentence = '「回执（已核对）：真实工作目录 = ' + dir + ending;
    const linked = readableResourceLinks({type:'root', children:[{type:'text',value:sentence}]});
    const anchors = linked.children.filter(n=>n.tagName==='a');
    assert.equal(anchors.length,1);
    assert.equal(anchors[0].properties.href,dir);
    assert.equal(anchors[0].properties.title,dir);
    assert.equal(linked.children.at(-1).value,ending);
  }
  const { host, click, locations, errors } = await bodyLinks(t, '/Users/test/Library');
  await click(dir);
  assert.deepEqual(locations,[dir]);
  host.locatePath=undefined; // A remote conversation has no native local-directory capability.
  await click(dir);
  assert.deepEqual(locations,[dir]);
  assert.match(errors.at(-1),/desktop Host/);
});

test('slash-separated words remain intact beside real paths in conversation Markdown', async t => {
  const oldSelf = globalThis.self;
  globalThis.self = {};
  t.after(() => { if (oldSelf === undefined) delete globalThis.self; else globalThis.self = oldSelf; });
  const [{ ReadingMarkdown, MarkdownContent }, { ConversationReadingLinks }] = await loadGuiModules(t, [
    '/src/components/local-agent/BufferedMarkdown.tsx', '/src/components/local-agent/useConversationBodyLinks.tsx',
  ]);
  const words = ['青柚/松岚Q72/29', '松岚Q72/111/青柚', '年/月/日', 'cafe\u0301/a/b', '１２/３４/５６'];
  const source = words.join('，') + '。文件：/项目/说明.md，另见 [文档](/docs/guide.md)。';
  const h = createElement;
  for (const content of [h(ReadingMarkdown, { text: source }), h(MarkdownContent, null, source)]) {
    const html = renderToStaticMarkup(h(ConversationReadingLinks, { sessionId: 'child', language: 'zh-CN' }, content));
    for (const word of words) assert.ok(html.includes(word), word);
    assert.equal([...html.matchAll(/<a\b/gu)].length, 2);
    assert.match(html, /href="\/项目\/说明.md"/u);
    assert.match(html, /href="\/docs\/guide.md"/u);
  }
});

test('only scoped lists of standalone local files replace their bullets with decorative file icons', async t => {
  const oldSelf = globalThis.self;
  globalThis.self = {};
  t.after(() => { if (oldSelf === undefined) delete globalThis.self; else globalThis.self = oldSelf; });
  const [{ ReadingMarkdown, MarkdownContent }, { ConversationReadingLinks }] = await loadGuiModules(t, [
    '/src/components/local-agent/BufferedMarkdown.tsx', '/src/components/local-agent/useConversationBodyLinks.tsx',
  ]);
  const links = ['/work/A/save%20%231.md#L3C2', 'workspace://A/review.log', './report.md', '/work/A/remote.txt'];
  const labels = ['独立审查与提交记录', '完整必验日志', '实测与消耗对比', '远端回读记录'];
  const items = links.map((path, i) => '- [' + labels[i] + '](' + path + ')');
  const preview = createElement(MarkdownContent, { documentPreview:true }, items.join('\n'));
  assert.doesNotMatch(renderToStaticMarkup(createElement(ConversationReadingLinks,
    { sessionId:'child', language:'zh-CN' }, preview)), /data-file-links|data-ui-icon/u);
  for (const view of [text => createElement(ReadingMarkdown, { text }), text => createElement(MarkdownContent, null, text)]) {
    const render = text => renderToStaticMarkup(createElement(ConversationReadingLinks, {sessionId:'child', language:'zh-CN'}, view(text)));
    for (const separator of ['\n', '\n\n']) {
      const html = render(items.join(separator));
      assert.match(html, /<ul\b[^>]*data-file-links/u);
      assert.match(html, /<ul\b[^>]*role="list"/u);
      assert.deepEqual([...html.matchAll(/<a\b[^>]*href="([^"]+)"/gu)].map(m => m[1]), links);
      assert.deepEqual([...html.matchAll(/<svg\b[^>]*data-ui-icon="([^"]+)"[^>]*aria-hidden="true"/gu)].map(m => m[1]),
        ['artifact', 'terminal', 'artifact', 'file']);
      assert.deepEqual([...html.matchAll(/<\/svg>([^<]+)<\/a>/gu)].map(m => m[1]), labels);
    }
    for (const text of [items[0] + ' 的说明', items[0] + '\n- 普通文字', items[0] + '\n- [网页](https://example.org/file.md)',
      '1. [有序](/work/A/save.md)', '- [ ] [待办](/work/A/save.md)', '- [归档](artifact://A)', '- [目录](/work/A/)']) {
      assert.doesNotMatch(render(text), /data-file-links|data-ui-icon/u);
    }
    assert.doesNotMatch(renderToStaticMarkup(view(items.join('\n'))), /data-file-links|data-ui-icon/u);
  }
});

async function bodyLinks(t, root = '/work/A', source) {
  const [{ useConversationBodyLinks }, { useConversationHost }] = await loadGuiModules(t, [
    '/src/components/local-agent/useConversationBodyLinks.tsx', '/src/components/local-agent/ConversationHost.tsx',
  ]);
  const host = useConversationHost();
  const original = { resolveResource: host.resolveResource, locatePath: host.locatePath };
  const previousElement = globalThis.Element;
  class Anchor {
    constructor(href) { this.href = href; }
    closest() { return this; }
    getAttribute() { return this.href; }
    contains(element) { return element === this; }
  }
  globalThis.Element = Anchor;
  t.after(() => { Object.assign(host, original); globalThis.Element = previousElement; });
  const errors = [], locations = [], reads = [];
  const projection = { sessionId: 'session:test', workspaceBindings: [ { workspaceId: 'A' }, { workspaceId: 'B' } ], messages: [] };
  const offline = Object.assign(new Error('original root B unavailable'), { code: 'conversation_resource_unavailable' });
  const denied = Object.assign(new Error('original target permission denied'), { code: 'host_inspection_path_unavailable' });
  const missing = Object.assign(new Error('original target missing'), { code: 'host_inspection_path_not_found' });
  host.resolveResource = async (session, workspace, path) => {
    assert.equal(session, projection.sessionId); reads.push([workspace, path]);
    if (workspace === 'B') throw offline;
    if (path === '.') return { path: root, kind: 'directory' };
    if (path === 'denied') throw denied;
    if (path === 'missing') throw missing;
    return { path: root + '/' + path, kind: 'directory' };
  };
  host.locatePath = async path => { locations.push(path); };
  let open;
  function View() { open = useConversationBodyLinks(source ?? projection, 'en-US', message => errors.push(message), true).open; return null; }
  renderToStaticMarkup(createElement(View));
  function click(href, button = 0, onIcon = false) {
    const anchor = new Anchor(href);
    const target = onIcon ? Object.assign(new Anchor(), { closest: () => anchor }) : anchor;
    const event = { target, currentTarget: anchor, button, defaultPrevented: false, preventDefault() { this.defaultPrevented = true; } };
    const completed = open(event);
    assert.equal(event.defaultPrevented, true, 'do not follow this anchor in the browser');
    return completed;
  }
  return { host, errors, locations, reads, click };
}

test('file icons and their labels route to the same original file, with binary locations separate from external URLs', async t => {
  const { click, host, locations, errors } = await bodyLinks(t);
  const web = [], reads = [], opened = [];
  const previous = globalThis.window;
  globalThis.window = { dispatchEvent: event => opened.push(event.detail) };
  t.after(() => { if (previous === undefined) delete globalThis.window; else globalThis.window = previous; });
  t.mock.method(host, 'openExternalLink', async href => { web.push(href); });
  host.resolveResource = async (session, workspace, path, probe) => {
    if (path === '.') return { kind: 'directory', path: '/work/' + workspace };
    reads.push([session, workspace, path, probe]);
    return { kind: 'file', path: '/resolved/' + path, binary: probe && path === 'download' };
  };
  const url = 'https://example.org/dist.zip?view=1#details';
  await click(url);
  assert.deepEqual(web, [url]);
  assert.deepEqual(reads, []);
  for (const icon of [true, false]) await click('/work/A/save%20%231.md#L3C2', 0, icon);
  await click('workspace://A/dist%20%231.ZIP', 0, true);
  await click('/work/A/download');
  assert.deepEqual(errors.filter(Boolean), []);
  assert.deepEqual(locations, ['/resolved/dist #1.ZIP', '/resolved/download']);
  assert.deepEqual(opened, Array(2).fill({sessionId:'session:test', target:{kind:'workspace', workspaceId:'A',
    logicalPath:'save #1.md', canonicalPath:'/resolved/save #1.md', line:3, column:2}}));
  assert.deepEqual(reads, ['save #1.md', 'save #1.md', 'dist #1.ZIP', 'download'].map(path => ['session:test','A',path,path === 'download']));
  assert.deepEqual(web, [url]);
});

test('member mail with an unknown original working directory keeps relative links out of the current parent workspace', async t => {
  const { click, reads, locations, errors } = await bodyLinks(t, '/current-project', {sessionId:'session:test', absoluteOnly:true});
  await click('notes/relative.md');
  assert.deepEqual(reads,[]);
  assert.deepEqual(locations,[]);
  assert.match(errors.at(-1),/original folder/);
});

test('relative links continue to another workspace only on a genuine missing-path code', async t => {
  const { resolveLocalTargets } = await loadGuiModule(t, '/src/components/local-agent/resourceLinks.ts');
  const roots = [{ workspaceId: 'A', root: '/A' }, { workspaceId: 'B', root: '/B' }];
  const visited = [];
  const resolve = failure => resolveLocalTargets({ absolute: false, path: 'notes' }, roots, async workspaceId => {
    visited.push(workspaceId);
    if (workspaceId === 'A') throw failure;
    return { path: '/B/notes', kind: 'file' };
  });
  const invalid = Object.assign(new Error('unexpected response'), { code: ['conversation_resource_not_found'] });
  await assert.rejects(resolve(invalid), error => error === invalid);
  assert.deepEqual(visited, ['A']);
  for (const code of ['conversation_resource_not_found', 'host_inspection_path_not_found']) {
    const matches = await resolve(Object.assign(new Error('missing'), { code }));
    assert.deepEqual(matches.map(match => match.workspaceId), ['B']);
  }
});

test('an exact absolute link can use healthy A; unknown or denied targets never fall back to the OS', async t => {
  const { click, locations, reads, errors } = await bodyLinks(t);
  await click('/work/A/dir'); await tick();
  assert.deepEqual(locations, ['/work/A/dir']); assert.ok(reads.some(([w, p]) => w === 'A' && p === 'dir'));
  for (const [href, message] of [
    ['/work/A/denied', 'original target permission denied'], ['/work/A/missing', 'original target missing'],
    ['/work/B/dir', 'original root B unavailable'], ['/outside/file', 'original root B unavailable'],
    ['dir', 'original root B unavailable'],
  ]) {
    await click(href); await tick();
    assert.ok(errors.at(-1)?.includes(message), href + ': ' + errors.at(-1));
    assert.deepEqual(locations, ['/work/A/dir']);
  }
});

test('WebView2 drive links follow the bound Windows resource, not the external HTTP handler', async t => {
  const root = String.raw`\\?\E:\Work`;
  const { click, host, reads, locations, errors } = await bodyLinks(t, root);
  const external = [];
  t.mock.method(host, 'openExternalLink', async href => { external.push(href); });
  const base = 'http://achbit-gui.localhost/';
  const link = base + 'e:/Work/%E8%B5%84%E6%96%99%20%231?view=1#L12C3';
  await click(link);
  assert.deepEqual(external, [], 'the workspace link must never launch a browser');
  assert.ok(reads.some(([workspace, path]) => workspace === 'A' && path === '资料 #1'));
  assert.deepEqual(locations, [root + '/资料 #1']);
  await click(base + 'e:/Work/denied');
  assert.match(errors.at(-1), /original target permission denied/);
  assert.deepEqual(locations, [root + '/资料 #1']);
  const { parseLocalTarget, readableResourceLinks } = await loadGuiModule(t, '/src/components/local-agent/resourceLinks.ts');
  assert.deepEqual(parseLocalTarget(link), { path: 'e:/Work/资料 #1', absolute: true, line: 12, column: 3 });
  const tree = { type: 'root', children: [{ type: 'element', tagName: 'code', properties: {}, children: [{ type: 'text', value: link }] }] };
  assert.equal(readableResourceLinks(tree).children[0].properties.href, link, 'do not escape an already encoded URL a second time');
  const other = [base + 'index.html', 'http://localhost/e:/Work/dir', 'http://achbit-gui.localhost:8080/e:/Work/dir',
    'https://achbit-gui.localhost/e:/Work/dir', 'http://user@achbit-gui.localhost/e:/Work/dir'];
  for (const href of other) { assert.equal(parseLocalTarget(href), null); await click(href); }
  assert.deepEqual(external, other);
});

test('starting a click clears obsolete feedback; only the current native failure can publish an error', async t => {
  const { click, host, errors } = await bodyLinks(t);
  const gates = [];
  host.locatePath = path => new Promise((resolve, reject) => { gates.push({ path, resolve, reject }); });
  const start = async () => { click('workspace://A/dir'); await tick(); return gates.at(-1); };
  const first = await start(); first.reject(new Error('first actual rejection')); await tick();
  assert.match(errors.at(-1), /first actual rejection/);
  const notifications = errors.length;
  click('workspace://A/dir'); assert.deepEqual(errors.slice(notifications), [null], 'clear during the new event, not after its Host acknowledgement');
  await tick(); const retry = gates.at(-1);
  assert.notEqual(retry, first); assert.deepEqual(errors.slice(notifications), [null], 'no success notice while native work is pending');
  const third = await start(); third.reject(new Error('latest actual rejection')); await tick();
  assert.match(errors.at(-1), /latest actual rejection/);
  retry.resolve(); await tick(); assert.match(errors.at(-1), /latest actual rejection/, 'a late success cannot erase the latest rejection');
  const fourth = await start(), fifth = await start(); fifth.resolve(); await tick();
  const afterSuccess = [...errors]; fourth.reject(new Error('late failure')); await tick();
  assert.deepEqual(errors, afterSuccess); assert.equal(errors.at(-1), null);
});

test('empty main body links prevent navigation without a resource read or native action', async t => {
  const { click, reads, locations } = await bodyLinks(t);
  for (const button of [0, 1]) await click('', button);
  await tick(); assert.deepEqual(reads, []); assert.deepEqual(locations, []);
});

test('fixed JSON artifacts preserve exact bytes, including ordinary reports shaped like Host errors', async t => {
  const { readConversationArtifact } = await loadGuiModule(t, '/src/services/localAgentApi.ts');
  const envelope = '{ "ok":false,"error":"artifact_read_failed","message":"a recorded error","data":null }\n';
  const responses = [
    new Response(envelope, { headers: { 'Content-Type': 'application/json', 'Cache-Control': 'private, immutable' } }),
    new Response('{"error":"recorded metric"}\n', { headers: { 'Content-Type': 'application/json' } }),
    Response.json({ ok: false, error: 'artifact_not_found', message: 'original archive error', data: null }),
    new Response('original proxy error', { status: 502 }),
  ];
  installGuiFetch(t, async () => responses.shift());
  const read = () => readConversationArtifact('session:test', 'artifact:report');
  const blob = await read(); assert.equal(blob.type, 'application/json');
  assert.deepEqual(Buffer.from(await blob.arrayBuffer()), Buffer.from(envelope));
  assert.equal(await (await read()).text(), '{"error":"recorded metric"}\n');
  await assert.rejects(read(), error => error.code === 'artifact_not_found' && error.message.includes('original archive error'));
  await assert.rejects(read(), /original proxy error/);
  assert.equal(responses.length, 0);
});
