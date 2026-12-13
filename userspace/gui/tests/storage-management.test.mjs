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
