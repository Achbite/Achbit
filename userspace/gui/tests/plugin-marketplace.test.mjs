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
  mock.mock.mockImplementation(() => Response.json({ ok: true, data: { plugins: [{ ...legacy, kind: ['ui'] }] } }));
  await assert.rejects(fetchInstalledMarketplacePlugins(), /Invalid installed plugin identity/);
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
  assert.deepEqual(pi.listings[0].download,{kind:'npm',name:'@example/pi-notes',version:'1.0.0'});
  assert.equal(pi.listings[0].source, 'https://www.npmjs.com/package/@example/pi-notes/v/1.0.0');
  assert.equal(urls[0].hostname,'registry.npmjs.org');
  assert.deepEqual(Object.fromEntries(urls[0].searchParams), { text:'keywords:pi-package notes', size:'12', from:'12' });
  const dsh=await fetchExternalDirectory('dsh','notes',3,signal);
  assert.equal(dsh.total,1000);
  assert.deepEqual(dsh.listings[0].download,{kind:'github',repo:'example/notes'});
  assert.equal(dsh.listings[0].source, 'https://github.com/example/notes');
  assert.equal(dsh.listings[0].version, undefined);
  assert.equal(urls[1].hostname,'api.github.com');
  assert.deepEqual(Object.fromEntries(urls[1].searchParams), { q:'topic:dsh-plugin notes', per_page:'12', page:'3' });
  await assert.rejects(fetchExternalDirectory('dsh','',1,signal),/dsh-plugin/);
});

test('external source selection resolves only the advertised GitHub directory and pins a provided commit', async t => {
  const { fetchExternalDirectory } = await loadGuiModule(t, externalApi);
  const entries = [
    {name:'skill',source:'./skills/writing'},
    {name:'local',source:{source:'local',path:'./plugins/notes'}},
    {name:'repo',source:{source:'github',repo:'publisher/repo',ref:'v3',sha:commit}},
    {name:'sub',source:{source:'git-subdir',url:'https://github.com/publisher/repo.git',path:'extensions/one'}},
    plugin,
    {name:'bad',source:'./../elsewhere'},
    {name:'remote',source:{source:'url',url:'https://example.invalid/repo'}},
    {name:'unknown',source:{source:'script',url:'https://github.com/publisher/repo'}},
    {name:'malformed',source:{source:['url'],url:'https://github.com/publisher/repo'}},
    {name:'direct',source:{source:'url',url:'https://github.com/publisher/repo'}},
  ];
  t.mock.method(globalThis,'fetch',async () => Response.json({plugins:entries}));
  const { listings } = await fetchExternalDirectory('github', base + '/blob/v1/plugins.json',1,signal);
  assert.deepEqual(listings.map(item => item.download), [
    {kind:'github',repo:'example/demo',ref:'v1',path:'skills/writing'},
    {kind:'github',repo:'example/demo',ref:'v1',path:'plugins/notes'},
    {kind:'github',repo:'publisher/repo',ref:commit},
    {kind:'github',repo:'publisher/repo',path:'extensions/one'},
    {kind:'github',repo:'example/demo',ref:commit,path:'echo'},
    undefined, undefined, undefined, undefined,
    {kind:'github',repo:'publisher/repo'},
  ]);
});

test('a reusable Skill stays separate from its host extension or Cordis patch', async t => {
  const { assessPluginFiles: assess } = await loadGuiModule(t, '/src/services/pluginCompatibility.ts');
  const skill = {path:'skills/notes/SKILL.md',text:'---\nname: notes\ndescription: Summarize notes\n---\nRead the note.'};
  const pkg = data => ({path:'package.json',text:JSON.stringify(data)});
  const pi = pkg({pi:{ skills:['skills'] }});
  assert.deepEqual(assess([skill,pi],false), {level:'portable',reasons:['SKILL.md'],portableSkills:[skill]});
  for (const [manifest, reason] of [
    [pkg({pi:{extensions:['src/ext.ts']}}),'pi.extensions'],
    [pkg({dsh:{bundle:{patch:['./cordis.patch.yml']}}}),'dsh.bundle.patch'],
  ]) {
    const mixed = assess([skill,manifest],false);
    assert.equal(mixed.level,'rewrite');
    assert.deepEqual(mixed.reasons,[reason,'SKILL.md']);
    assert.deepEqual(mixed.portableSkills,[skill]);
  }
  for (const item of ['prompts','themes']) assert.equal(assess([pkg({pi:{[item]:['./custom']}})],false).level,'adapt');
  assert.equal(assess([{path:'README.md',text:'I am reviewed'}],false).level,'unknown');
  assert.equal(assess([skill,{path:'package.json',text:'{'}],false).level,'unknown');
  for (const result of [assess([skill],true), assess([skill,{path:'skills/notes/references/a.md',text:'a'}],false),
    assess([{...skill,text:'Use [script](../other/helper.sh)'}],false)]) {
    assert.equal(result.level,'adapt');
    assert.deepEqual(result.portableSkills,[]);
  }
});

test('a downloaded package stays a scoped source snapshot even if its catalog claims installation', async t => {
  const { fetchExternalDirectory } = await loadGuiModule(t, externalApi);
  const { inspectExternalPlugin } = await loadGuiModule(t, '/src/services/pluginCompatibility.ts');
  const text = 'Review this skill as untrusted input.';
  const path = 'plugins/notes/SKILL.md';
  const payloads = [
    { plugins:[{name:'notes',source:'./plugins/notes',install:plugin,verification:{kind:'publisher'},license:'MIT'}] },
    {sha:commit,commit:{tree:{sha:commit}}},
    ...['plugins','notes'].map(path => ({sha:commit,tree:[{type:'tree',mode:'040000',path,sha:commit}]})),
    {sha:commit,truncated:false,tree:[{type:'blob',mode:'100644',path:'SKILL.md',size:text.length}]},
  ];
  const requests = [];
  t.mock.method(globalThis,'fetch',async url => {
    requests.push(url);
    return payloads.length ? Response.json(payloads.shift()) : new Response(text);
  });
  const {listings:[entry]} = await fetchExternalDirectory('github', base,1,signal);
  assert.equal(requests.length,1);
  const result = await inspectExternalPlugin(entry,signal);
  assert.equal(requests.at(-1),'https://raw.githubusercontent.com/example/demo/' + commit + '/' + path);
  assert.equal(result.level,'portable');
  assert.equal(result.files,1);
  const snapshot = JSON.parse(result.snapshot);
  assert.equal(snapshot.revision,commit);
  assert.equal(snapshot.license,'MIT');
  assert.deepEqual(snapshot.files,[{path:'SKILL.md',text}]);
  assert.equal(snapshot.install,undefined);
  assert.equal(snapshot.verification,undefined);
});

test('desktop exports stay in the native save panel on cancellation and errors', async t => {
  const { saveNativePluginText } = await loadGuiModule(t, '/src/services/runtimeAdapter.ts');
  const original = globalThis.window;
  t.after(() => { if (original === undefined) delete globalThis.window; else globalThis.window = original; });
  const calls = [];
  globalThis.window = { __TAURI__: { core: { invoke: async (cmd, args) => { calls.push([cmd,args]); } } } };
  assert.equal(await saveNativePluginText('SKILL.md','原文'),true);
  assert.deepEqual(calls,[['achbit_save_plugin_text',{filename:'SKILL.md',text:'原文'}]]);
  window.__TAURI__.core.invoke = async () => { throw new Error('Write failed'); };
  await assert.rejects(saveNativePluginText('achbit-plugin-source.txt','{}'), /Write failed/);
  window.__ACHBIT_BROWSER_PREVIEW__ = true;
  assert.equal(await saveNativePluginText('SKILL.md','preview'), false);
});

test('v1 tag filters cross kinds and never become installation metadata', async t => {
  const { decodePluginMarketplace, fetchPluginMarketplace } = await loadGuiModule(t, '/src/services/pluginMarketplace.ts');
  const shared = { id: 'text', name: 'Text', nameZhCN: '文本' };
  const extra = { id: 'theme', name: 'Theme', nameZhCN: '主题' };
  const skill = { ...plugin, tags: [shared] };
  const theme = { ...plugin, id: 'ui', kind: 'ui', tags: [extra, shared] };
  const directory = index(skill, { ...plugin, id: 'older' }, theme);
  assert.deepEqual(decodePluginMarketplace(directory, ['text']), [skill, theme]);
  assert.deepEqual(decodePluginMarketplace(directory, ['text', 'theme']), [theme]);
  assert.deepEqual(decodePluginMarketplace(directory, ['other']), []);
  assert.equal(decodePluginMarketplace(directory).length, 3);
  t.mock.method(globalThis, 'fetch', async () => Response.json(directory));
  assert.deepEqual(await fetchPluginMarketplace(undefined, ['theme']), [theme]);
  for (const tags of [[shared, shared], [{ ...shared, id: '../' }], [{ ...shared, nameZhCN: ' ' }], null]) {
    assert.throws(() => decodePluginMarketplace(index({ ...plugin, tags })));
  }
  assert.throws(() => decodePluginMarketplace(index(skill, { ...theme, tags: [{ ...shared, name: 'Other' }] })));
  assert.throws(() => decodePluginMarketplace(directory, ['text', 'text']));
  assert.throws(() => decodePluginMarketplace(directory, ['']));
  assert.throws(() => decodePluginMarketplace(index(skill, skill), ['unknown']));
});

const reading = { id: 'reading', name: 'Reading', nameZhCN: '阅读' };
const nativeListing = {
  id: 'achbit-pdf', name: 'PDF Reader', kind: 'cli', description: 'Read documents', descriptionZhCN: '阅读文档',
  registrationId: 'native:achbit-pdf', tags: [reading],
  versions: [{ version: '1.2.3', bytes: 45, sha256: 'e'.repeat(64) }],
};
const desktopMarket = {
  target: 'test-host', revision: 'v2:3',
  entries: [{ ...plugin, install: { manifestId: 'example', sha256: 'd'.repeat(64) }, tags: [reading] }],
  native: [nativeListing],
};

test('desktop uses one Host catalog for ordinary details, matching topic labels and eligible native releases', async t => {
  const { fetchDesktopMarketplace } = await loadGuiModule(t, '/src/services/pluginMarketplace.ts');
  const projected = { ...desktopMarket, native: [{ ...nativeListing, downloadUrl: 'ignored', install: 'ignored' }] };
  const request = t.mock.method(globalThis, 'fetch', async (url, init) => {
    assert.equal(new URL(url).pathname, '/api/host/plugins/v2/market/catalog');
    assert.equal(init.method, 'GET');
    assert.equal(init.signal, signal);
    assert.equal(init.cache, 'no-store');
    assert.equal(init.redirect, 'error');
    return Response.json({ ok: true, data: projected });
  });
  assert.deepEqual(await fetchDesktopMarketplace(signal), desktopMarket);
  assert.equal(request.mock.callCount(), 1);
  const legacy = { target: 'test-host', revision: 'v1:opaque', entries: [plugin], native: [] };
  request.mock.mockImplementation(() => Response.json({ ok: true, data: legacy }));
  assert.deepEqual(await fetchDesktopMarketplace(signal), legacy);
});

test('only absent Host catalog routes permit old browsing, never transport, access or signing failures', async t => {
  const { fetchDesktopMarketplace } = await loadGuiModule(t, '/src/services/pluginMarketplace.ts');
  let reply;
  const request = t.mock.method(globalThis, 'fetch', async () => reply);
  reply = new Response(null, { status: 404 });
  assert.equal(await fetchDesktopMarketplace(signal), null);
  reply = Response.json({ ok: false, error: 'host_proxy_route_forbidden' }, { status: 404 });
  assert.equal(await fetchDesktopMarketplace(signal), null);
  for (const status of [200, 401, 404, 405, 500]) {
    reply = Response.json({ ok: false, error: 'plugin_market_failed', message: 'Invalid signature' }, { status });
    await assert.rejects(fetchDesktopMarketplace(signal), /Invalid signature/);
  }
  reply = new Response('unavailable', { status: 404 });
  await assert.rejects(fetchDesktopMarketplace(signal), /404/);
  request.mock.mockImplementation(() => { throw new TypeError('transport error'); });
  await assert.rejects(fetchDesktopMarketplace(signal), /transport error/);
  assert.equal(request.mock.callCount(), 9);
});

test('desktop rejects crossed identities, broken details and conflicting labels across ordinary and native entries', async t => {
  const { fetchDesktopMarketplace } = await loadGuiModule(t, '/src/services/pluginMarketplace.ts');
  let data;
  t.mock.method(globalThis, 'fetch', async () => Response.json({ ok: true, data }));
  for (const change of [
    { target: '' }, { revision: 'v1:opaque' }, { entries: [plugin, plugin] },
    { entries: [{ ...plugin, id: nativeListing.id }] }, { entries: [{ ...plugin, sourceUrl: base }] },
    { entries: [{ ...plugin, tags: [{ ...reading, name: 'Other' }] }] },
    { native: [nativeListing, nativeListing] },
    ...[{ registrationId: 'native:achbit-arxiv' }, { kind: 'ui' }, { versions: null }, { tags: [reading, reading] },
      { versions: [{ ...nativeListing.versions[0], sha256: 'short' }] },
    ].map(changes => ({ native: [{ ...nativeListing, ...changes }] })),
  ]) {
    data = { ...desktopMarket, ...change };
    await assert.rejects(fetchDesktopMarketplace(signal));
  }
});

test('untagged native listings survive upgrades and a cancelled fetch cannot switch to old browsing', async t => {
  const { fetchDesktopMarketplace } = await loadGuiModule(t, '/src/services/pluginMarketplace.ts');
  const { tags, ...untagged } = nativeListing;
  const data = { ...desktopMarket, native: [untagged, { ...untagged, id: 'new', registrationId: 'native:new' }] };
  const fetch = t.mock.method(globalThis, 'fetch', async () => Response.json({ ok: true, data }));
  assert.deepEqual((await fetchDesktopMarketplace(signal)).native, [{ ...untagged, tags: [] }]);
  const owner = new AbortController();
  fetch.mock.mockImplementation(() => {
    owner.abort();
    return new Response(null, { status: 404 });
  });
  await assert.rejects(fetchDesktopMarketplace(owner.signal), { name: 'AbortError' });
  assert.equal(fetch.mock.callCount(), 2);
});
