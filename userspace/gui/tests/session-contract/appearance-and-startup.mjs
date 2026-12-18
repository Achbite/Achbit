import assert from 'node:assert/strict';
import test from 'node:test';
import { InMemoryCommandJournal } from '../../../session-core/tests/support/memoryJournal.mjs';
import {
  decodeGuiProjection,
  loadGuiModelStore,
  loadGuiModule,
  loadGuiModules,
  installGuiFetch,
} from '../gui-projection-contract.mjs';
import {
  actorWith,
  fakeRunPreparation,
  emptyKernel,
  providerEvent,
  messageCommand,
  createSession,
  waitForProjection,
  waitUntil,
} from '../../../session-core/tests/local-agent-fixtures.mjs';

test('palette output preserves current namespace colors and validation errors', async t => {
  const [palette] = await loadGuiModules(t, ['/src/theme/palette.ts']);
  const colors = { '--ac-theme-light-background': '#f5f1ea', '--ac-theme-dark-background': '#202124', '--ac-custom-dark-accent': '#aaccee' };
  const encoded = JSON.stringify(colors);
  assert.deepEqual(palette.decodePaletteOverrides(encoded), colors);
  const css = palette.paletteOverrideCss(encoded);
  assert.match(css, /--ac-theme-light-background:#f5f1ea;/);
  assert.match(css, /--ac-theme-dark-background:#202124;/);
  assert.match(css, /--ac-custom-dark-accent:#aaccee;/);
  assert.throws(() => palette.decodePaletteOverrides('{"--ac-theme-dark-unknown":"#112233"}'), /Unknown palette token: --ac-theme-dark-unknown/);
  assert.throws(() => palette.decodePaletteOverrides('{"--ac-theme-dark-background":"#12"}'), /Invalid color for --ac-theme-dark-background: #12/);
});

test('custom light and dark palettes persist through the shared settings owner and reset independently', async (t) => {
  const [{ useSettingsStore }, palette] = await loadGuiModules(t, ['/src/state/settingsStore.ts', '/src/theme/palette.ts']);
  let persisted = { 'gui.colorTheme': 'system', 'gui.accentColor': 'purple' };
  let fail = false;
  installGuiFetch(t, (url, init) => {
    assert.equal(url.pathname, '/api/user-settings');
    if (init.method === 'PATCH') {
      const { patches } = JSON.parse(init.body);
      if (fail) return Response.json({ ok: false, message: 'palette write failed' });
      for (const [key, value] of Object.entries(patches)) {
        if (value === null) delete persisted[key]; else persisted[key] = value;
      }
      return Response.json({ ok: true, data: { settings: persisted, changedKeys: Object.keys(patches), activation: 'immediate' } });
    }
    return Response.json({ ok: true, data: { settings: persisted, runtimeSettings: persisted, storePath: '/test/user-settings.json' } });
  });
  await useSettingsStore.getState().loadUserSettings();
  const custom = { '--ac-theme-light-background': '#f5f1ea', '--ac-theme-dark-background': '#202124', '--ac-custom-dark-accent': '#aaccee' };
  assert.equal(await useSettingsStore.getState().patchUserSetting(palette.PALETTE_SETTING, JSON.stringify(custom)), 'immediate');
  const [{ useSettingsStore: reloaded }] = await loadGuiModules(t, ['/src/state/settingsStore.ts']);
  await reloaded.getState().loadUserSettings();
  const read = () => palette.decodePaletteOverrides(reloaded.getState().effectiveSettings[palette.PALETTE_SETTING]);
  assert.deepEqual(read(), custom);
  assert.equal(palette.paletteColor(read(), 'dark', 'accent', 'purple'), '#aaccee');
  assert.equal(palette.paletteColor(read(), 'light', 'accent', 'purple'), palette.UI_PALETTE.tokens['--ac-accent-purple-light']);
  fail = true;
  assert.equal(await reloaded.getState().patchUserSetting(palette.PALETTE_SETTING, '{}'), null);
  assert.match(reloaded.getState().errorMessage, /palette write failed/);
  assert.deepEqual(read(), custom);
  fail = false;
  const lightOnly = palette.resetPaletteTheme(read(), 'dark');
  assert.equal(await reloaded.getState().patchUserSetting(palette.PALETTE_SETTING, JSON.stringify(lightOnly)), 'immediate');
  await reloaded.getState().loadUserSettings();
  assert.deepEqual(read(), { '--ac-theme-light-background': '#f5f1ea' });
  assert.equal(reloaded.getState().effectiveSettings['gui.colorTheme'], 'system');
  assert.equal(reloaded.getState().effectiveSettings['gui.accentColor'], 'purple');
  assert.equal(await reloaded.getState().resetUserSetting(palette.PALETTE_SETTING), 'immediate');
  await reloaded.getState().loadUserSettings();
  assert.deepEqual(read(), {});
});

test('palette rejects incomplete input and reset removes custom colors and derived contrast', async (t) => {
  const { decodePaletteOverrides, paletteOverrideCss, resetPaletteTheme } = await loadGuiModule(t, '/src/theme/palette.ts');
  for (const encoded of ['{broken', '[]', 'null', '{"unknown":"#112233"}', '{"--ac-theme-dark-background":"#12"}', '{"--ac-theme-dark-background":null}']) {
    assert.throws(() => decodePaletteOverrides(encoded));
    assert.throws(() => paletteOverrideCss(encoded));
  }
  const custom = { '--ac-custom-dark-accent': '#aabbcc', '--ac-theme-light-border': '#11223322' };
  const css = paletteOverrideCss(JSON.stringify(custom));
  assert.match(css, /--ac-custom-dark-accent-contrast:var\(--ac-shadow-color\)/);
  const reset = paletteOverrideCss(JSON.stringify(resetPaletteTheme(custom, 'dark')));
  assert.doesNotMatch(reset, /custom-dark/);
  assert.match(reset, /--ac-theme-light-border:#11223322/);
  assert.equal(paletteOverrideCss('{}'), ':root{}');
});

test('named themes validate before import and select light and dark palettes independently', async (t) => {
  const library = await loadGuiModule(t, '/src/theme/themeLibrary.ts');
  const palette = await loadGuiModule(t, '/src/theme/palette.ts');
  const imported = library.importTheme(JSON.stringify({ name: 'Review Theme', light: { background: '#F4F2ED' }, dark: { accent: '#BBAADD' } }));
  assert.equal(imported.light.background, '#f4f2ed');
  const themes = [...library.builtinThemes(), { id: 'review', ...imported }];
  let applied = library.applyThemePalette({}, imported, 'light');
  assert.equal(library.selectedThemeId(themes, applied, 'light'), 'review');
  assert.equal(library.selectedThemeId(themes, applied, 'dark'), 'default');
  applied = library.applyThemePalette(applied, themes[0], 'dark');
  assert.equal(applied['--ac-theme-light-background'], '#f4f2ed');
  assert.equal(library.selectedThemeId(themes, applied, 'dark'), themes[0].id);
  const edited = { ...applied, '--ac-custom-dark-accent': '#abcdef' };
  assert.equal(library.selectedThemeId(themes, edited, 'dark'), 'custom');
  assert.deepEqual(library.applyThemePalette(applied, null, 'dark'), { '--ac-theme-light-background': '#f4f2ed' });
  for (const theme of themes) palette.decodePaletteOverrides(JSON.stringify(library.themeOverrides(theme)));
  for (const document of [null, [], { name: 'Empty' }, { name: 'Bad', dark: { unknown: '#112233' } }, { name: 'Bad', dark: { accent: '#12' } }]) {
    assert.throws(() => library.importTheme(JSON.stringify(document)));
  }
  assert.throws(() => library.decodeThemeLibrary(JSON.stringify([{ id: 'same', ...imported }, { id: 'same', ...imported }])));
});

test('theme library and UI fonts persist without changing active colors or appearance mode', async (t) => {
  const [{ useSettingsStore }, library, fonts, i18n] = await loadGuiModules(t, ['/src/state/settingsStore.ts', '/src/theme/themeLibrary.ts', '/src/theme/typography.ts', '/src/i18n.ts']);
  let persisted = { 'gui.colorTheme': 'system', 'workbench.styleTokenOverrides': '{"--ac-custom-dark-accent":"#ccbbaa"}' };
  installGuiFetch(t, (url, init) => {
    assert.equal(url.pathname, '/api/user-settings');
    if (init.method === 'PATCH') {
      const { patches } = JSON.parse(init.body);
      for (const [key, value] of Object.entries(patches)) { if (value === null) delete persisted[key]; else persisted[key] = value; }
      return Response.json({ ok: true, data: { settings: persisted, changedKeys: Object.keys(patches), activation: 'immediate' } });
    }
    return Response.json({ ok: true, data: { settings: persisted, runtimeSettings: persisted, storePath: '/test/user-settings.json' } });
  });
  const saved = [{ id: 'user-theme', name: 'User theme', dark: { background: '#202022' } }];
  await useSettingsStore.getState().patchUserSetting(library.THEME_LIBRARY_SETTING, JSON.stringify(saved));
  await useSettingsStore.getState().patchUserSettingsBatch({ [fonts.UI_FONT_FAMILY_SETTING]: 'PingFang SC', [fonts.UI_FONT_SIZE_SETTING]: 16, [fonts.CODE_FONT_SIZE_SETTING]: 11 });
  const [{ useSettingsStore: reloaded }] = await loadGuiModules(t, ['/src/state/settingsStore.ts']);
  await reloaded.getState().loadUserSettings();
  const settings = reloaded.getState().effectiveSettings;
  assert.deepEqual(library.decodeThemeLibrary(settings[library.THEME_LIBRARY_SETTING]), saved);
  assert.equal(settings['gui.colorTheme'], 'system');
  assert.equal(settings['workbench.styleTokenOverrides'], '{"--ac-custom-dark-accent":"#ccbbaa"}');
  assert.match(fonts.uiFontFamily(settings[fonts.UI_FONT_FAMILY_SETTING]), /^"PingFang SC",/);
  assert.equal(fonts.uiFontSize(settings[fonts.UI_FONT_SIZE_SETTING]), 16);
  assert.equal(fonts.codeFontSize(settings[fonts.CODE_FONT_SIZE_SETTING]), 11);
  await reloaded.getState().patchUserSettingsBatch({
    [fonts.UI_FONT_FAMILY_SETTING]: 'warm',
    [fonts.INTERFACE_FONT_FAMILY_SETTING]: 'inherit',
    [fonts.CONTENT_FONT_FAMILY_SETTING]: 'system',
    [fonts.TERMINAL_FONT_FAMILY_SETTING]: 'compact',
    [fonts.CONTENT_FONT_SIZE_SETTING]: 14,
  });
  await reloaded.getState().loadUserSettings();
  const mixed = fonts.typographyStyles(reloaded.getState().effectiveSettings);
  assert.match(mixed['--ac-font-ui'], /Achbit Quiet Reading SC/);
  assert.equal(mixed['--ac-font-reading'], fonts.UI_FONT_PRESETS.system);
  assert.match(mixed['--ac-font-code'], /Achbit Quiet Mono SC/);
  assert.equal(mixed['--ac-font-reading-size'], '14px');
  assert.equal(mixed['--ac-font-code-size'], '11px');
  assert.equal(mixed['--ac-ui-font-scale'], String(16 / 14));
  await reloaded.getState().patchUserSettingsBatch({
    [fonts.CONTENT_FONT_FAMILY_SETTING]: 'warm-sans',
    [fonts.TERMINAL_FONT_FAMILY_SETTING]: 'compact-kai',
  });
  await reloaded.getState().loadUserSettings();
  const variants = fonts.typographyStyles(reloaded.getState().effectiveSettings);
  assert.equal(variants['--ac-font-ui'], mixed['--ac-font-ui']);
  assert.match(variants['--ac-font-reading'], /^"Achbit Quiet Reading Sans SC",/);
  assert.match(variants['--ac-font-code'], /^"Achbit Quiet Mono Kai SC",/);
  assert.equal(variants['--ac-font-reading-size'], '14px');
  assert.equal(variants['--ac-font-code-size'], '11px');
  assert.equal(reloaded.getState().effectiveSettings['workbench.styleTokenOverrides'], '{"--ac-custom-dark-accent":"#ccbbaa"}');
  for (const [choice, chinese, english] of [
    ['warm', '温和阅读 · 文楷', 'Gentle reading · Kai'],
    ['warm-sans', '温和阅读 · 无衬线', 'Gentle reading · Sans'],
    ['compact-kai', '紧凑终端 · 文楷', 'Compact terminal · Kai'],
    ['compact', '紧凑终端 · 无衬线', 'Compact terminal · Sans'],
  ]) {
    assert.equal(i18n.t('zh-CN', `settings.font.${choice}`), chinese);
    assert.equal(i18n.t('en-US', `settings.font.${choice}`), english);
  }
  await reloaded.getState().patchUserSettingsBatch({
    [fonts.UI_FONT_FAMILY_SETTING]: 'system',
    [fonts.INTERFACE_FONT_FAMILY_SETTING]: null,
    [fonts.CONTENT_FONT_FAMILY_SETTING]: null,
    [fonts.TERMINAL_FONT_FAMILY_SETTING]: null,
    [fonts.CONTENT_FONT_SIZE_SETTING]: null,
  });
  const unified = fonts.typographyStyles(reloaded.getState().effectiveSettings);
  assert.equal(unified['--ac-font-ui'], fonts.UI_FONT_PRESETS.system);
  assert.equal(unified['--ac-font-reading'], fonts.UI_FONT_PRESETS.system);
  assert.match(unified['--ac-font-code'], /^ui-monospace/);
  assert.equal(fonts.codeFontSize(undefined), 12);
  assert.throws(() => fonts.codeFontSize(9));
  assert.throws(() => fonts.codeFontSize(19));
  assert.throws(() => fonts.codeFontSize(12.5));
  assert.throws(() => fonts.uiFontFamily(''));
  assert.throws(() => fonts.uiFontFamily('bad; family'));
  assert.throws(() => fonts.uiFontSize(0));
  assert.throws(() => fonts.uiFontSize(14.5));
  await reloaded.getState().patchUserSettingsBatch({ [fonts.UI_FONT_FAMILY_SETTING]: null, [fonts.UI_FONT_SIZE_SETTING]: null, [fonts.CODE_FONT_SIZE_SETTING]: null });
  assert.equal(reloaded.getState().effectiveSettings[fonts.UI_FONT_FAMILY_SETTING], 'system');
  const defaultFonts = fonts.typographyStyles(reloaded.getState().effectiveSettings);
  assert.equal(defaultFonts['--ac-font-ui'], fonts.UI_FONT_PRESETS.system);
  assert.equal(defaultFonts['--ac-font-reading'], fonts.UI_FONT_PRESETS.system);
  assert.equal(defaultFonts['--ac-font-code'], fonts.UI_FONT_PRESETS.mono);
  assert.equal(fonts.uiFontFamily(undefined), fonts.UI_FONT_PRESETS.system);
  assert.equal(fonts.uiFontFamily(undefined, true), fonts.UI_FONT_PRESETS.mono);
  await reloaded.getState().patchUserSetting(fonts.UI_FONT_FAMILY_SETTING, 'warm-sans');
  await reloaded.getState().loadUserSettings();
  assert.equal(reloaded.getState().effectiveSettings[fonts.UI_FONT_FAMILY_SETTING], 'warm-sans');
  const bundledFonts = fonts.typographyStyles(reloaded.getState().effectiveSettings);
  for (const key of ['--ac-font-ui', '--ac-font-reading', '--ac-font-code']) {
    assert.equal(bundledFonts[key], fonts.UI_FONT_PRESETS['warm-sans']);
  }
  assert.equal(fonts.uiFontFamily('warm-sans'), fonts.UI_FONT_PRESETS['warm-sans']);
  assert.equal(reloaded.getState().effectiveSettings[fonts.UI_FONT_SIZE_SETTING], 14);
  assert.equal(reloaded.getState().effectiveSettings[fonts.CODE_FONT_SIZE_SETTING], 12);
  assert.deepEqual(library.decodeThemeLibrary(reloaded.getState().effectiveSettings[library.THEME_LIBRARY_SETTING]), saved);
});

test('GUI consumes diagnostic attempts and failure snapshots while rejecting malformed facts', async (t) => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:gui-diagnostic';
  await createSession(journal, sessionId);
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    yield providerEvent(request.requestId, 'failed', { code: 'provider_http_failed', message: 'HTTP 401', diagnostics: {
      source: 'providerTransport', phase: 'response', category: 'http', retryable: false,
      causes: [{ message: 'Authentication rejected' }], archivePath: '/test/attempt/timeline.jsonl',
    } });
  } }, emptyKernel(), fakeRunPreparation().port, 'gui-diag');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:diag', 'Test failure.'));
  const projection = await waitForProjection(actor, (value) => value.run?.status === 'failed');
  assert.equal(projection.providerAttempts.length, 1);
  assert.equal(projection.failureSnapshot.error.diagnostics.retryable, false);
  assert.deepEqual(await decodeGuiProjection(projection), projection);
  for (const mutate of [
    (p) => { p.providerAttempts[0].attempt = 0; },
    (p) => { p.terminalError.diagnostics.retryable = 'yes'; },
    (p) => { p.failureSnapshot.error.diagnostics.causes[0].osCode = 'unknown'; },
    (p) => { p.failureSnapshot.revision = -1; },
  ]) {
    const malformed = structuredClone(projection); mutate(malformed);
    await assert.rejects(decodeGuiProjection(malformed), /conversation_projection_invalid/);
  }
});

test('startup opens a new draft even when history exists, and status failure does not erase the reader', async (t) => {
  const { emptySessionState, projectSession } = await import('../../../session-core/dist/index.js');
  const history = projectSession(emptySessionState('session:history'));
  let statusFailed = false;
  const requests = [];
  installGuiFetch(t, async (url) => {
    requests.push(url.pathname);
    if (url.pathname === '/api/conversation/catalog') return Response.json({ ok: true, data: { projects: [], sessions: [{
      id: 'session:history', title: 'Existing history', workspaceBindings: [], createdAt: '2026-09-01', updatedAt: '2026-09-01',
    }] } });
    if (url.pathname === '/api/conversation/plugins') return Response.json({ ok: true, data: { revision: 'catalog:test', plugins: [] } });
    if (url.pathname === '/api/llm/profiles') return Response.json({ ok: true, data: { profiles: [] } });
    if (url.pathname === '/api/conversation/statuses') {
      statusFailed = true;
      throw new Error('original_status_failure');
    }
    if (url.pathname.endsWith('/projection')) return Response.json({ ok: true, data: history });
    throw new Error(`Unexpected request: ${url.pathname}`);
  });
  const store = await loadGuiModelStore(t);
  await store.getState().initialize();
  await waitUntil(() => statusFailed, 'status response');
  await store.getState().refresh();
  assert.equal(store.getState().sessionId, null);
  assert.equal(store.getState().projection, null);
  assert.equal(requests.some((path) => path.endsWith('/projection')), false);
  store.setState({ sessionId: history.sessionId, projection: history, error: 'command_failure', errorSource: 'command' });
  await store.getState().refresh();
  assert.equal(store.getState().statusError, 'original_status_failure');
  assert.equal(store.getState().error, 'command_failure');
  assert.deepEqual(store.getState().projection, history);
});
