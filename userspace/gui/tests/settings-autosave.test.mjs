import assert from 'node:assert/strict';
import test from 'node:test';
import { Children, createElement, isValidElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { DEFAULT_USER_SETTINGS } from '../../protocol/dist/index.js';
import { loadGuiModule, loadGuiModules, installGuiFetch } from './gui-projection-contract.mjs';

const flush = () => new Promise(resolve => setImmediate(resolve));
function elements(root, matches) {
  const result = [];
  const visit = value => Children.forEach(value, node => {
    if (!isValidElement(node)) return;
    if (matches(node)) result.push(node);
    visit(node.props.children);
  });
  visit(root); return result;
}
function capture(Component, props, renderChildren = true) {
  let tree;
  function Probe() { tree = Component(props); return renderChildren ? tree : null; }
  return { html: renderToStaticMarkup(createElement(Probe)), get tree() { return tree; } };
}
function settingsFixture(t, store, overrides = {}) {
  const initial = store.getInitialState(), previous = { ...initial };
  const writes = [];
  let fail = false;
  const patch = async patches => {
    writes.push(structuredClone(patches));
    if (fail) { store.setState({ errorMessage: 'settings write failed' }); return null; }
    const next = { ...store.getState().effectiveSettings, ...patches };
    for (const [key, value] of Object.entries(patches)) if (value === null) next[key] = DEFAULT_USER_SETTINGS[key];
    initial.effectiveSettings = next;
    store.setState({ effectiveSettings: next, errorMessage: null });
    return 'immediate';
  };
  const state = { effectiveSettings: { ...DEFAULT_USER_SETTINGS, 'workbench.language': 'en-US', ...overrides }, loading: false,
    patchUserSettingsBatch: patch, patchUserSetting: (key, value) => patch({ [key]: value }), resetUserSetting: key => patch({ [key]: null }) };
  Object.assign(initial, state); store.setState(state);
  t.after(() => Object.assign(initial, previous));
  return { writes, failNext() { fail = true; } };
}

test('subagent switches and model choices persist their own fields without a form Save; numeric confirmation stays independent', async t => {
  const [{ useSettingsStore }, { default: Subagents }, { t: text }] = await loadGuiModules(t, [
    '/src/state/settingsStore.ts', '/src/components/settings-center/model-services/SubagentSettings.tsx', '/src/i18n.ts',
  ]);
  const fixture = settingsFixture(t, useSettingsStore);
  const { tree, html } = capture(Subagents, { profiles: [], connections: [] });
  assert.doesNotMatch(html, /type="submit"|>Save<\/button>/);
  const toggle = elements(tree, node => node.props.checked === false && typeof node.props.onChange === 'function')[0];
  toggle.props.onChange({ target: { checked: true } });
  await flush();
  assert.deepEqual(fixture.writes[0], { 'agent.subagents.enabled': true });
  assert.equal(useSettingsStore.getState().effectiveSettings['agent.subagents.enabled'], true);
  const number = elements(tree, node => node.props.label === text('en-US', 'settings.subagents.maxConcurrent'))[0];
  assert.equal(await number.props.onCommit(7), true);
  assert.deepEqual(fixture.writes.at(-1), { 'agent.subagents.maxConcurrent': 7 });
  const fields = elements(tree, node => node.props.profileId === '' && typeof node.props.mainProfileId !== 'undefined')[0];
  fields.props.onChange({ reasoningEffort: '' });
  await flush();
  assert.deepEqual(fixture.writes.at(-1), { 'agent.subagents.reasoningEffort': '' });
  fixture.failNext();
  assert.equal(await number.props.onCommit(9), false);
  assert.equal(useSettingsStore.getState().effectiveSettings['agent.subagents.maxConcurrent'], 7);
});

test('preset fonts and sizes save immediately through the shared settings owner without a second Save', async t => {
  const [{ useSettingsStore }, { default: Fonts }, typography] = await loadGuiModules(t, [
    '/src/state/settingsStore.ts', '/src/components/settings-center/GuiFontSettings.tsx', '/src/theme/typography.ts',
  ]);
  const fixture = settingsFixture(t, useSettingsStore, { 'gui.fontFamily': 'warm-sans', 'gui.fontSize': 16 });
  const { tree, html } = capture(Fonts, { language: 'en-US' });
  assert.doesNotMatch(html, />(Save|Reset)<\/button>/);
  const preset = elements(tree, node => node.props.selected === 'warm-sans' && typeof node.props.onSelect === 'function')[0];
  preset.props.onSelect('compact');
  await flush();
  assert.deepEqual(fixture.writes[0], { 'gui.fontFamily': 'compact', 'gui.interfaceFontFamily': 'inherit',
    'gui.contentFontFamily': 'inherit', 'gui.terminalFontFamily': 'inherit' });
  assert.match(typography.typographyStyles(useSettingsStore.getState().effectiveSettings)['--ac-font-ui'], /Achbit Quiet Mono SC/);
  const size = elements(tree, node => node.props.value === 12 && typeof node.props.onChange === 'function')[0];
  size.props.onChange({ target: { value: '11' } });
  await flush();
  assert.deepEqual(fixture.writes.at(-1), { 'gui.codeFontSize': 11 });
  assert.equal(useSettingsStore.getState().effectiveSettings['gui.fontSize'], 16);
  assert.equal(typography.typographyStyles(useSettingsStore.getState().effectiveSettings)['--ac-font-code-size'], '11px');
});

test('font menus pin System, collate localized names, and keep explicit group choices until the default changes', async t => {
  const [{ useSettingsStore }, { default: Fonts }, { UI_FONT_PRESETS }, { t: text }] = await loadGuiModules(t, [
    '/src/state/settingsStore.ts', '/src/components/settings-center/GuiFontSettings.tsx', '/src/theme/typography.ts', '/src/i18n.ts',
  ]);
  const fixture = settingsFixture(t, useSettingsStore, { 'gui.contentFontFamily': 'PingFang SC', 'gui.terminalFontFamily': 'compact-kai' });
  for (const language of ['en-US', 'zh-CN']) {
    const { tree, html } = capture(Fonts, { language });
    assert.match(html, /<details class="appearance-font-details">/);
    assert.match(html, /aria-haspopup="listbox" aria-expanded="false"/);
    assert.ok(html.includes(text(language, 'settings.font.description')));
    const [base, ui, content, code] = elements(tree, node => Array.isArray(node.props.choices));
    assert.deepEqual([base, ui, content, code].map(item => item.props.selected), ['system', 'inherit', 'custom', 'compact-kai']);
    const choices = base.props.choices;
    assert.equal(choices[0].id, 'system');
    assert.equal(choices.at(-1).id, 'custom');
    assert.deepEqual(choices.slice(0, -1).map(choice => choice.id).sort(), Object.keys(UI_FONT_PRESETS).sort());
    const names = choices.slice(1, -1).map(choice => choice.name);
    assert.deepEqual(names, [...names].sort(new Intl.Collator(language).compare));
    for (const item of [ui, content, code]) {
      assert.equal(item.props.choices[0].id, 'inherit');
      assert.deepEqual(item.props.choices.slice(1), choices);
    }
    base.props.onSelect('system');
    base.props.onSelect('custom');
    await flush();
    assert.deepEqual(fixture.writes, [], 'reselecting System and opening a custom draft do not clear overrides');
  }
  const { tree } = capture(Fonts, { language: 'en-US' });
  const input = elements(tree, node => node.type === 'input' && node.props.value === 'PingFang SC')[0];
  input.props.onKeyDown({ key: 'Enter', nativeEvent: { isComposing: false }, currentTarget: { value: 'Custom Family' },
    preventDefault() {}, stopPropagation() {} });
  await flush();
  assert.deepEqual(fixture.writes, [{ 'gui.contentFontFamily': 'Custom Family' }]);
  assert.equal(useSettingsStore.getState().effectiveSettings['gui.terminalFontFamily'], 'compact-kai');
});

test('invalid custom font drafts explain why saving is blocked and accept a correction', async t => {
  const [{ useSettingsStore }, { default: Fonts }] = await loadGuiModules(t, [
    '/src/state/settingsStore.ts', '/src/components/settings-center/GuiFontSettings.tsx',
  ]);
  const fixture = settingsFixture(t, useSettingsStore, { 'gui.fontFamily': 'Custom Base', 'gui.contentFontFamily': 'Custom Body' });
  for (const [language, original, invalid, expected] of [
    ['en-US', 'Custom Body', '    ', /Enter a font family name/],
    ['zh-CN', 'Custom Base', 'bad;name', /字体名称.*120/],
  ]) {
    let field;
    function edit(value) {
      function Drive() {
        const tree = Fonts({ language });
        field = elements(tree, node => node.type === 'input' && [original, invalid, value].includes(node.props.value))[0];
        if (field.props.value !== value) field.props.onChange({ target: { value } });
        return tree;
      }
      return renderToStaticMarkup(createElement(Drive));
    }
    const enter = () => field.props.onKeyDown({ key: 'Enter', nativeEvent: { isComposing: false },
      currentTarget: { value: field.props.value }, preventDefault() {}, stopPropagation() {} });
    const writes = fixture.writes.length;
    const rejected = edit(invalid);
    assert.equal(field.props.value, invalid);
    assert.equal(field.props['aria-invalid'], true);
    assert.ok(rejected.includes(`id="${field.props['aria-describedby']}"`));
    assert.match(rejected, expected);
    assert.match(rejected, /<button[^>]*disabled=""[^>]*>(Save|保存)<\/button>/);
    enter(); await flush();
    assert.equal(fixture.writes.length, writes);
    const corrected = edit('Corrected ' + original);
    assert.doesNotMatch(corrected, expected);
    assert.doesNotMatch(corrected, /aria-invalid="true"/);
    enter(); await flush();
    assert.equal(fixture.writes.length, writes + 1);
  }
});

test('numbers commit on Enter, not typing, and retain native validity, IME and optional-empty semantics', async t => {
  const { default: NumberInput } = await loadGuiModule(t, '/src/components/shared/ConfirmedNumberInput.tsx');
  const commits = [];
  const { tree } = capture(NumberInput, { value: 4, language: 'en-US', label: 'Concurrent tasks', required: true, min: 1,
    onCommit: async value => { commits.push(value); return true; } });
  const input = elements(tree, node => node.type === 'input')[0];
  input.props.onChange({ target: { value: '7', valueAsNumber: 7 } });
  assert.deepEqual(commits, []);
  const event = overrides => ({ key: 'Enter', nativeEvent: { isComposing: false }, repeat: false,
    currentTarget: { value: '7', valueAsNumber: 7, reportValidity: () => true }, preventDefault() {}, stopPropagation() {}, ...overrides });
  await input.props.onKeyDown(event({ nativeEvent: { isComposing: true } }));
  await input.props.onKeyDown(event({ repeat: true }));
  await input.props.onKeyDown(event({ currentTarget: { value: '', valueAsNumber: NaN, reportValidity: () => false } }));
  assert.deepEqual(commits, []);
  await input.props.onKeyDown(event());
  assert.deepEqual(commits, [7]);
  const optional = capture(NumberInput, { value: 0.5, language: 'en-US', label: 'Temperature', min: 0, max: 2,
    onCommit: async value => { commits.push(value); return true; } });
  await elements(optional.tree, node => node.type === 'input')[0].props.onKeyDown(event({
    currentTarget: { value: '', valueAsNumber: NaN, reportValidity: () => true },
  }));
  assert.deepEqual(commits, [7, undefined]);
});

test('usage widget choices and palette pickers save immediately while text drafts remain explicit', async t => {
  const [{ useSettingsStore }, { default: SettingsField }, { default: Palette }, palette] = await loadGuiModules(t, [
    '/src/state/settingsStore.ts', '/src/components/settings-center/SettingsField.tsx',
    '/src/components/settings-center/GuiPaletteSettings.tsx', '/src/theme/palette.ts',
  ]);
  const fixture = settingsFixture(t, useSettingsStore, { [palette.PALETTE_SETTING]: JSON.stringify({
    '--ac-theme-light-background': '#abcdef', '--ac-theme-dark-background': '#202124',
  }) });
  function widgetField(key,control,value,options) {
    const definition={key,control,label:key,description:'Widget preferences',options};
    return capture(SettingsField,{definition,value,language:'en-US',onChange:useSettingsStore.getState().patchUserSetting});
  }
  const currency=widgetField('gui.usageWidget.currency','select','USD',[{value:'USD',label:'USD'},{value:'CNY',label:'CNY'}]);
  assert.doesNotMatch(currency.html,/type="submit"/);
  elements(currency.tree,node=>typeof node.props.onChange==='function')[0].props.onChange({target:{value:'CNY'}});
  await flush();
  assert.deepEqual(fixture.writes.at(-1),{'gui.usageWidget.currency':'CNY'});
  const enabled=widgetField('gui.usageWidget.enabled','boolean',true);
  elements(enabled.tree,node=>typeof node.props.checked==='boolean')[0].props.onChange({target:{checked:false}});
  await flush();
  assert.deepEqual(fixture.writes.at(-1),{'gui.usageWidget.enabled':false});
  const colors = capture(Palette, { language: 'en-US' });
  assert.doesNotMatch(colors.html, />(Save|Reset this palette|Restore default colors)<\/button>/);
  const background = elements(colors.tree, node => node.props.type === 'color')[0];
  assert.equal(background.props.value, '#abcdef', 'the saved color is shown before any write');
  background.props.onChange({ target: { value: '#123456' } });
  await flush();
  const stored = palette.decodePaletteOverrides(useSettingsStore.getState().effectiveSettings[palette.PALETTE_SETTING]);
  assert.equal(stored[palette.paletteToken('light', palette.PALETTE_FIELDS[0])], '#123456');
  assert.deepEqual(JSON.parse(fixture.writes.at(-1)[palette.PALETTE_SETTING]), {
    '--ac-theme-light-background': '#123456', '--ac-theme-dark-background': '#202124',
  }, 'the next save retains other saved colors');
});

test('existing model choices persist independently and reuse confirmed state; new model creation stays explicit', async t => {
  const [{ default: ModelEditor }, { useSettingsStore }] = await loadGuiModules(t, [
    '/src/components/settings-center/model-services/ModelEditor.tsx', '/src/state/settingsStore.ts',
  ]);
  settingsFixture(t, useSettingsStore);
  const connection = { id: 'connection:autosave', name: 'Fixture', adapterId: 'custom', billingMode: 'metered', baseUrl: 'https://example.invalid', credentialKind: 'apiKey' };
  let saved = { id: 'model:autosave', connectionId: connection.id, name: 'Saved name', model: 'fixture-model', kind: 'responses',
    enabled: true, contextWindowTokens: 128_000, maxOutputTokens: 4096, providerFlavor: 'openai' };
  const writes = [];
  installGuiFetch(t, (url, init) => {
    assert.equal(url.pathname, '/api/llm/profiles');
    assert.equal(init.method, 'PATCH');
    const { profile } = JSON.parse(init.body);
    writes.push(profile); saved = profile;
    return Response.json({ ok: true, data: { profiles: [saved], connections: [connection], defaultProfileId: saved.id } });
  });
  const props = { profile: saved, adapter: { id: 'custom', protocols: ['responses', 'openaiCompatible'], models: [] }, defaultId: saved.id,
    async onSaved() {} };
  const editor = capture(ModelEditor, props);
  assert.doesNotMatch(editor.html, /type="submit"/);
  elements(editor.tree, node => node.props.checked === true && typeof node.props.onChange === 'function')[0]
    .props.onChange({ target: { checked: false } });
  await flush();
  assert.equal(saved.enabled, false);
  assert.equal(saved.name, 'Saved name');
  const contextField = editor => elements(editor.tree, node => node.props.label === 'Context window')[0];
  const number = contextField(editor);
  assert.equal(await number.props.onCommit(64_000), true);
  assert.equal(saved.contextWindowTokens, 64_000);
  assert.equal(saved.enabled, false, 'the next change uses the acknowledged profile, not the opening snapshot');
  const enterBudget = (field, value) => {
    const input = elements(capture(field.type, field.props).tree, node => node.type === 'input' && node.props.name === 'contextWindowTokens')[0];
    assert.equal(input.props.type, 'number');
    return input.props.onKeyDown({
      key: 'Enter', nativeEvent: {}, preventDefault() {}, stopPropagation() {},
      currentTarget: { value: String(value), valueAsNumber: value, reportValidity: () => true },
    });
  };
  for (const value of [1_000_000, 512_000]) {
    const previous = saved;
    await enterBudget(number, value);
    await flush();
    assert.deepEqual(saved, { ...previous, contextWindowTokens: value });
  }
  const created = capture(ModelEditor, { ...props, profile: { ...props.profile, id: 'model:new' }, onRemove() {} });
  assert.match(created.html, /type="submit"[^>]*>Add model/);
  const count = writes.length;
  await enterBudget(contextField(capture(ModelEditor, { ...props, profile: saved })), 512_000);
  await flush();
  assert.equal(writes.length, count, 'entering the saved window does not repeat the write');
  await contextField(created).props.onCommit(32_000);
  await enterBudget(contextField(created), 1_000_000);
  let stage = 0;
  function NewDraft() {
    const field = contextField({ tree: ModelEditor({ ...props, onRemove() {} }) });
    if (stage === 0) void field.props.onCommit(1_000_000);
    else if (stage === 1) field.props.onDraftChange(888_000);
    else assert.equal(field.props.value, 1_000_000, 'Escape still restores the last explicit choice after typing');
    stage++;
    return null;
  }
  renderToStaticMarkup(createElement(NewDraft));
  assert.equal(stage, 3);
  await flush();
  assert.equal(writes.length, count, 'a new model is not created by editing one option');
});

test('Save changes activates for numeric-only or mixed drafts and submits the acknowledged profile once', async t => {
  const [{ default: ModelEditor }, { useSettingsStore }, { Button }] = await loadGuiModules(t, [
    '/src/components/settings-center/model-services/ModelEditor.tsx', '/src/state/settingsStore.ts', '/src/ui-components/index.ts',
  ]);
  settingsFixture(t, useSettingsStore);
  const profile = { id: 'model:button', connectionId: 'connection:button', name: 'Saved', model: 'fixture', kind: 'responses',
    enabled: true, providerFlavor: 'openai', contextWindowTokens: 128000, maxOutputTokens: 16000, temperature: 0.7 };
  const writes = [];
  installGuiFetch(t, (url, init) => {
    assert.equal(url.pathname, '/api/llm/profiles'); assert.equal(init.method, 'PATCH');
    const saved = JSON.parse(init.body).profile; writes.push(saved);
    return Response.json({ ok: true, data: { profiles: [saved] } });
  });
  function edited(changes) {
    let staged = false, tree;
    function Drive() {
      tree = ModelEditor({ profile, adapter: { id: 'custom', protocols: ['responses'], models: [] }, async onSaved() {} });
      if (!staged) {
        staged = true;
        for (const [key, value] of changes) {
          const field = elements(tree, node => node.props.name === key)[0];
          if (field.props.onDraftChange) field.props.onDraftChange(value);
          else field.props.onChange({ target: { value } });
        }
      }
      return tree;
    }
    renderToStaticMarkup(createElement(Drive));
    return { save: elements(tree, node => node.type === Button && node.props.children === 'Save changes')[0],
      form: elements(tree, node => node.type === 'form')[0] };
  }
  const original = globalThis.HTMLInputElement;
  class Input { constructor(valid) { this.valid = valid; } reportValidity() { return this.valid; } }
  globalThis.HTMLInputElement = Input;
  t.after(() => { if (original) globalThis.HTMLInputElement = original; else delete globalThis.HTMLInputElement; });
  const event = valid => ({ preventDefault() {}, currentTarget: { elements: { namedItem: () => new Input(valid) } } });
  assert.equal(edited([['maxOutputTokens', 10000], ['maxOutputTokens', 16000]]).save.props.disabled, true);
  for (const changes of [[['maxOutputTokens', 24000]], [['name', 'New name']],
    [['name', 'Together'], ['contextWindowTokens', 200000], ['maxOutputTokens', 150000], ['temperature', undefined]]]) {
    const before = writes.length, { save, form } = edited(changes);
    assert.equal(writes.length, before, 'typing does not write');
    assert.equal(save.props.type, 'submit'); assert.equal(save.props.disabled, false);
    save.props.onClick({ preventDefault() {}, currentTarget: { form: event(false).currentTarget } });
    assert.equal(writes.length, before, 'explicit Save also honors field validity');
    form.props.onSubmit(event(false)); assert.equal(writes.length, before, 'invalid inputs do not write');
    form.props.onSubmit(event(true)); form.props.onSubmit(event(true)); await flush();
    assert.equal(writes.length, before + 1);
    assert.deepEqual(writes.at(-1), JSON.parse(JSON.stringify({ ...profile, ...Object.fromEntries(changes) })));
  }
});

test('canonical field refresh preserves independent text edits and removes acknowledged optional fields', async t => {
  const { reconcileSettingFields, reconcileJsonSettingDraft } = await loadGuiModule(t, '/src/components/settings-center/settingDraft.ts');
  const previous = { name: 'Saved', enabled: true, temperature: 0.5 };
  assert.deepEqual(reconcileSettingFields({ ...previous, name: 'Unsaved text' }, previous, { name: 'Saved', enabled: false }),
    { name: 'Unsaved text', enabled: false });
  const before = JSON.stringify({ font: 'saved', size: 14 });
  const draft = { saved: before, text: JSON.stringify({ font: 'Unsaved family', size: 14 }) };
  const updated = reconcileJsonSettingDraft(draft, JSON.stringify({ font: 'saved', size: 16 }), ['size']);
  assert.deepEqual(JSON.parse(updated.text), { font: 'Unsaved family', size: 16 });
});

test('rapid shared-setting writes and readback stay ordered without dropping either update', async t => {
  const { useSettingsStore } = await loadGuiModule(t, '/src/state/settingsStore.ts');
  let persisted = {}, release;
  const gate = new Promise(resolve => { release = resolve; });
  const writes = [];
  installGuiFetch(t, async (url, init) => {
    assert.equal(url.pathname, '/api/user-settings');
    if (init.method === 'PATCH') {
      const { patches } = JSON.parse(init.body);
      writes.push(patches);
      if (writes.length === 1) await gate;
      persisted = { ...persisted, ...patches };
      return Response.json({ ok: true, data: { settings: persisted, changedKeys: Object.keys(patches), activation: 'immediate' } });
    }
    return Response.json({ ok: true, data: { settings: persisted, runtimeSettings: persisted, storePath: '/fixture/settings.json' } });
  });
  const first = useSettingsStore.getState().patchUserSetting('gui.showReasoning', true);
  const second = useSettingsStore.getState().patchUserSetting('gui.usageWidget.currency', 'CNY');
  await flush();
  assert.equal(writes.length, 1);
  release();
  assert.deepEqual(await Promise.all([first, second]), ['immediate', 'immediate']);
  assert.deepEqual(writes, [{ 'gui.showReasoning': true }, { 'gui.usageWidget.currency': 'CNY' }]);
  assert.equal(useSettingsStore.getState().effectiveSettings['gui.showReasoning'], true);
  assert.equal(useSettingsStore.getState().effectiveSettings['gui.usageWidget.currency'], 'CNY');
});
