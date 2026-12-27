import assert from 'node:assert/strict';
import test from 'node:test';
import { InMemoryCommandJournal } from '../../../session-core/tests/support/memoryJournal.mjs';
import { DEFAULT_USER_SETTINGS } from '../../../protocol/dist/index.js';
import { loadGuiModelStore, loadGuiModule, loadGuiModules, installGuiFetch } from '../gui-projection-contract.mjs';
import {
  actorWith,
  fakeRunPreparation,
  emptyKernel,
  messageCommand,
  createSession,
  waitForProjection,
  waitUntil,
} from '../../../session-core/tests/local-agent-fixtures.mjs';

test('decision prose displays escaped paragraphs without rewriting code or raw content', async (t) => {
  const { formatDecisionProse } = await loadGuiModule(t, '/src/components/local-agent/streamingMarkdown.ts');
  const source = '请确认范围。\\n\\n保留源码。';
  assert.equal(formatDecisionProse(source), '请确认范围。\n\n保留源码。');
  assert.equal(source, '请确认范围。\\n\\n保留源码。');
  const protectedText = [
    '`printf "\\n\\n"`', '```sh\nprintf "\\n\\n"\n```',
    '    printf "\\n\\n"', '[path](https://example.test/\\n\\n)',
    'C:\\new\\next', 'Actual\n\nparagraph', String.raw`Literal \\n\\n`,
  ];
  for (const text of protectedText) assert.equal(formatDecisionProse(text), text);
  assert.equal(formatDecisionProse('Before\\n\\n`\\n\\n` and **after**'), 'Before\n\n`\\n\\n` and **after**');
  const { MarkdownContent } = await loadGuiModule(t, '/src/components/local-agent/BufferedMarkdown.tsx');
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const render = (decisionProse) => renderToStaticMarkup(createElement(MarkdownContent, { children: source, decisionProse }));
  assert.equal((render(true).match(/<p>/g) ?? []).length, 2);
  assert.match(render(false), /\\n\\n/);
});

test('browser annotations preserve the exact preview identity and separate the user comment', async (t) => {
  const { formatBrowserAnnotation } = await loadGuiModule(t, '/src/components/local-agent/browserReview.ts');
  const annotation = { id: 'annotation:1', mode: 'element', url: 'file:///input/interactive-test.html',
    title: 'Page', selector: '#btn', text: 'Page content', rect: { x: 1, y: 2, width: 3, height: 4 },
    viewport: { width: 800, height: 600, scrollX: 0, scrollY: 0 }, comment: 'Make this button white.' };
  for (const chinese of [true, false]) {
    const text = formatBrowserAnnotation(annotation, 'preview-12', chinese);
    const evidence = JSON.parse(text.split('\n').filter(line => line.startsWith('> ')).map(line => line.slice(2)).join('\n'));
    assert.equal(evidence.previewId, 'preview-12');
    assert.equal(evidence.url, annotation.url);
    assert.equal(evidence.selector, '#btn');
    assert.ok(text.endsWith('\n\n' + annotation.comment));
  }
});

test('streaming Markdown retains stable blocks and reconciles GFM and references on completion', async (t) => {
  const { StreamingMarkdownParser } = await loadGuiModule(t, '/src/components/local-agent/streamingMarkdown.ts');
  const parser = new StreamingMarkdownParser();
  const prefix = '# Result\n\nFirst paragraph.\n\nSecond paragraph.\n\n';
  const first = parser.update(prefix + 'Last', true);
  const next = parser.update(prefix + 'Last paragraph.\n\n```cpp\nint value', true);
  assert.equal(next[0], first[0], 'already displayed heading must retain its render block');
  const text = prefix + 'Last paragraph.\n\n```cpp\nint value = 1;\n```\n\n[Guide][guide]\n\n[guide]: https://example.com\n';
  const complete = parser.update(text, false);
  assert.equal(complete[0].key, first[0].key, 'completion must retain source keys');
  assert.deepEqual(complete, new StreamingMarkdownParser().update(text, false));
  assert.match(JSON.stringify(complete), /https:\/\/example.com/);
  const replacement = parser.update('Replacement\n\n| A | B |\n| - | - |\n| 1 | 2 |', true);
  assert.doesNotMatch(JSON.stringify(replacement), /First paragraph/);
  assert.match(JSON.stringify(replacement), /"tagName":"table"/);
});

test('late definitions update references without reverting settled code or diagrams to a draft', async t => {
  const { StreamingMarkdownParser } = await loadGuiModule(t, '/src/components/local-agent/streamingMarkdown.ts');
  for (const definition of ['[doc]: https://example.org/docs', '> [doc]: https://example.org/docs', '[^note]: 来源']) {
    const parser = new StreamingMarkdownParser();
    const start = '~~~mermaid\ngraph LR\nA --> B\n~~~\n\n~~~ts\nlet a = 1;\n~~~\n\n查看[说明][doc]或注释[^note]。\n\n继续。';
    const first = parser.update(start, true);
    const cited = start + '\n\n' + definition + '\n\n';
    for (const source of [cited, cited + '补充。']) {
      const current = parser.update(source, true);
      assert.equal(current[0], first[0]);
      assert.equal(current[1], first[1]);
      assert.ok(!current[0].streaming && !current[1].streaming);
      assert.match(JSON.stringify(current), definition.startsWith('[^') ? /来源/ : /https:\/\/example.org\/docs/);
    }
    const replaced = parser.update(cited.replace('B', 'C'), true);
    assert.notEqual(replaced[0], first[0]);
    assert.match(JSON.stringify(replaced[0]), /A --> C/);
    assert.ok(parser.update('~~~mermaid\ngraph LR\nA -->', true)[0].streaming);
    assert.ok(parser.update('[doc]: /test\n\n~~~achbit-preview\nartifact\n~~~\n\na\n\nb', true)[0].streaming);
  }
});

test('nested diagrams remain diagrams as links resolve without enabling an interactive preview early', async t => {
  const self = globalThis.self;
  globalThis.self = {};
  t.after(() => { if (self === undefined) delete globalThis.self; else globalThis.self = self; });
  const [{ MarkdownContent }, { PreviewArtifactsScope }] = await loadGuiModules(t, [
    '/src/components/local-agent/BufferedMarkdown.tsx', '/src/components/local-agent/InteractivePreview.tsx',
  ]);
  const { createElement: h } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const scope = { sessionId: 'session:preview', artifacts: [{ artifactId: 'artifact:sample', label: 'Sample', contentMode: 'fixed', contentType: 'text/html' }] };
  const contents = '[来源][ref]\n\n~~~mermaid\ngraph LR\nA --> B\n~~~\n\n~~~achbit-preview\nartifact://artifact:sample\n~~~';
  for (const prefix of ['> ', '  ']) {
    const quote = (prefix === '  ' ? '- 示例\n\n' : '') + contents.split('\n').map(line => prefix + line).join('\n');
    const text = quote + '\n\n正文\n\n后续\n\n[ref]: https://example.org/docs';
    const render = streaming => renderToStaticMarkup(h(PreviewArtifactsScope.Provider, { value: scope }, h(MarkdownContent, { streaming }, text)));
    const live = render(true);
    assert.match(live, /class="conversation-diagram"/);
    assert.match(live, /href="https:\/\/example.org\/docs"/);
    assert.match(live, /interactive-preview--pending/);
    assert.doesNotMatch(live, /data-preview-artifact/);
    assert.match(render(false), /data-preview-artifact="artifact:sample"/);
  }
});

test('worker and synchronous parsing retain original quote positions after compact formulas', async t => {
  const self = globalThis.self;
  let result;
  globalThis.self = { postMessage: message => { result = structuredClone(message); } };
  t.after(() => { if (self === undefined) delete globalThis.self; else globalThis.self = self; });
  const [{ StreamingMarkdownParser, completeMarkdown }] = await loadGuiModules(t, [
    '/src/components/local-agent/streamingMarkdown.ts', '/src/components/local-agent/markdownParser.worker.ts',
  ]);
  const text = '$$a\r\n+b$$\r\n\r\n$$b\r\n+c$$\r\n\r\n> [!NOTE]\r\n> 内容\r\n\r\n' + '正文'.repeat(12_000);
  globalThis.self.onmessage({ data: { text, decisionProse: false } });
  assert.ok(result.root);
  const worker = completeMarkdown(result.root);
  assert.deepEqual(new StreamingMarkdownParser().update(text, false), worker);
  const quote = worker.find(block => block.tree.children[0].tagName === 'blockquote');
  assert.equal(quote.tree.children[0].position.start.offset, text.indexOf('>') + 4);
  assert.equal(quote.tree.children[0].data.rawStart, text.indexOf('>'));
  const first = new StreamingMarkdownParser().update(text.slice(0, text.indexOf('正文')), true);
  assert.equal(first.find(block => block.tree.children[0].tagName === 'blockquote').tree.children[0].data.rawStart, text.indexOf('>'));
});

test('settled dollar fences and literals leave the live parser input with their source offsets intact', async t => {
  const [{ StreamingMarkdownParser }, { markdownGrammar }] = await loadGuiModules(t, [
    '/src/components/local-agent/streamingMarkdown.ts', '/src/components/local-agent/markdownGrammar.ts',
  ]);
  const calls = t.mock.method(markdownGrammar, 'parse');
  for (const head of ['~~~sh\necho $$\n~~~', '$$\nx=1\n$$', '$$x=1$$', '$$x=1\n+2$$', '`echo $$`', '\\$$']) {
    const parser = new StreamingMarkdownParser();
    const initial = head + '\n\n中文。\n\n下一段。\n\n';
    parser.update(initial, true);
    calls.mock.resetCalls();
    const text = initial + '$$y=2$$\n\n~~~ts\nconst a = 1;\n~~~\n\n末段。';
    const live = parser.update(text, true);
    assert.ok(calls.mock.calls.length > 0);
    assert.ok(calls.mock.calls.every(({ arguments: [input] }) => !input.startsWith(head)));
    const final = parser.update(text, false);
    assert.deepEqual(live.map(block => block.key), final.map(block => block.key));
    const html = JSON.stringify(live);
    assert.match(html, /y=2/);
    assert.match(html, /const a = 1;/);
  }
});

test('open code fences append literal lines and defer possible closers to Markdown', async t => {
  const [{ StreamingMarkdownParser }, { markdownGrammar }] = await loadGuiModules(t, [
    '/src/components/local-agent/streamingMarkdown.ts', '/src/components/local-agent/markdownGrammar.ts',
  ]);
  const calls = t.mock.method(markdownGrammar, 'parse');
  for (const fence of ['~~~', '````']) {
    const parser = new StreamingMarkdownParser();
    let source = fence + 'ts\r\n' + 'const x = 1;\r\n'.repeat(180);
    parser.update(source, true);
    for (const chunk of ['中文\r', '\n', 'x = "$$";\r\n\r\n', '🔎\t\n', '    ' + fence + '\n', fence.slice(1), 'x\n  ', fence, '\r\n\r\n**结束**']) {
      source += chunk;
      calls.mock.resetCalls();
      const live = parser.update(source, true);
      if (!chunk.includes(fence[0]) && live.length === 1) {
        assert.ok(calls.mock.calls.every(({ arguments: [input] }) => !input.includes('const x = 1;')));
      }
      assert.deepEqual(live, new StreamingMarkdownParser().update(source, true));
    }
    assert.deepEqual(parser.update(source, false), new StreamingMarkdownParser().update(source, false));
    for (const nested of ['> ', '- ', '  ']) {
      const prefix = nested + fence + 'js\n';
      parser.update(prefix, true);
      const text = prefix + nested + 'const a = 1;\n' + nested + fence;
      assert.deepEqual(parser.update(text, true), new StreamingMarkdownParser().update(text, true));
    }
  }
});

test('open fences after references grow without reparsing or replacing generated footnotes', async t => {
  const [{ StreamingMarkdownParser, completeMarkdown }, { markdownGrammar, parseMarkdown }] = await loadGuiModules(t, [
    '/src/components/local-agent/streamingMarkdown.ts', '/src/components/local-agent/markdownGrammar.ts',
  ]);
  const calls = t.mock.method(markdownGrammar, 'parse');
  for (const prefix of ['[link][ref]\n\n[ref]: guide.md', 'note[^1]\n\n[^1]: source']) {
    const parser = new StreamingMarkdownParser();
    const source = prefix + '\n\n$$x=1$$\n\n~~~ts\n' + 'const line = 1;\n'.repeat(180);
    parser.update(source, true);
    calls.mock.resetCalls();
    const next = source + 'console.log(line);\n';
    const live = parser.update(next, true);
    assert.equal(calls.mock.callCount(), 0);
    assert.deepEqual(live, new StreamingMarkdownParser().update(next, true));
    const closed = next + '~~~\n\n[more]: file.md';
    assert.deepEqual(parser.update(closed, true), new StreamingMarkdownParser().update(closed, true));
    assert.deepEqual(parser.update(closed, false), completeMarkdown(parseMarkdown(closed).root));
  }
});

test('Markdown table reading preserves streaming cells, source links and GFM alignment', async (t) => {
  const previousSelf = globalThis.self;
  globalThis.self = {};
  t.after(() => { if (previousSelf === undefined) delete globalThis.self; else globalThis.self = previousSelf; });
  const { StreamingMarkdownParser } = await loadGuiModule(t, '/src/components/local-agent/streamingMarkdown.ts');
  const { MarkdownContent } = await loadGuiModule(t, '/src/components/local-agent/BufferedMarkdown.tsx');
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const prefix = '# 参考实现\n\n第一段说明。\n\n第二段说明。\n\n';
  const header = '| 项目 | 许可 | 机制 | 对齐 |\n| :--- | --- | --- | ---: |\n';
  const row = '| [ObjectPool](https://example.com/pool) | BSD | `create/validate/destroy`，**原始语义** | 12 |\n';
  const end = '| Recycler | Apache-2.0 | `Recycler<T,Size,Align>` | 23 |\n\n公式 $i$ 与 [完整来源](https://example.com/reference)。';
  const parser = new StreamingMarkdownParser();
  const start = parser.update(prefix + header, true);
  const partial = parser.update(prefix + header + row.slice(0, row.indexOf('destroy') + 3), true);
  const streamed = parser.update(prefix + header + row + end, true);
  assert.equal(partial[0], start[0], 'table growth must retain the frozen heading');
  assert.equal(streamed[0], start[0], 'later prose must retain the frozen heading');
  const tableKey = (blocks) => blocks.find((block) => block.tree.children.some((node) => node.type === 'element' && node.tagName === 'table')).key;
  assert.equal(tableKey(start), tableKey(partial));
  assert.equal(tableKey(start), tableKey(streamed));
  const text = prefix + header + row + end;
  const final = parser.update(text, false);
  assert.equal(tableKey(final), tableKey(start));
  assert.deepEqual(final, new StreamingMarkdownParser().update(text, false));
  const settled = renderToStaticMarkup(createElement(MarkdownContent, { children: text }));
  const received = renderToStaticMarkup(createElement(MarkdownContent, { children: text, streaming: true }));
  const tableHtml = (html) => html.match(/<table>[\s\S]*?<\/table>/)[0];
  assert.equal(tableHtml(received), tableHtml(settled), 'a complete streamed table and its settled view contain identical cells');
  assert.equal((settled.match(/<table>/g) ?? []).length, 1, 'a closed expanded view must not duplicate the table');
  assert.equal((settled.match(/<tr>/g) ?? []).length, 3);
  assert.equal((settled.match(/<td[ >]/g) ?? []).length, 8);
  assert.match(settled, /style="text-align:right"/);
  assert.match(settled, /href="https:\/\/example.com\/pool"/);
  assert.match(settled, /<code>create\/<wbr\/>validate\/<wbr\/>destroy<\/code>/);
  assert.match(settled, /<code>Recycler&lt;T,Size,Align&gt;<\/code>/);
  assert.match(settled, /<strong>原始语义<\/strong>/);
  assert.match(settled, /class="katex"/);
});

test('draft and committed provider text occupy the same round and row identity', async (t) => {
  const { conversationRounds } = await loadGuiModule(t, '/src/components/local-agent/conversationItems.ts');
  const user = { type: 'message', sequence: 1, value: { messageId: 'user:1', role: 'user', content: 'Continue' } };
  const draft = { type: 'text', block: { streamId: 'stream:answer', kind: 'message', content: 'Answer', outputIndex: 0 } };
  const before = conversationRounds([user], [draft], 'run:1');
  const answer = { type: 'message', sequence: 5, streamId: 'stream:answer', value: { messageId: 'answer:1', role: 'assistant', runId: 'run:1', content: 'Answer' } };
  const after = conversationRounds([user, answer], [draft], 'run:1');
  assert.equal(after.at(-1).key, before.at(-1).key);
  assert.equal(after.at(-1).rows[0].key, before.at(-1).rows[0].key);
  assert.equal(after.at(-1).rows.length, 1, 'commit and residual draft must not duplicate text');
});

test('small deltas coalesce without simulating keystrokes or delaying a whole phrase', async t => {
  const { StreamingTextBuffer } = await loadGuiModule(t, '/src/components/local-agent/streamingText.ts');
  const buffer = new StreamingTextBuffer('已检查');
  buffer.update('已检查侧', 10);
  assert.equal(buffer.advance(26), '已检查');
  buffer.update('已检查侧栏', 28);
  assert.equal(buffer.advance(58), '已检查侧栏');
  buffer.update('已检查侧栏。', 65);
  assert.equal(buffer.advance(80), '已检查侧栏。');
  buffer.update('已检查侧栏。以下是四项测试结果', 85);
  assert.equal(buffer.advance(101), '已检查侧栏。以下是四项测试结果');
  assert.equal(buffer.complete, true);
});

test('medium bursts advance evenly across frames without dumping their tail or extending the window', async t => {
  const { StreamingTextBuffer } = await loadGuiModule(t, '/src/components/local-agent/streamingText.ts');
  const buffer = new StreamingTextBuffer('已收到');
  const text = buffer.text + '均匀展示接下来的一段文字'.repeat(5);
  buffer.update(text, 0);
  const lengths = [30, 60, 90, 120].map(now => buffer.advance(now).length - 3);
  assert.deepEqual(lengths, [15, 30, 45, 60]);
  assert.equal(buffer.text, text);

  buffer.update(text + '新'.repeat(48), 140);
  assert.equal(buffer.advance(170), text + '新'.repeat(12));
  buffer.update(text + '新'.repeat(60), 180);
  assert.equal(buffer.advance(200), text + '新'.repeat(28));
  assert.equal(buffer.advance(260), text + '新'.repeat(60));
  assert.ok(buffer.complete);
});

test('streamed text advances between snapshots and catches up without a character-rate backlog', async (t) => {
  const { StreamingTextBuffer } = await loadGuiModule(t, '/src/components/local-agent/streamingText.ts');
  const buffer = new StreamingTextBuffer();
  let source = 'A received paragraph. '.repeat(80);
  buffer.update(source, 0);
  let previous = '';
  for (const time of [16, 32, 48, 64, 80, 96]) {
    if (time === 64) { source += 'More received text. '.repeat(40); buffer.update(source, time); }
    const shown = buffer.advance(time);
    assert.ok(shown.startsWith(previous) && shown.length > previous.length);
    assert.ok(source.startsWith(shown) && shown.length < source.length);
    previous = shown;
  }
  assert.equal(buffer.advance(120), source, 'new arrivals must not extend the pending display deadline');
  assert.equal(buffer.complete, true);
  buffer.update(source + ' Next chunk.', 200);
  assert.equal(buffer.advance(320), source + ' Next chunk.');
  buffer.update('Authoritative replacement.', 330);
  assert.equal(buffer.text, 'Authoritative replacement.');
  assert.equal(buffer.advance(400), 'Authoritative replacement.', 'replacement must discard the previous tail');
});

test('streamed text keeps Unicode pairs intact and settled history displays immediately', async (t) => {
  const { StreamingTextBuffer } = await loadGuiModule(t, '/src/components/local-agent/streamingText.ts');
  const text = '中文🙂🚀，代码与公式。';
  const buffer = new StreamingTextBuffer();
  buffer.update(text, 0);
  for (let time = 1; time <= 120; time += 1) {
    const shown = buffer.advance(time);
    assert.equal(shown, [...shown].filter((character) => !/^[\uD800-\uDFFF]$/u.test(character)).join(''));
    assert.ok(text.startsWith(shown));
  }
  assert.equal(buffer.text, text);
  const history = new StreamingTextBuffer(text);
  assert.equal(history.text, text);
  assert.equal(history.complete, true);
});

test('the main conversation observes changes only after Host readiness and releases observation on unmount', async (t) => {
  const { startConversationUpdates } = await loadGuiModule(t, '/src/components/local-agent/useConversationUpdates.ts');
  let subscriptions = 0, signal, reject, refreshes = 0;
  const errors = [];
  const refresh = async () => { refreshes++; };
  const watch = (sessionId, receivedSignal, read) => {
    assert.equal(sessionId, null, 'sidebar and child changes can affect the current projection');
    subscriptions++; signal = receivedSignal;
    assert.equal(read, refresh);
    return new Promise((_resolve, fail) => { reject = fail; });
  };
  startConversationUpdates(refresh, false, error => errors.push(error), watch)();
  assert.equal(subscriptions, 0, 'disconnected Hosts do not subscribe or read');
  let stop = startConversationUpdates(refresh, true, error => errors.push(error), watch);
  assert.equal(subscriptions, 1);
  assert.equal(refreshes, 0, 'the event observer owns the initial read boundary');
  reject(new Error('original observation failure'));
  await Promise.resolve();
  assert.deepEqual(errors, ['original observation failure']);
  assert.equal(subscriptions, 1, 'a failure does not start automatic polling or reconnect');
  stop(); assert.equal(signal.aborted, true);
  stop = startConversationUpdates(refresh, true, error => errors.push(error), watch);
  assert.equal(subscriptions, 2, 'an explicit retry can create a fresh subscription');
  stop(); reject(new Error('aborted read')); await Promise.resolve();
  assert.deepEqual(errors, ['original observation failure']);
});

test('unchanged status snapshots do not publish redundant GUI state updates', async (t) => {
  installGuiFetch(t, async (url) => {
    assert.equal(url.pathname, '/api/conversation/statuses');
    return Response.json({ ok: true, data: [] });
  });
  const store = await loadGuiModelStore(t);
  let publications = 0;
  const unsubscribe = store.subscribe(() => { publications += 1; });
  t.after(unsubscribe);
  await store.getState().refresh();
  await store.getState().refresh();
  assert.equal(publications, 0);
  store.setState({ statusError: 'Status request failed', error: 'Retained command failure', errorSource: 'command' });
  await store.getState().refresh();
  assert.equal(store.getState().statusError, null, 'a successful refresh clears only its previous status error');
  assert.equal(store.getState().error, 'Retained command failure');
  assert.equal(publications, 2);
});

test('round change totals use first before and final after, without summing repeated edits', async (t) => {
  const { changedFiles, readRoundChange } = await loadGuiModule(t, '/src/components/local-agent/fileChangeSummary.ts');
  const { calculateChangedLines: countChangedLines } = await loadGuiModule(t, '/src/components/local-agent/fileChangeLineCounts.ts');
  const change = { workspaceId: 'workspace:1', path: 'src/pool.cpp', kind: 'modify', before: { exists: true }, after: { exists: true } };
  const activity = (recordId) => ({ tool: { recordId, fileChanges: [change] } });
  const files = changedFiles([activity('edit:1'), activity('edit:2'), activity('edit:2')]);
  assert.equal(files.length, 1);
  assert.equal(files[0].changes.length, 2);
  const read = async (_session, recordId) => ({ workspaceId: change.workspaceId, path: change.path,
    before: recordId === 'edit:1' ? 'original\n' : 'temporary\n',
    after: recordId === 'edit:1' ? 'temporary\n' : 'original\nadded\n',
  });
  const round = await readRoundChange(read, 'session:1', files[0], new AbortController().signal);
  assert.deepEqual(await countChangedLines(round.before, round.after), { added: 1, removed: 0 });
  assert.deepEqual(await countChangedLines(null, 'new\nfile\n'), { added: 2, removed: 0 });
  assert.deepEqual(await countChangedLines('removed\n', null), { added: 0, removed: 1 });
});

test('binary changes do not interrupt text totals and immutable line statistics are cached per revision', async (t) => {
  const { readFileChange } = await loadGuiModule(t, '/src/services/localAgentApi.ts');
  const { changedFiles, readChangeStatistics } = await loadGuiModule(t, '/src/components/local-agent/fileChangeSummary.ts');
  const { calculateChangedLines } = await loadGuiModule(t, '/src/components/local-agent/fileChangeLineCounts.ts');
  const calls = [];
  let unavailable = true;
  installGuiFetch(t, (_url, init) => {
    const { recordId } = JSON.parse(init.body);
    calls.push(recordId);
    if (recordId === 'binary') return Response.json({ ok: false, error: 'file_change_binary_content', message: 'bin/demo 是二进制文件。' });
    if (recordId === 'missing' && unavailable) return Response.json({ ok: false, error: 'file_change_content_unavailable', message: 'snapshot missing' });
    return Response.json({ ok: true, data: { workspaceId: 'workspace:1', path: `${recordId}.txt`, before: null, after: 'one\ntwo\n' } });
  });
  const files = changedFiles(['first', 'binary', 'last', 'missing'].map((recordId) => ({ tool: { recordId, fileChanges: [{ workspaceId: 'workspace:1', path: `${recordId}.txt`, kind: 'create', before: { exists: false }, after: { exists: true } }] } })));
  const count = async (before, after) => calculateChangedLines(before, after);
  const signal = new AbortController().signal;
  const values = [];
  for (const file of files.slice(0, 3)) values.push(await readChangeStatistics(readFileChange, 'session:counts', file, signal, count));
  assert.deepEqual(values, [{ kind: 'text', counts: { added: 2, removed: 0 } }, { kind: 'binary' }, { kind: 'text', counts: { added: 2, removed: 0 } }]);
  for (const file of files.slice(0, 3)) await readChangeStatistics(readFileChange, 'session:counts', file, signal, count);
  assert.deepEqual(calls, ['first', 'binary', 'last'], 'switching cards reuses classifications without reading or diffing again');
  await assert.rejects(readChangeStatistics(readFileChange, 'session:counts', files[3], signal, count), /snapshot missing/);
  unavailable = false;
  assert.equal((await readChangeStatistics(readFileChange, 'session:counts', files[3], signal, count)).kind, 'text', 'failed reads are not cached as success');
  await readChangeStatistics(readFileChange, 'session:other', files[0], signal, count);
  assert.equal(calls.at(-1), 'first', 'separate sessions do not share results');
});

test('line statistics compute full-file creation, deletion and replacement without per-edit timers', async (t) => {
  const { calculateChangedLines } = await loadGuiModule(t, '/src/components/local-agent/fileChangeLineCounts.ts');
  const source = Array.from({ length: 1200 }, (_, index) => `line ${index}\n`).join('');
  const replacement = Array.from({ length: 400 }, (_, index) => `replacement ${index}\n`).join('');
  assert.deepEqual(calculateChangedLines(null, source), { added: 1200, removed: 0 });
  assert.deepEqual(calculateChangedLines(source, null), { added: 0, removed: 1200 });
  assert.deepEqual(calculateChangedLines(source, source), { added: 0, removed: 0 });
  assert.deepEqual(calculateChangedLines(source, replacement), { added: 400, removed: 1200 });
  assert.deepEqual(calculateChangedLines(null, ''), { added: 0, removed: 0 });
  assert.deepEqual(calculateChangedLines(null, 'first\r\nsecond'), { added: 2, removed: 0 });
  assert.deepEqual(calculateChangedLines('first\r\nsecond\r\n', null), { added: 0, removed: 2 });
  assert.deepEqual(calculateChangedLines('unchanged', 'unchanged\n'), { added: 1, removed: 1 });
});


test('disabled model bindings survive catalog refresh and cannot submit a new run', async (t) => {
  const profiles = [
    { id: 'profile:bound', name: 'Bound model', enabled: false, thinking: 'enabled' },
    { id: 'profile:available', name: 'Available model', enabled: true, thinking: 'enabled' },
  ];
  installGuiFetch(t, async (url) => {
    assert.equal(url.pathname, '/api/llm/profiles');
    return Response.json({ ok: true, data: { profiles, defaultProfileId: profiles[0].id } });
  });
  const store = await loadGuiModelStore(t);
  store.setState({ sessionId: 'session:bound', selectedProfileId: profiles[0].id });
  await store.getState().refreshProfiles();
  assert.equal(store.getState().selectedProfileId, profiles[0].id);
  assert.equal(store.getState().defaultProfileId, profiles[0].id);
  assert.deepEqual(store.getState().profiles, profiles);
  await assert.rejects(store.getState().sendMessage('Continue.'), /llm_profile_unavailable/);
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const { default: Selector } = await loadGuiModule(t, '/src/components/local-agent/SessionModelSelector.tsx');
  const html = renderToStaticMarkup(createElement(Selector, {
    language: 'zh-CN', profiles, selectedProfileId: profiles[0].id,
    contextUsage: null, contextCompositions: [], reasoningEffortOverride: null,
  }));
  assert.match(html, /Bound model · 已停用/);
  store.getState().startNewSession();
  assert.equal(store.getState().selectedProfileId, profiles[0].id, 'an invalid configured default remains visible');
});

test('polling and command reconciliation read draft snapshots in order at the same revision', async (t) => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:ordered-draft';
  await createSession(journal, sessionId);
  const provider = { async *stream(_request, signal) {
    if (!signal.aborted) await new Promise((resolve) => signal.addEventListener('abort', resolve, { once: true }));
  } };
  const actor = actorWith(journal, sessionId, provider, emptyKernel(), fakeRunPreparation().port, 'ordered-draft');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:ordered-start', 'Plan the work.'));
  const base = structuredClone(await waitForProjection(actor, (value) => Boolean(value.assistantDraft)));
  base.assistantDraft.planPreview = { callIndex: 0, providerCallId: 'call:ordered-plan', title: 'Plan', summary: '', steps: ['Read source'], truncated: false };
  const latest = structuredClone(base);
  latest.assistantDraft.planPreview.steps.push('Verify behavior');
  let releaseOld;
  const held = new Promise((resolve) => { releaseOld = resolve; });
  let releaseCommand;
  const commandHeld = new Promise((resolve) => { releaseCommand = resolve; });
  t.after(releaseCommand);
  let reads = 0;
  let commands = 0;
  installGuiFetch(t, async (url, init) => {
    if (url.pathname === '/api/llm/profiles') {
      assert.equal(init.method ?? 'GET', 'GET', 'existing Session selection reads back acknowledged defaults; it never duplicates the Host write');
      return Response.json({ ok: true, data: { profiles: [{ id: 'profile:test', enabled: true, reasoningEffort: commands === 1 ? 'low' : 'high' }], defaultProfileId: 'profile:test' } });
    }
    if (url.pathname === '/api/user-settings') {
      assert.equal(init.method ?? 'GET', 'GET');
      return Response.json({ ok: true, data: { settings: DEFAULT_USER_SETTINGS, runtimeSettings: DEFAULT_USER_SETTINGS, storePath: 'fixture' } });
    }
    if (url.pathname === '/api/conversation/statuses') return Response.json({ ok: true, data: [
      { sessionId, revision: base.revision, run: { runId: base.run.runId, status: base.run.status } },
    ] });
    if (url.pathname.endsWith('/commands')) {
      assert.equal(init.signal, undefined, 'view navigation does not own command cancellation');
      commands += 1;
      if (commands === 2) await commandHeld;
      const command = JSON.parse(init.body);
      assert.equal(command.sessionId, sessionId);
      return Response.json({ ok: true, data: { schemaVersion: 'achbit.command-reply.v3', sessionId, commandId: command.commandId, status: 'accepted', revision: base.revision } });
    }
    assert.ok(url.pathname.endsWith('/projection'));
    reads += 1;
    if (reads === 1) { await held; return Response.json({ ok: true, data: base }); }
    return Response.json({ ok: true, data: latest });
  });
  const store = await loadGuiModelStore(t);
  store.setState({ sessionId, projection: base, selectedProfileId: 'profile:test', profiles: [
    { id: 'profile:test', enabled: true, thinking: 'enabled' },
  ] });
  const polling = store.getState().refresh();
  await waitUntil(() => reads === 1);
  const saving = store.getState().selectModel('profile:test', 'low');
  await waitUntil(() => commands === 1);
  assert.equal(reads, 1, 'the post-command read waits for the earlier in-flight read');
  releaseOld();
  await Promise.all([polling, saving]);
  assert.equal(store.getState().error, null);
  assert.equal(reads, 2);
  assert.deepEqual(store.getState().projection.assistantDraft.planPreview.steps, ['Read source', 'Verify behavior']);
  assert.equal(store.getState().projection.revision, base.revision);
  await store.getState().refresh();
  assert.equal(reads, 3, 'running drafts are read even when the status revision matches the cache');
  const savingWhileLeaving = store.getState().selectModel('profile:test', 'high');
  await waitUntil(() => commands === 2);
  store.getState().startNewSession();
  releaseCommand();
  await savingWhileLeaving;
  assert.equal(reads, 4, 'the command finishes its own reconciliation after the view leaves');
  assert.equal(store.getState().sessionId, null);
  assert.equal(store.getState().projection, null, 'the command reply cannot restore the departed view');
});

test('desktop startup diagnostics render the Host failure and log reference verbatim', async (t) => {
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const { HostStartupDiagnostic } = await loadGuiModule(t, '/src/components/shared/HostStartupDiagnostic.tsx');
  const status = { phase: 'failed', code: 'host_startup_process_exited',
    message: 'Kernel exited: exit status: 71', diagnosticRef: '/runtime/logs/startup.log' };
  const html = renderToStaticMarkup(createElement(HostStartupDiagnostic, { status, language: 'zh-CN' }));
  assert.match(html, /Kernel exited: exit status: 71/);
  assert.match(html, /\/runtime\/logs\/startup.log/);
  assert.equal(renderToStaticMarkup(createElement(HostStartupDiagnostic, { status: { ...status, phase: 'ready' }, language: 'zh-CN' })), '');
  const workspaceFailure = renderToStaticMarkup(createElement(HostStartupDiagnostic, {
    status: { ...status, phase: 'ready' }, workspaceError: 'Workspace open denied: /workspace/default',
    language: 'zh-CN', onRetry() {},
  }));
  assert.match(workspaceFailure, /Workspace open denied: \/workspace\/default/);
  assert.match(workspaceFailure, /role="alert"/);
  assert.doesNotMatch(workspaceFailure, /host_startup_process_exited|startup.log|<button/);
});
