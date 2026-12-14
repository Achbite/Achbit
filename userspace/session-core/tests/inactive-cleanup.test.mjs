import test from 'node:test';
import assert from 'node:assert/strict';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import { SessionService } from '../dist/local-agent/service.js';
import { HttpCommandJournal } from '../dist/local-agent/httpPorts.js';
import { createSession, readEvents } from './local-agent-fixtures.mjs';

// TCR: .task-artifacts/T-077-Storage_Management-20261213/backend-TCR.md
const root = 'session:old';
const inactivePreview = '30.sha256:' + 'a'.repeat(64);

test('inactive cleanup requires a durable family check and never drops a changed preflight', async t => {
  const journal = new InMemoryCommandJournal();
  await createSession(journal, root);
  const service = new SessionService(journal, { async create() { assert.fail('No Actor should be opened.'); } });
  t.after(() => service.dispose());
  const calls = [];
  journal.prepareFamilyDeletion = async (id, ids, preview) => {
    calls.push([id, [...ids], preview]);
    throw new Error('storage_inactive_preview_changed');
  };
  for (const options of [{ inactivePreview }, { trackCleanup: true, inactivePreview: '' },
    { trackCleanup: true, unstartedOnly: true, inactivePreview }]) {
    await assert.rejects(service.deleteSession(root, options), /session_delete_options_invalid/);
  }
  await assert.rejects(service.deleteSession(root, { trackCleanup: true, inactivePreview }), /storage_inactive_preview_changed/);
  assert.deepEqual(calls, [[root, [root], inactivePreview]]);
  assert.ok((await readEvents(journal, root)).length);
});

test('the private journal forwards the exact preview only for a reviewed family', async () => {
  const calls = [];
  const journal = new HttpCommandJournal({ apiBase: 'http://fixture', serviceToken: 'private', fetchImpl: async (url, init) => {
    assert.equal(new URL(url).pathname, '/api/local-agent/journal/check-deletion');
    assert.equal(init.headers['x-achbit-session-service-token'], 'private');
    calls.push(JSON.parse(init.body));
    return Response.json({ ok: true, data: [] });
  } });
  await journal.prepareFamilyDeletion(root, [root], inactivePreview);
  await journal.prepareFamilyDeletion(root, [root]);
  assert.deepEqual(calls, [
    { rootSessionId: root, sessionIds: [root], inactivePreview },
    { rootSessionId: root, sessionIds: [root] },
  ]);
});
