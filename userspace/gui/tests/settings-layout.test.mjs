import assert from 'node:assert/strict';
import test from 'node:test';
import { Children, createElement, isValidElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { DEFAULT_USER_SETTINGS } from '../../protocol/dist/index.js';
import { findReactElement, loadGuiModules } from './gui-projection-contract.mjs';

function capture(Component, props) {
  let tree;
  function Probe() { tree = Component(props); return tree; }
  return { html: renderToStaticMarkup(createElement(Probe)), tree };
}
function fieldKeys(root) {
  const keys = [];
  const visit = children => Children.forEach(children, node => {
    if (!isValidElement(node)) return;
    if (node.props.definition) keys.push(node.props.definition.key);
    visit(node.props.children);
  });
  visit(root); return keys;
}
function fixture(t, store, language) {
  const initial = store.getInitialState(), original = { ...initial };
  const settings = { ...DEFAULT_USER_SETTINGS, 'workbench.language': language };
  const state = { effectiveSettings: settings,
    environment: { os: 'macos' }, loading: false, errorMessage: null };
  Object.assign(initial, state); store.setState(state);
  t.after(() => Object.assign(initial, original));
  return initial;
}
const generalKeys = ['workbench.language', 'gui.navigationDensity', 'gui.showContextRail', 'gui.showReasoning',
  'gui.autoUpdate', 'workbench.preventIdleSleep', 'gui.completionSound.foreground', 'gui.usageWidget.enabled', 'gui.usageWidget.visibility', 'gui.usageWidget.currency'];
const fileKeys = ['gui.defaultFileOpen', 'gui.showRuntimeFiles', 'gui.diffLayout'];
const styleKeys = ['tone', 'warmth', 'enthusiasm', 'emoji', 'visuals', 'structure', 'detail', 'emphasis'].map(field => 'agent.responseStyle.' + field);
const agentKeys = ['agent.responseLanguage', ...styleKeys, 'agent.contextManagement.enabled', 'agent.contextManagement.thresholdTokens', 'agent.systemPrompt',
  'agent.minimalMode', 'agent.permissions.workspaceMutation', 'agent.permissions.engineeringDecisions'];
const accessKeys = ['agent.permissions.shell', 'agent.permissions.shellAccess', 'agent.permissions.networkRead', 'agent.permissions.external'];

test('completion sound controls and their search entry are available only in the desktop shell', async t => {
  const previous = globalThis.window;
  t.after(() => { globalThis.window = previous; });
  const [{ default: CompletionSoundSettings }, { settingsSearchDefinitions }] = await loadGuiModules(t, [
    '/src/components/settings-center/CompletionSoundSettings.tsx',
    '/src/components/settings-center/sections/CategorizedSettingsSections.tsx',
  ]);
  globalThis.window = { __TAURI__: { core: { invoke() {} } } };
  const desktop = capture(CompletionSoundSettings, { language: 'zh-CN' });
  assert.match(desktop.html, /试听/);
  for (const [language, name, current, choose] of [
    ['zh-CN', '任务完成提醒', '柔和叮咚', '选择音频'],
    ['en-US', 'Task completion reminders', 'Soft ding-dong', 'Choose audio'],
  ]) {
    const { html, tree } = capture(CompletionSoundSettings, { language });
    assert.equal(html.match(/<button\b/g)?.length, 2, 'only preview and the sound menu are visible');
    assert.match(html, /data-ui-action="settings.completionSound.preview"/);
    assert.match(html, /aria-haspopup="listbox"/);
    const picker = findReactElement(tree, node => node.props.actions?.open?.['data-ui-action'] === 'settings.completionSound.open').props;
    assert.equal(picker.label, name);
    assert.equal(picker.selected, 'default');
    assert.deepEqual(picker.choices, [{ id: 'default', name: current }, { id: 'choose', name: choose + '…' }]);
    assert.deepEqual(JSON.parse(picker.actions.select('choose')['data-ui-target']), { choice: 'choose' });
  }
  assert.match(desktop.html, /type="file"/);
  assert.equal(settingsSearchDefinitions('zh-CN', 'macos').filter(x => x.id === 'gui.completionSound').length, 1);
  window.__ACHBIT_BROWSER_PREVIEW__ = true;
  assert.equal(capture(CompletionSoundSettings, { language: 'zh-CN' }).html, '');
  assert.equal(settingsSearchDefinitions('zh-CN', 'macos').some(x => x.id === 'gui.completionSound'), false);
});

for (const language of ['zh-CN', 'en-US']) test(`settings include Agent management and open on General preferences (${language})`, async t => {
  const [{ useSettingsStore }, { default: SettingsCenter }, { GuiSettingsSection, AgentSettingsSection, settingsSearchDefinitions }] = await loadGuiModules(t, [
    '/src/state/settingsStore.ts', '/src/components/settings-center/SettingsCenter.tsx',
    '/src/components/settings-center/sections/CategorizedSettingsSections.tsx',
  ]);
  const initial = fixture(t, useSettingsStore, language);
  const center = capture(SettingsCenter, { apiStatus: 'connected' });
  const navigation = findReactElement(center.tree, node => node.props.data?.kind === 'settingsNavigation').props.data;
  assert.equal(navigation.activePage, 'general');
  assert.deepEqual(navigation.pages.map(page => page.id), ['general', 'gui', 'files', 'storage', 'agent', 'members', 'llm', 'permissions', 'plugins', 'about']);
  assert.deepEqual(navigation.pages.map(page => page.label), language === 'zh-CN'
    ? ['通用', '外观', '文件与预览', '数据与存储', 'Agent 行为', 'Agent 管理', '模型与服务', '工具权限', '插件', '关于']
    : ['General', 'Appearance', 'Files & preview', 'Data & storage', 'Agent behavior', 'Agent management', 'Models & services', 'Tool permissions', 'Plugins', 'About']);
  assert.match(center.html, /id="setting-page-general"/);
  assert.match(center.html, /class="ac-search-field settings-search"[^>]*><svg/);
  assert.match(center.html, language === 'zh-CN' ? /placeholder="搜索"/ : /placeholder="Search"/);
  const general = capture(GuiSettingsSection, { category: 'general', apiStatus: 'connected' });
  const files = capture(GuiSettingsSection, { category: 'files', apiStatus: 'connected' });
  assert.deepEqual(fieldKeys(files.tree), fileKeys);
  assert.equal(DEFAULT_USER_SETTINGS['gui.diffLayout'], 'inline');
  assert.equal(center.html.match(/class="settings-nav-group"/g)?.length, 1);
  assert.doesNotMatch(center.html, /settings-nav-group__label|<hr\b/);
  assert.match(files.html, language === 'zh-CN' ? /行内.*并排/ : /Inline.*Side by side/);
  const agent = capture(AgentSettingsSection, { category: 'agent' });
  assert.deepEqual(fieldKeys(general.tree), generalKeys);
  const power = findReactElement(general.tree, node => node.props.definition?.key === 'workbench.preventIdleSleep');
  assert.equal(power.props.value, true);
  assert.equal(power.props.definition.control, 'boolean');
  const entry = settingsSearchDefinitions(language, 'macos').filter(item => item.id === power.props.definition.key);
  assert.deepEqual(entry.map(item => [item.category, item.title]), [['general', language === 'zh-CN' ? '任务运行时防止自动休眠' : 'Prevent idle sleep during tasks']]);
  const permissions = capture(AgentSettingsSection, { category: 'permissions' });
  assert.deepEqual(fieldKeys(permissions.tree), accessKeys);
  assert.match(permissions.html, /<details[^>]*id="setting-page-environment"[^>]*><summary/);
  assert.match(permissions.html, language === 'zh-CN' ? /执行环境/ : /Execution environment/);
  assert.match(permissions.html, language === 'zh-CN' ? /刷新环境/ : /Refresh environment/);
  const legacy = capture(SettingsCenter, { apiStatus: 'connected', initialPage: 'environment' });
  assert.equal(findReactElement(legacy.tree, node => node.props.data?.kind === 'settingsNavigation').props.data.activePage, 'permissions');
  assert.match(legacy.html, /<details[^>]*id="setting-page-environment"[^>]*open=""/);
  assert.deepEqual(fieldKeys(agent.tree), agentKeys);
  const instructions = findReactElement(agent.tree, node => node.props.definition?.key === 'agent.systemPrompt');
  const savedPrompt = 'a private saved instruction';
  const row = capture(instructions.type, { ...instructions.props, value: savedPrompt });
  const label = language === 'zh-CN' ? '自定义指令' : 'Custom instructions';
  assert.ok(row.html.includes(label));
  assert.match(row.html, language === 'zh-CN' ? />编辑<\/button>/ : />Edit<\/button>/);
  assert.doesNotMatch(row.html, /<textarea|a private saved instruction/);
  const search = settingsSearchDefinitions(language, 'macos').find(item => item.id === 'agent.systemPrompt');
  assert.equal(search.title, label);
  assert.match(search.keywords, language === 'zh-CN' ? /系统提示词/ : /system prompt/i);
  const advanced = findReactElement(agent.tree, node => node.type === 'details');
  assert.deepEqual(fieldKeys(advanced), styleKeys.slice(6));
  assert.equal(Boolean(advanced.props.open), false);
  for (const key of styleKeys) {
    const field = findReactElement(agent.tree, node => node.props.definition?.key === key);
    assert.equal(field.props.value, 'default');
    assert.equal(field.props.definition.options[0].value, 'default');
    assert.ok(field.props.definition.options.every(option => option.value !== option.label));
    assert.ok(!field.props.definition.label.includes('agent.'));
  }
  assert.match(agent.html, language === 'zh-CN' ? /表情符号.*不主动使用.*更多选项.*加粗与分隔线/s : /Emoji.*None by default.*More options.*Emphasis and dividers/s);
  assert.doesNotMatch(agent.html, /试用截图组合|仅预览|Try reference|Preview only/);
  initial.effectiveSettings['agent.responseStyle.emoji'] = 'less';
  const customized = capture(AgentSettingsSection, { category: 'agent' });
  assert.equal(findReactElement(customized.tree, node => node.props.definition?.key === 'agent.responseStyle.emoji').props.value, 'less');
  assert.deepEqual(fieldKeys(customized.tree), agentKeys);
  assert.doesNotMatch(customized.html, /恢复默认回复风格|Restore default reply style/);
  initial.effectiveSettings['agent.responseStyle.emoji'] = 'default';
  for (const page of [general, files, agent]) {
    assert.doesNotMatch(page.html, />(重置|Reset|保存|Save)<\/button>/,
      'shared settings apply without a second confirmation or reset action');
  }
  const appearance = capture(GuiSettingsSection, { category: 'appearance', apiStatus: 'connected' });
  assert.deepEqual(fieldKeys(appearance.tree), [], 'appearance does not render general or Agent controls');
  for (const [page, count] of [[general, 4], [appearance, 3]]) {
    const groups = page.html.match(/<section class="settings-group settings-preferences[^"]*"[^>]*>/g) ?? [];
    assert.equal(groups.length, count);
    for (const group of groups) assert.match(group, /aria-label="[^"]+"/);
    assert.doesNotMatch(page.html, /<section class="settings-group settings-preferences[^"]*"[^>]*><h3/);
  }
  assert.match(appearance.html, /data-theme-choice=/);
  assert.match(appearance.html, /id="ui-font-heading"/);
  assert.match(appearance.html, /settings-palette__summary/);
  assert.doesNotMatch(appearance.html, />(重置|Reset|重置此配色|Reset this palette|恢复默认配色|Restore default colors)<\/button>/);
  const entries = settingsSearchDefinitions(language, 'macos');
  assert.equal(new Set(entries.map(entry => entry.id)).size, entries.length);
  assert.deepEqual(entries.filter(entry => entry.category === 'files').map(entry => entry.id), fileKeys);
  assert.deepEqual(entries.filter(entry => entry.category === 'general').map(entry => entry.id), generalKeys);
  assert.deepEqual(entries.filter(entry => entry.category === 'agent').map(entry => entry.id), agentKeys);
  assert.deepEqual(entries.filter(entry => entry.category === 'permissions').map(entry => entry.id), accessKeys);
  assert.deepEqual(entries.filter(entry => entry.category === 'gui').map(entry => entry.id), ['gui.colorTheme', 'gui.accentColor', 'gui.composerPet', 'gui.composerPetSize']);
  assert.equal(DEFAULT_USER_SETTINGS['gui.composerPet'], 'off');
  assert.equal(DEFAULT_USER_SETTINGS['gui.composerPetSize'], 100);
  assert.match(appearance.html, language === 'zh-CN' ? /桌宠大小/ : /Pet size/);
  assert.match(appearance.html, /<button(?=[^>]*settings-pet-size__trigger)(?=[^>]*aria-expanded="false")[^>]*><span[^>]*>100%<\/span>/);
  assert.match(appearance.html, /type="range"[^>]*min="75"[^>]*max="200"[^>]*step="5"[^>]*value="100"/);
  assert.match(appearance.html, language === 'zh-CN' ? /恢复 100%/ : /Reset to 100%/);
  assert.match(appearance.html, language === 'zh-CN' ? /输入框桌宠/ : /Composer pet/);
  for (const pet of ['off', 'feiwan', 'jiangyuan', 'ahuang', 'sixi', 'huajuan']) assert.ok(appearance.html.includes('value="' + pet + '"'));
  initial.errorMessage = 'settings_write_failed: permission denied';
  for (const Component of [GuiSettingsSection, AgentSettingsSection]) {
    const html = renderToStaticMarkup(createElement(Component, { apiStatus: 'connected' }));
    assert.match(html, /settings_write_failed: permission denied/, 'simplification retains original save failures');
  }
});

test('interface reload restores the current settings page once, then subsequent openings return to General', async t => {
  const previous = globalThis.sessionStorage;
  const values = new Map([['achbit:interface-reload', JSON.stringify({ settingsPage: 'agent', settingsScroll: 120 })]]);
  globalThis.sessionStorage = { getItem: key => values.get(key) ?? null, removeItem: key => values.delete(key) };
  t.after(() => { if (previous === undefined) delete globalThis.sessionStorage; else globalThis.sessionStorage = previous; });
  const [{ useSettingsStore }, { default: SettingsCenter }] = await loadGuiModules(t, [
    '/src/state/settingsStore.ts', '/src/components/settings-center/SettingsCenter.tsx',
  ]);
  fixture(t, useSettingsStore, 'en-US');
  const page = () => findReactElement(capture(SettingsCenter, { apiStatus: 'connected' }).tree,
    node => node.props.data?.kind === 'settingsNavigation').props.data.activePage;
  assert.equal(page(), 'agent');
  assert.equal(page(), 'general');
  assert.equal(page(), 'general');
  assert.equal(values.has('achbit:interface-reload'), false);
});

for (const language of ['zh-CN', 'en-US']) test(`Windows automatic shell shows its observed name without fallback instructions (${language})`, async t => {
  const [{ useSettingsStore }, { AgentSettingsSection, settingsSearchDefinitions }] = await loadGuiModules(t, [
    '/src/state/settingsStore.ts', '/src/components/settings-center/sections/CategorizedSettingsSections.tsx',
  ]);
  const initial = fixture(t, useSettingsStore, language);
  const windowsKeys = ['agent.windows.shell', 'agent.windows.gitBashPath'];
  assert.deepEqual(settingsSearchDefinitions(language, 'windows').filter(entry => windowsKeys.includes(entry.id))
    .map(entry => [entry.id, entry.category]), windowsKeys.map(key => [key, 'permissions']));
  assert.equal(settingsSearchDefinitions(language, 'macos').some(entry => windowsKeys.includes(entry.id)), false);
  const fallback = { os: 'windows', shellAvailable: true, configuration: { windowsShell: 'auto' },
    workspaceSandbox: { available: true, backend: 'windows-lpac' },
    shell: { dialect: 'windowsPowerShell', executable: 'C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe' } };
  const render = environment => {
    initial.environment = environment;
    const page = capture(AgentSettingsSection, { category: 'permissions' });
    const field = findReactElement(page.tree, node => node.props.definition?.key === 'agent.windows.shell');
    return { ...page, field };
  };
  for (const [dialect, name] of [['windowsPowerShell', 'Windows PowerShell 5.1'], ['powershell7', 'PowerShell 7']]) {
    const { html, field } = render({ ...fallback, shell: { ...fallback.shell, dialect } });
    assert.doesNotMatch(html, /<details[^>]*id="setting-page-environment"[^>]*open=""/);
    assert.match(html, new RegExp(`<option value="auto" selected="">${name.replace('.', '\\.')}</option>`));
    assert.equal(field.props.definition.options.filter(option => option.label === name).length, 1);
    assert.equal(field.props.value, 'auto', 'displaying discovery must not pin the saved automatic preference');
    assert.doesNotMatch(html, /winget install|未检测到 PowerShell|优先|未安装时|fall back|Install PowerShell|windows-lpac/);
    assert.match(html, language === 'zh-CN' ? />可用</ : />Available</);
    assert.equal(field.props.definition.description, '');
  }
  const automatic = language === 'zh-CN' ? '自动' : 'Automatic';
  for (const other of [
    { ...fallback, configuration: { windowsShell: 'windowsPowerShell' } },
    { ...fallback, shellAvailable: false },
  ]) assert.equal(render(other).field.props.definition.options.find(option => option.value === 'auto').label, automatic,
    'unknown automatic discovery must not be inferred from a manual selection or an unavailable shell');
  const unsupported = render({ ...fallback, workspaceSandbox: { available: false, reason: 'missing_support' } });
  assert.match(unsupported.html, /<details[^>]*id="setting-page-environment"[^>]*open=""/);
  assert.match(unsupported.html, /missing_support/);
  assert.match(unsupported.html, language === 'zh-CN' ? /检查 Windows 支持/ : /Check Windows support/);
  initial.effectiveSettings['agent.windows.shell'] = 'powershell7';
  const explicit = render(fallback).field;
  assert.equal(explicit.props.value, 'powershell7');
  assert.equal(explicit.props.definition.options.find(option => option.value === 'auto').label, automatic);
  const writes = [];
  initial.patchUserSetting = async (key, value) => { writes.push([key, value]); return 'nextRun'; };
  await render(fallback).field.props.onChange('agent.windows.shell', 'windowsPowerShell');
  assert.deepEqual(writes, [['agent.windows.shell', 'windowsPowerShell']]);
  const backendKey = 'agent.windows.debugSandbox';
  assert.equal(settingsSearchDefinitions(language, 'windows').some(entry => entry.id === backendKey), false);
  assert.equal(settingsSearchDefinitions(language, 'windows', true).find(entry => entry.id === backendKey)?.category, 'permissions');
  assert.equal(settingsSearchDefinitions(language, 'linux', true).some(entry => entry.id === backendKey), false);
  const enabled = render({ ...fallback, windowsSandboxSelectable: true });
  const backend = findReactElement(enabled.tree, node => node.props.definition?.key === backendKey);
  assert.deepEqual(backend.props.definition.options.map(item => item.value), ['windows-lpac', 'windows-mxc']);
  await backend.props.onChange(backendKey, 'windows-mxc');
  assert.deepEqual(writes.at(-1), [backendKey, 'windows-mxc']);
  initial.environment = { ...fallback, os: 'linux' };
  assert.doesNotMatch(capture(AgentSettingsSection, { category: 'permissions' }).html, /aria-label="Windows [Ss]hell"/);
});
