import test from 'node:test';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import {
  createSession, fakeRunPreparation, providerEvent, emptyKernel, messageCommand, waitUntil,
  forwardingJournal, actorWith, waitForProjection, readEvents,
} from './local-agent-fixtures.mjs';
import { SessionService } from '../dist/index.js';
import assert from 'node:assert/strict';
import { NO_AGENT_CAPS } from './support/agentManagerFixture.mjs';
import { HttpCommandJournal } from '../dist/local-agent/httpPorts.js';
import { LoopFailure } from '../dist/local-agent/loopFailure.js';


test('Session service owns Host activity through background completion', async (t) => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:host-background-activity';
  await createSession(journal, sessionId);
  let finish;
  const held = new Promise((resolve) => { finish = resolve; });
  const preparation = fakeRunPreparation();
  const service = new SessionService(journal, {
    async create() {
      return { composition: {
          provider: { async *stream(request) {
          await held;
          yield providerEvent(request.requestId, 'text.delta', { text: 'Background work completed.' });
          yield providerEvent(request.requestId, 'completed', {});
        } },
          kernel: emptyKernel(), runPreparation: preparation.port,
        async dispose() {},
      } };
    },
  });
  t.after(async () => { finish(); await service.dispose(); });
  assert.deepEqual(await service.activity(), { active: false, keepAwake: false });
  await service.submit(messageCommand(sessionId, 'command:host-background', 'Complete this work.'));
  assert.deepEqual(await service.activity(), { active: true, keepAwake: true });
  await assert.rejects(service.deleteSession(sessionId), { message: `session_delete_active_run:${sessionId}` });
  assert.equal(preparation.released.length, 0, 'deletion leaves the live Provider and its runtime intact');
  finish();
  await waitUntil(async () => !(await service.activity()).active, 'background completion releases Host without a shell snapshot');
  assert.deepEqual(await service.activity(), { active: false, keepAwake: false });
  assert.equal(preparation.released.length, 1);
});

test('deletion remains available while an unloadable actor rolls back cleanly', async () => {
  const baseJournal = new InMemoryCommandJournal();
  const sessionId = 'session:delete-unloadable';
  await baseJournal.createSession({ sessionId, displayTitle: 'Unloadable', workspaceBindings: [], recipe: { runner: { id: 'fixture-unavailable' } } });
  let recoveryStartedResolve;
  let releaseRecoveryResolve;
  const recoveryStarted = new Promise((resolve) => { recoveryStartedResolve = resolve; });
  const releaseRecovery = new Promise((resolve) => { releaseRecoveryResolve = resolve; });
  const journal = baseJournal;
  let disposeCount = 0;
  const preparation = fakeRunPreparation();
  const service = new SessionService(journal, {
    async create() {
      recoveryStartedResolve();
      await releaseRecovery;
      return {
        composition: {
              provider: { async *stream() { throw new Error('unexpected_provider_turn'); } },
                  kernel: emptyKernel(),
          runPreparation: preparation.port,
          async dispose() { disposeCount += 1; },
        },
      };
    },
  });

  const snapshot = service.submit(messageCommand(sessionId, 'command:open-for-delete', 'Start explicitly.'));
  await recoveryStarted;
  const deletion = service.deleteSession(sessionId);
  releaseRecoveryResolve();
  await assert.rejects(snapshot, /agent_loop_unavailable:fixture-unavailable/u);
  await deletion;
  assert.equal(disposeCount, 1);
  await assert.rejects(async () => {
    for await (const _event of baseJournal.read(sessionId)) {
      // The deleted journal must not yield any event.
    }
  }, /session_not_found/u);
  await service.dispose();
});

test('family deletion rejects an unreadable journal and preserves its data', async () => {
  const baseJournal = new InMemoryCommandJournal();
  const sessionId = 'session:delete-unreadable';
  await createSession(baseJournal, sessionId);
  const before = [];
  for await (const event of baseJournal.read(sessionId)) before.push(event);
  const journal = forwardingJournal(baseJournal, async function* () {
    throw new Error('fixture_journal_unreadable');
  });
  const service = new SessionService(journal, {
    async create() { throw new Error('unexpected_composition_create'); },
  });
  try {
    await assert.rejects(service.deleteSession(sessionId), /fixture_journal_unreadable/u);
    const after = [];
    for await (const event of baseJournal.read(sessionId)) after.push(event);
    assert.deepEqual(after, before);
  } finally {
    await service.dispose();
  }
});

for (const started of [false, true]) test(`missing child Journal errors retain their code across HTTP (started=${started})`, async t => {
  const base = new InMemoryCommandJournal(), ownerId = 'session:missing-child-owner', childId = 'session:missing-child';
  await createSession(base, ownerId);
  const original = { code: 'agent_permission_not_grantable', message: 'Child cannot widen parent permissions.' };
  let actor, recorded = false;
  actor = actorWith(base, ownerId, { async *stream(request) {
    if (!recorded) {
      recorded = true;
      await actor.recordAgentEvents([
        { type: 'agent.task.created', sessionId: ownerId, runId: request.runId, callId: 'call:child', payload: {
          taskId: 'task:missing-child', agentSessionId: childId, capabilities: NO_AGENT_CAPS, createsAgent: true,
          displayName: 'Child', text: 'Attempt a child task.', delivery: 'async',
        } },
        ...(started ? [{ type: 'agent.task.started', sessionId: ownerId, runId: request.runId, payload: {
          taskId: 'task:missing-child', childRunId: 'run:missing-child',
        } }] : []),
        { type: 'agent.task.completed', sessionId: ownerId, runId: request.runId, payload: {
          taskId: 'task:missing-child', result: { outcome: 'failed', error: original },
        } },
      ]);
    }
    yield providerEvent(request.requestId, 'text.delta', { text: 'Parent continues after the rejected child task.' });
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel(), fakeRunPreparation().port, 'missing-child');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(ownerId, 'command:missing-child', 'Run.'));
  const before = await waitForProjection(actor, value => value.run?.status === 'completed');
  await actor.dispose();
  let code = 'journal_read_failed';
  const http = new HttpCommandJournal({ apiBase: 'http://fixture', serviceToken: 'fixture', fetchImpl: async url => {
    assert.ok(new URL(url).pathname.includes(encodeURIComponent(childId)));
    return Response.json({ ok: false, error: code, message: 'Session 不存在。' });
  } });
  const journal = forwardingJournal(base, (id, after) => id === childId ? http.read(id, after) : base.read(id, after));
  journal.readAgentLifecycle = id => id === childId ? http.readAgentLifecycle(id) : base.readAgentLifecycle(id);
  const service = new SessionService(journal, { async create() { throw new Error('read_must_not_open_actor'); } });
  t.after(() => service.dispose());
  const expectError = error => error instanceof LoopFailure && error.code === code && error.message === 'Session 不存在。';
  await assert.rejects(service.snapshot(ownerId), expectError, 'Unrelated read errors must not be hidden by their message');
  await assert.rejects(service.deleteSession(ownerId), expectError);
  assert.ok((await readEvents(base, ownerId)).length > 0, 'A failed read must not delete the parent');
  code = 'session_not_found';
  if (started) {
    await assert.rejects(service.snapshot(ownerId), expectError, 'A started child cannot silently disappear');
  } else {
    const after = await service.snapshot(ownerId);
    assert.deepEqual(after.run, before.run);
    assert.deepEqual(after.agentTasks[0].result.error, original, 'The child permission failure must remain recorded');
    assert.deepEqual(after.totalTokenUsage, after.tokenUsage);
    assert.deepEqual(await service.deleteSession(ownerId), { deletedSessionIds: [ownerId] });
  }
});

test('partial family deletion preserves the original error and exact deleted IDs', async (t) => {
  const { SessionDeletionError } = await import('../dist/local-agent/service.js');
  const base = new InMemoryCommandJournal(), ownerId = 'session:partial-owner', childId = 'session:partial-child';
  await createSession(base, ownerId);
  let initialized = false, actor;
  const provider = { async *stream(request) {
    if (!initialized) {
      initialized = true;
      await base.createSession({ sessionId: childId, displayTitle: 'Child', workspaceBindings: [], agentContext: {
        capabilities: NO_AGENT_CAPS, ownerSessionId: ownerId, parentSessionId: ownerId,
        parentRunId: request.runId, parentCallId: 'call:create-child',
      } });
      await actor.recordAgentEvents([
        { type: 'agent.task.created', sessionId: ownerId, runId: request.runId, callId: 'call:create-child', payload: {
          taskId: 'task:partial-child', agentSessionId: childId, capabilities: NO_AGENT_CAPS, createsAgent: true,
          displayName: 'Child', text: 'A recorded task.', delivery: 'async',
        } },
        { type: 'agent.task.completed', sessionId: ownerId, runId: request.runId, payload: {
          taskId: 'task:partial-child', result: { outcome: 'failed', error: { code: 'fixture_start_failed', message: 'Start failed.' } },
        } },
      ]);
    }
    yield providerEvent(request.requestId, 'text.delta', { text: 'Task failure recorded.' });
    yield providerEvent(request.requestId, 'completed', {});
  } };
  actor = actorWith(base, ownerId, provider, emptyKernel(), fakeRunPreparation().port, 'partial-delete');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(ownerId, 'command:partial-owner', 'Run the task.'));
  await waitForProjection(actor, value => value.run?.status === 'completed');
  await actor.dispose();
  const original = new Error('fixture_owner_delete_failed');
  const journal = forwardingJournal(base, (...args) => base.read(...args));
  journal.deleteSession = async id => { if (id === ownerId) throw original; await base.deleteSession(id); };
  const service = new SessionService(journal, { async create() { throw new Error('unexpected_composition_create'); } });
  try {
    await assert.rejects(service.deleteSession(ownerId), error => {
      assert.ok(error instanceof SessionDeletionError);
      assert.equal(error.errors[0], original);
      assert.deepEqual(error.details, { deletedSessionIds: [childId], remainingSessionIds: [ownerId] });
      return true;
    });
    await assert.rejects(readEvents(base, childId), /session_not_found/);
    assert.ok((await readEvents(base, ownerId)).length > 0);
  } finally { await service.dispose(); }
});

test('tracked family deletion reads relationships and rechecks running work without loading message bodies', async t => {
  const journal = new InMemoryCommandJournal();
  const root = 'session:delete-large';
  const sibling = 'session:delete-collaboration';
  for (const id of [root, sibling]) await createSession(journal, id);
  const reads = [];
  const lifecycle = journal.readRunLifecycle.bind(journal);
  journal.readRunLifecycle = async (id, after) => {
    reads.push(id);
    return lifecycle(id, after);
  };
  journal.read = async function* () { assert.fail('full history read during deletion'); };
  const checks = [];
  journal.prepareFamilyDeletion = async (id, ids) => {
    assert.equal(id, root);
    checks.push([...ids]);
    return ids.includes(sibling) ? [] : [sibling];
  };
  const service = new SessionService(journal, { async create() { assert.fail('opened an actor'); } }, {});
  t.after(() => service.dispose());
  assert.deepEqual(await service.deleteSession(root, { trackCleanup: true }), { deletedSessionIds: [sibling, root] });
  assert.deepEqual(checks, [[root], [sibling, root]]);
  assert.deepEqual(reads, [root, sibling, root]);
});

test('a failed relationship read prevents a tracked deletion from being accepted', async t => {
  const journal = new InMemoryCommandJournal();
  const id = 'session:delete-corrupt';
  await createSession(journal, id);
  const service = new SessionService(journal, {});
  t.after(() => service.dispose());
  journal.readAgentLifecycle = async () => { throw new Error('session_event_sequence_gap'); };
  journal.prepareFamilyDeletion = async () => { assert.fail('unexpected acceptance'); };
  await assert.rejects(service.deleteSession(id, { trackCleanup: true }), /session_event_sequence_gap/);
  assert.equal((await readEvents(journal, id)).length, 1);
});
