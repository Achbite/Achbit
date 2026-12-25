import assert from 'node:assert/strict';
import test from 'node:test';
import { InMemoryCommandJournal } from '../../../session-core/tests/support/memoryJournal.mjs';
import { loadGuiModelStore, loadGuiModule, loadGuiModules, installGuiFetch } from '../gui-projection-contract.mjs';
import {
  workspaceBinding,
  actorWith,
  fakeRunPreparation,
  emptyKernel,
  providerEvent,
  createSession,
  waitForProjection,
} from '../../../session-core/tests/local-agent-fixtures.mjs';

test('paste detection preserves Unicode text and derives only a display title', async (t) => {
  const { isLongPastedText, pastedTextTitle } = await loadGuiModule(t, '/src/services/pastedText.ts');
  assert.equal(isLongPastedText('ordinary question'), false);
  const text = '文档标题\n' + '原文🙂\n'.repeat(5000);
  assert.equal(isLongPastedText(text), true);
  assert.equal(pastedTextTitle(text), '文档标题');
  assert.ok(text.endsWith('原文🙂\n'));
});

test('large GUI input uploads the complete text and submits only the resulting resource reference', async (t) => {
  const api = await loadGuiModule(t, '/src/services/localAgentApi.ts');
  const content = '  完整输入🙂\n'.repeat(10000);
  const reference = { referenceId: 'input:one', workspaceId: 'workspace:input', logicalPath: 'user-input.txt', displayName: '完整输入🙂', kind: 'file', mediaType: 'text/plain', byteLength: Buffer.byteLength(content), source: 'pastedText' };
  const seen = [];
  installGuiFetch(t, (url, init) => {
    seen.push(url.pathname);
    if (url.pathname.includes('/input-resources/')) {
      assert.equal(init.body, content);
      return Response.json({ ok: true, data: { text: '', reference } });
    }
    const command = JSON.parse(init.body);
    assert.equal(command.text, '', 'transport guidance must not replace the displayed user message');
    assert.deepEqual(command.filesystemReferences, [reference]);
    assert.ok(Buffer.byteLength(init.body) < 2000);
    return Response.json({ ok: true, data: { schemaVersion: 'achbit.command-reply.v3', commandId: command.commandId, sessionId: command.sessionId, status: 'accepted', revision: 1 } });
  });
  await api.submitLocalAgentCommand({ schemaVersion: 'achbit.command.v3', type: 'message.submit', commandId: 'command:upload', sessionId: 'session:upload', text: content });
  assert.equal(seen.length, 2);
});

test('implicit UTF-8 text uploads share the eight attachment slots for messages and focus', async t => {
  const { submitLocalAgentCommand } = await loadGuiModule(t, '/src/services/localAgentApi.ts');
  const reference = i => ({ referenceId: 'ref:' + i, workspaceId: 'workspace:input', logicalPath: i + '.txt',
    displayName: i + '.txt', kind: 'file', mediaType: 'text/plain', byteLength: 32769 });
  const limit = '文'.repeat(10922) + 'aa';
  const calls = [];
  installGuiFetch(t, (url, init) => {
    if (url.pathname.includes('/input-resources/')) {
      calls.push('upload');
      return Response.json({ ok: true, data: { reference: reference('text') } });
    }
    const command = JSON.parse(init.body);
    calls.push(command.filesystemReferences.length);
    return Response.json({ ok: true, data: { schemaVersion: 'achbit.command-reply.v3', commandId: command.commandId,
      sessionId: command.sessionId, status: 'accepted', revision: 1 } });
  });
  for (const type of ['message.submit', 'context.focus']) {
    const submit = (n, text) => submitLocalAgentCommand({ schemaVersion: 'achbit.command.v3', type, sessionId: 'session:limit',
      commandId: 'command:limit', [type === 'message.submit' ? 'text' : 'task']: text,
      filesystemReferences: Array.from({ length: n }, (_, i) => reference(i)) });
    await submit(8, limit);
    await submit(7, limit + 'x');
    await assert.rejects(submit(8, limit + 'x'), /message_filesystem_reference_limit/u);
    assert.deepEqual(calls.splice(0), [8, 'upload', 8]);
  }
});

test('over-limit text fails before draft creation and pasted uploads', async t => {
  const store = await loadGuiModelStore(t);
  const calls = [];
  installGuiFetch(t, url => { calls.push(url.pathname); throw new Error('unexpected request'); });
  const pastes = Array.from({ length: 8 }, (_, i) => ({ inputId: 'paste:' + i, text: 'sample' }));
  await assert.rejects(store.getState().sendMessage('文'.repeat(11000), [], [], pastes), /message_filesystem_reference_limit/u);
  assert.deepEqual(calls, []);
  const { localizedError } = await loadGuiModule(t, '/src/i18n.ts');
  assert.equal(store.getState().error, 'message_filesystem_reference_limit');
  assert.match(localizedError('zh-CN', store.getState().error), /长文本/u);
  assert.match(localizedError('en-US', store.getState().error), /long text/iu);
});

test('GUI submits an image-only message and keeps its bound attachment', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:image-only-gui';
  await createSession(journal, sessionId, [workspaceBinding]);
  const image = { referenceId: 'reference:screen', workspaceId: 'workspace:screen', logicalPath: 'screen.png',
    displayName: 'screen.png', kind: 'file', mediaType: 'image/png', byteLength: 8 };
  const requests = [], commands = [];
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    requests.push(request);
    yield providerEvent(request.requestId, 'text.delta', { text: 'Image received.' });
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel(), fakeRunPreparation().port, 'image-only-gui');
  t.after(() => actor.dispose());
  installGuiFetch(t, async (url, init) => {
    if (url.pathname.endsWith('/filesystem-references/resolve')) return Response.json({ ok: true, data: [image] });
    if (url.pathname.endsWith('/commands')) {
      const command = JSON.parse(init.body); commands.push(command);
      return Response.json({ ok: true, data: await actor.submit(command) });
    }
    if (url.pathname.endsWith('/projection')) return Response.json({ ok: true, data: await actor.snapshot() });
    if (url.pathname.endsWith('/catalog')) return Response.json({ ok: true, data: { projects: [], sessions: [] } });
    if (url.pathname.endsWith('/plugins')) return Response.json({ ok: true, data: { revision: 'plugins:images', plugins: [] } });
    throw new Error(`unexpected_gui_request:${url.pathname}`);
  });
  const store = await loadGuiModelStore(t);
  store.setState({ sessionId, projection: await actor.snapshot(), selectedProfileId: 'profile:test', profiles: [{ id: 'profile:test', enabled: true }] });
  await store.getState().sendMessage('', [{ path: '/pictures/screen.png', kind: 'file' }]);
  assert.equal(commands[0].text, '');
  assert.deepEqual(commands[0].filesystemReferences, [image]);
  const completed = await waitForProjection(actor, value => value.run?.status === 'completed');
  assert.deepEqual(completed.messages[0].filesystemReferences, [image]);
  assert.equal(requests[0].messages.find(message => message.images)?.images[0].workspaceId, image.workspaceId);
  await assert.rejects(store.getState().sendMessage(''), /message_empty/);
});

test('GUI composer submits slash text through the real store and Session with its original text and references', async t => {
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const journal = new InMemoryCommandJournal(), sessionId = 'session:slash-input';
  await createSession(journal, sessionId, [workspaceBinding]);
  const reference = { referenceId: 'reference:directory', workspaceId: 'workspace:directory', logicalPath: '.',
    displayName: 'workspace', kind: 'directory' };
  const commands = [];
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    yield providerEvent(request.requestId, 'text.delta', { text: 'Received.' });
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel(), fakeRunPreparation().port, 'slash-input');
  t.after(() => actor.dispose());
  installGuiFetch(t, async (url, init) => {
    if (url.pathname.endsWith('/filesystem-references/resolve')) return Response.json({ ok: true, data: [reference] });
    if (url.pathname.endsWith('/commands')) {
      const command = JSON.parse(init.body); commands.push(command);
      return Response.json({ ok: true, data: await actor.submit(command) });
    }
    if (url.pathname.endsWith('/projection')) return Response.json({ ok: true, data: await actor.snapshot() });
    if (url.pathname.endsWith('/catalog')) return Response.json({ ok: true, data: { projects: [], sessions: [] } });
    if (url.pathname.endsWith('/plugins')) return Response.json({ ok: true, data: { revision: 'plugins:slash', plugins: [] } });
    throw new Error(`unexpected_gui_request:${url.pathname}`);
  });
  const [{ useLocalAgentStore: store }, { useAgentComposer }] = await loadGuiModules(t, [
    '/src/state/localAgentStore.ts', '/src/components/local-agent/useAgentComposer.ts',
  ]);
  const previousStorage = globalThis.sessionStorage, previousDocument = globalThis.document;
  let draft, composer;
  globalThis.document = { activeElement: null };
  globalThis.sessionStorage = {
    getItem: () => JSON.stringify({ draft, pastedTexts: [], pastedImages: [],
      filesystemPaths: [{ path: '/remote/workspace', kind: 'directory' }], pluginSelections: [] }),
    setItem() {},
  };
  t.after(() => {
    if (previousStorage === undefined) delete globalThis.sessionStorage; else globalThis.sessionStorage = previousStorage;
    if (previousDocument === undefined) delete globalThis.document; else globalThis.document = previousDocument;
  });
  function Probe() { composer = useAgentComposer('zh-CN', () => {}); return null; }
  for (const text of ['/Users/example/file.txt 请检查\n保留正文  ', '/tmp', '/unknown 请解释这个名字',
    '/model 是什么意思？', ' /new', '\t/focus 讨论命令', ' /reply 1']) {
    draft = text;
    store.setState({ sessionId, projection: await actor.snapshot(), selectedProfileId: 'profile:test',
      profiles: [{ id: 'profile:test', enabled: true, thinking: 'disabled' }] });
    Object.assign(store.getInitialState(), store.getState());
    renderToStaticMarkup(createElement(Probe));
    assert.equal(composer.canSend, true, text);
    await composer.submitDraft();
    assert.equal(store.getState().error, null, text);
    const command = commands.at(-1);
    assert.equal(command.type, 'message.submit', text);
    assert.equal(command.text, text);
    assert.deepEqual(command.filesystemReferences, [reference]);
    const completed = await waitForProjection(actor, value => value.run?.status === 'completed');
    const message = completed.messages.filter(message => message.role === 'user').at(-1);
    assert.equal(message.content, text);
    assert.deepEqual(message.filesystemReferences, [reference]);
    assert.equal(store.getState().sessionId, sessionId, 'escaped /new keeps the conversation');
  }
  assert.equal(commands.length, 7);
});

test('GUI submission keeps the ordinary message separate from pasted text references', async (t) => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:pasted-message';
  await createSession(journal, sessionId, [workspaceBinding]);
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    yield providerEvent(request.requestId, 'assistant.message', { messageId: 'answer:pasted', content: 'Received.' });
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel(), fakeRunPreparation().port, 'pasted');
  t.after(() => actor.dispose());
  const reference = { referenceId: 'reference:pasted', workspaceId: 'workspace:pasted', logicalPath: 'user-input.txt',
    displayName: '长文标题', kind: 'file', mediaType: 'text/plain', byteLength: 40000, source: 'pastedText' };
  const content = '长文内容'.repeat(10000);
  const commands = [];
  const catalog = { projects: [], sessions: [] };
  installGuiFetch(t, async (url, init) => {
    if (url.pathname.includes('/input-resources/')) {
      assert.equal(init.body, content);
      return Response.json({ ok: true, data: { text: '', reference } });
    }
    if (url.pathname.endsWith('/commands')) {
      const command = JSON.parse(init.body);
      commands.push(command);
      return Response.json({ ok: true, data: await actor.submit(command) });
    }
    if (url.pathname.endsWith('/projection')) return Response.json({ ok: true, data: await actor.snapshot() });
    if (url.pathname.endsWith('/catalog')) return Response.json({ ok: true, data: catalog });
    if (url.pathname.endsWith('/plugins')) return Response.json({ ok: true, data: { revision: 'plugins:pasted', plugins: [] } });
    throw new Error(`unexpected_gui_request:${url.pathname}`);
  });
  const store = await loadGuiModelStore(t);
  store.setState({ sessionId, projection: await actor.snapshot(), catalog,
    selectedProfileId: 'profile:test', profiles: [{ id: 'profile:test', enabled: true }] });
  await store.getState().sendMessage('这份协议说了什么', [], [], [{ inputId: 'paste:one', text: content }]);
  const command = commands.find((command) => command.type === 'message.submit');
  assert.equal(command.text, '这份协议说了什么');
  assert.deepEqual(command.filesystemReferences, [reference]);
  const projection = await waitForProjection(actor, (value) => value.run?.status === 'completed');
  const message = projection.messages.find((message) => message.role === 'user');
  assert.equal(message.content, '这份协议说了什么');
  assert.deepEqual(message.filesystemReferences, [reference]);
});
