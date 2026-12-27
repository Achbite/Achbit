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
