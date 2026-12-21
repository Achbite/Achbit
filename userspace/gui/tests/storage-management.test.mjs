import assert from 'node:assert/strict';
import test from 'node:test';
import { loadGuiModules } from './gui-projection-contract.mjs';

async function fixture(t, respond) {
  const [storage, api] = await loadGuiModules(t, ['/src/services/storageManagement.ts', '/src/services/localAgentApi.ts']);
  const calls = [];
  const original = globalThis.fetch;
  t.after(() => { globalThis.fetch = original; });
  globalThis.fetch = async (url, init) => {
    const target = new URL(url);
    calls.push({ target, method: init.method, body: init.body && JSON.parse(init.body), signal: init.signal });
    if (respond) return respond();
    return Response.json({ ok: true, data: init.method === 'DELETE' ? { projects: [], sessions: [] }
      : { items: [], next: null, total: 26, privateBytes: 3072 } });
  };
  return { storage, api, calls };
}

test('storage requests put sort and inactive duration on every page, scoped to the selected filter', async t => {
  const { storage, calls } = await fixture(t);
  for (const sort of ['recent', 'oldest', 'largest', 'smallest']) {
    const options = { filter: 'inactive', sort, query: '中文 / project', inactiveDays: 90 };
    const { signal } = new AbortController();
    const page = await storage.storageSessions(options, null, signal);
    assert.equal(page.total, 26);
    assert.equal(page.privateBytes, 3072);
    const first = calls.at(-1);
    assert.equal(first.target.pathname, '/api/conversation/storage/sessions');
    assert.equal(first.method, 'POST');
    assert.equal(first.signal, signal);
    assert.deepEqual(first.body, options);
    const cursor = [0, 'session:0'];
    await storage.storageSessions(options, cursor, signal);
    assert.deepEqual(calls.at(-1).body, { ...options, after: cursor });
    await storage.storageSessions({ ...options, filter: 'archived' }, null, signal);
    assert.deepEqual(calls.at(-1).body, { filter: 'archived', sort, query: options.query });
  }
});

test('inactive cleanup pins the reviewed family, reports each change and never retries an unguarded deletion', async t => {
  const { storage, api, calls } = await fixture(t);
  const rows = [
    { id: 'session:child', branch: true, inactivePreview: 'branch:7' },
    { id: 'session:main', branches: 1, inactivePreview: 'a+b=/? #', archived: true },
    { id: 'session:changed', branches: 0, inactivePreview: 'outdated' },
    { id: 'session:missing' }, { id: 'session:empty', inactivePreview: ' ' },
    { id: 'session:active', active: true, inactivePreview: 'running' },
    { id: 'session:pending', pending: true, inactivePreview: 'pending' },
  ];
  const progress = [], order = [];
  const result = await storage.removeInactiveChats(rows, async (id, source, check) => {
    order.push([id, source, check]);
    if (id === 'session:changed') throw Error('storage_inactive_preview_changed');
    await api.deleteConversationSession(id, undefined, check);
  }, n => progress.push(n));
  assert.deepEqual(order, [
    ['session:main', 'archived', 'a+b=/? #'], ['session:changed', undefined, 'outdated'], ['session:child', undefined, 'branch:7'],
  ]);
  assert.deepEqual(progress, [1, 2, 3, 4, 5, 6, 7]);
  assert.deepEqual(result.filter(r => !r.failed).map(r => r.row.id), ['session:main', 'session:child']);
  assert.equal(result.filter(r => r.failed && r.error.message === 'storage_inactive_preview_changed').length, 5);
  assert.deepEqual(calls.map(c => [c.method, c.target.pathname, c.target.searchParams.get('inactivePreview')]), [
    ['DELETE', '/api/conversation/storage/sessions/session%3Amain/inactive', 'a+b=/? #'],
    ['DELETE', '/api/conversation/storage/sessions/session%3Achild/inactive', 'branch:7'],
  ]);
  await api.deleteConversationSession('session:ordinary');
  assert.equal(calls.at(-1).method, 'DELETE');
  assert.equal(calls.at(-1).target.pathname, '/api/conversation/sessions/session%3Aordinary');
  assert.equal(calls.at(-1).target.search, '');
  await storage.clearPackageCache('cache-preview');
  assert.equal(calls.at(-1).target.pathname, '/api/conversation/storage/clear-cache');
  assert.deepEqual(calls.at(-1).body, { preview: 'cache-preview' });
});

test('inactive deletion never falls back to ordinary deletion when the Host is old, refuses or disconnects', async t => {
  const failures = [
    [() => new Response('Not found', { status: 404 }), /conversation_response_invalid:HTTP 404/],
    [() => Response.json({ ok: false, error: 'unsupported' }, { status: 405 }), /unsupported/],
    [() => Response.json({ ok: false, error: 'storage_inactive_preview_changed' }), /storage_inactive_preview_changed/],
    [() => { throw new Error('disconnected'); }, /disconnected/],
  ];
  let respond;
  const { storage, api, calls } = await fixture(t, () => respond());
  const row = { id: 'session:a/b', inactivePreview: 'test/+?=' };
  for (const [reject, expected] of failures) {
    respond = reject;
    const before = calls.length;
    const [result] = await storage.removeInactiveChats([row],
      (id, _source, check) => api.deleteConversationSession(id, undefined, check), () => {});
    assert.equal(result.failed, true);
    assert.match(result.error.message, expected);
    assert.deepEqual(calls.slice(before).map(c => [c.method, c.target.pathname, c.target.searchParams.get('inactivePreview')]), [
      ['DELETE', '/api/conversation/storage/sessions/session%3Aa%2Fb/inactive', row.inactivePreview],
    ]);
  }
});

test('opening management only requests counts and a lightweight list, concurrent explicit scans share a scan', async t => {
  const { storage, calls } = await fixture(t);
  const { signal } = new AbortController();
  await storage.storageCounts(signal);
  await storage.storageSessions({ filter: 'all', sort: 'recent', query: '', inactiveDays: 30 }, null, signal, true);
  assert.equal(calls[0].target.search, '?light=true');
  assert.deepEqual(calls[1].body, { filter: 'all', query: '', sort: 'recent', light: true });
  const scan = storage.storageOverview();
  assert.equal(storage.storageOverview(), scan);
  await scan;
  assert.equal(calls.length, 3);
  assert.equal(calls[2].target.pathname, '/api/conversation/storage/overview');
  assert.equal(calls[2].target.search, '');
  await storage.storageOverview();
  assert.equal(calls.length, 4);
});

test('inactive cleanup orders selected ancestors by lineage without renewing a changed preview', async t => {
  const { storage } = await fixture(t);
  const rows = [4, 2, 1].map(depth => ({
    id: 'branch:' + depth, branch: true, branchDepth: depth, branches: 1,
    inactivePreview: 'original:' + depth, archived: depth === 1,
  }));
  const attempted = [];
  const outcomes = await storage.removeInactiveChats(rows, async (id, source, preview) => {
    attempted.push([id, source, preview]);
    if (id === 'branch:2') throw new Error('storage_inactive_preview_changed');
  }, () => {});
  assert.deepEqual(attempted, [
    ['branch:1', 'archived', 'original:1'],
    ['branch:2', undefined, 'original:2'],
    ['branch:4', undefined, 'original:4'],
  ]);
  assert.deepEqual(outcomes.map(result => result.failed ? result.error.message : result.row.id),
    ['branch:1', 'storage_inactive_preview_changed', 'branch:4']);
  assert.deepEqual(rows.map(row => row.branchDepth), [4, 2, 1]);
});

test('a source lookup only offers restoration for the exact archived chat and never changes it', async t => {
  const target = 'session:archived';
  let items = [{ id: target, title: 'Archived original', archived: true }];
  const { storage, calls } = await fixture(t, () => Response.json({ ok: true, data: { items, next: null } }));
  assert.deepEqual(await storage.findArchivedSession(target), items[0]);
  items = [{ id: 'session:unrelated', archived: true }];
  assert.equal(await storage.findArchivedSession(target), undefined);
  items = [{ id: target, archived: true, pending: true }];
  assert.equal(await storage.findArchivedSession(target), undefined);
  items = [{ id: target, archived: false }];
  assert.equal(await storage.findArchivedSession(target), undefined);
  assert.equal(calls.length, 4);
  for (const { target: url, body } of calls) {
    assert.equal(url.pathname, '/api/conversation/storage/sessions');
    assert.deepEqual(body, { filter: 'archived', light: true, sort: 'recent', query: '', sessionId: target });
  }
});

test('a mismatched archive receipt cannot navigate to a different chat', async t => {
  const { storage, calls } = await fixture(t, () => Response.json({ ok: true,
    data: { sessionId: 'session:unrelated', archived: false } }));
  await assert.rejects(storage.changeArchive('session:original', false), /storage_archive_response_invalid/);
  assert.deepEqual(calls.map(call => call.body), [{ sessionId: 'session:original', archived: false }]);
});

test('only an old Host rejecting the exact archive filter falls back to paged light reads', async t => {
  const id = 'session:archived';
  const archived = { id, title: 'Legacy chat', archived: true };
  const responses = [
    new Response('unknown field sessionId', { status: 422 }),
    Response.json({ ok: true, data: { items: [{ id: 'different', archived: true }], next: [1, 'different'] } }),
    Response.json({ ok: true, data: { items: [archived], next: null } }),
    new Response('service unavailable', { status: 503 }),
  ];
  const { storage, calls } = await fixture(t, () => responses.shift());
  assert.deepEqual(await storage.findArchivedSession(id), archived);
  await assert.rejects(storage.findArchivedSession(id), { status: 503 });
  assert.deepEqual(calls.map(({ body }) => [body.sessionId, body.after, body.light]), [
    [id, undefined, true], [undefined, undefined, true], [undefined, [1, 'different'], true], [id, undefined, true],
  ]);
});

test('cache cleanup distinguishes unconfirmed release from a live task and retains unknown failures', async t => {
  const [{ failure }] = await loadGuiModules(t, ['/src/components/settings-center/sections/storage/storageFormat.ts']);
  const unconfirmed = new Error('storage_cache_cleanup_unconfirmed');
  assert.match(failure(unconfirmed, true), /尚未确认旧任务已释放资源/);
  assert.match(failure(unconfirmed, false), /resource release is confirmed/);
  assert.match(failure('storage_cache_in_use', false), /running tasks/);
  assert.equal(failure(new Error('EIO reading cache'), true), 'EIO reading cache');
});

test('maintenance only submits selected server previews, never paths or archive titles', async t => {
  const { storage, calls } = await fixture(t);
  await storage.inspectArchives();
  await storage.compressArchives({ sessionId: 'session:one', preview: 'signed-set', title: 'private', path: 'ignored' });
  await storage.reclaimDatabase('tools', 'reviewed-pages');
  assert.deepEqual(calls.map(c => c.body), [
    { action: 'inspectArchives' }, { action: 'compress', sessionId: 'session:one', preview: 'signed-set' },
    { action: 'reclaim', database: 'tools', preview: 'reviewed-pages' },
  ]);
  assert.ok(calls.every(c => c.method === 'POST' && c.target.pathname === '/api/conversation/storage/maintenance'));
});
