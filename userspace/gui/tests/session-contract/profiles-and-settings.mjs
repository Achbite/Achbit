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
  messageCommand,
  createSession,
  waitForProjection,
} from '../../../session-core/tests/local-agent-fixtures.mjs';
import { journalPageResponse } from './journal-page-response.mjs';

test('model settings distinguish a failed read from a successfully empty catalog and retain loaded profiles', async (t) => {
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const [{ default: LlmSection }, api] = await loadGuiModules(t, [
    '/src/components/settings-center/sections/LlmSection.tsx', '/src/services/apiClient.ts',
  ]);
  const initial = renderToStaticMarkup(createElement(LlmSection));
  assert.match(initial, /role="status"/);
  assert.doesNotMatch(initial, /暂无连接|No connections/, 'unread connections are not an empty catalog');
  let unavailable = true;
  installGuiFetch(t, (url) => {
    assert.equal(url.pathname, '/api/llm/profiles');
    if (unavailable) throw new TypeError('Failed to fetch');
    return Response.json({ ok: true, data: { profiles: [], connections: [] } });
  });
  const failed = await api.getLlmProfiles();
  assert.equal(failed.ok, false);
  assert.match(failed.message, /Failed to fetch/);
  const profiles = [
    { id: 'profile:existing', name: 'Existing model', enabled: true },
    { id: 'profile:disabled', name: 'Disabled model', enabled: false },
  ];
  const store = await loadGuiModelStore(t);
  store.setState({ profiles, defaultProfileId: profiles[0].id, selectedProfileId: profiles[0].id });
  await store.getState().refreshProfiles();
  assert.deepEqual(store.getState().profiles, profiles);
  assert.equal(store.getState().defaultProfileId, profiles[0].id);
  assert.equal(store.getState().selectedProfileId, profiles[0].id);
  assert.match(store.getState().error, /Failed to fetch/);
  unavailable = false;
  const empty = await api.getLlmProfiles();
  assert.equal(empty.ok, true);
  assert.deepEqual(empty.data.profiles, []);
  await store.getState().refreshProfiles();
  assert.deepEqual(store.getState().profiles, []);
  assert.equal(store.getState().defaultProfileId, null);
  assert.equal(store.getState().error, null);
  assert.equal(store.getState().selectedProfileId, profiles[0].id, 'reading an empty catalog does not silently change the selected model');
});

test('compact display math fences retain aligned formulas and following Markdown in streamed and settled views', async (t) => {
  const [{ StreamingMarkdownParser }, { MarkdownContent }] = await loadGuiModules(t, [
    '/src/components/local-agent/streamingMarkdown.ts', '/src/components/local-agent/BufferedMarkdown.tsx',
  ]);
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const formula = String.raw`$$\begin{aligned}
\text{buy1}_i &= \max_{i_1 \le i}(-p_{i_1})\\
\text{sell1}_i &= \max_{i_1 \le j_1 \le i}(p_{j_1}-p_{i_1})
\end{aligned}$$`;
  const following = '\n\n## Verification\n\n- **Result** stays outside math.\n\n| Cost | Space |\n| --- | --- |\n| $O(n)$ | $O(1)$ |';
  const text = '# Proof\n\n' + formula + following;
  const render = (source, streaming) => renderToStaticMarkup(createElement(MarkdownContent, { children: source, streaming }));
  const completed = render(text, false);
  assert.doesNotMatch(completed, /katex-error/);
  assert.match(completed, /class="katex-display"/);
  assert.match(completed, /<h2>Verification<\/h2>/);
  assert.match(completed, /<strong>Result<\/strong>/);
  assert.match(completed, /<table>/);
  assert.equal(render(text, true), completed);
  const stream = new StreamingMarkdownParser();
  for (const end of [text.indexOf('sell1'), text.indexOf('aligned}$$') + 9, text.indexOf('## Verification'), text.length]) {
    stream.update(text.slice(0, end), true);
  }
  assert.deepEqual(stream.update(text, false), new StreamingMarkdownParser().update(text, false));
  const fencedCode = render('```tex\n' + formula + '\n```', false);
  assert.doesNotMatch(fencedCode, /class="katex/);
  assert.match(fencedCode, /\$\$\\begin\{aligned\}/);
  const inlineCode = render('`$$\\begin{aligned} a &= b \\end{aligned}$$`', false);
  assert.doesNotMatch(inlineCode, /class="katex/);
  assert.match(render('$$\na &= b\n$$\n\n## Original error', false), /katex-error/);
});

test('invalid default profiles retain editable settings and do not prevent reading conversation history', async (t) => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:profile-error-history';
  await createSession(journal, sessionId, [workspaceBinding]);
  const provider = { async *stream(request) {
    yield providerEvent(request.requestId, 'assistant.message', { messageId: 'message:history', content: 'Saved conversation response.' });
    yield providerEvent(request.requestId, 'completed', {});
  } };
  const actor = actorWith(journal, sessionId, provider, emptyKernel(), fakeRunPreparation().port, 'profile-error-history');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:history', 'Keep this conversation.'));
  const projection = await waitForProjection(actor, (value) => value.run?.status === 'completed');
  assert.ok(projection.messages.some((message) => message.role === 'assistant'));
  const profile = { id: 'profile:kept', name: 'My configured model', kind: 'responses', model: 'configured-model', enabled: true, secretRef: 'local-secret:profile:kept' };
  const editable = { profiles: [profile], defaultProfileId: 'profile:missing', storePath: '/config/settings/llm-profiles.json' };
  const failure = { ok: false, error: 'invalid_llm_profile_store_schema', message: 'defaultProfileId: profile:missing', data: editable };
  const catalog = { projects: [], sessions: [{ id: sessionId, title: 'Saved conversation', workspaceBindings: [workspaceBinding], profileId: profile.id,
    createdAt: '2026-09-14T00:00:00Z', updatedAt: '2026-09-14T00:00:00Z' }] };
  installGuiFetch(t, (url, init) => {
    if (url.pathname.endsWith('/read')) return journalPageResponse(journal, sessionId, init);
    assert.equal(init.method ?? 'GET', 'GET');
    if (url.pathname === '/api/llm/profiles') return Response.json(failure);
    if (url.pathname === '/api/conversation/catalog') return Response.json({ ok: true, data: catalog });
    if (url.pathname === '/api/conversation/plugins') return Response.json({ ok: true, data: { revision: 'plugin-catalog:empty', plugins: [] } });
    if (url.pathname === '/api/conversation/statuses') return Response.json({ ok: true, data: [{ sessionId, revision: projection.revision,
      run: { runId: projection.run.runId, status: projection.run.status } }] });
    if (url.pathname.endsWith('/projection')) return Response.json({ ok: true, data: projection });
    throw new Error(`Unexpected request: ${url.pathname}`);
  });
  const api = await loadGuiModule(t, '/src/services/apiClient.ts');
  assert.deepEqual(await api.getLlmProfiles(), failure);
  const store = await loadGuiModelStore(t);
  await store.getState().initialize();
  assert.deepEqual(store.getState().catalog, catalog);
  await store.getState().activateSession(sessionId);
  assert.equal(store.getState().loading, false);
  assert.deepEqual(store.getState().projection.messages, projection.messages);
  await assert.rejects(store.getState().sendMessage('Start a new run.'), /llm_profile_unavailable/);
  assert.deepEqual((await actor.snapshot()).messages, projection.messages);
});

test('saving valid profiles enables an unbound draft and clears its profile error', async (t) => {
  const profile = { id: 'profile:configured', name: 'Configured model', kind: 'responses', model: 'configured-model', enabled: true };
  let profileResponse = { ok: false, error: 'invalid_llm_profile_store_schema', message: 'defaultProfileId: profile:missing',
    data: { profiles: [profile], defaultProfileId: 'profile:missing' } };
  installGuiFetch(t, (url) => {
    if (url.pathname === '/api/llm/profiles') return Response.json(profileResponse);
    if (url.pathname === '/api/conversation/catalog') return Response.json({ ok: true, data: { projects: [], sessions: [] } });
    if (url.pathname === '/api/conversation/plugins') return Response.json({ ok: true, data: { revision: 'plugin-catalog:empty', plugins: [] } });
    if (url.pathname === '/api/conversation/statuses') return Response.json({ ok: true, data: [] });
    throw new Error(`Unexpected request: ${url.pathname}`);
  });
  const store = await loadGuiModelStore(t);
  await store.getState().initialize();
  assert.equal(store.getState().sessionId, null);
  assert.equal(store.getState().selectedProfileId, null);
  assert.equal(store.getState().defaultProfileId, null);
  assert.equal(store.getState().error, profileResponse.message);
  profileResponse = { ok: true, data: { profiles: [profile], defaultProfileId: profile.id } };
  await store.getState().refreshProfiles();
  assert.equal(store.getState().selectedProfileId, profile.id);
  assert.deepEqual(store.getState().profiles, [profile]);
  assert.equal(store.getState().error, null);
  assert.equal(store.getState().errorSource, null);
});

test('settings drafts survive refreshes and failed saves without converting an empty number to zero', async (t) => {
  const [{ reconcileSettingDraft, parseSettingDraft }, { useSettingsStore }] = await loadGuiModules(t, ['/src/components/settings-center/settingDraft.ts', '/src/state/settingsStore.ts']);
  let draft = { saved: 'old prompt', text: 'new prompt\nwith a second line' };
  const saved = draft.saved;
  useSettingsStore.setState({ effectiveSettings: { ...useSettingsStore.getState().effectiveSettings, 'agent.systemPrompt': saved } });
  let release;
  const gate = new Promise((resolve) => { release = resolve; });
  installGuiFetch(t, async (url, init) => {
    assert.equal(url.pathname, '/api/user-settings');
    assert.equal(init.method, 'PATCH');
    assert.equal(JSON.parse(init.body).patches['agent.systemPrompt'], draft.text);
    await gate;
    return Response.json({ ok: false, message: 'settings_write_failed: read-only directory' });
  });
  const saving = useSettingsStore.getState().patchUserSetting('agent.systemPrompt', draft.text);
  assert.equal(useSettingsStore.getState().effectiveSettings['agent.systemPrompt'], saved);
  release();
  assert.equal(await saving, null);
  assert.equal(useSettingsStore.getState().errorMessage, 'settings_write_failed: read-only directory');
  assert.equal(useSettingsStore.getState().effectiveSettings['agent.systemPrompt'], saved);
  draft = reconcileSettingDraft(draft, saved);
  assert.equal(draft.text, 'new prompt\nwith a second line');
  draft = reconcileSettingDraft(draft, 'updated by another window');
  assert.equal(draft.text, 'new prompt\nwith a second line');
  assert.equal(draft.saved, 'updated by another window');
  assert.deepEqual(reconcileSettingDraft({ saved: 'old', text: 'old' }, 'new'), { saved: 'new', text: 'new' });
  assert.equal(parseSettingDraft('', true), null);
  assert.equal(parseSettingDraft('12', true), 12);
  assert.equal(parseSettingDraft('', false), '');
});

test('settings search matches words across field and model metadata without order dependence', async (t) => {
  const { matchesSettingsQuery } = await loadGuiModule(t, '/src/components/settings-center/settingsSearch.tsx');
  assert.equal(matchesSettingsQuery('项目 Shell', '项目执行环境', 'Shell 配置'), true);
  assert.equal(matchesSettingsQuery('flash deepseek', 'DeepSeek Flash', 'deepseek-v4-flash'), true);
  assert.equal(matchesSettingsQuery('shell windows', 'Windows Shell'), true);
  assert.equal(matchesSettingsQuery('github python', 'GitHub', 'Read repositories'), false);
});

test('environment settings keep Windows controls platform-specific and need no document interpreter', async (t) => {
  const [{ AgentSettingsSection, settingsSearchDefinitions }, { useSettingsStore, agentSettingDefinitions }] = await loadGuiModules(t, [
    '/src/components/settings-center/sections/CategorizedSettingsSections.tsx',
    '/src/state/settingsStore.ts',
  ]);
  const React = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const settings = { ...useSettingsStore.getState().effectiveSettings, 'agent.windows.shell': 'gitBash', 'agent.windows.gitBashPath': 'C:\\Git\\bin\\bash.exe' };
  // React's server renderer reads Zustand's initial snapshot, not getState().
  const initialSnapshot = useSettingsStore.getInitialState();
  const original = { effectiveSettings: initialSnapshot.effectiveSettings, environment: initialSnapshot.environment };
  t.after(() => { Object.assign(initialSnapshot, original); });
  Object.assign(initialSnapshot, { effectiveSettings: settings, environment: { os: 'macos' } });
  useSettingsStore.setState({ effectiveSettings: settings, environment: initialSnapshot.environment });
  const mac = renderToStaticMarkup(React.createElement(AgentSettingsSection, { category: 'permissions' }));
  assert.doesNotMatch(mac, /aria-label="Windows Shell"/);
  assert.doesNotMatch(mac, /aria-label="Git Bash (路径|path)"/);
  assert.doesNotMatch(mac, /PDF generation environment|PDF 生成环境|WeasyPrint/);
  assert.equal(Object.hasOwn(settings, 'agent.documents.pythonPath'), false);
  assert.equal(agentSettingDefinitions().some(({ key }) => key === 'agent.documents.pythonPath'), false);
  for (const os of ['macos', 'windows']) {
    assert.equal(settingsSearchDefinitions('en-US', os).some(({ id }) => id === 'agent.documents.pythonPath'), false);
  }
  initialSnapshot.environment = { os: 'windows' };
  useSettingsStore.setState({ environment: initialSnapshot.environment });
  const windows = renderToStaticMarkup(React.createElement(AgentSettingsSection, { category: 'permissions' }));
  assert.match(windows, /aria-label="Windows Shell"/);
  assert.match(windows, /aria-label="Git Bash (路径|path)"/);
  assert.equal(useSettingsStore.getState().effectiveSettings, settings);
});

test('picker navigation skips unavailable tools and supports wrapping and tab endpoints', async (t) => {
  const { nextEnabledIndex } = await loadGuiModule(t, '/src/components/shared/keyboardNavigation.ts');
  const tools = [false, true, false, true];
  assert.equal(nextEnabledIndex(tools, -1, 'ArrowDown'), 1);
  assert.equal(nextEnabledIndex(tools, 1, 'ArrowDown'), 3);
  assert.equal(nextEnabledIndex(tools, 3, 'ArrowDown'), 1);
  assert.equal(nextEnabledIndex(tools, 1, 'ArrowUp'), 3);
  assert.equal(nextEnabledIndex([false], 0, 'Home'), -1);
  assert.equal(nextEnabledIndex([true, true], 1, 'Home'), 0);
  assert.equal(nextEnabledIndex([true, true], 0, 'End'), 1);
  // Model and sidebar menus filter disabled buttons before sharing this navigation.
  for (const key of ['ArrowDown', 'ArrowUp', 'ArrowLeft', 'ArrowRight', 'Home', 'End']) {
    assert.equal(nextEnabledIndex([], -1, key), -1, `empty menu: ${key}`);
    assert.equal(nextEnabledIndex([true], -1, key), 0, `single button: ${key}`);
  }
  for (const key of ['ArrowDown', 'ArrowRight']) {
    assert.equal(nextEnabledIndex([true, true, true], -1, key), 0, `neutral focus forward: ${key}`);
    assert.equal(nextEnabledIndex([true, true, true], 2, key), 0, `forward wrap: ${key}`);
  }
  for (const key of ['ArrowUp', 'ArrowLeft']) {
    assert.equal(nextEnabledIndex([true, true, true], -1, key), 2, `neutral focus backward: ${key}`);
    assert.equal(nextEnabledIndex([true, true, true], 0, key), 2, `backward wrap: ${key}`);
  }
});

test('UI update detection compares entry resources and retains the original load failure', async (t) => {
  const { interfaceResourcesChanged, interfaceUpdateSnapshot, reportInterfaceLoadError, subscribeInterfaceUpdates } = await loadGuiModule(t, '/src/services/interfaceUpdates.ts');
  assert.equal(interfaceResourcesChanged(['entry-a.js', 'style-a.css'], ['style-a.css', 'entry-a.js']), false);
  assert.equal(interfaceResourcesChanged(['entry-a.js'], ['entry-b.js']), true);
  assert.equal(interfaceResourcesChanged(['entry-a.js'], ['entry-a.js', 'style-b.css']), true);
  let notifications = 0;
  const unsubscribe = subscribeInterfaceUpdates(() => notifications++);
  reportInterfaceLoadError(new Error('Importing a module script failed: SettingsCenter-old.js'));
  assert.equal(interfaceUpdateSnapshot().error, 'Importing a module script failed: SettingsCenter-old.js');
  assert.equal(interfaceUpdateSnapshot().available, false);
  assert.equal(notifications, 1);
  unsubscribe();
  reportInterfaceLoadError(new Error('second failure'));
  assert.equal(notifications, 1);
});

test('interface refresh preserves view state and leaves unsaved settings for the user', async (t) => {
  const previous = { window: globalThis.window, sessionStorage: globalThis.sessionStorage };
  const saved = new Map();
  const scheduled = [];
  let reloads = 0;
  globalThis.sessionStorage = { getItem: key => saved.get(key) ?? null, removeItem: key => saved.delete(key), setItem: (key, value) => saved.set(key, value) };
  globalThis.window = { setTimeout: callback => scheduled.push(callback), location: { reload: () => reloads++ } };
  t.after(() => {
    for (const key of Object.keys(previous)) {
      if (previous[key] === undefined) delete globalThis[key]; else globalThis[key] = previous[key];
    }
  });
  const { refreshInterface, registerInterfaceReloadGuard, registerInterfaceReloadView } = await loadGuiModule(t, '/src/services/interfaceReload.ts');
  let guard = { label: 'External tool connection', busy: false };
  const releaseGuard = registerInterfaceReloadGuard(() => guard);
  const importGuard = { label: 'Import theme', busy: false };
  const releaseImport = registerInterfaceReloadGuard(() => importGuard);
  const releaseView = registerInterfaceReloadView('reader', () => ({ previewId: 'preview-7', scroll: 42 }));
  t.after(() => { releaseGuard(); releaseImport(); releaseView(); });
  assert.deepEqual(refreshInterface(), { status: 'needsUser', guards: [guard, importGuard] });
  guard = { ...guard, busy: true };
  assert.deepEqual(refreshInterface(), { status: 'needsUser', guards: [guard, importGuard] });
  releaseImport();
  assert.deepEqual(refreshInterface(), { status: 'needsUser', guards: [guard] });
  assert.equal(saved.size, 0);
  assert.equal(scheduled.length, 0);
  releaseGuard();
  assert.deepEqual(refreshInterface(), { status: 'scheduled', guards: [] });
  assert.deepEqual(JSON.parse(saved.get('achbit:interface-reload')), { reader: { previewId: 'preview-7', scroll: 42 } });
  assert.equal(reloads, 0);
  scheduled.shift()();
  assert.equal(reloads, 1);
});
