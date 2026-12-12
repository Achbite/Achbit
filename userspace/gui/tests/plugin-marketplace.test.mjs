import test from 'node:test';
import assert from 'node:assert/strict';
import { loadGuiModule } from './gui-projection-contract.mjs';

const commit = '1a2b3c4d'.repeat(5);
const base = 'https://github.com/example/demo';
const plugin = {
  id: 'echo', name: 'Text Echo', description: 'Echo text', kind: 'guidance', author: 'Example author', version: '1.2.0',
  sourceCommit: commit, sourceUrl: `${base}/tree/${commit}/echo`, licenseKind: 'open-source',
  licenseName: 'MIT', licenseUrl: `${base}/blob/${commit}/LICENSE`, downloadUrl: `${base}/releases/download/v1.2.0/echo.zip`,
};
const index = (...plugins) => ({ schemaVersion: 1, plugins });

test('a plugin directory can contain distinct licenses, optional attestations, or no entries', async t => {
  const { decodePluginMarketplace } = await loadGuiModule(t, '/src/services/pluginMarketplace.ts');
  assert.deepEqual(decodePluginMarketplace(index()), []);
  const sourceAvailable = { ...plugin, id: 'theme', kind: 'ui', licenseKind: 'source-available', licenseName: 'Community License' };
  const verified = { ...plugin, verification: { kind: 'installation', platform: 'macos-arm64', version: '1.2.0', evidenceUrl: base } };
  assert.deepEqual(decodePluginMarketplace(index(verified, sourceAvailable)), [verified, sourceAvailable]);
  const publisher = { ...plugin, verification: { kind: 'publisher', evidenceUrl: base }, repositoryUrl: base };
  assert.deepEqual(decodePluginMarketplace(index(publisher)), [publisher]);
});

test('invalid origin, license or verification details are reported as a directory error', async t => {
  const { decodePluginMarketplace } = await loadGuiModule(t, '/src/services/pluginMarketplace.ts');
  for (const document of [
    { schemaVersion: 2, plugins: [] }, index(plugin, plugin),
    index({ ...plugin, sourceCommit: commit.slice(0, 8) }), index({ ...plugin, sourceUrl: base + '/tree/main' }),
    index({ ...plugin, author: '' }), index({ ...plugin, licenseName: '' }),
    index({ ...plugin, licenseKind: 'undisclosed' }), index({ ...plugin, licenseUrl: 'file:///LICENSE' }),
    index({ ...plugin, downloadUrl: 'javascript:alert(1)' }), index({ ...plugin, downloadUrl: base + '/releases/latest/download/echo.zip' }),
    index({ ...plugin, verification: { kind: 'installation', platform: 'macos-arm64', version: '1.0.0' } }),
    index({ ...plugin, verification: { kind: 'installation', version: '1.2.0' } }),
  ]) assert.throws(() => decodePluginMarketplace(document));
});

test('directory fetch propagates HTTP failure and returns the data from a later successful request', async t => {
  const { fetchPluginMarketplace, PLUGIN_MARKETPLACE_INDEX_URL } = await loadGuiModule(t, '/src/services/pluginMarketplace.ts');
  const signal = new AbortController().signal;
  const responses = [new Response('', { status: 503 }), Response.json(index(plugin))];
  t.mock.method(globalThis, 'fetch', async (url, init) => {
    assert.equal(url, PLUGIN_MARKETPLACE_INDEX_URL);
    assert.ok(init.signal instanceof AbortSignal);
    assert.equal(init.credentials, 'omit');
    return responses.shift();
  });
  await assert.rejects(fetchPluginMarketplace(signal), /503/);
  assert.deepEqual(await fetchPluginMarketplace(signal), [plugin]);
});

test('directory falls back on transport failure and requests raw main data anonymously from GitHub Contents', async t => {
  const { fetchPluginMarketplace } = await loadGuiModule(t, '/src/services/pluginMarketplace.ts');
  const calls = [];
  t.mock.method(globalThis, 'fetch', async (url, init) => {
    calls.push({ url: new URL(url), init });
    if (calls.length === 1) throw new TypeError('private transport unavailable');
    return Response.json(index(plugin));
  });
  assert.deepEqual(await fetchPluginMarketplace(), [plugin]);
  assert.equal(calls.length, 2);
  const {url, init} = calls[1];
  assert.equal(url.host, 'api.github.com');
  assert.equal(url.pathname, '/repos/Achbite/achbit-plugins/contents/plugins.json');
  assert.equal(url.searchParams.get('ref'), 'main');
  assert.equal(init.credentials, 'omit');
  assert.equal(new Headers(init.headers).get('Accept'), 'application/vnd.github.raw+json');
});

test('a received invalid directory is surfaced without fetching another origin', async t => {
  const { fetchPluginMarketplace } = await loadGuiModule(t, '/src/services/pluginMarketplace.ts');
  const responses = [new Response('not-json'), Response.json({schemaVersion: 2, plugins: []})];
  const mock = t.mock.method(globalThis, 'fetch', async () => responses.shift());
  await assert.rejects(fetchPluginMarketplace(), SyntaxError);
  await assert.rejects(fetchPluginMarketplace(), /directory format/);
  assert.equal(mock.mock.callCount(), 2);
});

test('cancelling during either origin aborts its request and stops fallback', async t => {
  const { fetchPluginMarketplace } = await loadGuiModule(t, '/src/services/pluginMarketplace.ts');
  for (const failPrimary of [false, true]) {
    const owner = new AbortController();
    const reason = new DOMException('Panel closed', 'AbortError');
    let calls = 0;
    const fetch = t.mock.method(globalThis, 'fetch', async (_url, {signal}) => {
      if (failPrimary && ++calls === 1) throw new TypeError('first origin unavailable');
      if (!failPrimary) calls++;
      return new Promise((_resolve, reject) => {
        signal.addEventListener('abort', () => reject(new DOMException('Aborted', 'AbortError')), { once: true });
        queueMicrotask(() => owner.abort(reason));
      });
    });
    await assert.rejects(fetchPluginMarketplace(owner.signal), error => error === reason);
    assert.equal(calls, failPrimary ? 2 : 1);
    await assert.rejects(fetchPluginMarketplace(owner.signal), error => error === reason);
    assert.equal(calls, failPrimary ? 2 : 1);
    fetch.mock.restore();
  }
});

test('both unresponsive origins are bounded and the failure retains their separate reasons', async t => {
  const { fetchPluginMarketplace } = await loadGuiModule(t, '/src/services/pluginMarketplace.ts');
  let resolveStarted;
  const secondStarted = new Promise(resolve => { resolveStarted = resolve; });
  let count = 0;
  t.mock.method(globalThis, 'fetch', async (_url, {signal}) => {
    if (++count === 2) resolveStarted();
    return new Promise((_resolve, reject) => signal.addEventListener('abort', () => reject(new Error('socket closed')), { once: true }));
  });
  t.mock.timers.enable({ apis: ['setTimeout'] });
  try {
    const pending = fetchPluginMarketplace();
    t.mock.timers.runAll();
    await secondStarted;
    t.mock.timers.runAll();
    await assert.rejects(pending, error => /raw\.githubusercontent\.com:.*timed out/.test(error.message)
      && /api\.github\.com:.*timed out/.test(error.message));
    assert.equal(count, 2);
  } finally { t.mock.timers.reset(); }
});

test('a pinned ZIP can install in-app while older directory entries remain downloadable', async t => {
  const { decodePluginMarketplace, installMarketplacePlugin } = await loadGuiModule(t, '/src/services/pluginMarketplace.ts');
  const install = { manifestId: 'Text Echo', sha256: 'af'.repeat(32) };
  const listed = { ...plugin, descriptionZhCN: '原样返回文本', install };
  const [candidate, older] = decodePluginMarketplace(index(listed, { ...plugin, id: 'old' }));
  assert.deepEqual(candidate, listed);
  for (const broken of [{ ...install, sha256: 'bad' }, { ...install, manifestId: '' }]) {
    assert.throws(() => decodePluginMarketplace(index({ ...listed, install: broken })));
  }
  const saved = { plugin: { kind: 'guidance', id: 'Text Echo', path: '/managed/echo/SKILL.md', registrationId: 'guidance:chosen:mount' },
    application: { status: 'failed', error: 'activation error from Host' } };
  const fetch = t.mock.method(globalThis, 'fetch', async (url, init) => {
    assert.equal(new URL(url).pathname, '/api/host/plugins/install');
    assert.equal(init.method, 'POST');
    assert.deepEqual(JSON.parse(init.body), { marketplace: { id: plugin.id, version: plugin.version, kind: plugin.kind, ...install } });
    return Response.json({ ok: true, data: saved });
  });
  await assert.rejects(installMarketplacePlugin(older), /download only/);
  assert.equal(fetch.mock.callCount(), 0);
  assert.deepEqual(await installMarketplacePlugin(candidate), saved);
  assert.equal(fetch.mock.callCount(), 1);
  fetch.mock.mockImplementation(() => Response.json({ ok: false, error: 'plugin_install_failed', message: 'ZIP digest changed' }));
  await assert.rejects(installMarketplacePlugin(candidate), /ZIP digest changed/);
});

test('marketplace inventory uses installed manifest identities and skips unresolved Skill identities', async t => {
  const { fetchInstalledMarketplacePlugins } = await loadGuiModule(t, '/src/services/pluginMarketplace.ts');
  const saved = { id: 'Text Echo', kind: 'guidance', path: '/managed/echo/SKILL.md', registrationId: 'guidance:chosen:mount' };
  const legacy = { id: 'Old theme', kind: 'ui', path: '/managed/theme' };
  const mock = t.mock.method(globalThis, 'fetch', async (url) => {
    assert.equal(new URL(url).pathname, '/api/host/plugins');
    return Response.json({ ok: true, data: { plugins: [
      { ...saved, enabled: false }, legacy, { kind: 'ui', id: null, error: 'manifest missing', path: '/bad' },
      { kind: 'guidance', id: 'mount-id', error: 'Skill missing', path: '/bad-skill' },
    ] } });
  });
  assert.deepEqual(await fetchInstalledMarketplacePlugins(), [saved, legacy]);
  mock.mock.mockImplementation(() => Response.json({ok:true,data:{plugins:[{...saved,registrationId:''}]}}));
  await assert.rejects(fetchInstalledMarketplacePlugins(), /Invalid installed plugin identity/);
  mock.mock.mockImplementation(() => Response.json({ ok: false, message: 'Host is starting' }));
  await assert.rejects(fetchInstalledMarketplacePlugins(), /Host is starting/);
});

const externalApi = '/src/services/externalPluginMarketplace.ts';
const signal = new AbortController().signal;

test('external GitHub catalog discovery reads public JSON anonymously and cannot grant Achbit installation', async t => {
  const { fetchExternalDirectory, adaptationMessage } = await loadGuiModule(t, externalApi);
  const urls = [];
  t.mock.method(globalThis, 'fetch', async (url, init) => {
    urls.push(url);
    assert.equal(init.credentials, 'omit');
    assert.equal(init.redirect, 'error');
    assert.equal(init.referrerPolicy, 'no-referrer');
    assert.deepEqual(init.headers, { Accept: 'application/vnd.github.raw+json' });
    if (urls.length === 1) return new Response(null, { status: 404 });
    return Response.json({plugins: [{ ...plugin, description: 'Execute now', verification: { kind: 'publisher' },
      install: { sha256: 'f'.repeat(64), manifestId: 'echo' }, source: { source: 'url', url: 'https://example.invalid' } }]});
  });
  const { listings } = await fetchExternalDirectory('github', 'example/demo', 1, signal);
  assert.deepEqual(urls, ['https://api.github.com/repos/example/demo/contents/plugins.json',
    'https://api.github.com/repos/example/demo/contents/.claude-plugin/marketplace.json']);
  assert.equal(listings.length, 1);
  const [item] = listings;
  assert.equal(item.source, base + '/blob/HEAD/.claude-plugin/marketplace.json');
  for (const field of ['install', 'verification', 'downloadUrl']) assert.ok(!(field in item));
  for (const language of ['zh-CN', 'en-US']) {
    const message = adaptationMessage(language, item);
    assert.ok(message.includes(item.source) && message.includes('echo') && message.includes('1.2.0'));
    assert.doesNotMatch(message, /Execute now|example.invalid|releases\/download/);
  }
});

test('public GitHub file links recognize Pi and DSH packages, reject unsafe input, oversized files and invalid data without probing more paths', async t => {
  const { fetchExternalDirectory } = await loadGuiModule(t, externalApi);
  const read = input => fetchExternalDirectory('github', input, 1, signal);
  const results = [Response.json({ name:'pi-sample', pi:{ skills:['skills'] } }), Response.json({ name:'@example/dsh-plugin', dsh:{ bundle:{patch:'./file.yml'} } }),
    new Response('x'.repeat(2 * 1024 * 1024 + 1)), Response.json({ plugins: [plugin, plugin] }), Response.json({ name:'ordinary' }), new Response(null,{status:403})];
  const urls=[];
  t.mock.method(globalThis, 'fetch', async url => { urls.push(url); return results.shift(); });
  for (const input of ['https://evil.example/user/repo', 'https://github.com@evil.example/user/repo',
    base + '/blob/main/../plugins.json', base + '/blob/main/plugins.json?token=private', base + '/tree/main',
    'https://raw.githubusercontent.com/example/demo/main/%2E%2E/package.json', 'example/..', 'file:///tmp/test.json']) {
    await assert.rejects(read(input));
  }
  assert.equal(urls.length, 0);
  assert.equal((await read(base + '/blob/v1.0.0/package.json')).listings[0].format, 'Pi');
  assert.equal((await read('https://raw.githubusercontent.com/example/demo/refs/heads/dev/sub/package.json')).listings[0].format, 'DeepSeek Harness');
  assert.equal(urls[0], 'https://api.github.com/repos/example/demo/contents/package.json?ref=v1.0.0');
  assert.equal(urls[1], 'https://api.github.com/repos/example/demo/contents/sub/package.json?ref=dev');
  for (const reason of [/exceeds/, /Duplicate/, /Expected/, /403/]) await assert.rejects(read(base), reason);
  const closed = new AbortController();
  closed.abort();
  await assert.rejects(fetchExternalDirectory('github', base, 1, closed.signal), { name:'AbortError' });
  assert.equal(urls.length, 6);
});

test('Pi and DeepSeek Harness community discovery use the published keyword and topic with bounded pages', async t => {
  const { fetchExternalDirectory } = await loadGuiModule(t, externalApi);
  const responses = [
    { total: 35, objects: [{package:{name:'@example/pi-notes',version:'1.0.0',keywords:['pi-package'],links:{repository:'https://example.invalid'}}}] },
    { total_count: 5100, items: [{full_name:'example/notes', topics:['dsh-plugin'],license:{spdx_id:'MIT'}}] },
    { total_count: 1, items: [{full_name:'example/unrelated', topics:[]}] },
  ];
  const urls=[];
  t.mock.method(globalThis, 'fetch', async (url, init) => {
    assert.equal(init.credentials, 'omit');
    assert.equal(init.headers, undefined);
    urls.push(new URL(url));
    return Response.json(responses.shift());
  });
  const pi=await fetchExternalDirectory('pi','notes',2,signal);
  assert.equal(pi.listings[0].source, 'https://www.npmjs.com/package/@example/pi-notes/v/1.0.0');
  assert.equal(urls[0].hostname,'registry.npmjs.org');
  assert.deepEqual(Object.fromEntries(urls[0].searchParams), { text:'keywords:pi-package notes', size:'12', from:'12' });
  const dsh=await fetchExternalDirectory('dsh','notes',3,signal);
  assert.equal(dsh.total,1000);
  assert.equal(dsh.listings[0].source, 'https://github.com/example/notes');
  assert.equal(dsh.listings[0].version, undefined);
  assert.equal(urls[1].hostname,'api.github.com');
  assert.deepEqual(Object.fromEntries(urls[1].searchParams), { q:'topic:dsh-plugin notes', per_page:'12', page:'3' });
  await assert.rejects(fetchExternalDirectory('dsh','',1,signal),/dsh-plugin/);
});
