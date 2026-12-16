import assert from 'node:assert/strict';
import test from 'node:test';
import { loadGuiModule, loadGuiModules, installGuiFetch } from '../gui-projection-contract.mjs';

test('sidebar reordering preserves project ownership and ignores stale drag targets', async (t) => {
  const { moveSidebarItem } = await loadGuiModule(t, '/src/achbit-gui/layout/sidebarOrder.ts');
  const projects = [{ id: 'p:a' }, { id: 'p:b' }, { id: 'p:c' }];
  const sessions = [
    { id: 's:a', projectId: 'p:a' }, { id: 's:b', projectId: 'p:a' },
    { id: 's:c', projectId: 'p:b' }, { id: 's:d' }, { id: 's:e' },
  ];
  const original = structuredClone({ projects, sessions });
  const project = (id) => ({ kind: 'project', id });
  const session = (id) => ({ kind: 'session', ...sessions.find((entry) => entry.id === id) });
  const empty = { projects: [], sessions: [] };
  const first = moveSidebarItem(empty, projects, sessions, project('p:c'), project('p:a'), 'before');
  assert.deepEqual(first.projects, ['p:c', 'p:a', 'p:b']);
  assert.deepEqual(moveSidebarItem(first, projects, sessions, project('p:c'), project('p:b'), 'after').projects, ['p:a', 'p:b', 'p:c']);
  const nested = moveSidebarItem(first, projects, sessions, session('s:b'), session('s:a'), 'before');
  assert.deepEqual(nested.sessions, ['s:b', 's:a', 's:c', 's:d', 's:e']);
  assert.deepEqual(nested.projects, first.projects);
  const standalone = moveSidebarItem(nested, projects, sessions, session('s:e'), session('s:d'), 'before');
  assert.deepEqual(standalone.sessions, ['s:b', 's:a', 's:c', 's:e', 's:d']);
  assert.equal(moveSidebarItem(standalone, projects, sessions, session('s:a'), session('s:c'), 'before'), null);
  assert.equal(moveSidebarItem(standalone, projects, sessions, session('s:a'), session('s:d'), 'after'), null);
  assert.equal(moveSidebarItem(standalone, projects, sessions, project('p:a'), session('s:a'), 'after'), null);
  assert.equal(moveSidebarItem(standalone, projects, sessions, project('p:deleted'), project('p:a'), 'before'), null);
  const changed = sessions.map((entry) => entry.id === 's:b' ? { ...entry, projectId: 'p:b' } : entry);
  assert.equal(moveSidebarItem(standalone, projects, changed, session('s:b'), session('s:a'), 'after'), null);
  assert.deepEqual({ projects, sessions }, original);
});

test('sidebar manual order survives catalog updates while new and deleted entries remain correct', async (t) => {
  const { orderSidebarItems, readSidebarOrder } = await loadGuiModule(t, '/src/achbit-gui/layout/sidebarOrder.ts');
  const saved = readSidebarOrder(JSON.stringify({ projects: ['p:b', 'p:deleted', 'p:a'], sessions: [] }));
  const updatedCatalog = [{ id: 'p:a', updatedAt: 'later' }, { id: 'p:new' }, { id: 'p:b', updatedAt: 'earlier' }];
  assert.deepEqual(orderSidebarItems(updatedCatalog, saved.projects).map((entry) => entry.id), ['p:new', 'p:b', 'p:a']);
  assert.deepEqual(orderSidebarItems([], saved.projects), []);
  assert.deepEqual(orderSidebarItems(updatedCatalog, []).map((entry) => entry.id), updatedCatalog.map((entry) => entry.id));
  assert.throws(() => readSidebarOrder('{broken'), SyntaxError);
  assert.throws(() => readSidebarOrder('{"projects":false,"sessions":[]}'), /gui.sidebarOrder/);
});

test('sidebar order uses the shared settings store and failed saves retain the saved order', async (t) => {
  const [{ useSettingsStore }, { SIDEBAR_ORDER_SETTING, readSidebarOrder }] = await loadGuiModules(t, [
    '/src/state/settingsStore.ts', '/src/achbit-gui/layout/sidebarOrder.ts',
  ]);
  let persisted = { 'gui.colorTheme': 'dark' };
  let fail = false;
  installGuiFetch(t, (url, init) => {
    assert.equal(url.pathname, '/api/user-settings');
    if (init.method === 'PATCH') {
      const { patches } = JSON.parse(init.body);
      assert.deepEqual(Object.keys(patches), [SIDEBAR_ORDER_SETTING]);
      if (fail) return Response.json({ ok: false, message: 'settings write failed' });
      persisted = { ...persisted, ...patches };
      return Response.json({ ok: true, data: { settings: persisted, changedKeys: Object.keys(patches), activation: 'immediate' } });
    }
    return Response.json({ ok: true, data: { settings: persisted, runtimeSettings: persisted, storePath: '/test/user-settings.json' } });
  });
  await useSettingsStore.getState().loadUserSettings();
  assert.deepEqual(readSidebarOrder(useSettingsStore.getState().effectiveSettings[SIDEBAR_ORDER_SETTING]), { projects: [], sessions: [] });
  const order = { projects: ['p:b', 'p:a'], sessions: ['s:b', 's:a'] };
  assert.equal(await useSettingsStore.getState().patchUserSetting(SIDEBAR_ORDER_SETTING, JSON.stringify(order)), 'immediate');
  const [{ useSettingsStore: reloaded }] = await loadGuiModules(t, ['/src/state/settingsStore.ts']);
  await reloaded.getState().loadUserSettings();
  assert.deepEqual(readSidebarOrder(reloaded.getState().effectiveSettings[SIDEBAR_ORDER_SETTING]), order);
  assert.equal(reloaded.getState().effectiveSettings['gui.colorTheme'], 'dark');
  fail = true;
  assert.equal(await reloaded.getState().patchUserSetting(SIDEBAR_ORDER_SETTING, '{"projects":[],"sessions":[]}'), null);
  assert.match(reloaded.getState().errorMessage, /settings write failed/);
  assert.deepEqual(readSidebarOrder(reloaded.getState().effectiveSettings[SIDEBAR_ORDER_SETTING]), order);
});

test('runtime file visibility is a searchable shared GUI preference and failed saves retain its value', async (t) => {
  const [{ useSettingsStore, shellPreferenceSettingDefinitions }, { GuiSettingsSection, settingsSearchDefinitions }, { matchesSettingsQuery }] = await loadGuiModules(t, [
    '/src/state/settingsStore.ts', '/src/components/settings-center/sections/CategorizedSettingsSections.tsx',
    '/src/components/settings-center/settingsSearch.tsx',
  ]);
  const key = 'gui.showRuntimeFiles';
  const definition = shellPreferenceSettingDefinitions('gui').find(item => item.key === key);
  assert.equal(definition.control, 'boolean');
  assert.deepEqual(definition.catalog.shellSurface, ['gui']);
  let persisted = { 'workbench.language': 'en-US', 'gui.defaultFileOpen': 'reader' };
  let fail = false;
  installGuiFetch(t, (url, init) => {
    assert.equal(url.pathname, '/api/user-settings');
    if (init.method === 'PATCH') {
      const { patches } = JSON.parse(init.body);
      assert.deepEqual(Object.keys(patches), [key]);
      if (fail) return Response.json({ ok: false, message: 'settings write failed' });
      persisted = { ...persisted, ...patches };
      return Response.json({ ok: true, data: { settings: persisted, changedKeys: [key], activation: 'immediate' } });
    }
    return Response.json({ ok: true, data: { settings: persisted, runtimeSettings: persisted, storePath: '/test/user-settings.json' } });
  });
  await useSettingsStore.getState().loadUserSettings();
  assert.equal(useSettingsStore.getState().effectiveSettings[key], false);
  assert.equal(await useSettingsStore.getState().patchUserSetting(key, true), 'immediate');
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const initial = useSettingsStore.getInitialState();
  const original = initial.effectiveSettings;
  t.after(() => { initial.effectiveSettings = original; });
  initial.effectiveSettings = useSettingsStore.getState().effectiveSettings;
  const html = renderToStaticMarkup(createElement(GuiSettingsSection, { category: 'files', apiStatus: 'ready' }));
  assert.match(html, /aria-label="Show runtime files"[^>]*checked=""/);
  assert.match(html, /aria-label="Open files with"/, 'the destination page retains its complete settings');
  for (const [language, label] of [['zh-CN', '显示运行环境文件'], ['en-US', 'Show runtime files']]) {
    const search = settingsSearchDefinitions(language, 'macos').find(item => item.id === key);
    assert.equal(search.category, 'files');
    assert.equal(search.title, label);
    assert.equal(matchesSettingsQuery('runtime', search.title, search.keywords), true);
    const fileOpen = settingsSearchDefinitions(language, 'macos').find(item => item.id === 'gui.defaultFileOpen');
    assert.equal(matchesSettingsQuery('runtime', fileOpen.title, fileOpen.keywords), false);
  }
  const { useSettingsStore: reloaded } = await loadGuiModule(t, '/src/state/settingsStore.ts');
  await reloaded.getState().loadUserSettings();
  assert.equal(reloaded.getState().effectiveSettings[key], true);
  assert.equal(reloaded.getState().effectiveSettings['gui.defaultFileOpen'], 'reader');
  fail = true;
  assert.equal(await reloaded.getState().patchUserSetting(key, false), null);
  assert.equal(reloaded.getState().effectiveSettings[key], true);
  assert.match(reloaded.getState().errorMessage, /settings write failed/);
});

test('file preview preferences retain diff layout across reloads and failed saves', async t => {
  const key = 'gui.diffLayout';
  let persisted = {}, fail = false;
  installGuiFetch(t, (url, init) => {
    assert.equal(url.pathname, '/api/user-settings');
    if (init.method === 'PATCH') {
      if (fail) return Response.json({ ok: false, message: 'settings write failed' });
      const { patches } = JSON.parse(init.body);
      assert.deepEqual(patches, { [key]: 'split' });
      persisted = patches;
      return Response.json({ ok: true, data: { settings: persisted, changedKeys: [key], activation: 'immediate' } });
    }
    return Response.json({ ok: true, data: { settings: persisted, runtimeSettings: persisted, storePath: '/test/settings.json' } });
  });
  const load = async () => {
    const { useSettingsStore } = await loadGuiModule(t, '/src/state/settingsStore.ts');
    await useSettingsStore.getState().loadUserSettings();
    return useSettingsStore;
  };
  const first = await load();
  assert.equal(first.getState().effectiveSettings[key], 'inline');
  assert.equal(await first.getState().patchUserSetting(key, 'split'), 'immediate');
  const second = await load();
  assert.equal(second.getState().effectiveSettings[key], 'split');
  fail = true;
  assert.equal(await second.getState().patchUserSetting(key, 'inline'), null);
  assert.equal(second.getState().effectiveSettings[key], 'split');
  assert.match(second.getState().errorMessage, /settings write failed/);
});

test('native path selection preserves OS paths, cancellation and dialog errors', async (t) => {
  const previousWindow = globalThis.window;
  const [{ pickNativePaths, hasNativePathPicker }] = await loadGuiModules(t, ['/src/services/runtimeAdapter.ts']);
  t.after(() => { if (previousWindow === undefined) delete globalThis.window; else globalThis.window = previousWindow; });
  const calls = [];
  let selected = null;
  let failure = null;
  const invoke = async (command, args) => {
    calls.push({ command, args });
    if (failure) throw failure;
    return selected;
  };
  globalThis.window = { __TAURI__: { core: { invoke } }, __TAURI_INTERNALS__: { invoke } };
  assert.equal(hasNativePathPicker(), true);
  for (const path of [String.raw`C:\Users\开发者\My Skills`, String.raw`\\server\team share\Skills`]) {
    selected = path;
    assert.deepEqual(await pickNativePaths({ kind: 'directory', title: 'Choose a Skill folder' }), [{ path, kind: 'directory' }]);
    assert.equal(calls.at(-1).command, 'plugin:dialog|open');
    assert.equal(calls.at(-1).args.options.directory, true);
    assert.equal(calls.at(-1).args.options.multiple, false);
  }
  selected = '/Users/developer/My Skills/SKILL.md';
  const filters = [{ name: 'Skill', extensions: ['md'] }];
  assert.deepEqual(await pickNativePaths({ kind: 'file', title: 'Choose SKILL.md', filters }), [{ path: selected, kind: 'file' }]);
  assert.equal(calls.at(-1).args.options.directory, false);
  assert.deepEqual(calls.at(-1).args.options.filters, filters);
  selected = null;
  assert.equal(await pickNativePaths({ kind: 'directory', title: 'Choose folder' }), null);
  failure = new Error('dialog could not open');
  await assert.rejects(pickNativePaths({ kind: 'file', title: 'Choose file' }), (error) => error === failure);
  failure = null;
  window.navigator = { platform: 'MacIntel' };
  for (const kind of ['file', 'directory', 'path']) {
    const options = { kind, title: 'Choose item', defaultPath: '/Users/developer', filters };
    assert.equal(await pickNativePaths(options), null);
    const { command, args } = calls.at(-1);
    assert.equal(command, 'achbit_pick_path');
    assert.equal(args.options.kind, kind);
    assert.equal(args.options.defaultPath, options.defaultPath);
    assert.deepEqual(args.options.filters, filters);
    selected = [{ path: '/Users/developer/资料', kind: kind === 'file' ? 'file' : 'directory' }];
    assert.deepEqual(await pickNativePaths(options), selected);
    selected = null;
  }
  failure = new Error('native_dialog_already_open');
  await assert.rejects(pickNativePaths({ kind: 'file', title: 'Choose file' }), error => error === failure);
  globalThis.window = {};
  assert.equal(hasNativePathPicker(), false);
  const callCount = calls.length;
  await assert.rejects(pickNativePaths({ kind: 'directory', title: 'Choose folder' }), /native_path_picker_unavailable/);
  assert.equal(calls.length, callCount);
});

test('Windows sandbox initialization uses the injected Host origin and preserves setup failures', async (t) => {
  const previousWindow = globalThis.window;
  t.after(() => { if (previousWindow === undefined) delete globalThis.window; else globalThis.window = previousWindow; });
  const uiToken = `acui_${'12'.repeat(32)}`;
  globalThis.window = {
    location: { protocol: 'http:', hostname: 'achbit-gui.localhost', origin: 'http://achbit-gui.localhost' },
    __ACHBIT_HOST_BOOT__: { schemaVersion: 'achbit.host-ui-bootstrap', host: '127.0.0.1', port: '49123', uiToken, windowChrome: 'custom' },
  };
  const [{ initializeWorkspaceSandbox }] = await loadGuiModules(t, ['/src/services/apiClient.ts']);
  let calls = 0;
  installGuiFetch(t, (url, init) => {
    calls += 1;
    assert.equal(url.href, 'http://127.0.0.1:49123/api/user-settings/workspace-sandbox');
    assert.equal(init.method, 'POST');
    assert.equal(init.headers['x-achbit-host-ui-token'], uiToken);
    assert.deepEqual(JSON.parse(init.body), {});
    return Response.json({ ok: false, error: 'workspace_sandbox_setup_failed', message: 'administrator request declined' });
  });
  const result = await initializeWorkspaceSandbox();
  assert.equal(calls, 1);
  assert.equal(result.ok, false);
  assert.equal(result.error, 'workspace_sandbox_setup_failed');
  assert.equal(result.message, 'administrator request declined');
});

test('Host workspace initialization preserves the current workspace or opens the native default directory', async (t) => {
  const previousWindow = globalThis.window;
  const previousDocument = globalThis.document;
  t.after(() => {
    if (previousWindow === undefined) delete globalThis.window; else globalThis.window = previousWindow;
    if (previousDocument === undefined) delete globalThis.document; else globalThis.document = previousDocument;
  });
  const { initializeHostWorkspace } = await loadGuiModule(t, '/src/services/workspaceInitialization.ts');
  globalThis.document = { documentElement: { dataset: { product: 'achbit-gui' } } };
  let defaultPath = '/Users/developer/Achbit workspace';
  const calls = [];
  globalThis.window = { __TAURI__: { core: { invoke: async (command) => {
    calls.push(command);
    assert.equal(command, 'achbit_default_workspace_path');
    return defaultPath;
  } } } };
  const workspace = { id: 'workspace:current', name: 'Existing', source: 'directory', sourcePath: null,
    folders: [{ id: 'folder:current', name: 'Existing', absolutePath: '/existing', originalPath: '/existing', isAbsolute: true }],
    unsupportedFields: [], openedAt: '2026-09-18T00:00:00Z' };
  let current = workspace;
  installGuiFetch(t, (url, init) => {
    calls.push(url.pathname);
    if (url.pathname === '/api/workspaces/current') return Response.json({ ok: true, data: { current, fallbackUsed: false, lastError: null } });
    assert.equal(url.pathname, '/api/workspaces/open');
    assert.equal(init.method, 'POST');
    assert.deepEqual(JSON.parse(init.body), { path: defaultPath });
    return Response.json({ ok: true, data: { workspace } });
  });
  await initializeHostWorkspace();
  assert.deepEqual(calls.splice(0), ['/api/workspaces/current']);
  current = null;
  await initializeHostWorkspace();
  assert.deepEqual(calls.splice(0), ['/api/workspaces/current', 'achbit_default_workspace_path', '/api/workspaces/open']);
  defaultPath = null;
  await initializeHostWorkspace();
  assert.deepEqual(calls, ['/api/workspaces/current', 'achbit_default_workspace_path']);
});

test('Host workspace initialization propagates the failing request without opening or retrying', async (t) => {
  const previousDocument = globalThis.document;
  t.after(() => { if (previousDocument === undefined) delete globalThis.document; else globalThis.document = previousDocument; });
  globalThis.document = { documentElement: { dataset: {} } };
  const { initializeHostWorkspace } = await loadGuiModule(t, '/src/services/workspaceInitialization.ts');
  const paths = ['/api/workspaces/current', '/api/workspaces/default-path', '/api/workspaces/open'];
  const replies = [
    { ok: true, data: { current: null, fallbackUsed: false, lastError: null } },
    { ok: true, data: { path: '/workspace/default' } },
  ];
  let failureAt;
  let invalidSuccess;
  let calls;
  installGuiFetch(t, (url) => {
    const index = calls.length;
    calls.push(url.pathname);
    assert.equal(url.pathname, paths[index]);
    return Response.json(index === failureAt
      ? invalidSuccess ? { ok: true } : { ok: false, error: 'workspace_failed', message: `Original failure: ${paths[index]}` }
      : replies[index]);
  });
  for (failureAt = 0; failureAt < paths.length; failureAt += 1) {
    calls = [];
    invalidSuccess = false;
    await assert.rejects(initializeHostWorkspace(), { message: `Original failure: ${paths[failureAt]}` });
    assert.deepEqual(calls, paths.slice(0, failureAt + 1));
    calls = [];
    invalidSuccess = true;
    await assert.rejects(initializeHostWorkspace());
    assert.deepEqual(calls, paths.slice(0, failureAt + 1));
  }
});

test('one native reference request returns the actual file or folder kind', async (t) => {
  const previousWindow = globalThis.window;
  t.after(() => { if (previousWindow === undefined) delete globalThis.window; else globalThis.window = previousWindow; });
  const [{ pickNativePaths }] = await loadGuiModules(t, ['/src/services/runtimeAdapter.ts']);
  const options = { kind: 'path', title: 'Files and folders', selectLabel: 'Attach', cancelLabel: 'Cancel' };
  let selection;
  let failure;
  let calls = 0;
  globalThis.window = { __TAURI__: { core: { invoke: async (command, args) => {
    calls += 1;
    assert.equal(command, 'achbit_pick_path');
    assert.equal(args.options.title, options.title);
    assert.equal(args.options.selectLabel, 'Attach');
    assert.equal(args.options.cancelLabel, 'Cancel');
    if (failure) throw failure;
    return selection;
  } } } };
  const references = [
    { path: String.raw`C:\Users\开发者\project\README.md`, kind: 'file' },
    // A dot in a directory name must not turn it into a file reference.
    { path: String.raw`\\server\team share\source.v2`, kind: 'directory' },
    { path: '/Users/developer/project/src', kind: 'directory' },
    { path: '/Users/developer/project/Makefile', kind: 'file' },
  ];
  for (const reference of references) {
    selection = [reference];
    assert.deepEqual(await pickNativePaths(options), [reference]);
  }
  selection = [references[0], references[3]];
  assert.deepEqual(await pickNativePaths({ ...options, multiple: true }), selection);
  await assert.rejects(pickNativePaths(options), /native_path_selection_count_invalid/);
  selection = null;
  assert.equal(await pickNativePaths(options), null);
  failure = new Error('native selection failed');
  await assert.rejects(pickNativePaths(options), (error) => error === failure);
  assert.equal(calls, references.length + 4);
});

test('Skill settings read mounted guidance from the live plugin catalog', async (t) => {
  const catalog = { revision: 'catalog:skills', plugins: [{ uri: 'plugin://example@local',
    displayName: 'Example', shortDescription: 'A text Skill.', source: 'mounted',
    category: 'reference', contributionKind: 'skill', discovery: 'default',
    activationMediaTypes: [], enabled: true, available: true,
    management: { key: 'skills.mounts', id: 'skill:example' } }] };
  installGuiFetch(t, async (url, init) => {
    assert.equal(url.pathname, '/api/conversation/plugins');
    assert.equal(init.method ?? 'GET', 'GET');
    return Response.json({ ok: true, data: catalog });
  });
  const { getPluginCatalog } = await loadGuiModule(t, '/src/services/localAgentApi.ts');
  assert.deepEqual(await getPluginCatalog(), catalog);
});
