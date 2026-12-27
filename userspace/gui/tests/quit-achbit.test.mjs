import assert from 'node:assert/strict';
import test from 'node:test';
import { Children, createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { findReactElement, loadGuiModules } from './gui-projection-contract.mjs';

const sectionsPath = '/src/components/settings-center/sections/CategorizedSettingsSections.tsx';
const startupPath = '/src/components/shared/HostStartupDiagnostic.tsx';
const actionPath = '/src/components/settings-center/QuitAchbitAction.tsx';
const runtimePath = '/src/services/runtimeAdapter.ts';
function shell(t, { remote = false, preview = false, native = true, bound = true } = {}) {
  const old = globalThis.window, calls = [];
  globalThis.window = { location: new URL('achbit-gui://localhost/index.html'),
    ...(bound && { __ACHBIT_HOST_BOOT__: { schemaVersion: 'achbit.host-ui-bootstrap', host: '127.0.0.1', port: '32123',
      uiToken: `acui_${'a'.repeat(64)}`, windowChrome: 'custom', remote } }),
    __ACHBIT_BROWSER_PREVIEW__: preview,
    ...(native && { __TAURI__: { core: { invoke: async (...args) => { calls.push(args); return { status: 'exiting' }; } } } }),
  };
  t.after(() => { if (old === undefined) delete globalThis.window; else globalThis.window = old; });
  return calls;
}

function capture(fn) {
  let tree;
  function Probe() { tree = fn(); return null; }
  renderToStaticMarkup(createElement(Probe));
  return tree;
}

test('About exposes a one-shot local quit action; opening or finding it sends nothing', async t => {
  const calls = shell(t);
  const [{ GuiSettingsSection, settingsSearchDefinitions }] = await loadGuiModules(t, [sectionsPath]);
  const about = renderToStaticMarkup(createElement(GuiSettingsSection, { category: 'about', apiStatus: 'connected' }));
  assert.match(about, /退出 Achbit|Quit Achbit/, 'the local desktop About page has a quit action');
  for (const [locale, title] of [['zh-CN', '退出 Achbit'], ['en-US', 'Quit Achbit']]) {
    const entries = settingsSearchDefinitions(locale, 'macos').filter(entry => entry.title === title);
    assert.equal(entries.length, 1); assert.equal(entries[0].category, 'about');
  }
  assert.deepEqual(calls, [], 'showing or searching About must not query or stop the Host');
});

const stalled = { phase: 'failed', stage: 'health', code: 'host_connection_health_failed',
  message: 'Resource temporarily unavailable (os error 35)', diagnosticRef: 'host-startup/test' };

test('local startup failure exposes the same Quit flow before attachment and preserves Retry', async t => {
  const calls = shell(t);
  const [{ HostStartupDiagnostic }, { default: QuitAchbitAction }] = await loadGuiModules(t, [startupPath, actionPath]);
  const onRetry = () => {};
  const view = (status, language, extra) => HostStartupDiagnostic({ status, language, onRetry, ...extra });
  for (const [language, title] of [['zh-CN', '退出 Achbit'], ['en-US', 'Quit Achbit']]) {
    const startup = view(stalled, language);
    const text = renderToStaticMarkup(startup);
    assert.ok(text.includes(title), 'a failed Host must remain quittable without opening Settings');
    assert.ok(text.includes(stalled.message) && text.includes(stalled.diagnosticRef));
    assert.ok(findReactElement(startup, node => node.props.onClick === onRetry));
    assert.equal(findReactElement(startup, node => node.type === QuitAchbitAction).props.language, language);
    assert.ok(renderToStaticMarkup(view({ ...stalled, phase: 'blocked' }, language)).includes(title));
    for (const other of [view({ ...stalled, stage: 'ssh' }, language), view(null, language, { workspaceError: 'offline' }),
      view(stalled, language, { busy: true })]) assert.equal(renderToStaticMarkup(other).includes(title), false);
  }
  assert.deepEqual(calls, [], 'showing a diagnostic cannot request shutdown');
});

test('remote windows, browser previews and unbound native contexts cannot target a local Host', async t => {
  for (const [name, options] of [['SSH', { remote: true }], ['preview', { preview: true }],
    ['ordinary browser', { native: false, bound: false }], ['secondary WebView', { bound: false }]]) {
    await t.test(name, async sub => {
      const calls = shell(sub, options);
      const [{ GuiSettingsSection, settingsSearchDefinitions }, runtime, { HostStartupDiagnostic }] =
        await loadGuiModules(sub, [sectionsPath, runtimePath, startupPath]);
      assert.doesNotMatch(renderToStaticMarkup(createElement(HostStartupDiagnostic,
        { status: stalled, language: 'en-US', onRetry: () => {} })), /Quit Achbit/);
      assert.equal(runtime.canQuitAchbit(), false);
      assert.doesNotMatch(renderToStaticMarkup(createElement(GuiSettingsSection, { category: 'about', apiStatus: 'connected' })), /退出 Achbit|Quit Achbit/);
      assert.equal(settingsSearchDefinitions('en-US', 'macos').some(entry => entry.title === 'Quit Achbit'), false);
      await assert.rejects(runtime.quitAchbit(null, false), /local_quit_unavailable/);
      assert.deepEqual(calls, []);
    });
  }
});

const byAction = (view, name) => findReactElement(view, node => node.props['data-ui-action'] === `settings.quit.${name}`);
test('About quit layout: Quit follows Reload and its explanation belongs to the confirmation', async t => {
  const calls = shell(t);
  const [{ GuiSettingsSection }, { QuitAchbitControls }, { useSettingsStore }, { t: label }] = await loadGuiModules(t,
    [sectionsPath, actionPath, '/src/state/settingsStore.ts', '/src/i18n.ts']);
  const settings = useSettingsStore.getInitialState(), saved = settings.effectiveSettings;
  t.after(() => { settings.effectiveSettings = saved; });
  for (const [language, reload] of [['zh-CN', '重新加载界面'], ['en-US', 'Reload interface']]) {
    settings.effectiveSettings = { ...saved, 'workbench.language': language };
    const view = capture(() => GuiSettingsSection({ category: 'about', apiStatus: 'connected' }));
    const row = findReactElement(view, e => Children.toArray(e.props.children).some(child => child.props?.children === reload));
    const buttons = [...renderToStaticMarkup(row).matchAll(/<button\b[^>]*>([^<]*)<\/button>/g)].map(match => match[1]);
    assert.equal(buttons[buttons.indexOf(reload) + 1], label(language, 'settings.quit.action'), 'both actions share the same row in this order');
    const controls = capture(() => QuitAchbitControls({ language, state: { busy: false, prompt: null, error: null }, action: {} }));
    const button = byAction(controls, 'open');
    assert.equal(button.props['aria-haspopup'], 'dialog');
    assert.equal(renderToStaticMarkup(controls).includes(label(language, 'settings.quit.scope')), false);
  }
  assert.deepEqual(calls, []);
});

const flush = () => new Promise(resolve => setImmediate(resolve));
const request = (confirmHostId = null, hasUnsavedChanges = false) => ['achbit_quit', { confirmHostId, hasUnsavedChanges }];

test('opening or cancelling Quit keeps an idle Host running; confirming exits once', async t => {
  const calls = shell(t);
  const [{ createQuitAction, QuitAchbitControls }, { ModalDialog }] = await loadGuiModules(t, [actionPath, '/src/ui-components/index.ts']);
  let state = { busy: false, prompt: null, error: null };
  const flow = createQuitAction(next => { state = next; });
  const view = language => capture(() => QuitAchbitControls({ language, state, action: flow }));
  for (const [language, message] of [['zh-CN', /断开所有连接/], ['en-US', /all clients/]]) {
    const entry = byAction(view(language), 'open');
    assert.equal(entry.props.onFocus, undefined);
    assert.equal(entry.props.onMouseEnter, undefined);
    entry.props.onClick();
    const opened = view(language);
    const dialog = findReactElement(opened, node => node.type === ModalDialog);
    assert.match(renderToStaticMarkup(dialog.props.children), message);
    dialog.props.onClose();
    byAction(opened, 'confirm').props.onClick();
  }
  assert.deepEqual(calls, [], 'dismissed prompts and stale controls cannot quit');
  flow.open();
  const current = state.prompt;
  await Promise.all([flow.submit(current), flow.submit(current)]);
  flow.open();
  await flow.submit(current);
  assert.equal(state.busy, true);
  assert.deepEqual(calls, [request()]);
});

test('quit confirmation defaults to cancel, preserves unsaved warnings and confirms only the original Host', async t => {
  const calls = shell(t);
  const [{ createQuitAction, QuitAchbitControls }, guards, { ModalDialog }] = await loadGuiModules(t,
    [actionPath, '/src/services/interfaceReload.ts', '/src/ui-components/index.ts']);
  const clear = guards.registerInterfaceReloadGuard(() => ({ label: 'Remote profile', busy: false })); t.after(clear);
  let state, finishExit;
  const flow = createQuitAction(next => { state = next; });
  window.__TAURI__.core.invoke = async (...args) => {
    calls.push(args);
    return args[1].confirmHostId === null ? { status: 'confirmationRequired', hostId: 'host:first', active: true }
      : new Promise(resolve => { finishExit = resolve; });
  };
  const controls = (language = 'en-US') => capture(() => QuitAchbitControls({ language, state, action: flow }));
  flow.open(); await flow.submit(state.prompt);
  const initial = controls(), modal = findReactElement(initial, node => node.type === ModalDialog);
  const text = renderToStaticMarkup(modal.props.children);
  assert.match(text, /shared Host on this computer/); assert.match(text, /all clients/);
  assert.match(text, /Unfinished tasks will stop/); assert.match(text, /Remote profile/);
  assert.equal(byAction(initial, 'cancel').props.autoFocus, true);
  assert.notEqual(byAction(initial, 'confirm').props.autoFocus, true);
  const chinese = renderToStaticMarkup(findReactElement(controls('zh-CN'), node => node.type === ModalDialog).props.children);
  assert.match(chinese, /本机共享/); assert.match(chinese, /尚未保存/);
  byAction(initial, 'cancel').props.onClick();
  byAction(initial, 'confirm').props.onClick(); // A control from the dismissed dialog has no consent.
  assert.deepEqual(calls, [request(null, true)]);
  flow.open(); await flow.submit(state.prompt); findReactElement(controls(), node => node.type === ModalDialog).props.onClose();
  assert.deepEqual(calls, [request(null, true), request(null, true)], 'Escape or backdrop never confirms');
  flow.open(); await flow.submit(state.prompt);
  const live = controls(); clear(); // Read current guards when the user actually confirms.
  byAction(live, 'confirm').props.onClick(); byAction(live, 'confirm').props.onClick(); byAction(live, 'cancel').props.onClick();
  assert.equal(state.busy, true); assert.equal(byAction(controls(), 'cancel').props.disabled, true);
  assert.deepEqual(calls.slice(2), [request(null, true), request('host:first', false)]);
  finishExit({ status: 'exiting' }); await flush();
  assert.equal(state.prompt, null); assert.equal(state.busy, true);
});

test('failed shutdown offers a separate force confirmation bound to the same local Host', async t => {
  const calls = shell(t);
  const [{ createQuitAction, QuitAchbitControls }, { ModalDialog }] = await loadGuiModules(t,
    [actionPath, '/src/ui-components/index.ts']);
  const reason = 'managed_process_cleanup_failed: Process registry lock failed';
  window.__TAURI__.core.invoke = async (...args) => {
    calls.push(args);
    const { confirmHostId, force } = args[1];
    if (force) return { status: 'exiting' };
    return { status: 'confirmationRequired', hostId: 'host:attached', active: true,
      ...(confirmHostId && { forceReason: reason }) };
  };
  let state;
  const action = createQuitAction(next => { state = next; });
  action.open(); await action.submit(state.prompt);
  const ordinary = state.prompt;
  await action.submit(ordinary);
  const forcePrompt = state.prompt;
  const view = capture(() => QuitAchbitControls({ language: 'zh-CN', state, action }));
  const modal = findReactElement(view, node => node.type === ModalDialog);
  assert.match(renderToStaticMarkup(modal.props.children), /立即中断未完成的任务/);
  assert.match(renderToStaticMarkup(modal.props.children), /Process registry lock failed/);
  assert.equal(byAction(view, 'confirm').props.children, '强制退出');
  const desktop = capture(() => QuitAchbitControls({ language: 'zh-CN', action,
    state: { ...state, prompt: { ...state.prompt, hostId: 'desktop:1234', desktopOnly: true } } }));
  const desktopText = renderToStaticMarkup(findReactElement(desktop, node => node.type === ModalDialog).props.children);
  assert.match(desktopText, /无法确认共享 Host 的状态/);
  assert.doesNotMatch(desktopText, /断开所有|立即中断/);
  assert.equal(byAction(view, 'cancel').props.autoFocus, true);
  await action.submit(ordinary);
  action.cancel(forcePrompt);
  await action.submit(forcePrompt);
  assert.deepEqual(calls, [request(), request('host:attached')]);
  action.open(); await action.submit(state.prompt);
  await action.submit(state.prompt);
  await action.submit(state.prompt);
  assert.deepEqual(calls.at(-1), ['achbit_quit', { confirmHostId: 'host:attached', hasUnsavedChanges: false, force: true }]);
  assert.equal(state.busy, true);
});

test('a quit failure remains visible and retry starts with no previous Host confirmation', async t => {
  const calls = shell(t);
  const [{ createQuitAction, QuitAchbitControls }, runtime] = await loadGuiModules(t, [actionPath, runtimePath]);
  const problem = new Error('quit_target_changed: original native error');
  window.__TAURI__.core.invoke = async () => { throw problem; };
  await assert.rejects(runtime.quitAchbit(null, false), error => error === problem);
  let state;
  const flow = createQuitAction(next => { state = next; });
  window.__TAURI__.core.invoke = async (...args) => {
    calls.push(args);
    if (args[1].confirmHostId !== null) throw problem;
    return calls.length === 1 ? { status: 'confirmationRequired', hostId: 'host:previous', active: true } : { status: 'exiting' };
  };
  flow.open(); await flow.submit(state.prompt); await flow.submit(state.prompt);
  const view = capture(() => QuitAchbitControls({ language: 'en-US', state, action: flow }));
  assert.equal(findReactElement(view, node => node.props.role === 'alert').props.children, problem.message);
  assert.equal(byAction(view, 'open').props.disabled, false);
  byAction(view, 'open').props.onClick(); await flow.submit(state.prompt);
  assert.deepEqual(calls, [request(), request('host:previous'), request()]);
});
