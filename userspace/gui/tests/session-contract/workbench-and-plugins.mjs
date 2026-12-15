import assert from 'node:assert/strict';
import test from 'node:test';
import { InMemoryCommandJournal } from '../../../session-core/tests/support/memoryJournal.mjs';
import { decodeGuiProjection, loadGuiModelStore, loadGuiModule, installGuiFetch } from '../gui-projection-contract.mjs';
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
  waitUntil,
} from '../../../session-core/tests/local-agent-fixtures.mjs';

test('Pane resizing follows the grabbed edge and stops at the usable width limits', async t => {
  const { PANE_GEOMETRY, resizedPaneWidth, boundedPaneWidth } = await loadGuiModule(t, '/src/components/shared/paneGeometry.ts');
  const nav = PANE_GEOMETRY.navigation;
  const tree = PANE_GEOMETRY.fileTree;
  assert.equal(nav.initial,296);
  assert.equal(resizedPaneWidth(nav.initial, 60, 1, 1, nav.min, nav.max), 356, 'moving the left navigation edge right widens it');
  assert.equal(resizedPaneWidth(tree.initial, -60, -1, 1, tree.min, tree.max), 270, 'moving the right tree edge left widens it');
  assert.equal(resizedPaneWidth(nav.initial, -1000, 1, 1, nav.min, nav.max), nav.min);
  assert.equal(resizedPaneWidth(tree.initial, -1000, -1, 1, tree.min, tree.max), tree.max);
  assert.equal(boundedPaneWidth(360, tree.min, 240), 240, 'a narrower reader retains room for the document');
  assert.equal(resizedPaneWidth(240, 32, -1, 1, tree.min, 240), 208, 'a subsequent drag starts at the displayed width');
});

test('Project rail starts at the rendered CSS width and restores its preference after a narrower view', async t => {
  const { projectRailGeometry, readProjectRailWidth } = await loadGuiModule(t, '/src/achbit-gui/layout/ProjectRail.tsx');
  assert.equal(projectRailGeometry(1030, 381.1, null).width, 381.1);
  const existing = Object.getOwnPropertyDescriptor(globalThis, 'window');
  let saved = null;
  Object.defineProperty(globalThis, 'window', { configurable: true, value: { localStorage: {
    getItem(key) { assert.equal(key, 'achbit.gui.project-rail-width'); return saved; },
  } } });
  t.after(() => {
    if (existing) Object.defineProperty(globalThis, 'window', existing);
    else delete globalThis.window;
  });
  assert.equal(readProjectRailWidth(), null);
  saved = '1790';
  assert.deepEqual(projectRailGeometry(1000, 381.1, readProjectRailWidth()), { width: 640, min: 240, max: 640 });
  assert.equal(projectRailGeometry(2150, 640, readProjectRailWidth()).width, 1790);
  for (saved of ['0', '-1', 'Infinity', 'broken']) assert.equal(readProjectRailWidth(), null);
});

test('Preview resizing uses its container width for percentage units', async t => {
  const { PANE_GEOMETRY, resizedPaneWidth } = await loadGuiModule(t, '/src/components/shared/paneGeometry.ts');
  const preview = PANE_GEOMETRY.preview;
  assert.equal(resizedPaneWidth(55, -120, -1, 12, preview.min, preview.max), 65, '120px in a 1200px workspace adds ten percentage points');
  assert.equal(resizedPaneWidth(55, 120, -1, 12, preview.min, preview.max), 45);
  assert.equal(resizedPaneWidth(55, -1200, -1, 12, preview.min, preview.max), 75);
});

test('Workbench view history deduplicates locations and branches after navigating back', async (t) => {
  const { visitLocation, locationKey } = await loadGuiModule(t, '/src/achbit-gui/layout/navigationHistory.ts');
  const conversation = { sessionId: 'session:view', draftProjectId: null, settingsOpen: false,
    reader: { sessionId: 'session:view', target: null, visible: false, expanded: false } };
  const file = { ...conversation, reader: { ...conversation.reader, visible: true,
    target: { kind: 'workspace', workspaceId: 'workspace:view', logicalPath: 'main.ts', line: 12 } } };
  const settings = { ...file, settingsOpen: true };
  let history = visitLocation({ entries: [], cursor: -1 }, conversation);
  history = visitLocation(history, file);
  assert.equal(visitLocation(history, { ...file }), history);
  history = visitLocation(history, settings);
  history = visitLocation({ ...history, cursor: 1 }, { ...conversation, draftProjectId: 'project:new', sessionId: null,
    reader: { ...conversation.reader, sessionId: null } });
  assert.equal(history.cursor, 2);
  assert.equal(history.entries.length, 3);
  assert.equal(history.entries[1], file);
  assert.equal(history.entries[2].settingsOpen, false);
  assert.equal(history.entries[2].draftProjectId, 'project:new');
  assert.notEqual(locationKey(file), locationKey({ ...file, reader: { ...file.reader, target: { ...file.reader.target, line: 40 } } }));
});

test('Workbench history cannot reactivate a closed native browser page', async (t) => {
  const { visitLocation, forgetClosedBrowser } = await loadGuiModule(t, '/src/achbit-gui/layout/navigationHistory.ts');
  const conversation = { sessionId: 'session:view', draftProjectId: null, settingsOpen: false,
    reader: { sessionId: 'session:view', target: null, visible: true, expanded: false } };
  const browser = { ...conversation, reader: { ...conversation.reader, target: { kind: 'browser', previewId: 'page:closed' } } };
  const file = { ...conversation, reader: { ...conversation.reader, target: { kind: 'file', path: '/workspace/main.ts' } } };
  let history = [conversation, browser, file].reduce(visitLocation, { entries: [], cursor: -1 });
  assert.equal(forgetClosedBrowser(history, 'session:other', 'browser:page:closed'), history);
  history = forgetClosedBrowser(history, 'session:view', 'browser:page:closed');
  assert.deepEqual(history.entries, [conversation, file]);
  assert.equal(history.cursor, 1);
  assert.equal(forgetClosedBrowser(history, 'session:view', 'file:/workspace/main.ts'), history);
});

test('Shell history diagnostics are read without applying current execution policy', async (t) => {
  const { isShellExecutionEnvironment } = await loadGuiModule(t, '/src/services/shellActivityCodec.ts');
  const environment = {
    shell: '/bin/bash', interactive: false, executionScope: 'workspace', terminal: false,
    pathSource: 'recordedPath', writeScope: 'kernelTemporaryOnly', homeWritable: false, networkAccess: false,
  };
  for (const writeScope of ['kernelTemporaryOnly', 'workspaceAndKernelTemporary', 'recordedScope']) {
    assert.equal(isShellExecutionEnvironment({ ...environment, writeScope }), true);
  }
  assert.equal(isShellExecutionEnvironment({ ...environment, writeScope: '' }), false);
  assert.equal(isShellExecutionEnvironment({ ...environment, homeWritable: 'false' }), false);
  assert.equal(isShellExecutionEnvironment({ ...environment, networkAccess: null }), false);
});

test('GUI message editing submits a revision-bound Session command and reconciles its projection', async (t) => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:gui-message-edit';
  await createSession(journal, sessionId, [workspaceBinding]);
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    yield providerEvent(request.requestId, 'text.delta', { text: 'Completed answer.' });
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel(), fakeRunPreparation().port, 'gui-message-edit');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:original', 'Original message.'));
  const initial = await waitForProjection(actor, (value) => value.run?.status === 'completed');
  const commands = [];
  installGuiFetch(t, async (url, init) => {
    if (url.pathname.endsWith('/commands')) {
      const command = JSON.parse(init.body);
      commands.push(command);
      return Response.json({ ok: true, data: await actor.submit(command) });
    }
    if (url.pathname.endsWith('/projection')) return Response.json({ ok: true, data: await actor.snapshot() });
    throw new Error(`Unexpected request: ${url.pathname}`);
  });
  const store = await loadGuiModelStore(t);
  store.setState({ sessionId, projection: initial, loading: false });
  await store.getState().editMessage(initial.messages[0].messageId, 'Edited text.', initial.revision);
  assert.equal(commands.length, 1);
  assert.equal(commands[0].type, 'message.edit');
  assert.equal(commands[0].messageId, initial.messages[0].messageId);
  assert.equal(commands[0].expectedRevision, initial.revision);
  assert.equal(commands[0].text, 'Edited text.');
  assert.deepEqual(store.getState().projection.messages.filter((message) => message.role === 'user').map((message) => message.content), ['Edited text.']);
  assert.equal(store.getState().submitting, false);
  await waitForProjection(actor, (value) => value.run?.status === 'completed');
});

test('permissions stay in their continuous activity group before and after the tool completes', async (t) => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:permission-history';
  await createSession(journal, sessionId, [workspaceBinding]);
  const preparation = fakeRunPreparation({ tools: [{
    toolBindingRef: 'binding:permission', name: 'web.fetch', description: 'Fetch', origin: 'coreBuiltin', availability: 'callable',
    possibleEffects: ['network'], inputSchema: { type: 'object', properties: { url: { type: 'string' } } },
  }] });
  let calls = 0;
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    if (++calls === 1) yield providerEvent(request.requestId, 'tool.call', { callId: 'provider:permission',
      name: request.tools.find((tool) => tool.inputSchema.properties?.url).name, input: { url: 'https://example.test' } });
    else yield providerEvent(request.requestId, 'text.delta', { text: 'Finished.' });
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel({ async execute(request) {
    if (!request.nonWorkspaceAuthority) return { schemaVersion: 'achbit.kernel-reply', type: 'tool.execution',
      requestId: request.requestId, callId: request.callId, status: 'approvalRequired', approvalId: 'approval:history',
      preview: { summary: 'Allow access to https://example.test?', effects: ['external'], logicalTargets: ['https://example.test'] } };
    const reply = completedExecutionReply(request, { content: 'Result' });
    reply.record.preparedEffect.logicalTargets = [request.input.url];
    return reply;
  } }), preparation.port, 'permission-history');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:start', 'Fetch the page.'));
  const waiting = await waitForProjection(actor, (state) => state.pendingApproval !== null);
  const { projectionItems } = await loadGuiModule(t, '/src/components/local-agent/conversationItems.ts');
  const pendingRows = projectionItems(await decodeGuiProjection(waiting));
  const record = pendingRows.find(row => row.type === 'toolGroup').values.find(activity => activity.kind === 'approval');
  assert.equal(record.label, 'Allow access to https://example.test?');
  assert.equal(record.status, 'waiting');
  assert.equal(pendingRows.at(-1).type, 'toolGroup');
  const { approvalId, callId, runId } = waiting.pendingApproval;
  await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'approval.respond', commandId: 'command:allow',
    sessionId, approvalId, callId, runId, decision: 'allow' });
  const completed = await waitForProjection(actor, (state) => state.run?.status === 'completed');
  const rows = projectionItems(await decodeGuiProjection(completed));
  const accepted = rows.find(row => row.type === 'toolGroup').values.find(activity => activity.kind === 'approval');
  assert.equal(accepted.activityId, record.activityId);
  assert.equal(accepted.status, 'completed');
  assert.equal(completed.pendingApproval, null);
  assert.equal(rows.filter(row => row.type === 'toolGroup').length, 1);
  assert.deepEqual(rows.find(row => row.type === 'toolGroup').values.map(activity => activity.kind), ['approval', 'tool']);
  assert.equal(rows.at(-1).type, 'message');
});

test('UI plugin replacement releases styles and effects and retires failed renderers', async (t) => {
  const { UiPluginRuntime } = await loadGuiModule(t, '/src/ui-plugins/runtime.ts');
  const styles = new Set();
  const signals = [];
  const disposed = [];
  const renderer = () => ({ update() {}, dispose() {} });
  const runtime = new UiPluginRuntime(async (code) => {
    if (code === 'broken') throw new Error('original module syntax failure');
    return { apply(ctx) {
      signals.push(ctx.signal);
      ctx.addStyle(code);
      ctx.onDispose(() => disposed.push(code));
      ctx.register('message.markdown', renderer);
    } };
  }, (css) => { styles.add(css); return () => styles.delete(css); });
  t.after(() => runtime.dispose());
  const file = (source) => ({ path: '/plugins/reader', enabled: true, manifest: { id: 'reader', name: 'Reader', entry: 'index.js', slots: ['message.markdown'] }, source, error: null });
  await runtime.replace([file('first')]);
  assert.equal(runtime.getSnapshot()[0].renderers.get('message.markdown'), renderer);
  const firstGeneration = runtime.getSnapshot()[0].generation;
  await runtime.replace([file('second')]);
  assert.deepEqual([...styles], ['second']);
  assert.deepEqual(disposed, ['first']);
  assert.equal(signals[0].aborted, true);
  assert.ok(runtime.getSnapshot()[0].generation > firstGeneration);
  await runtime.replace([file('broken')]);
  assert.equal(styles.size, 0);
  assert.equal(runtime.getSnapshot()[0].status, 'error');
  assert.match(runtime.getSnapshot()[0].error, /original module syntax failure/);
  assert.equal(runtime.getSnapshot()[0].renderers.size, 0);
  await runtime.replace([file('third')]);
  await runtime.report(runtime.getSnapshot()[0], new Error('view update failed'));
  assert.equal(styles.size, 0);
  assert.match(runtime.getSnapshot()[0].error, /view update failed/);
  await runtime.replace([{ ...file(null), enabled: false }]);
  assert.equal(runtime.getSnapshot()[0].status, 'disabled');
});

test('UI module imports finishing late cannot replace a newer generation', async (t) => {
  const { UiPluginRuntime } = await loadGuiModule(t, '/src/ui-plugins/runtime.ts');
  const activated = [];
  let finishOld;
  const runtime = new UiPluginRuntime((source) => source === 'old' ? new Promise((resolve) => { finishOld = resolve; })
    : Promise.resolve({ apply() { activated.push(source); } }), () => () => {});
  t.after(() => runtime.dispose());
  const file = (source) => ({ path: '/plugins/theme', enabled: true, manifest: { id: 'theme', name: 'Theme', entry: 'index.js', slots: ['theme'] }, source, error: null });
  const oldLoad = runtime.replace([file('old')]);
  await waitUntil(() => Boolean(finishOld));
  const newLoad = runtime.replace([file('new')]);
  finishOld({ apply() { activated.push('old'); } });
  await Promise.all([oldLoad, newLoad]);
  assert.deepEqual(activated, ['new']);
  assert.equal(runtime.getSnapshot()[0].status, 'active');
  await runtime.replace([]);
  assert.deepEqual(runtime.getSnapshot(), []);
});

test('UI plugin scopes release all resources even if one disposer fails', async (t) => {
  const { createPluginScope } = await loadGuiModule(t, '/src/ui-plugins/runtime.ts');
  const calls = [];
  const scope = createPluginScope((css) => () => calls.push(css), (error) => { throw error; });
  scope.addStyle('stylesheet');
  scope.onDispose(() => { throw new Error('dispose failure'); });
  scope.onDispose(() => calls.push('event listener'));
  await assert.rejects(scope.dispose(), /dispose failure/);
  assert.equal(scope.signal.aborted, true);
  assert.deepEqual(calls, ['event listener', 'stylesheet']);
  await assert.rejects(scope.dispose(), /dispose failure/);
});

test('UI replacement waits for asynchronous views and module disposal', async (t) => {
  const { UiPluginRuntime } = await loadGuiModule(t, '/src/ui-plugins/runtime.ts');
  const order = []; let releaseView;
  const runtime = new UiPluginRuntime(async source => ({ apply(ctx) {
    order.push(`apply:${source}`); ctx.onDispose(async () => { await Promise.resolve(); order.push(`dispose:${source}`); });
  } }), () => () => {});
  t.after(() => runtime.dispose());
  const file = source => ({path:'/plugins/theme',enabled:true,manifest:{id:'theme',name:'Theme',entry:'index.js',slots:['theme']},source,error:null});
  await runtime.replace([file('first')]);
  runtime.attachView(runtime.getSnapshot()[0], () => new Promise(resolve => {releaseView = () => {order.push('view:disposed');resolve();};}));
  const replacement = runtime.replace([file('second')]);
  await waitUntil(() => Boolean(releaseView));
  assert.deepEqual(order, ['apply:first']);
  releaseView(); await replacement;
  assert.deepEqual(order, ['apply:first','view:disposed','dispose:first','apply:second']);
});

test('conflicting display slots are explicit and unload when the selection changes', async (t) => {
  const { UiPluginRuntime } = await loadGuiModule(t, '/src/ui-plugins/runtime.ts');
  const runtime = new UiPluginRuntime(async () => ({ apply(ctx) { ctx.register('document.html', () => ({ update() {}, dispose() {} })); } }), () => () => {});
  t.after(() => runtime.dispose());
  const file = (id) => ({ path: `/plugins/${id}`, enabled: true, manifest: { id, name: id, entry: 'index.js', slots: ['document.html'] }, source: 'module', error: null });
  await runtime.replace([file('a')]);
  await runtime.replace([file('a'), file('b')]);
  assert.ok(runtime.getSnapshot().every((entry) => entry.status === 'error'));
  await runtime.replace([file('b')]);
  assert.equal(runtime.getSnapshot()[0].status, 'active');
});

test('Back restores the last selected change in a single round tab', async t => {
  const { visitLocation } = await loadGuiModule(t, '/src/achbit-gui/layout/navigationHistory.ts');
  const { selectReaderTarget } = await loadGuiModule(t, '/src/components/local-agent/readerState.ts');
  const sessionId = 'session:changes';
  const round = ['A.ts', 'B.ts'].map((path, index) => ({ path, key: path, changes: [{ recordId: 'record:1', index }] }));
  let current = { sessionId, tabs: [], activeId: null, visible: false, expanded: false };
  let history = { entries: [], cursor: -1 };
  function open(target) {
    current = selectReaderTarget(current, sessionId, target);
    const active = current.tabs.find(tab => tab.id === current.activeId);
    history = visitLocation(history, { sessionId, draftProjectId: null, settingsOpen: false,
      reader: { sessionId, target: active.target, visible: true, expanded: false } });
  }
  for (const file of round) open({ kind: 'diff', file, round });
  assert.equal(current.tabs.length, 1);
  open({ kind: 'file', path: '/other.txt' });
  const back = history.entries[history.cursor - 1].reader.target;
  assert.equal(back.file.key, 'B.ts');
  open(back);
  assert.equal(current.tabs.length, 2);
});
