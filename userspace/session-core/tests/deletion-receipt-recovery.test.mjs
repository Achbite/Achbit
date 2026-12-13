import assert from 'node:assert/strict';
import test from 'node:test';
import { HttpCommandJournal } from '../dist/local-agent/httpPorts.js';
import { SessionDeletionError, SessionService } from '../dist/local-agent/service.js';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import { createSession, messageCommand, readEvents, runtimeSnapshot } from './local-agent-fixtures.mjs';

const root = 'session:root';
const child = 'session:child';

function deletionService(t, journal) {
  const service = new SessionService(journal, {
    async create() { assert.fail('checking a deletion must not reopen execution'); },
  });
  t.after(() => service.dispose());
  return service;
}

for (const failure of ['before-root', 'after-root', 'after-child']) {
  test(`family deletion reconciles a lost reply and clears only deleted history (${failure})`, async t => {
    const journal = new InMemoryCommandJournal();
    const service = deletionService(t, journal);
    journal.historyVersion = async () => 'retained';
    for (const id of [root, child]) {
      await createSession(journal, id);
      await service.snapshot(id);
    }
    journal.prepareFamilyDeletion = async (id, family) => family.includes(child) ? [] : [child];
    const remove = journal.deleteSession.bind(journal);
    const calls = [];
    const original = new Error('root_delete_refused');
    journal.deleteSession = async id => {
      calls.push(id);
      if (id === root && failure === 'before-root') throw original;
      await remove(id);
      if (id === child && failure !== 'after-root' || id === root && failure === 'after-root') {
        throw new Error('delete_reply_lost');
      }
    };
    const result = service.deleteSession(root, { trackCleanup: true });
    if (failure === 'before-root') {
      await assert.rejects(result, error => {
        assert.ok(error instanceof SessionDeletionError);
        assert.equal(error.errors[0], original);
        assert.deepEqual(error.details, { deletedSessionIds: [child], remainingSessionIds: [root] });
        return true;
      });
      assert.equal((await service.snapshot(root)).sessionId, root);
      assert.equal((await readEvents(journal, root)).length, 1);
    } else {
      assert.deepEqual(await result, { deletedSessionIds: [child, root] });
      await assert.rejects(service.snapshot(root), /session_not_found/);
      await assert.rejects(readEvents(journal, root), /session_not_found/);
    }
    assert.deepEqual(calls, [child, root]);
    await assert.rejects(service.snapshot(child), /session_not_found/);
    await assert.rejects(readEvents(journal, child), /session_not_found/);
  });
}

test('an unreadable deletion outcome retains both errors without retrying a mutation', async t => {
  const journal = new InMemoryCommandJournal();
  await createSession(journal, root);
  const service = deletionService(t, journal);
  const original = new Error('delete_transport_failed');
  const readFailure = new Error('journal_unavailable');
  let deletions = 0;
  journal.deleteSession = async () => { deletions++; throw original; };
  journal.readRunLifecycle = async () => { throw readFailure; };
  await assert.rejects(service.deleteSession(root), error => {
    assert.deepEqual(error.errors, [original, readFailure]);
    return true;
  });
  assert.equal(deletions, 1);
  assert.equal((await readEvents(journal, root)).length, 1);
});

for (const removed of [true, false]) {
  test(`permission cache follows a confirmed deletion only (removed=${removed})`, async t => {
    const base = new InMemoryCommandJournal();
    await createSession(base, root);
    const key = 'agent.permissions.workspaceMutation';
    let revision = 4;
    let mode = 'plan';
    const journal = new HttpCommandJournal({
      apiBase: 'http://fixture', serviceToken: 'fixture',
      async fetchImpl(url, init) {
        const path = new URL(url).pathname;
        if (path.endsWith('/check-deletion')) return Response.json({ ok: true, data: true });
        if (init.method === 'DELETE') throw new Error('delete_reply_lost');
        if (path.endsWith('/run-lifecycle')) {
          if (removed) return Response.json({ ok: false, error: 'session_not_found', message: '会话不存在。' });
          return Response.json({ ok: true, data: { sessionId: root, revision, events: [] } });
        }
        if (path.endsWith('/events')) return Response.json({ ok: true, data: {
          value: await readEvents(base, root),
          permissions: { [root]: { revision, settings: { [key]: mode } } },
        } });
        throw new Error(`unexpected_path:${path}`);
      },
    });
    const service = deletionService(t, journal);
    const result = service.deleteSession(root);
    if (removed) assert.deepEqual(await result, { deletedSessionIds: [root] });
    else await assert.rejects(result, /delete_reply_lost/);
    const settings = [];
    const unsubscribe = journal.subscribePermissions(root, item => settings.push(item[key]));
    t.after(unsubscribe);
    assert.deepEqual(settings, removed ? [] : ['plan']);
    if (removed) {
      revision = 1;
      mode = 'allow';
      await readEvents(journal, root);
      assert.deepEqual(settings, ['allow']);
    }
  });
}

test('a delayed family preflight excludes duplicate deletes and submissions but leaves other sessions independent',
  { timeout: 10_000 }, async t => {
    const journal = new InMemoryCommandJournal();
    const service = deletionService(t, journal);
    const others = Array.from({ length: 64 }, (_, index) => `session:other-${index}`);
    await Promise.all([root, ...others].map(id => createSession(journal, id)));
    const entered = Promise.withResolvers();
    const resume = Promise.withResolvers();
    journal.assertSessionsDeletable = async ids => {
      if (ids.includes(root)) {
        entered.resolve();
        await resume.promise;
      }
    };
    const calls = [];
    const remove = journal.deleteSession.bind(journal);
    journal.deleteSession = async id => {
      calls.push(id);
      await remove(id);
      if (id === root) throw new Error('delete_reply_lost');
    };
    const first = service.deleteSession(root);
    await entered.promise;
    try {
      await Promise.all([
        ...Array.from({ length: 32 }, () => assert.rejects(service.deleteSession(root), /session_delete_in_progress/)),
        assert.rejects(service.submit(messageCommand(root, 'command:late', 'Late')), /session_delete_in_progress/),
        ...others.map(async id => assert.deepEqual(await service.deleteSession(id), { deletedSessionIds: [id] })),
      ]);
    } finally {
      resume.resolve();
    }
    assert.deepEqual(await first, { deletedSessionIds: [root] });
    assert.equal(calls.length, 65);
    assert.deepEqual(new Set(calls), new Set([root, ...others]));
  });

for (const view of ['statuses', 'resources', 'snapshot']) {
  test(`late ${view} from a deleted archive cannot revive it for a reused ID`, { timeout: 5_000 }, async t => {
    const journal = new InMemoryCommandJournal();
    const service = deletionService(t, journal);
    const runId = 'run:previous';
    await createSession(journal, root, [{ workspaceId: 'workspace:old', displayName: 'Old workspace' }]);
    await journal.append({ type: 'message.committed', sessionId: root,
      payload: { messageId: 'message:old', role: 'user', content: 'Old' } });
    await journal.append({ type: 'run.started', sessionId: root, runId,
      payload: { inputMessageId: 'message:old', workspaceBindings: [], runtimeSnapshot: runtimeSnapshot(runId) } });

    const captured = Promise.withResolvers();
    const deliver = Promise.withResolvers();
    async function delayOnce(result) {
      captured.resolve();
      await deliver.promise;
      return result;
    }
    let read;
    if (view === 'statuses') {
      const original = journal.readRunLifecycle.bind(journal);
      journal.readRunLifecycle = async (...args) => {
        journal.readRunLifecycle = original;
        return delayOnce(await original(...args));
      };
      read = async () => (await service.statuses([root]))[0].run?.runId ?? null;
    } else if (view === 'resources') {
      const original = journal.readResources.bind(journal);
      journal.readResources = async (...args) => {
        journal.readResources = original;
        return delayOnce(await original(...args));
      };
      read = async () => (await service.resourceSnapshot(root)).workspaceBindings[0]?.workspaceId ?? null;
    } else {
      journal.historyVersion = async () => 'constant';
      const original = journal.read.bind(journal);
      journal.read = async function* (id) {
        journal.read = original;
        yield* await delayOnce(await readEvents(journal, id));
      };
      read = async () => (await service.snapshot(root)).run?.runId ?? null;
    }
    const previous = read();
    await captured.promise;
    await service.deleteSession(root);
    await createSession(journal, root);
    const current = view === 'statuses' ? null : read();
    deliver.resolve();
    assert.equal(await previous, view === 'resources' ? 'workspace:old' : runId);
    assert.equal(await (current ?? read()), null);
    assert.equal(await read(), null);
  });
}
