import assert from 'node:assert/strict';
import test from 'node:test';
import { InMemoryCommandJournal } from '../../../session-core/tests/support/memoryJournal.mjs';
import {
  decodeGuiProjection,
  findReactElement,
  loadGuiModelStore,
  loadGuiModule,
  loadGuiModules,
  installGuiFetch,
} from '../gui-projection-contract.mjs';
import {
  workspaceBinding,
  actorWith,
  fakeRunPreparation,
  emptyKernel,
  completedExecutionReply,
  providerEvent,
  messageCommand,
  createSession,
  waitForProjection,
} from '../../../session-core/tests/local-agent-fixtures.mjs';

test('document preview requests preserve workspace identity, full bytes and read failures', async (t) => {
  const { readResourceBlob } = await loadGuiModule(t, '/src/services/conversationResources.ts');
  let failure = false;
  const body = '<!doctype html><h1>中文报告</h1>';
  installGuiFetch(t, (url, init) => {
    assert.equal(url.pathname, '/api/conversation/sessions/session%3Adoc/resources/read');
    assert.deepEqual(JSON.parse(init.body), { workspaceId: 'workspace:docs', logicalPath: '报告.html', format: 'document' });
    return failure ? Response.json({ ok: false, error: 'conversation_document_read_failed', message: 'original read error' })
      : new Response(body, { headers: { 'Content-Type': 'text/html; charset=utf-8' } });
  });
  assert.equal(await (await readResourceBlob('session:doc', { workspaceId: 'workspace:docs', logicalPath: '报告.html' }, 'document')).text(), body);
  failure = true;
  await assert.rejects(readResourceBlob('session:doc', { workspaceId: 'workspace:docs', logicalPath: '报告.html' }, 'document'), /original read error/);
});

test('multi-workspace links resolve exact targets and never guess through read errors', async t => {
  const { resolveLocalTargets, parseLocalTarget } = await loadGuiModule(t, '/src/components/local-agent/resourceLinks.ts');
  const roots = [{ workspaceId: 'main', root: '/project' }, { workspaceId: 'drafts', root: '/session' }];
  const missing = Object.assign(new Error('canonicalize /session/README.md: No such file'), { code: 'host_inspection_path_not_found' });
  const calls = [];
  const one = await resolveLocalTargets(parseLocalTarget('README.md:12:3'), roots, async (workspace, path) => {
    calls.push([workspace, path]);
    if (workspace === 'drafts') throw missing;
    return { path: `/project/${path}`, kind: 'file' };
  });
  assert.deepEqual(calls, [['main', 'README.md'], ['drafts', 'README.md']]);
  assert.deepEqual(one, [{ workspaceId: 'main', logicalPath: 'README.md', path: '/project/README.md', kind: 'file', line: 12, column: 3 }]);
  const multiple = await resolveLocalTargets(parseLocalTarget('README.md'), roots, async (workspace, path) => ({ path: `${roots.find(root => root.workspaceId === workspace).root}/${path}`, kind: 'file' }));
  assert.equal(multiple.length, 2, 'the UI must offer both targets');
  const caseSensitive = await resolveLocalTargets(parseLocalTarget('README.md'), roots, async workspace => ({
    path: workspace === 'main' ? 'C:/docs/README.md' : 'C:/Docs/README.md', kind: 'file',
  }));
  assert.deepEqual(caseSensitive.map(target => target.path), ['C:/docs/README.md', 'C:/Docs/README.md']);
  const denied = Object.assign(new Error('permission denied'), { code: 'host_inspection_path_unavailable' });
  await assert.rejects(resolveLocalTargets(parseLocalTarget('README.md'), roots, async workspace => {
    if (workspace === 'drafts') throw denied;
    return { path: '/project/README.md', kind: 'file' };
  }), error => error === denied);
  await assert.rejects(resolveLocalTargets(parseLocalTarget('README.md'), roots, async () => { throw missing; }), /canonicalize.*No such file/);
  const { ResourceLinkChoices } = await loadGuiModule(t, '/src/components/local-agent/ResourceLinkChoices.tsx');
  let selected;
  const dialog = ResourceLinkChoices({ targets: multiple, language: 'zh-CN', onSelect: target => { selected = target; }, onClose() {} });
  const list = dialog.props.children.find(child => child.type === 'ul');
  list.props.children[1].props.children.props.onClick();
  assert.equal(selected, multiple[1]);
});

test('body link activation uses the owning Session, file preference, directory and original errors', async t => {
  const [{ useConversationBodyLinks }, { useConversationHost }, { useSettingsStore }, { READER_OPEN_EVENT }] =
    await loadGuiModules(t, ['/src/components/local-agent/useConversationBodyLinks.tsx', '/src/components/local-agent/ConversationHost.tsx',
      '/src/state/settingsStore.ts', '/src/components/local-agent/readerState.ts']);
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const host = useConversationHost();
  const oldHost = { resolveResource: host.resolveResource, openFile: host.openFile, locatePath: host.locatePath };
  const settings = useSettingsStore.getState().effectiveSettings;
  const actions = [], resolves = [];
  const previousWindow = globalThis.window, previousElement = globalThis.Element;
  class Link {
    constructor(href) { this.href = href; }
    closest() { return this; }
    getAttribute() { return this.href; }
    contains(target) { return target === this; }
  }
  globalThis.Element = Link;
  globalThis.window = new EventTarget();
  t.after(() => {
    globalThis.window = previousWindow; globalThis.Element = previousElement;
    Object.assign(host, oldHost); useSettingsStore.setState({ effectiveSettings: settings });
  });
  window.addEventListener(READER_OPEN_EVENT, event => actions.push(['reader', event.detail]));
  Object.assign(host, {
    async resolveResource(sessionId, workspaceId, path) {
      resolves.push([sessionId, workspaceId]);
      const root = '/' + workspaceId;
      if (path === '.') return { path: root, kind: 'directory' };
      if (path === '中文 目录') return { path: root + '/' + path, kind: 'directory' };
      if (path === '笔记 A.md' || path === '图.png') return { path: root + '/' + path, kind: 'file' };
      throw Object.assign(new Error('Host: missing ' + path), { code: 'host_inspection_path_not_found' });
    },
    async openFile(path, position) { actions.push(['vscode', path, position?.line, position?.column]); },
    async locatePath(path) { actions.push(['directory', path]); },
  });
  async function click(workspaceId, href, document) {
    const projection = { sessionId: 'session:' + workspaceId, workspaceBindings: [{ workspaceId }], messages: [], artifacts: [] };
    let open;
    const feedback = [];
    function View() {
      open = useConversationBodyLinks(document ? { sessionId: projection.sessionId, document } : projection, 'en-US', message => feedback.push(message), workspaceId === 'main').open;
      return null;
    }
    renderToStaticMarkup(createElement(View));
    const anchor = new Link(href);
    const event = { target: anchor, currentTarget: anchor, button: 0, preventDefault() { this.defaultPrevented = true; } };
    const complete = open(event);
    assert.equal(event.defaultPrevented, true);
    assert.deepEqual(feedback, [null], 'starting a request clears obsolete feedback, not a completion receipt');
    await complete;
    return feedback.at(-1);
  }
  useSettingsStore.setState({ effectiveSettings: { ...settings, 'gui.defaultFileOpen': 'reader' } });
  assert.equal(await click('child', 'file:///child/笔记%20A.md#L4C2'), null);
  assert.deepEqual(actions.pop(), ['reader', { sessionId: 'session:child', target: {
    kind: 'workspace', workspaceId: 'child', logicalPath: '笔记 A.md', canonicalPath: '/child/笔记 A.md', line: 4, column: 2,
  } }]);
  assert.match(await click('child', '/main/笔记%20A.md'), /No bound workspace/);
  assert.equal(actions.length, 0);
  assert.ok(resolves.every(([session, workspace]) => session === 'session:child' && workspace === 'child'));
  useSettingsStore.setState({ effectiveSettings: { ...settings, 'gui.defaultFileOpen': 'vscode' } });
  assert.equal(await click('main', './笔记%20A.md:7:3'), null);
  assert.deepEqual(actions.pop(), ['vscode', '/main/笔记 A.md', 7, 3]);
  assert.equal(await click('main', './中文%20目录'), null);
  assert.deepEqual(actions.pop(), ['directory', '/main/中文 目录']);
  assert.equal(await click('main', 'workspace://main/图.png'), null);
  assert.equal(actions.pop()[0], 'reader');
  assert.match(await click('main', './README.md', {}), /document has no local directory/);
  assert.equal(actions.length, 0, 'an archive without a file origin cannot direct a relative link to an arbitrary folder');
  assert.match(await click('main', './missing.txt'), /Host: missing missing\.txt/);
  assert.equal(actions.length, 0);
});

test('error dismissal clears only its owner and allows the next error to appear', async t => {
  const [{ DismissibleError }, { CloseButton, IconButton, Button }] = await loadGuiModules(t, [
    '/src/components/local-agent/DismissibleError.tsx', '/src/ui-components/index.ts',
  ]);
  const store = await loadGuiModelStore(t);
  const projection = { retained: 'failed execution facts' };
  store.setState({ sessionId: 'session:error', error: 'command failed', errorSource: 'command', projection });
  const view = DismissibleError({ language: 'zh-CN', children: store.getState().error, onDismiss: store.getState().clearError });
  assert.equal(view.props.role, 'alert');
  const control = findReactElement(view, child => child.type === CloseButton);
  const close = Button(IconButton(CloseButton(control.props).props).props);
  assert.equal(close.type, 'button');
  assert.equal(close.props['aria-label'], '关闭提示');
  close.props.onClick();
  assert.equal(store.getState().error, null);
  assert.equal(store.getState().projection, projection);
  store.setState({ error: 'new failure', errorSource: 'command' });
  const next = DismissibleError({ language: 'en-US', children: store.getState().error, onDismiss: store.getState().clearError });
  assert.equal(next.props.children[0].props.children, 'new failure');
  assert.equal(next.props.children[1].props['aria-label'], 'Dismiss message');
});

test('document links retain Unicode paths and choose the appropriate reader', async (t) => {
  const { documentFormat, workspaceResourceLink } = await loadGuiModule(t, '/src/components/local-agent/documentResources.ts');
  assert.equal(documentFormat('Reports/REPORT.PDF'), 'pdf');
  assert.equal(documentFormat('报告.html'), 'html');
  assert.equal(documentFormat('notes.markdown'), 'markdown');
  assert.equal(documentFormat('src/main.rs'), null);
  assert.deepEqual(workspaceResourceLink('workspace://workspace%3Adoc/reports%2F%E6%8A%A5%E5%91%8A%20a.pdf'), { workspaceId: 'workspace:doc', logicalPath: 'reports/报告 a.pdf' });
  assert.equal(workspaceResourceLink('https://example.com/report.pdf'), null);
  assert.equal(workspaceResourceLink('workspace://workspace:doc/%FF'), null);
});

test('Reader opens manually selected images, PDF and text through their respective viewers', async t => {
  const { selectedFilePreview } = await loadGuiModule(t, '/src/components/local-agent/documentResources.ts');
  const bytes = Uint8Array.from(Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jrS8AAAAASUVORK5CYII=', 'base64'));
  const picture = await selectedFilePreview('/work/图 像.PNG', new Blob([bytes]));
  assert.equal(picture.status, 'document');
  assert.equal(picture.format, 'image');
  assert.equal(picture.blob.type, 'image/png');
  assert.deepEqual(new Uint8Array(await picture.blob.arrayBuffer()), bytes);
  const svg = await selectedFilePreview('图.svg', new Blob(['<svg xmlns="http://www.w3.org/2000/svg"/>']));
  assert.equal(svg.blob.type, 'image/svg+xml');
  assert.equal(svg.format, 'image');
  const pdf = new Blob(['%PDF-1.7\n']);
  assert.deepEqual(await selectedFilePreview('报告.pdf', pdf), { status: 'document', format: 'pdf', blob: pdf });
  assert.deepEqual(await selectedFilePreview('文字.txt', new Blob(['原文'])), { status: 'source', content: '原文' });
  await assert.rejects(selectedFilePreview('损坏.pdf', new Blob(['text'])), { message: 'document_invalid_pdf' });
  await assert.rejects(selectedFilePreview('损坏.txt', new Blob([Uint8Array.of(0xff)])), /encoded|encoding|decode/i);
});

test('reader text decoding preserves Unicode BOM documents and rejects unsupported bytes', async (t) => {
  const { readDocumentText } = await loadGuiModule(t, '/src/components/local-agent/documentResources.ts');
  assert.equal(await readDocumentText(new Blob(['# 中文文档\n正文'])), '# 中文文档\n正文');
  assert.equal(await readDocumentText(new Blob([Uint8Array.from([0xff, 0xfe, 0x2d, 0x4e, 0x87, 0x65])])), '中文');
  assert.equal(await readDocumentText(new Blob([Uint8Array.from([0xfe, 0xff, 0x4e, 0x2d, 0x65, 0x87])])), '中文');
  await assert.rejects(readDocumentText(new Blob([Uint8Array.from([0xff, 0x00, 0xa1])])));
  await assert.rejects(readDocumentText(new Blob(['text\0binary'])), /file_encoding_unsupported/);
});

test('local links preserve locations, workspace roots and unambiguous readable labels', async (t) => {
  const { parseLocalTarget, bindLocalTarget, readableResourceLinks } = await loadGuiModule(t, '/src/components/local-agent/resourceLinks.ts');
  const roots = [{ workspaceId: 'workspace:main', root: '/project/测试 项目' }];
  const root = parseLocalTarget('achbit-gui://localhost/project/%E6%B5%8B%E8%AF%95%20%E9%A1%B9%E7%9B%AE');
  assert.equal(bindLocalTarget(root, roots).logicalPath, '.');
  assert.deepEqual(parseLocalTarget('file:///project/测试%20项目/src/main.rs#L12C3'), { path: '/project/测试 项目/src/main.rs', absolute: true, line: 12, column: 3 });
  assert.equal(bindLocalTarget(parseLocalTarget('README.md:12'), roots).logicalPath, 'README.md');
  assert.equal(bindLocalTarget(parseLocalTarget('./src/../README.md'), roots).logicalPath, 'README.md');
  assert.equal(bindLocalTarget(parseLocalTarget('/project/测试 项目-other/file'), roots), null);
  assert.equal(bindLocalTarget(parseLocalTarget('file:///c:/Work'), [{ workspaceId: 'windows', root: 'C:\\Work' }]).logicalPath, '.');
  assert.equal(bindLocalTarget(parseLocalTarget('/usr/local/bin/c++'), roots), null);
  assert.throws(() => bindLocalTarget(parseLocalTarget('README.md'), [...roots, { workspaceId: 'second', root: '/other' }]), /unambiguous/);
  for (const href of ['https://example.com/path', '#section', 'file://remote/path', 'javascript:alert(1)']) assert.equal(parseLocalTarget(href), null);
  assert.deepEqual(parseLocalTarget('file:///project/A%23L21.md?download=1#Build%20Docs'), { path: '/project/A#L21.md', absolute: true, fragment: 'Build Docs' });
  assert.deepEqual(parseLocalTarget('notes%3Fv%23L21'), { path: 'notes?v#L21', absolute: false });
  assert.deepEqual(parseLocalTarget('notes.md?version=3#L21C2'), { path: 'notes.md', absolute: false, line: 21, column: 2 });
  const a = (href, text = href) => ({ type: 'element', tagName: 'a', properties: { href }, children: [{ type: 'text', value: text }] });
  const tree = readableResourceLinks({ type: 'root', children: [a('/one/src/main.rs:12'), a('/two/lib/main.rs'), a('/project/测试 项目', '项目根目录'),
    { type: 'element', tagName: 'pre', properties: {}, children: [{ type: 'text', value: '/one/src/main.rs' }] }] });
  assert.equal(tree.children[0].children[0].value, 'src/main.rs:12');
  assert.equal(tree.children[1].children[0].value, 'lib/main.rs');
  assert.equal(tree.children[2].children[0].value, '项目根目录');
  assert.equal(tree.children[0].properties.title, '/one/src/main.rs:12');
  assert.equal(tree.children[3].children[0].value, '/one/src/main.rs');
});

test('document Plan scope and completed artifacts pass through Session to the GUI reader', async (t) => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:document-artifact';
  await createSession(journal, sessionId, [workspaceBinding]);
  const tool = {
    toolBindingRef: 'tool-binding:document:g1', name: 'document.render', description: 'Render a document.',
    inputSchema: { type: 'object', required: ['path', 'format', 'content'], properties: {
      path: { type: 'string' }, format: { type: 'string', enum: ['pdf'] }, content: { type: 'string' },
    } }, possibleEffects: ['workspaceMutation'], availability: 'callable', origin: 'coreBuiltin',
  };
  const artifact = { artifactId: 'artifact:document', label: '报告.pdf', workspaceId: workspaceBinding.workspaceId, logicalPath: '报告.pdf', contentType:'application/pdf', contentMode:'fixed' };
  let calls = 0;
  let documentRecordId;
  let documentRecord;
  const provider = { async *stream(request) {
    if (++calls === 1) {
      const plan = request.tools.find((entry) => entry.inputSchema.properties?.mutationManifest);
      yield providerEvent(request.requestId, 'tool.call', { callId: 'provider-call:document-plan', name: plan.name, input: {
        title: 'Document', summary: 'Publish the requested report.', steps: [{ stepId: 'report', title: 'Report', details: 'Render the report.' }],
        mutationManifest: [{ workspace: 'primary', operation: 'document.render', target: '报告.pdf' }],
      } });
    } else if (calls === 2) {
      const renderer = request.tools.find((entry) => entry.inputSchema.properties?.format?.enum?.includes('pdf'));
      yield providerEvent(request.requestId, 'tool.call', { callId: 'provider-call:document-render', name: renderer.name,
        input: { workspace: 'primary', path: '报告.pdf', format: 'pdf', content: '= Report' } });
    } else if (calls === 3) {
      const current = await actor.snapshot();
      assert.equal(current.todoList, null, 'confirmation and file execution do not manufacture progress');
      const progress = request.tools.find((entry) => entry.name === 'todo_update');
      yield providerEvent(request.requestId, 'tool.call', { callId: 'provider-call:document-progress', name: progress.name,
        input: { items: [{ text: 'Report', status: 'completed' }] } });
    } else {
      yield providerEvent(request.requestId, 'assistant.message', { messageId: 'provider-message:document-done', content: 'Report is ready.' });
    }
    yield providerEvent(request.requestId, 'completed', {});
  } };
  const kernel = emptyKernel({ async execute(request) {
    assert.equal(request.toolName, 'document.render');
    assert.equal(request.input.workspaceId, workspaceBinding.workspaceId);
    assert.equal(request.input.content, '= Report');
    assert.deepEqual(request.planAuthorities[0].coveredOperations, [{ workspaceId: workspaceBinding.workspaceId, operation: 'document.render', target: '报告.pdf' }]);
    const reply = completedExecutionReply(request, { artifacts: [artifact] });
    documentRecordId = reply.record.recordId;
    documentRecord = reply.record;
    return reply;
  } });
  const actor = actorWith(journal, sessionId, provider, kernel, fakeRunPreparation({
    tools: [tool], contextWindowTokens: 8192, permissions: { 'agent.permissions.workspaceMutation': 'plan' },
  }).port, 'document-artifact');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:document-start', 'Render a report.'));
  const waiting = await waitForProjection(actor, (value) => value.pendingPlan !== null);
  assert.equal(waiting.pendingPlan.mutationManifest[0].operation, 'document.render');
  const { planOperationDetail } = await loadGuiModule(t, '/src/components/local-agent/planReview.ts');
  assert.equal(planOperationDetail(waiting.pendingPlan.mutationManifest[0], 'zh-CN'), '生成文档 · 报告.pdf');
  assert.equal(planOperationDetail(waiting.pendingPlan.mutationManifest[0], 'en-US'), 'Render document · 报告.pdf');
  await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'plan.respond', commandId: 'command:document-confirm', sessionId,
    runId: waiting.run.runId, planId: waiting.pendingPlan.planId, revision: waiting.pendingPlan.revision, response: { kind: 'confirm' } });
  const completed = await waitForProjection(actor, (value) => value.run?.status === 'completed');
  assert.deepEqual((await decodeGuiProjection(completed)).artifacts, [{ ...artifact,
    sessionId, runId:documentRecord.runId, callId:documentRecord.callId,
    recordId:documentRecord.recordId, createdAt:documentRecord.completedAt,
  }]);
  assert.equal(completed.activities.find((activity) => activity.kind === 'tool').status, 'completed');
});
