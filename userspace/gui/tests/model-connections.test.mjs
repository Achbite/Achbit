import test from 'node:test';
import assert from 'node:assert/strict';
import { Children, createElement, useState } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { loadGuiModule, loadGuiModules, findReactElement, installGuiFetch } from './gui-projection-contract.mjs';

test('connection creation follows authentication capability, independently of plan billing', async t => {
  const { ConnectionDetail, adapterCredentialKind } = await loadGuiModule(t, '/src/components/settings-center/sections/LlmSection.tsx');
  for (const [billing, methods, expected] of [
    ['metered', ['apiKey'], 'apiKey'], ['subscription', ['apiKey'], 'apiKey'],
    ['subscription', ['browser', 'deviceCode'], 'oauth'], ['metered', ['none'], 'none'],
  ]) {
    const adapter = { id: `test-${expected}`, name: 'Test service', billingModes: [billing], authMethods: methods,
      protocols: ['openaiCompatible'], defaultBaseUrl: 'https://example.test/v1', models: [], pricing: false, quota: false, source: 'builtin' };
    assert.equal(adapterCredentialKind(adapter), expected);
    const html = renderToStaticMarkup(createElement(ConnectionDetail, {
      adapters: [adapter], profiles: [], mode: billing, onMode() {}, async onSaved() {}, onBack() {},
    }));
    assert.equal(/type="password"/.test(html), expected === 'apiKey');
    assert.equal(/type="url"/.test(html), expected !== 'oauth');
    assert.equal(/创建并继续登录|Create and continue to sign in/.test(html), expected === 'oauth');
    assert.match(html, /list="connection-model-templates"/);
    assert.match(html, /aria-pressed="true"/);
    if (billing === 'subscription' && expected === 'apiKey') assert.match(html, /套餐 Key|Plan keys/);
  }
});

test('creating a Kimi connection saves a custom first model with its provider behavior', async t => {
  const { ConnectionDetail } = await loadGuiModule(t, '/src/components/settings-center/sections/LlmSection.tsx');
  const adapter = { id: 'moonshot', name: 'Kimi', billingModes: ['metered'], authMethods: ['apiKey'],
    protocols: ['openaiCompatible'], defaultBaseUrl: 'https://api.moonshot.ai/v1', models: [{
      name: 'Kimi K3', model: 'kimi-k3', kind: 'openaiCompatible', providerFlavor: 'moonshot', enabled: true,
      contextWindowTokens: 1048576, maxOutputTokens: 32768, imageInput: true, thinking: 'enabled',
    }] };
  const customId = 'my-kimi-deployment';
  let form;
  function FillConnection() {
    const panel = ConnectionDetail({ adapters: [adapter], profiles: [], mode: 'metered', async onSaved() {}, onBack() {} });
    const field = findReactElement(panel, node => node.type === 'input' && node.props.list);
    if (field.props.value !== customId) field.props.onChange({ target: { value: customId } });
    form = findReactElement(panel, node => node.type === 'form');
    return null;
  }
  const writes = [];
  installGuiFetch(t, (url, init) => {
    writes.push({ path: url.pathname, method: init.method, ...JSON.parse(init.body) });
    return Response.json({ ok: true, data: {} });
  });
  renderToStaticMarkup(createElement(FillConnection));
  form.props.onSubmit({ preventDefault() {} });
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(writes.length, 1);
  const [{ path, method, connection, profile }] = writes;
  assert.equal(path, '/api/llm/connections');
  assert.equal(method, 'PATCH');
  assert.equal(writes[0].expectedConnection, null);
  assert.equal(connection.adapterId, 'moonshot');
  assert.equal(profile.connectionId, connection.id);
  assert.equal(profile.name, customId);
  assert.equal(profile.model, customId);
  assert.equal(profile.kind, 'openaiCompatible');
  assert.equal(profile.providerFlavor, 'moonshot');
  assert.equal(profile.contextWindowTokens, 512_000);
  assert.equal(profile.maxOutputTokens, 16000);
  assert.equal(profile.imageInput, undefined);
  assert.equal(profile.thinking, undefined);
});

test('a connection form submits the original settings separately from the draft', async t => {
  const { ConnectionDetail } = await loadGuiModule(t, '/src/components/settings-center/sections/LlmSection.tsx');
  const adapter = { id: 'custom', billingModes: ['metered'], authMethods: ['apiKey'], models: [] };
  const original = { id: 'demo', name: 'Local', adapterId: 'custom', billingMode: 'metered',
    credentialKind: 'apiKey', baseUrl: 'http://127.0.0.1:1/v1' };
  const current = { ...original, credentialRef: 'local-secret:fixture', authStatus: 'ready' };
  const writes = [];
  installGuiFetch(t, (_url, init) => {
    writes.push(JSON.parse(init.body));
    return Response.json({ ok: false, error: 'connection_changed' });
  });
  let form, reloads = 0;
  function Rename() {
    const panel = ConnectionDetail({ current, adapters: [adapter], profiles: [], mode: 'metered',
      async onSaved() { reloads++; }, onBack() {} });
    form = findReactElement(panel, node => node.type === 'form');
    const field = findReactElement(form, node => node.type === 'input' && !node.props.type);
    if (field.props.value === original.name) field.props.onChange({ target: { value: '草稿 Draft' } });
    return null;
  }
  renderToStaticMarkup(createElement(Rename));
  form.props.onSubmit({ preventDefault() {} });
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(reloads, 0);
  assert.deepEqual(writes, [{
    connection: { ...original, name: '草稿 Draft' },
    expectedConnection: { ...original, credentialRef: current.credentialRef },
  }]);
});

test('a refreshed catalog cannot transfer a draft to a replacement API key', async t => {
  const { ConnectionDetail } = await loadGuiModule(t, '/src/components/settings-center/sections/LlmSection.tsx');
  const writes = [];
  installGuiFetch(t, (_url, init) => {
    writes.push(JSON.parse(init.body));
    return Response.json({ ok: false, error: 'connection_changed' });
  });
  for (const credentialKind of ['apiKey', 'oauth']) {
    let form;
    function Refresh() {
      const [credentialRef, setRef] = useState('original');
      const current = { id: 'demo', name: 'Local', adapterId: 'example', billingMode: 'metered',
        credentialKind, credentialRef, authStatus: 'ready' };
      const adapter = { id: 'example', billingModes: ['metered'], authMethods: [credentialKind], models: [] };
      const panel = ConnectionDetail({ current, adapters: [adapter], profiles: [], mode: 'metered',
        async onSaved() {}, onBack() {} });
      if (credentialRef === 'original') setRef('replacement');
      form = findReactElement(panel, node => node.type === 'form');
      return null;
    }
    renderToStaticMarkup(createElement(Refresh));
    form.props.onSubmit({ preventDefault() {} });
    await new Promise(resolve => setImmediate(resolve));
  }
  assert.deepEqual(writes.map(write => write.expectedConnection.credentialRef), ['original', 'replacement']);
});

test('context budgets use a single number input and preserve saved, custom and preset values', async t => {
  const { default: Editor, newModelDraft } = await loadGuiModule(t, '/src/components/settings-center/model-services/ModelEditor.tsx');
  const adapter = { id: 'kimi-coding', protocols: ['responses'], models: ['k3-256k', 'kimi-for-coding-highspeed'].map(model => ({
    model, name: model, kind: 'responses', providerFlavor: 'moonshot', enabled: true, contextWindowTokens: 262_144, maxOutputTokens: 32_768,
  })) };
  const render = profile => renderToStaticMarkup(createElement(Editor, { profile, adapter, async onSaved() {} }));
  const custom = newModelDraft('connection:custom', adapter);
  assert.equal(custom.contextWindowTokens, 512_000);
  const previous = render({ ...custom, contextWindowTokens: 128_000 });
  assert.match(previous, /name="contextWindowTokens"[^>]*value="128000"/);
  for (const html of [previous, render(custom), render({ ...custom, contextWindowTokens: 1_000_000 })]) {
    assert.equal(html.match(/name="contextWindowTokens"/g)?.length, 1);
    assert.doesNotMatch(html, />(?:512K|1M)<\/button>/);
    assert.doesNotMatch(html, /(?:服务商和账号|计入用量|actual limit|towards usage|Esc 撤销|Esc to cancel)[。.]/);
  }
  assert.match(render({ ...custom, contextWindowTokens: 1_000_000 }), /name="contextWindowTokens"[^>]*value="1000000"/);
  assert.match(previous, /服务商和账号|provider and account/);
  for (const { model } of adapter.models) {
    const draft = newModelDraft(custom.connectionId, adapter, model);
    assert.equal(draft.contextWindowTokens, 262_144);
    assert.equal(newModelDraft(custom.connectionId, adapter, ` ${model} `).contextWindowTokens, 262_144);
    assert.doesNotMatch(render(draft), />(?:512K|1M)<\/button>/);
  }
});

test('the editor keeps the submitted target and enforces the output bound without predicting compaction', async t => {
  const { default: Editor } = await loadGuiModule(t, '/src/components/settings-center/model-services/ModelEditor.tsx');
  const adapter = { id: 'openai-codex', protocols: ['responses'], models: [] };
  const profile = { id: 'model:test', connectionId: 'connection:test', model: 'gpt-6.3-astra', name: 'Test',
    kind: 'responses', providerFlavor: 'openai', enabled: true, contextWindowTokens: 512_000, maxOutputTokens: 128_000 };
  const windows = { [profile.model]: 872_000 };
  let input;
  const render = (value, contextWindows) => {
    function Capture() {
      const tree = Editor({ profile: value, adapter, contextWindows, async onSaved() {} });
      input = findReactElement(tree, node => node.props.name === 'contextWindowTokens');
      return tree;
    }
    return renderToStaticMarkup(createElement(Capture));
  };
  const daily = render(profile, windows);
  const inferred = /working target|runtime window|entry is preserved|reserves .*output|日常目标|运行窗口|保留填写值|预留 .*输出|872,000|384,000|744,000/i;
  assert.doesNotMatch(daily, inferred);
  assert.match(daily, /name="contextWindowTokens"[^>]*value="512000"/);
  assert.match(daily, /max="511999"/);
  const writes = [];
  installGuiFetch(t, (url, init) => {
    const body = JSON.parse(init.body);
    writes.push(body);
    return Response.json({ ok: true, data: { profiles: [body.profile] } });
  });
  assert.equal(await input.props.onCommit(1_000_000), true);
  const saved = { ...profile, contextWindowTokens: 1_000_000 };
  assert.deepEqual(writes, [{ profile: saved }]);
  const full = render(saved, windows);
  assert.match(full, /name="contextWindowTokens"[^>]*value="1000000"/);
  assert.doesNotMatch(full, inferred);
  assert.match(full, /max="871999"/);
  assert.doesNotMatch(render(saved), inferred);
  assert.match(render(saved), /max="999999"/);
  assert.doesNotMatch(render({ ...saved, model: 'constructor' }, windows), /872,000|744,000|NaN/);
});

test('foreground sound is a discoverable persisted GUI preference and defaults to silent', async t => {
  const { DEFAULT_USER_SETTINGS } = await import('../../protocol/dist/index.js');
  const { SETTING_DEFINITIONS } = await loadGuiModule(t, '/src/state/settingsStore.ts');
  assert.equal(DEFAULT_USER_SETTINGS['gui.completionSound.foreground'], false);
  const definition = SETTING_DEFINITIONS.find(value => value.key === 'gui.completionSound.foreground');
  assert.equal(definition.control, 'boolean');
  assert.equal(definition.group, 'gui');
});


test('the connection picker starts without a selection or write and cancellation does not save', async t => {
  const { default: Picker } = await loadGuiModule(t, '/src/components/settings-center/model-services/ModelPickerDialog.tsx');
  const models = ['fast', 'large'].map(model => ({ name: model.toUpperCase(), model, contextWindowTokens: 128_000 }));
  let tree, closed = 0, saved = 0;
  function Capture() { tree = Picker({ connection: { id: 'connection:catalog', name: 'Provider' },
    adapter: { name: 'Provider', protocols: ['responses'], models }, onClose() { closed++; }, async onSaved() { saved++; } }); return null; }
  renderToStaticMarkup(createElement(Capture));
  for (const model of models) {
    const row = findReactElement(tree, node => node.props.role === 'option' && JSON.parse(node.props['data-ui-target']).model === model.model);
    assert.equal(row.props['aria-selected'], false); assert.equal(row.props.tabIndex, model === models[0] ? 0 : -1);
  }
  const confirm = findReactElement(tree, node => node.props['data-ui-action'] === 'settings.model-picker.add');
  assert.equal(confirm.props.disabled, true); confirm.props.onClick();
  findReactElement(tree, node => node.props['data-ui-action'] === 'settings.model-picker.cancel').props.onClick();
  assert.deepEqual([closed, saved], [1, 0]);
});

test('adding a model applies its complete preset without changing identity or a custom display name', async t => {
  const { selectNewModelPreset } = await loadGuiModule(t, '/src/components/settings-center/model-services/ModelEditor.tsx');
  const large = { name: 'Kimi K3.1 Pro', model: 'k3.1-pro', kind: 'responses', providerFlavor: 'moonshot',
    contextWindowTokens: 1048576, maxOutputTokens: 32768, imageInput: true, thinking: 'enabled', reasoningEffort: 'high', enabled: true };
  const small = { name: 'Kimi K2.7 Code Highspeed', model: 'kimi-for-coding-highspeed', kind: 'responses', providerFlavor: 'moonshot',
    contextWindowTokens: 262144, maxOutputTokens: 32768, imageInput: true, thinking: 'enabled', enabled: true };
  const adapter = { models: [large, small] };
  const draft = { ...large, id: 'model:new', connectionId: 'connection:plan', temperature: 0.8, hostedWebSearch: 'web_search' };
  const partial = selectNewModelPreset(draft, adapter, 'kimi-for');
  const selected = selectNewModelPreset(partial, adapter, small.model);
  assert.equal(selected.name, small.name);
  assert.equal(selected.id, draft.id);
  assert.equal(selected.connectionId, draft.connectionId);
  assert.equal(selected.contextWindowTokens, 262144);
  assert.equal(selected.reasoningEffort, undefined, 'fixed-effort model must not inherit adjustable effort');
  assert.equal(selected.hostedWebSearch, undefined);
  assert.equal(selected.temperature, undefined);
  assert.equal(selectNewModelPreset({ ...draft, name: 'My coding model' }, adapter, small.model).name, 'My coding model');
  assert.equal(draft.contextWindowTokens, 1048576, 'the previous draft is not rewritten');
});

test('model settings expose supported thinking choices and retain unsupported saved choices visibly', async t => {
  const { default: ModelEditor } = await loadGuiModule(t, '/src/components/settings-center/model-services/ModelEditor.tsx');
  const adapter = { id: 'glm-coding', protocols: ['openaiCompatible'], models: [] };
  const profile = { id: 'model:glm', connectionId: 'connection:plan', name: 'GLM', model: 'glm-5.3', kind: 'openaiCompatible',
    providerFlavor: 'zhipu', contextWindowTokens: 1000000, maxOutputTokens: 131072, thinking: 'enabled', reasoningEffort: 'high', enabled: true };
  const render = value => {
    let tree;
    function Capture() { tree = ModelEditor({ profile: value, adapter, async onSaved() {} }); return tree; }
    const html = renderToStaticMarkup(createElement(Capture));
    const select = current => findReactElement(tree, node => node.props.value === current && typeof node.props.onChange === 'function');
    const options = current => Children.toArray(select(current).props.children).filter(node => node.type === 'option');
    return { html, select, options };
  };
  const current = render(profile);
  assert.deepEqual(current.options('high').map(node => node.props.value), ['', 'low', 'high', 'max']);
  assert.deepEqual(current.options('enabled').map(node => node.props.value), ['', 'enabled']);
  const saved = render({ ...profile, thinking: 'disabled', reasoningEffort: 'medium' });
  assert.equal(saved.options('disabled').find(node => node.props.value === 'disabled').props.disabled, true);
  assert.equal(saved.options('medium').find(node => node.props.value === 'medium').props.disabled, true);
  assert.match(saved.html, /role="alert"/);
  const fixed = render({ ...profile, providerFlavor: 'moonshot', model: 'kimi-for-coding-highspeed', reasoningEffort: 'high' });
  assert.equal(fixed.select('high').props.disabled, false, 'an unsupported saved effort can still be cleared');
  assert.equal(fixed.options('high')[0].props.value, '');
  assert.match(fixed.html, /role="alert"/);
});


test('a fixed-effort model can send with its service default without inventing a reasoning override', async t => {
  const [{ useLocalAgentStore: store }, { useAgentComposer }, { default: Selector }] = await loadGuiModules(t, [
    '/src/state/localAgentStore.ts', '/src/components/local-agent/useAgentComposer.ts',
    '/src/components/local-agent/SessionModelSelector.tsx',
  ]);
  const previousStorage = globalThis.sessionStorage;
  globalThis.sessionStorage = { getItem: () => JSON.stringify({ draft: 'Continue', pastedTexts: [], pastedImages: [], filesystemPaths: [], pluginSelections: [] }) };
  const initial = store.getInitialState(), previous = { ...initial };
  t.after(() => {
    Object.assign(initial, previous);
    if (previousStorage === undefined) delete globalThis.sessionStorage; else globalThis.sessionStorage = previousStorage;
  });
  const profile = { id: 'profile:fixed', connectionId: 'connection:kimi', name: 'Kimi Highspeed', enabled: true,
    kind: 'responses', providerFlavor: 'moonshot', model: 'kimi-for-coding-highspeed', thinking: 'enabled' };
  store.setState({ profiles: [profile], defaultProfileId: profile.id });
  store.getState().startNewSession();
  Object.assign(initial, store.getState());
  let composer;
  function Probe() { composer = useAgentComposer('en-US', () => {}); return null; }
  renderToStaticMarkup(createElement(Probe));
  assert.equal(composer.canSend, true);
  assert.equal(composer.modelSelectionConfirmed, true);
  assert.equal(composer.reasoningEffortOverride, null);
  const html = renderToStaticMarkup(createElement(Selector, { language: 'en-US', profiles: [profile],
    selectedProfileId: profile.id, reasoningEffortOverride: null, confirmed: composer.modelSelectionConfirmed,
    contextUsage: null, contextCompositions: [], onSelect: async () => {} }));
  assert.doesNotMatch(html, /Choose level/);
  assert.match(html, /Service default/);
});

test('subscription metadata shows configured login even when the Host omits the account label', async t => {
  const { subscriptionLoginLabel } = await loadGuiModule(t, '/src/components/settings-center/model-services/SubscriptionAuth.tsx');
  const en = 'en-US';
  assert.equal(subscriptionLoginLabel({ authStatus: 'ready' }, en), 'Subscription sign-in configured');
  assert.equal(subscriptionLoginLabel({ authStatus: 'ready', account: { label: 'Demo account' } }, en), 'Demo account');
  assert.equal(subscriptionLoginLabel({ authStatus: 'needsLogin', account: { label: 'Old label' } }, en), 'Signed out');
});

test('a rejected subscription offers sign-in again without deleting the saved connection first', async t => {
  const { default: SubscriptionAuth, subscriptionLoginLabel } = await loadGuiModule(t, '/src/components/settings-center/model-services/SubscriptionAuth.tsx');
  const connection = { id: 'test', credentialKind: 'oauth', credentialRef: 'local-secret:fixture', authStatus: 'needsLogin' };
  assert.equal(subscriptionLoginLabel(connection, 'en-US'), 'Sign in again');
  const html = renderToStaticMarkup(createElement(SubscriptionAuth, { connection, onChanged: async () => {} }));
  assert.match(html, /浏览器登录|Sign in with browser/);
  assert.match(html, /设备码登录|Use device code/);
  assert.match(html, /退出登录|Sign out/);
  assert.doesNotMatch(html, /local-secret:fixture|读取额度|Loading limits/);
});

test('OAuth callback errors use the structured reason, preserve diagnostics and follow the UI language', async t => {
  const [{ requireServiceData, ModelServiceError }, { localizedError }] = await loadGuiModules(t, [
    '/src/components/settings-center/model-services/modelServiceSettings.ts', '/src/i18n.ts',
  ]);
  const message = 'Could not bind OAuth callback port 1455: Address already in use';
  const response = { ok: false, error: 'authentication_start_failed', message };
  assert.throws(() => requireServiceData({ ...response, data: { reason: 'oauth_callback_bind_failed' } }), error => {
    assert.ok(error instanceof ModelServiceError);
    assert.equal(error.message, message);
    assert.match(localizedError('zh-CN', message, error.code), /无法监听 OAuth 回调端口 1455/);
    assert.match(localizedError('en-US', message, error.code), /OAuth callback port 1455/);
    return true;
  });
  assert.throws(() => requireServiceData(response), { code: 'authentication_start_failed', message });
  assert.throws(() => requireServiceData({ ...response, error: 'other', data: { reason: 'oauth_callback_bind_failed' } }),
    { code: 'other', message });
});

test('model settings failures keep server details and translate the same receipt when the language changes', async t => {
  const [{ requireServiceData, asServiceError }, { ModelServiceFailure }] = await loadGuiModules(t, [
    '/src/components/settings-center/model-services/modelServiceSettings.ts',
    '/src/components/settings-center/model-services/ModelServiceFailure.tsx',
  ]);
  const detail = 'Remove models from this connection first.';
  let error;
  try {
    requireServiceData({ ok: false, error: 'connection_save_failed', message: detail });
  } catch (reason) {
    error = asServiceError(reason);
  }
  assert.equal(error.code, 'connection_save_failed');
  for (const [language, label] of [['zh-CN', '无法保存连接更改。'], ['en-US', 'Could not save connection changes.']]) {
    const html = renderToStaticMarkup(createElement(ModelServiceFailure, { error, language }));
    assert.ok(html.includes(label));
    assert.match(html, /<details>.*Remove models from this connection first\.<\/details>/s);
    assert.equal(error.message, detail);
  }
});
