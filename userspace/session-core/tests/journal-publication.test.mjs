import test from 'node:test';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import {
  createSession, workspaceBinding, actorWith, emptyKernel, fakeRunPreparation, readEvents,
  providerEvent, messageCommand, waitForProjection,
} from './local-agent-fixtures.mjs';
import assert from 'node:assert/strict';
import { loopSnapshot, SessionActor } from '../dist/index.js';
import { HttpCommandJournal } from '../dist/local-agent/httpPorts.js';
import { responseFrames } from '../dist/responseFrames.js';


test('snapshot consumes the write publication without journal reads and matches full replay', async (t) => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:incremental';
  await createSession(journal, sessionId, [workspaceBinding]);
  const reads = [];
  const read = journal.read.bind(journal);
  journal.read = async function* (id, after = 0) { reads.push(after); yield* read(id, after); };
  const actor = actorWith(journal, sessionId, { async *stream() {} }, emptyKernel(), fakeRunPreparation().port, 'incremental');
  t.after(() => actor.dispose());
  const first = await actor.snapshot();
  const second = await actor.snapshot();
  assert.deepEqual(second, first);
  assert.deepEqual(reads, [0]);
  await actor.recordAgentEvents([{ type: 'session.model-settings.updated', sessionId,
    payload: { commandId: 'command:settings', settings: { profileId: 'profile:new', reasoningEffortOverride: null } } }]);
  assert.deepEqual(reads, [0]);
  const updated = await actor.snapshot();
  const { projectSession } = await import('../dist/local-agent/reducer.js');
  assert.deepEqual(updated, projectSession(loopSnapshot(sessionId, await readEvents(journal, sessionId)).state, null));
  assert.equal(updated.modelSettings.profileId, 'profile:new');
});

test('a delayed or unacknowledged journal write publishes a streamed answer without a projection gap', async t => {
  for (const lostAck of [false, true]) {
    await t.test(lostAck ? 'committed but acknowledgement lost' : 'durable acknowledgement', async () => {
      const journal = new InMemoryCommandJournal();
      const sessionId = 'session:stream-publication';
      await createSession(journal, sessionId);
      const writing = Promise.withResolvers();
      const finish = Promise.withResolvers();
      const appendBatch = journal.appendBatch.bind(journal);
      journal.appendBatch = async events => {
        if (!events.some(event => event.type === 'message.committed' && event.payload.role === 'assistant')) return appendBatch(events);
        writing.resolve();
        await finish.promise;
        const committed = await appendBatch(events);
        if (lostAck) throw new Error('acknowledgement_lost');
        return committed;
      };
      const answer = 'A streamed answer.';
      const provider = { async *stream(request) {
        yield providerEvent(request.requestId, 'text.delta', { text: answer });
        yield providerEvent(request.requestId, 'completed', {});
      } };
      const actor = actorWith(journal, sessionId, provider, emptyKernel(), fakeRunPreparation().port, 'stream-publish');
      try {
        await actor.submit(messageCommand(sessionId, 'command:start', 'A question.'));
        await writing.promise;
        const pending = await actor.snapshot();
        assert.equal(pending.assistantDraft?.blocks.at(-1)?.content, answer);
        assert.equal(pending.messages.some(message => message.role === 'assistant'), false);
        finish.resolve();
        const published = await waitForProjection(actor, value => value.messages.some(message => message.role === 'assistant'));
        assert.equal(published.assistantDraft, null);
        assert.deepEqual(published.messages.filter(message => message.role === 'assistant').map(message => message.content), [answer]);
      } finally {
        finish.resolve();
        await actor.dispose();
      }
    });
  }
});

test('Actor recovers a lost write acknowledgement once and publishes before subsequent reads', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:lost-ack';
  await createSession(journal, sessionId);
  const read = journal.read.bind(journal), reads = [];
  journal.read = async function* (id, after = 0) { reads.push(after); yield* read(id, after); };
  const actor = actorWith(journal, sessionId, { async *stream() {} }, emptyKernel(), fakeRunPreparation().port, 'lost-ack');
  t.after(() => actor.dispose());
  await actor.snapshot();
  const append = journal.append.bind(journal);
  journal.append = async event => { await append(event); throw Error('lost_ack_after_commit'); };
  await assert.rejects(actor.recordAgentEvents([{ type: 'session.model-settings.updated', sessionId,
    payload: { commandId: 'command:committed', settings: { profileId: 'profile:committed', reasoningEffortOverride: null } } }]), /lost_ack_after_commit/);
  assert.equal((await actor.snapshot()).modelSettings.profileId, 'profile:committed');
  await actor.snapshot();
  assert.deepEqual(reads, [0, 0]);
  const before = await actor.snapshot();
  journal.append = async () => { throw Error('write_not_committed'); };
  await assert.rejects(actor.recordAgentEvents([{ type: 'session.model-settings.updated', sessionId,
    payload: { commandId: 'command:failed', settings: { profileId: 'profile:failed', reasoningEffortOverride: null } } }]), /write_not_committed/);
  assert.deepEqual(await actor.snapshot(), before);
  assert.deepEqual(reads, [0, 0, 0]);
});

test('HTTP journal publishes inherited policy before acknowledging writes and orders delayed delivery', async () => {
  const requests = [], seen = [];
  const journal = new HttpCommandJournal({ apiBase: 'http://fixture', serviceToken: 'fixture',
    fetchImpl: () => new Promise(resolve => requests.push(resolve)) });
  const unsubscribe = journal.subscribePermissions('child', settings => seen.push(settings['agent.permissions.workspaceMutation']));
  const older = journal.append({ type: 'session.permissions.updated', sessionId: 'parent', payload: { commandId: 'older', patches: {} } });
  const newer = journal.append({ type: 'session.permissions.updated', sessionId: 'parent', payload: { commandId: 'newer', patches: {} } });
  const response = (revision, mode) => new Response(JSON.stringify({ ok: true, data: { value: {}, permissions: {
    child: { revision, settings: { 'agent.permissions.workspaceMutation': mode } },
  } } }));
  requests[1](response(2, 'plan'));
  await newer;
  assert.deepEqual(seen, ['plan']);
  requests[0](response(1, 'allow'));
  await older;
  assert.deepEqual(seen, ['plan']);
  const restored = [];
  const dispose = journal.subscribePermissions('child', settings => restored.push(settings['agent.permissions.workspaceMutation']));
  assert.deepEqual(restored, ['plan']);
  unsubscribe(); dispose();
});

test('inherited permission publications wake a Loop even when the journal revision is unchanged', { timeout: 3000 }, async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:permission-wake';
  await createSession(journal, sessionId);
  let publish;
  journal.subscribePermissions = (_id, listener) => { publish = listener; return () => {}; };
  const completed = [];
  const actor = new SessionActor(sessionId, journal, {
    provider: { async *stream() { throw Error('unexpected_provider'); } }, kernel: emptyKernel(),
    runPreparation: fakeRunPreparation().port, async dispose() {},
    runner: { async run(_initial, command, deps, signal) {
      publish({ 'agent.permissions.workspaceMutation': 'allow' });
      const before = await deps.readSnapshot();
      publish({ 'agent.permissions.workspaceMutation': 'plan' });
      // Delivery happened before subscribing; the publication identity closes the gap.
      await deps.waitForChange(before.state.revision, signal, before.state.publishedPermissions);
      const after = await deps.readSnapshot();
      assert.equal(after.state.revision, before.state.revision);
      assert.equal(after.state.publishedPermissions['agent.permissions.workspaceMutation'], 'plan');
      const waiting = deps.waitForChange(after.state.revision, signal, after.state.publishedPermissions);
      publish({ 'agent.permissions.workspaceMutation': 'allow' });
      await waiting;
      completed.push(true);
      await deps.commit({ type: 'run.finishing', sessionId, runId: command.runId, payload: { outcome: 'cancelled' } });
      return { status: 'finishing', runId: command.runId, settlement: { outcome: 'cancelled' } };
    } },
  });
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:permission-wake', 'Observe policy changes.'));
  const result = await waitForProjection(actor, value => ['cancelled', 'failed'].includes(value.run?.status));
  assert.equal(result.run.status, 'cancelled', JSON.stringify(result.terminalError));
  assert.deepEqual(completed, [true]);
});

test('transport: oversized Unicode replies preserve content within bounded frames', () => {
  const value = { protocolVersion: 'achbit.local-agent.v1', requestId: 'large', ok: true,
    data: { text: '中文🙂\n\"\\'.repeat(180_000) } };
  const frames = [...responseFrames(value)];
  assert.ok(frames.length > 1);
  const chunks = frames.map((frame, index) => {
    assert.ok(Buffer.byteLength(frame) <= 1024 * 1024);
    const chunk = JSON.parse(frame);
    assert.equal(chunk.index, index);
    assert.equal(chunk.final, index === frames.length - 1);
    return chunk.text;
  });
  assert.deepEqual(JSON.parse(chunks.join('')), value);
  assert.deepEqual([...responseFrames({ ok: true })], ['{"ok":true}']);
});
