import assert from 'node:assert/strict';
import test from 'node:test';
import { installGuiFetch, loadGuiModules, okFixture } from './gui-projection-contract.mjs';

const starting = () => Response.json({
  ok: false, error: 'host_runtime_starting', message: 'Host execution services are still starting.',
}, { status: 503 });

async function openStorage(t, respond) {
  const [storage, history] = await loadGuiModules(t, [
    '/src/services/storageManagement.ts', '/src/services/conversationHistory.ts',
  ]);
  installGuiFetch(t, (url, init) => respond(url.pathname.split('/').at(-1), init.body && JSON.parse(init.body)));
  return { storage, history };
}

test('a starting Host can recover individual storage reads without losing the requested page', async t => {
  const calls = [];
  const { storage, history } = await openStorage(t, (path, body) => {
    calls.push([path, body]);
    if (calls.filter(([name]) => name === path).length === 1 && path !== 'history') return starting();
    return okFixture({ path, after: body?.after });
  });
  const { signal } = new AbortController();
  const reads = await Promise.all([
    storage.storageCounts(signal),
    history.historySettings({ action: 'settings' }, signal),
    history.taskNotes({ action: 'status' }, signal),
    storage.storageSessions({ filter: 'all', query: 'draft', sort: 'recent' }, [20, 'id'], signal),
  ]);
  assert.deepEqual(reads.map(r => r.path), ['overview', 'history', 'task-notes', 'sessions']);
  assert.deepEqual(reads.at(-1).after, [20, 'id']);
  assert.equal(calls.length, 7);
  assert.equal(calls.filter(([name]) => name === 'history').length, 1);
});

test('leaving storage cancels startup retries while a genuine read failure remains visible', async t => {
  let calls = 0;
  const { storage, history } = await openStorage(t, () => ++calls === 1 ? starting()
    : Response.json({ ok: false, error: 'storage_unreadable', message: 'original detail' }, { status: 503 }));
  const controller = new AbortController();
  const counts = storage.storageCounts(controller.signal);
  setTimeout(() => controller.abort(), 10);
  await assert.rejects(counts, { name: 'AbortError' });
  await assert.rejects(history.taskNotes({ action: 'status' }, new AbortController().signal),
    { code: 'storage_unreadable', message: 'storage_unreadable:original detail' });
  assert.equal(calls, 2);
});

test('a startup reply never replays a mutation, including a POST that looks like a settings read', async t => {
  const calls = [];
  const { storage, history } = await openStorage(t, (path, body) => {
    calls.push(body.action || path);
    return starting();
  });
  const signal = new AbortController().signal;
  const outcomes = await Promise.allSettled([
    history.historySettings({ action: 'rebuild' }, signal),
    history.historySettings({ action: 'configure', enabled: false }, signal),
    history.taskNotes({ action: 'forget', sessionId: 'chat', runId: 'run' }, signal),
    history.taskNotes({ action: 'configure', enabled: false }, signal),
    storage.changeArchive('chat', true), storage.clearPackageCache('preview'),
  ]);
  assert.deepEqual(calls, ['rebuild', 'configure', 'forget', 'configure', 'archive', 'clear-cache']);
  assert.ok(outcomes.every(item => item.status === 'rejected' && item.reason.code === 'host_runtime_starting'));
});

test('a Host that never finishes startup returns its original diagnostic and stops polling', async t => {
  let calls = 0;
  const { storage } = await openStorage(t, () => { calls++; return starting(); });
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const done = assert.rejects(storage.storageCounts(new AbortController().signal),
    { code: 'host_runtime_starting', message: 'host_runtime_starting:Host execution services are still starting.' });
  for (let tick = 0; tick < 40; tick++) {
    await new Promise(resolve => setImmediate(resolve));
    t.mock.timers.tick(2000);
  }
  await done;
  assert.ok(calls > 1 && calls < 40);
});
