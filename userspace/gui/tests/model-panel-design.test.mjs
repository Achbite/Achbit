import test from 'node:test';
import assert from 'node:assert/strict';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { DEFAULT_USER_SETTINGS } from '../../protocol/dist/index.js';
import { findReactElement, installGuiFetch, loadGuiModules } from './gui-projection-contract.mjs';
const flush = () => new Promise(resolve => setImmediate(resolve));
function capture(Component, props) {
  let tree;
  function Probe() { tree = Component(props); return tree; }
  return { html: renderToStaticMarkup(createElement(Probe)), tree };
}

test('reasoning style persists via canonical settings, preserves the model and retains a failed save', async t => {
  const [{ default: Settings }, { useSettingsStore: store }, { useLocalAgentStore: agent }, style] = await loadGuiModules(t, [
    '/src/components/settings-center/ReasoningControlSettings.tsx', '/src/state/settingsStore.ts',
    '/src/state/localAgentStore.ts', '/src/components/local-agent/reasoningControlStyle.ts',
  ]);
  let settings = { ...DEFAULT_USER_SETTINGS }, fail = false;
  const writes = [];
  agent.setState({ selectedProfileId: 'profile:unchanged', reasoningEffortOverride: 'high' });
  installGuiFetch(t, (url, init) => {
    assert.equal(url.pathname, '/api/user-settings');
    if (init.method === 'PATCH') {
      const { patches } = JSON.parse(init.body); writes.push(patches);
      if (fail) return Response.json({ ok: false, message: 'fixture setting write failed' });
      settings = { ...settings, ...patches };
      return Response.json({ ok: true, data: { settings, activation: 'immediate', changedKeys: Object.keys(patches) } });
    }
    return Response.json({ ok: true, data: { settings, runtimeSettings: settings, storePath: 'fixture' } });
  });
  await store.getState().loadUserSettings();
  Object.assign(store.getInitialState(), store.getState());
  function renderPicker(language = 'en-US') {
    Object.assign(store.getInitialState(), store.getState());
    const page = capture(Settings, { language });
    assert.match(page.html, /aria-haspopup="listbox" aria-expanded="false"/);
    assert.match(page.html, /data-ui-action="settings.reasoningControl.open-style"/);
    assert.doesNotMatch(page.html, /type="radio"/);
    const picker = findReactElement(page.tree, node => Array.isArray(node.props.choices));
    assert.deepEqual(picker.props.choices.map(choice => choice.id), ['slider', 'segments']);
    return { html: page.html, ...picker.props };
  }
  const initial = renderPicker();
  assert.equal(initial.selected, 'slider');
  assert.match(initial.html, />Slider<\/span>/);
  assert.equal(style.reasoningControlStyle(undefined), 'slider');
  assert.equal(style.reasoningControlStyle(null), 'slider');
  assert.equal(style.reasoningControlStyle('segments'), 'segments');
  await initial.onSelect('slider');
  assert.deepEqual(writes, [], 'reselecting the default does not write a preference');
  await initial.onSelect('segments');
  await store.getState().loadUserSettings();
  const saved = renderPicker('zh-CN');
  assert.equal(saved.selected, 'segments');
  assert.match(saved.html, />分段按钮<\/span>/);
  assert.equal(saved.actions.select('segments')['data-ui-action'], 'settings.reasoningControl.select-style');
  await saved.onSelect('slider');
  await flush(); await flush();
  assert.deepEqual(writes, [{ [style.REASONING_CONTROL_SETTING]: 'segments' }, { [style.REASONING_CONTROL_SETTING]: 'slider' }]);
  assert.equal(store.getState().effectiveSettings[style.REASONING_CONTROL_SETTING], 'slider');
  assert.equal(agent.getState().selectedProfileId, 'profile:unchanged');
  assert.equal(agent.getState().reasoningEffortOverride, 'high');
  fail = true;
  await renderPicker().onSelect('segments');
  await flush(); await flush();
  assert.equal(store.getState().effectiveSettings[style.REASONING_CONTROL_SETTING], 'slider');
  assert.equal(store.getState().errorMessage, 'fixture setting write failed');
  assert.equal(renderPicker().selected, 'slider');
  assert.throws(() => style.reasoningControlStyle('invalid'), /invalid_reasoning_effort_control/);
  settings[style.REASONING_CONTROL_SETTING] = 'invalid';
  await store.getState().loadUserSettings();
  const invalid = renderPicker();
  assert.equal(invalid.selected, null);
  assert.match(invalid.html, /invalid_reasoning_effort_control:invalid/);
  fail = false;
  await invalid.onSelect('slider');
  assert.equal(renderPicker().selected, 'slider');
});

test('slider uses supplied discrete capabilities, previews without saving and commits on release', async t => {
  const [{ default: Slider }] = await loadGuiModules(t, ['/src/components/local-agent/ReasoningEffortSlider.tsx']);
  const writes = [], previews = [], efforts = ['low', 'high', 'max'];
  const props = { efforts, value: 'high', preview: null, disabled: false, language: 'en-US',
    onPreview: effort => previews.push(effort), onSelect: async effort => { writes.push(effort); } };
  const { tree, html } = capture(Slider, props);
  const range = findReactElement(tree, node => node.type === 'input');
  assert.equal(range.props.max, 2); assert.equal(range.props.value, 1);
  assert.equal(range.props['aria-valuetext'], 'High');
  range.props.onChange({ currentTarget: { valueAsNumber: 2 } });
  assert.deepEqual(previews, ['max'], 'the menu needs the actual supported effort before release');
  const dragging = capture(Slider, { ...props, preview: previews.at(-1), subagentsEnabled: true });
  assert.match(dragging.html, /aria-valuetext="Max"/);
  assert.doesNotMatch(dragging.html, /data-energized/, 'the boost still requires a confirmed maximum');
  assert.deepEqual(writes, []);
  range.props.onPointerUp({ button: 0, currentTarget: { valueAsNumber: 2 } });
  await flush(); assert.deepEqual(writes, ['max']);
  assert.equal(previews.at(-1), null);
  for (const cancel of [() => range.props.onPointerCancel(), () => range.props.onBlur(), () => range.props.onKeyDown({ key: 'Escape' })]) {
    range.props.onPointerDown({ button: 0 });
    range.props.onChange({ currentTarget: { valueAsNumber: 0 } });
    assert.equal(previews.at(-1), 'low');
    cancel();
    assert.equal(previews.at(-1), null);
    range.props.onFocus?.();
    range.props.onKeyUp({ key: 'ArrowDown', currentTarget: { valueAsNumber: 1 } });
    assert.deepEqual(writes, ['max'], 'focus alone cannot resume a cancelled adjustment');
    range.props.onChange({ currentTarget: { valueAsNumber: 2 } });
    assert.equal(previews.at(-1), null, 'late input from a cancelled drag must not restore a draft');
    range.props.onPointerUp({ button: 0, currentTarget: { valueAsNumber: 0 } });
    await flush();
    assert.deepEqual(writes, ['max']);
  }
  assert.match(html, /type="range"/);
  const unset = capture(Slider, { ...props, value: null });
  assert.match(unset.html, /data-unset="true"/);
  assert.match(unset.html, /aria-valuetext="Choose level"/);
  assert.equal(writes.length, 1, 'rendering an unset effort must not select the first level');
  const disabled = capture(Slider, { ...props, disabled: true });
  const locked = findReactElement(disabled.tree, node => node.type === 'input');
  locked.props.onKeyUp({ key: 'End', currentTarget: { valueAsNumber: 2 } });
  await flush(); assert.equal(writes.length, 1);
  for (const [key, valueAsNumber] of [['PageDown', 0], ['PageUp', 1]]) {
    range.props.onKeyDown({ key });
    range.props.onChange({ currentTarget: { valueAsNumber } });
    assert.equal(previews.at(-1), efforts[valueAsNumber]);
    range.props.onKeyUp({ key, currentTarget: { valueAsNumber } });
    await flush();
  }
  assert.deepEqual(writes, ['max', 'low', 'high']);
});

test('slider effect requires enabled subagents and the actual highest confirmed capability', async t => {
  const [{ default: Slider }] = await loadGuiModules(t, ['/src/components/local-agent/ReasoningEffortSlider.tsx']);
  const writes = [];
  const props = { efforts: ['low', 'high', 'max'], value: 'max', disabled: false, language: 'en-US',
    subagentsEnabled: true, onSelect: async value => { writes.push(value); } };
  assert.match(capture(Slider, props).html, /data-energized="true"/);
  for (const subagentsEnabled of [false, true]) {
    assert.match(capture(Slider, { ...props, subagentsEnabled }).html, /achbit-reasoning-slider__idle/,
      'the same stars must survive the speed transition at maximum effort');
  }
  assert.doesNotMatch(capture(Slider, { ...props, value: 'high' }).html, /achbit-reasoning-slider__idle/);
  assert.doesNotMatch(capture(Slider, { ...props, subagentsEnabled: false }).html, /data-energized/);
  assert.doesNotMatch(capture(Slider, { ...props, value: 'high' }).html, /data-energized/);
  assert.doesNotMatch(capture(Slider, { ...props, value: null }).html, /data-energized/);
  assert.doesNotMatch(capture(Slider, { ...props, value: 'xhigh' }).html, /data-energized/);
  assert.match(capture(Slider, { ...props, efforts: ['low', 'high'], value: 'high' }).html, /data-energized="true"/);
  assert.deepEqual(writes, [], 'visual feedback must not write model or subagent settings');
});

test('edge particles share the confirmed highest subagent gate and remain decorative', async t => {
  const [{ default: Slider }] = await loadGuiModules(t, ['/src/components/local-agent/ReasoningEffortSlider.tsx']);
  const props = { efforts: ['low', 'high', 'max'], value: 'max', disabled: false, language: 'en-US', subagentsEnabled: true,
    async onSelect() { assert.fail('rendering the edge effect must not submit a selection'); } };
  const { tree } = capture(Slider, props);
  const edge = findReactElement(tree, node => node.props.className === 'achbit-reasoning-slider__edge-particles');
  assert.equal(edge.props['aria-hidden'], 'true');
  assert.equal(edge.props.children.length, 6);
  assert.ok(edge.props.children.every(node => node.type === 'i' && node.props.tabIndex === undefined));
  assert.doesNotMatch(capture(Slider, { ...props, subagentsEnabled: false }).html, /data-energized|__edge-particles/);
  assert.match(capture(Slider, { ...props, efforts: ['low', 'high'], value: 'high' }).html, /__edge-particles/);
  for (const value of ['high', null, 'xhigh']) assert.doesNotMatch(capture(Slider, { ...props, value }).html, /data-energized|__edge-particles/);
  assert.doesNotMatch(capture(Slider, { ...props, efforts: [], value: null }).html, /data-energized|__edge-particles/);
});

test('energy particles are decorative and exist only while the highest subagent state is enabled', async t => {
  const [{ default: Slider }] = await loadGuiModules(t, ['/src/components/local-agent/ReasoningEffortSlider.tsx']);
  const props = { efforts: ['low', 'high', 'max'], value: 'max', disabled: false, language: 'en-US', subagentsEnabled: true,
    async onSelect() { assert.fail('rendering visual effects must not submit a selection'); } };
  const { tree } = capture(Slider, props);
  const particles = findReactElement(tree, node => node.props.className === 'achbit-reasoning-slider__particles');
  assert.equal(particles.props['aria-hidden'], 'true');
  assert.equal(particles.props.children.length, 8);
  assert.ok(particles.props.children.every(node => node.type === 'i' && node.props.tabIndex === undefined));
  const range = findReactElement(tree, node => node.type === 'input');
  assert.equal(range.props.type, 'range'); assert.equal(range.props['aria-valuetext'], 'Max');
  assert.doesNotMatch(capture(Slider, { ...props, subagentsEnabled: false }).html, /achbit-reasoning-slider__particles/);
  assert.doesNotMatch(capture(Slider, { ...props, value: 'high' }).html, /achbit-reasoning-slider__particles/);
});

test('model settings target opens only its matching editor without changing the default profile', async t => {
  const [{ ConnectionDetail }] = await loadGuiModules(t, ['/src/components/settings-center/sections/LlmSection.tsx']);
  const profiles = ['other', 'selected'].map(id => ({ id, connectionId: 'connection:one', name: id, model: id,
    enabled: true, kind: 'responses', providerFlavor: 'openai', reasoningEffort: 'high' }));
  const adapter = { id: 'custom', name: 'Fixture', billingModes: ['metered'], authMethods: ['apiKey'],
    protocols: ['responses'], models: [], defaultBaseUrl: 'https://example.test/v1' };
  const current = { id: 'connection:one', name: 'Fixture', adapterId: 'custom', billingMode: 'metered',
    baseUrl: adapter.defaultBaseUrl, credentialKind: 'apiKey', authStatus: 'ready' };
  const { tree, html } = capture(ConnectionDetail, { current, adapters: [adapter], profiles, defaultId: 'other',
    targetProfileId: 'selected', mode: 'metered', async onSaved() {}, onBack() {} });
  const target = findReactElement(tree, node => node.props.profile?.id === 'selected');
  const other = findReactElement(tree, node => node.props.profile?.id === 'other');
  assert.equal(target.props.reveal, true); assert.equal(other.props.reveal, false);
  assert.equal(target.props.defaultId, 'other');
  assert.match(html, /data-profile-id="selected" open=""/);
  assert.doesNotMatch(html, /data-profile-id="other" open/);
});

test('the explicit overview target opens Models & services without a connection or profile target', async t => {
  const [{ default: SettingsCenter }, { default: LlmSection }, { useSettingsStore: settings }, { useLocalAgentStore: agent }] = await loadGuiModules(t, [
    '/src/components/settings-center/SettingsCenter.tsx', '/src/components/settings-center/sections/LlmSection.tsx',
    '/src/state/settingsStore.ts', '/src/state/localAgentStore.ts',
  ]);
  Object.assign(settings.getInitialState(), { effectiveSettings: { ...DEFAULT_USER_SETTINGS, 'workbench.language': 'en-US' }, loading: false });
  agent.setState({ selectedProfileId: 'profile:keep', reasoningEffortOverride: 'high' });
  const target = { kind: 'overview' };
  const center = capture(SettingsCenter, { apiStatus: 'connected', initialModelTarget: target });
  assert.equal(findReactElement(center.tree, node => node.props.data?.kind === 'settingsNavigation').props.data.activePage, 'llm');
  const overview = capture(LlmSection, { initialModelTarget: target });
  assert.match(overview.html, /Models &amp; services/);
  assert.match(overview.html, /API connection/);
  assert.match(overview.html, /Coding Plan/);
  assert.doesNotMatch(overview.html, /model-breadcrumb|data-profile-id/);
  const detail = capture(LlmSection, { initialModelTarget: { kind: 'model', connectionId: 'connection:one', profileId: 'profile:keep' } });
  assert.match(detail.html, /model-breadcrumb/, 'explicit model deep links remain supported');
  assert.equal(agent.getState().selectedProfileId, 'profile:keep');
  assert.equal(agent.getState().reasoningEffortOverride, 'high');
});
