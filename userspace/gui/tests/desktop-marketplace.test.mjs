import assert from 'node:assert/strict';
import test from 'node:test';
import { loadGuiModule } from './gui-projection-contract.mjs';

const view = '/src/components/settings-center/sections/marketplaceView.ts';
const tags = {
  reading: { id: 'reading', name: 'Reading', nameZhCN: '阅读' },
  research: { id: 'research', name: 'Research', nameZhCN: '科研' },
};
const registrationId = 'native:achbit-arxiv';
const registration = { registrationId, state: 'installed', enabled: false };
const host = { target: 'a7d88d8b0efc-817fd79964dead37', plugins: { [registrationId]: registration }, marketConfigured: true };
const native = { registrationId, kind: 'cli', id: 'achbit-arxiv', name: 'arXiv', tags: Object.values(tags),
  versions: [{ version: '1.0.0' }], description: 'Read a paper.' };
const entries = [{ kind: 'guidance', id: 'guide', name: 'Manual', description: 'Guide', author: 'Test',
  tags: [tags.reading], verification: { kind: 'publisher' } },
  { kind: 'ui', id: 'old', name: 'Legacy', author: 'Test', description: 'Theme' }];
const catalog = { target: 'a7d88d8b0efc-817fd79964dead37', native: [native], entries };
const filter = { language: 'en-US', query: '', kind: 'all', verified: false, tags: [], page: 1 };

test('ordinary and signed listings share counts, tag intersection and localized search before paging', async t => {
  const { marketplaceView } = await loadGuiModule(t, view);
  const select = change => marketplaceView(catalog, host, { ...filter, ...change });
  assert.equal(select({}).total, 3);
  assert.deepEqual(select({}).tags.map(tag => [tag.id, tag.count]), [['reading', 2], ['research', 1]]);
  assert.equal(select({ tags: ['reading'] }).total, 2);
  assert.deepEqual(select({ tags: ['reading', 'research'] }).native.map(r => r.entry), [registration]);
  assert.equal(select({ query: '科研 achbit' }).total, 1);
  assert.equal(select({ language: 'zh-CN', query: 'RESEARCH 工具' }).total, 1);
  assert.equal(select({ kind: 'ui', tags: ['reading'] }).total, 0);
  assert.equal(select({ tags: ['unknown'] }).total, 0);
  assert.equal(select({ verified: true, kind: 'guidance' }).total, 1);
  assert.equal(select({ verified: true, kind: 'ui' }).total, 0);
  assert.equal(select({ query: 'legacy' }).entries[0].id, 'old');
  const many = { ...catalog, entries: Array.from({ length: 14 }, (_, id) => ({ ...entries[0], id: String(id) })) };
  const next = marketplaceView(many, host, { ...filter, page: 2 });
  assert.equal(next.total, 15);
  assert.equal(next.tags[0].count, 15);
  assert.deepEqual(next.entries.map(x => x.id), ['11', '12', '13']);
  assert.equal(next.native.length, 0);
});

test('only a matching Host registration can offer a release, old Host uses its existing version listing', async t => {
  const { marketplaceView } = await loadGuiModule(t, view);
  assert.equal(marketplaceView(catalog, host, filter).native[0].listing, native);
  for (const other of [null, { ...host, target: 'other' }, { ...host, marketConfigured: false }, { ...host, plugins: {} }]) {
    assert.equal(marketplaceView(catalog, other, filter).native.length, 0);
  }
  assert.equal(marketplaceView({ ...catalog, native: [] }, host, filter).native.length, 0);
  assert.equal(marketplaceView({ entries }, host, filter).native[0].listing, undefined);
  assert.equal(marketplaceView({ entries }, null, filter).total, 2);
});

test('market row metadata never exposes backend target, platform or state as the publisher', async t => {
  const { NativeMarketEntry } = await loadGuiModule(t, '/src/components/settings-center/sections/ManagedNative.tsx');
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const render = (version, versions) => renderToStaticMarkup(createElement(NativeMarketEntry, {
    manager: { host: { ...host, platform: 'linux-arm64' } }, language: 'zh-CN', entry: { ...registration, version },
    versions, failed: false, manage() {}, selections: [{}, () => {}],
  }));
  const release = [{ version: '1.1.0', bytes: 990, sha256: 'd'.repeat(64) }];
  for (const [version, versions, label] of [[null, release, 'Achbit · v1.1.0'], ['1.0.0', release, 'Achbit · v1.0.0'], [null, [], 'Achbit']]) {
    const html = render(version, versions);
    assert.equal(html.match(/class="plugin-market__meta">([^<]*)</u)?.[1], label);
    assert.doesNotMatch(html, /linux-arm64|a7d88d8b0efc-817fd79964dead37|独立安装|native:achbit-arxiv/);
  }
});

test('all trusted native plugins share local effects, labels, setup summaries and market discovery', async t => {
  const { nativePlugins, nativeIdFor, planNativeAction } = await loadGuiModule(t, '/src/services/managedNative.ts');
  const { pluginSetupSummary } = await loadGuiModule(t, '/src/components/local-agent/ApprovalOperationDetails.tsx');
  const { marketplaceView } = await loadGuiModule(t, view);
  const { t: translate } = await loadGuiModule(t, '/src/i18n.ts');
  const release = { version: '1.1.0', bytes: 990, sha256: 'd'.repeat(64) };
  let plan;
  t.mock.method(globalThis, 'fetch', async () => Response.json({ ok: true, data: plan }));
  const local = { ...host, platform: 'linux-arm64' };
  for (const [slug, effect] of [['pdf', 'workspaceRead'], ['arxiv', 'networkRead'], ['documents', 'workspaceWrite'], ['github', 'external']]) {
    const registrationId = 'native:achbit-' + slug;
    const contract = nativePlugins[registrationId];
    assert.equal(contract?.effect, effect);
    assert.equal(nativeIdFor(contract.uri), registrationId);
    const current = { registrationId, state: 'removed', enabled: true, version: null, revision: 17 };
    const target = { ...local, plugins: { [registrationId]: current } };
    const catalog = { target: target.target, entries: [], native: [{ registrationId, versions: [release] }] };
    for (const language of ['zh-CN', 'en-US']) {
      const name = translate(language, 'plugins.builtin.' + slug + '.name');
      for (const key of ['settings.native.permissions.' + slug, 'plugins.builtin.' + slug + '.name']) {
        assert.ok(translate(language, key) && translate(language, key) !== key);
      }
      assert.equal(marketplaceView(catalog, target, { ...filter, language, query: name }).total, 1);
      const logical = 'official-market:' + registrationId;
      const preview = { effects: ['external'], logicalTargets: [logical], summary: 'Run plugin.install: ' + logical,
        operation: { toolName: 'plugin.install', arguments: { registrationId } } };
      const label = pluginSetupSummary(preview, language);
      assert.ok(label?.includes(name) && !label.includes(registrationId));
      assert.equal(pluginSetupSummary({ ...preview, authorizationScope: 'runCommand' }, language), undefined);
    }
    plan = { ...release, registrationId, effect, currentVersion: null, enabled: true, planId: 'plan-17', revision: 17,
      target: target.target, platform: target.platform, action: 'install' };
    const review = () => planNativeAction(target, registrationId, 'install', new AbortController().signal, release);
    assert.deepEqual(await review(), plan);
    plan = { ...plan, effect: 'untrusted' };
    await assert.rejects(review(), /plan changed/);
  }
});

test('missing plugins offer install without manage or a redundant version selector, installed plugins retain management', async t => {
  const { NativeMarketEntry, NativeManagement } = await loadGuiModule(t, '/src/components/settings-center/sections/ManagedNative.tsx');
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const release = { version: '1.1.0', bytes: 990, sha256: 'd'.repeat(64) };
  const missing = { ...registration, state: 'removed', version: null, revision: 1, bundledAvailable: false };
  const props = { manager: { host: { ...host, platform: 'linux-arm64' } }, language: 'en-US', entry: missing,
    versions: [release], failed: false, manage() {}, selections: [{}, () => {}] };
  const render = changes => renderToStaticMarkup(createElement(NativeMarketEntry, { ...props, ...changes }));
  const html = render({});
  assert.match(html, />Install</u);
  assert.doesNotMatch(html, /Manage|<select|linux-arm64|a7d88d8b0efc-817fd79964dead37/u);
  assert.match(render({ versions: [release, { ...release, version: '1.0.0' }] }), /<select/u);
  const installed = { ...missing, state: 'installed', version: '1.1.0', previousVersion: '1.0.0' };
  assert.match(render({ entry: installed }), /Manage/u);
  const management = renderToStaticMarkup(createElement(NativeManagement, { ...props, entry: installed }));
  assert.match(management, /Roll back/u);
  assert.match(management, /<details class="settings-disclosure">.*a7d88d8b0efc-817fd79964dead37.*linux-arm64.*<\/details>/u);
  assert.doesNotMatch(management.split('<details')[0], /linux-arm64|a7d88d8b0efc-817fd79964dead37/u);
});

test('market compares against the effective preinstall and exposes one appropriate recovery action', async t => {
  const { NativeMarketEntry, NativeManagement } = await loadGuiModule(t, '/src/components/settings-center/sections/ManagedNative.tsx');
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const entry = { ...registration, state: 'bundled', version: null, bundledAvailable: true, bundledVersion: '1.0.2',
    effectiveVersion: '1.0.2', removedByUser: false, revision: 11 };
  const old = { version: '1.0.1', bytes: 123, sha256: 'a'.repeat(64) };
  const same = { ...old, version: '1.0.2' };
  const newer = { ...old, version: '1.0.10' };
  const render = (versions, changes = {}, component = NativeMarketEntry, language = 'en-US') =>
    renderToStaticMarkup(createElement(component, { manager: { host }, language, entry: { ...entry, ...changes },
      versions, failed: false, manage() {}, selections: [{}, () => {}] }));
  for (const versions of [[same], [old], [same, old]]) {
    const current = render(versions);
    assert.match(current, /Achbit · v1\.0\.2/);
    assert.match(current, />Manage</);
    assert.doesNotMatch(current, />Install<|>Update<|<select|class="plugin-native__releases/);
  }
  const upgrade = render([newer, same, old]);
  assert.match(upgrade, /Achbit · v1\.0\.2/);
  assert.match(upgrade, />Update</);
  assert.match(upgrade, /v1\.0\.10/);
  assert.doesNotMatch(upgrade, />Install<|<select/);
  const user = { state: 'installed', effectiveVersion: '1.0.10', version: '1.0.10', previousVersion: '1.0.4' };
  const actions = render([], user, NativeManagement, 'zh-CN');
  assert.match(actions, /回退 · 1\.0\.4/);
  assert.match(actions, /恢复预装版 · 1\.0\.2/);
  const broken = { bundledError: 'untrusted detail' };
  const repair = render([same], broken);
  assert.match(repair, />Repair</);
  assert.doesNotMatch(repair, /untrusted detail|>Install<|>Update</);
  assert.match(render([], broken, NativeManagement), /Preinstalled · v1\.0\.2/);
  const withdrawn = render([newer], broken);
  assert.match(withdrawn, />Update</);
  assert.doesNotMatch(withdrawn, />Repair<|>Install</);
  const runtime = { ...broken, runtimeError: 'raw prerequisite error' };
  const blocked = render([newer, same], runtime);
  assert.match(blocked, /runtime requirements/);
  assert.doesNotMatch(blocked, />Install<|>Repair<|>Update<|raw prerequisite error/);
  assert.doesNotMatch(render([], runtime, NativeManagement), />Repair<|>Restore</);
  const missingData = render([], { ...broken, bundledVersion: null, effectiveVersion: null }, NativeManagement);
  assert.match(missingData, /Repair Achbit/);
  assert.doesNotMatch(missingData, />Repair<|>Install</);
  assert.doesNotMatch(render([], { ...user, ...broken }, NativeManagement), /Restore|Repair/);
  const removed = render([same, old], { state: 'removed', removedByUser: true, effectiveVersion: null });
  assert.match(removed, /Restore preinstalled version/);
  assert.doesNotMatch(removed, />Install<|>Update<|<select/);
});
