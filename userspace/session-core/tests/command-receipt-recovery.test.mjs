import assert from 'node:assert/strict';
import test from 'node:test';
import { SessionService } from '../dist/local-agent/service.js';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import {
  actorWith, assertEventOrder, createSession, emptyKernel, fakeRunPreparation, messageCommand,
  providerEvent, readEvents, runtimeSnapshot, singleEvent, waitForAbort, waitForProjection,
} from './local-agent-fixtures.mjs';

function cancelCommand(sessionId, runId) {
  return { schemaVersion: 'achbit.command.v3', type: 'run.cancel', sessionId, runId, commandId: 'command:stop' };
}

function interruptOnce(journal, targetId, phase) {
  const fault = new Error(`interrupted_${phase}_commit`);
  const commit = journal.commitCommand.bind(journal);
  journal.commitCommand = async (command, events, reply) => {
    if (command.commandId !== targetId) return commit(command, events, reply);
    journal.commitCommand = commit;
    if (phase === 'after') await commit(command, events, reply);
    throw fault;
  };
  return fault;
}

async function interruptedRun(action, phase, index) {
  const journal = new InMemoryCommandJournal();
  const sessionId = `session:${action}-${phase}-${index}`;
  await createSession(journal, sessionId);
  const runtime = fakeRunPreparation();
  const entered = Promise.withResolvers();
  const requests = [];
  const actor = actorWith(journal, sessionId, {
    async *stream(request, signal) {
      requests.push(request.runId);
      if (action === 'cancel' && requests.length === 1) {
        entered.resolve(signal);
        await waitForAbort(signal);
        return;
      }
      yield providerEvent(request.requestId, 'text.delta', { text: 'Done' });
      yield providerEvent(request.requestId, 'completed', {});
    },
  }, emptyKernel(), runtime.port, `receipt-${index}`);

  try {
    let command = messageCommand(sessionId, 'command:start', 'First');
    let providerSignal;
    if (action === 'cancel') {
      await actor.submit(command);
      providerSignal = await entered.promise;
      command = cancelCommand(sessionId, requests[0]);
    }
    const fault = interruptOnce(journal, command.commandId, phase);
    if (phase === 'before') {
      await assert.rejects(actor.submit(command), error => error === fault);
      if (providerSignal) assert.equal(providerSignal.aborted, false);
      else {
        assert.deepEqual(requests, []);
        assert.equal(runtime.released[0].runId, runtime.prepared[0].runId);
      }
    }
    const [first, ...duplicates] = await Promise.all(Array.from({ length: 17 }, () => actor.submit(command)));
    assert.equal(first.status, 'accepted');
    for (const reply of duplicates) assert.deepEqual(reply, { ...first, status: 'replayed' });
    const conflict = { ...command, ...(providerSignal ? { runId: 'run:other' } : { text: 'Different' }) };
    assert.equal((await actor.submit(conflict)).error.code, 'command_id_conflict');
    if (providerSignal) assert.equal(providerSignal.aborted, true);

    const terminal = action === 'cancel' ? 'cancelled' : 'completed';
    await waitForProjection(actor, view => view.run?.status === terminal);
    const events = await readEvents(journal, sessionId);
    const start = singleEvent(events, 'run.started');
    const release = singleEvent(events, 'run.runtime.released');
    const settlement = singleEvent(events, 'run.settled');
    assertEventOrder(start, release, settlement);
    assert.deepEqual(requests, [start.runId]);
    assert.equal(settlement.payload.outcome, terminal);
    assert.deepEqual(runtime.released.filter(item => item.runId === start.runId), [{
      sessionId, runId: start.runId, kernelCatalogSnapshotRef: start.payload.runtimeSnapshot.kernelCatalogSnapshotRef,
    }]);
    const next = await actor.submit(messageCommand(sessionId, 'command:next', 'Second'));
    assert.equal(next.status, 'accepted');
    await waitForProjection(actor, view => view.run?.status === 'completed' && view.run.runId !== start.runId);
    assert.equal(requests.length, 2);
    assert.deepEqual(runtime.released.map(item => item.runId), runtime.prepared.map(item => item.runId));
  } finally {
    await actor.dispose();
  }
}

for (const action of ['start', 'cancel']) {
  for (const phase of ['before', 'after']) {
    test(`${action} interrupted ${phase} commit makes progress exactly once under concurrent retries`,
      { timeout: 15_000 }, async () => {
        await Promise.all(Array.from({ length: 12 }, (_, index) => interruptedRun(action, phase, index)));
      });
  }
}

for (const mismatch of ['command', 'revision', 'reply', 'run', 'owner']) {
  test(`a different ${mismatch} cannot acknowledge this prepared run`, async t => {
    const journal = new InMemoryCommandJournal();
    const sessionId = 'session:wrong-receipt';
    await createSession(journal, sessionId);
    const runtime = fakeRunPreparation();
    let providerCalls = 0;
    const actor = actorWith(journal, sessionId, {
      async *stream() { providerCalls++; },
    }, emptyKernel(), runtime.port, 'wrong-receipt');
    t.after(() => actor.dispose());
    const original = new Error('request_interrupted');
    const commit = journal.commitCommand.bind(journal);
    journal.commitCommand = async (command, events, reply) => {
      const other = structuredClone(events);
      const start = other.find(event => event.type === 'run.started');
      if (mismatch === 'run') {
        for (const event of other) if (event.runId) event.runId = 'run:other';
      }
      if (mismatch === 'owner') start.payload.runtimeSnapshot.kernelCatalogSnapshotRef = 'kernel-catalog:other';
      await commit(command, other, reply);
      throw original;
    };
    const read = journal.readCommand.bind(journal);
    journal.readCommand = async (...args) => {
      const stored = await read(...args);
      if (stored && mismatch === 'command') stored.command.text = 'Other text';
      if (stored && mismatch === 'revision') stored.reply.revision--;
      if (stored && mismatch === 'reply') stored.reply.sessionId = 'session:unrelated';
      return stored;
    };
    await assert.rejects(actor.submit(messageCommand(sessionId, 'command:start', 'First')), error => error === original);
    assert.equal(providerCalls, 0);
    assert.deepEqual(runtime.released.map(item => item.kernelCatalogSnapshotRef),
      [runtime.snapshots[0].kernelCatalogSnapshotRef]);
  });
}

test('a failed admission and failed release keep both errors in order', async t => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:double-fault';
  await createSession(journal, sessionId);
  const runtime = fakeRunPreparation();
  const original = interruptOnce(journal, 'command:start', 'before');
  const releaseError = new Error('failed_to_release_preparation');
  runtime.port.release = async () => { throw releaseError; };
  const actor = actorWith(journal, sessionId, {
    async *stream() { assert.fail('uncommitted run must not execute'); },
  }, emptyKernel(), runtime.port, 'double-fault');
  t.after(() => actor.dispose());
  await assert.rejects(actor.submit(messageCommand(sessionId, 'command:start', 'First')), error => {
    assert.deepEqual(error.errors, [original, releaseError]);
    return true;
  });
});

for (const action of ['start', 'cancel']) {
  for (const transient of [true, false]) {
    test(`${action} also loses the receipt lookup (transient=${transient})`, { timeout: 10_000 }, async t => {
      const journal = new InMemoryCommandJournal();
      const sessionId = 'session:confirmation';
      await createSession(journal, sessionId);
      const runtime = fakeRunPreparation();
      const entered = Promise.withResolvers();
      let calls = 0;
      const actor = actorWith(journal, sessionId, {
        async *stream(request, signal) {
          calls++;
          if (action === 'cancel' && calls === 1) {
            entered.resolve(signal);
            await waitForAbort(signal);
            return;
          }
          yield providerEvent(request.requestId, 'text.delta', { text: 'OK' });
          yield providerEvent(request.requestId, 'completed', {});
        },
      }, emptyKernel(), runtime.port, 'confirmation');
      t.after(() => actor.dispose());
      let command = messageCommand(sessionId, 'command:start', 'First');
      let signal;
      if (action === 'cancel') {
        await actor.submit(command);
        signal = await entered.promise;
        command = cancelCommand(sessionId, (await actor.snapshot()).run.runId);
      }
      const original = interruptOnce(journal, command.commandId, 'after');
      const read = journal.readCommand.bind(journal);
      const unavailable = new Error('command_read_unavailable');
      journal.readCommand = async (...args) => {
        const stored = await read(...args);
        if (!stored) return null;
        if (transient) journal.readCommand = read;
        throw unavailable;
      };
      if (transient) {
        assert.equal((await actor.submit(command)).status, 'accepted');
      } else {
        await assert.rejects(actor.submit(command), error => {
          assert.equal(error.errors[0], original);
          assert.equal(error.errors[1], unavailable);
          return true;
        });
        journal.readCommand = read;
        if (signal) assert.equal(signal.aborted, false);
        else {
          assert.equal(calls, 0);
          const settlement = singleEvent(await readEvents(journal, sessionId), 'run.settled');
          assert.equal(settlement.payload.outcome, 'failed');
          assert.equal(settlement.payload.error.message, original.message);
        }
      }
      const conflicting = signal ? { ...command, runId: 'run:other' } : { ...command, text: 'Other' };
      assert.equal((await actor.submit(conflicting)).error.code, 'command_id_conflict');
      assert.equal((await actor.submit(command)).status, 'replayed');
      const outcome = signal ? 'cancelled' : transient ? 'completed' : 'failed';
      await waitForProjection(actor, view => view.run?.status === outcome);
      if (signal) assert.equal(signal.aborted, true);
      assert.equal(runtime.released.length, 1);
      await actor.submit(messageCommand(sessionId, 'command:next', 'Second'));
      await waitForProjection(actor, view => view.run?.status === 'completed' && view.run.runId !== runtime.prepared[0].runId);
      assert.equal(calls, !signal && !transient ? 1 : 2);
    });
  }
}

async function interruptedColdStop(index, advanceRevision) {
  const sessionId = `session:cold-stop-${index}`;
  const runId = `run:cold-stop-${index}`;
  const journal = new InMemoryCommandJournal();
  await createSession(journal, sessionId);
  await journal.append({ type: 'message.committed', sessionId,
    payload: { messageId: 'message:first', role: 'user', content: 'Original' } });
  await journal.append({ type: 'run.started', sessionId, runId, payload: {
    inputMessageId: 'message:first', workspaceBindings: [], runtimeSnapshot: runtimeSnapshot(runId),
  } });
  const runtime = fakeRunPreparation();
  const open = () => new SessionService(journal, { async create() { return { composition: {
    provider: { async *stream() { assert.fail('A cold stop must never start the Provider'); } },
    kernel: emptyKernel(), runPreparation: runtime.port, async dispose() {},
  } }; } });
  const command = cancelCommand(sessionId, runId);
  const first = open();
  const original = interruptOnce(journal, command.commandId, 'after');
  const lookup = journal.readCommand.bind(journal);
  const unavailable = new Error('journal_read_interrupted');
  journal.readCommand = async (...args) => {
    if (await lookup(...args)) throw unavailable;
    return null;
  };
  try {
    await assert.rejects(first.submit(command), error => {
      assert.deepEqual(error.errors, [original, unavailable, unavailable]);
      return true;
    });
  } finally {
    journal.readCommand = lookup;
    await first.dispose();
  }
  assert.equal(runtime.released.length, 0);
  if (advanceRevision) {
    await journal.append({ type: 'session.mode.updated', sessionId, payload: { mode: 'minimal', commandId: 'command:mode' } });
  }
  const restarted = open();
  try {
    const conflict = await restarted.submit({ ...command, runId: 'run:other' });
    assert.equal(conflict.error.code, 'command_id_conflict');
    assert.equal(runtime.released.length, 0);
    const replay = await Promise.all(Array.from({ length: 8 }, () => restarted.submit(command)));
    for (const receipt of replay) assert.equal(receipt.status, 'replayed');
    if (advanceRevision) {
      assert.equal(runtime.released.length, 0);
      assert.equal((await restarted.snapshot(sessionId)).run.status, 'running');
      assert.equal((await restarted.submit({ ...command, commandId: 'command:fresh' })).status, 'accepted');
    }
    const history = await readEvents(journal, sessionId);
    assert.equal((await restarted.snapshot(sessionId)).run.status, 'cancelled');
    assertEventOrder(singleEvent(history, 'run.runtime.released'), singleEvent(history, 'run.settled'));
    assert.deepEqual(runtime.released.map(item => item.runId), [runId]);
    assert.equal(runtime.prepared.length, 0);
  } finally {
    await restarted.dispose();
  }
}

for (const advanceRevision of [false, true]) {
  test(`cold stop retries after lost commit and read replies only at its original revision (advanced=${advanceRevision})`,
    { timeout: 20_000 }, async () => {
      await Promise.all(Array.from({ length: 6 }, (_, index) => interruptedColdStop(index, advanceRevision)));
    });
}

async function interruptedQueuedInput(index, cancel) {
  const journal = new InMemoryCommandJournal();
  const sessionId = `session:queued-reply-${index}`;
  await createSession(journal, sessionId);
  const runtime = fakeRunPreparation();
  const started = Promise.withResolvers();
  const resume = Promise.withResolvers();
  const messages = [];
  const actor = actorWith(journal, sessionId, {
    async *stream(request, signal) {
      messages.push(request.messages.map(message => message.content));
      if (messages.length === 1) {
        started.resolve(request.runId);
        if (cancel) {
          await waitForAbort(signal);
          return;
        }
        await resume.promise;
      }
      yield providerEvent(request.requestId, 'text.delta', { text: 'Done' });
      yield providerEvent(request.requestId, 'completed', {});
    },
  }, emptyKernel(), runtime.port, `queued-reply-${index}`);
  try {
    await actor.submit(messageCommand(sessionId, 'command:first', 'First'));
    const runId = await started.promise;
    const followup = { ...messageCommand(sessionId, 'command:queued', 'Second'), runId };
    interruptOnce(journal, followup.commandId, 'after');
    const [accepted, ...replays] = await Promise.all(Array.from({ length: 16 }, () => actor.submit(followup)));
    assert.equal(accepted.status, 'accepted');
    for (const reply of replays) assert.deepEqual(reply, { ...accepted, status: 'replayed' });
    if (cancel) {
      interruptOnce(journal, 'command:stop', 'after');
      await actor.submit(cancelCommand(sessionId, runId));
    } else {
      resume.resolve();
    }
    const outcome = cancel ? 'cancelled' : 'completed';
    const final = await waitForProjection(actor, view => view.run?.status === outcome);
    const history = await readEvents(journal, sessionId);
    assertEventOrder(singleEvent(history, 'input.queued'), singleEvent(history, 'run.runtime.released'), singleEvent(history, 'run.settled'));
    if (cancel) assert.deepEqual(final.queuedInputs.map(item => [item.text, item.status]), [['Second', 'notApplied']]);
    assert.deepEqual(messages.flat().filter(text => text === 'Second'), cancel ? [] : ['Second']);
    await actor.submit(messageCommand(sessionId, 'command:after', 'New task'));
    await waitForProjection(actor, view => view.run?.status === 'completed' && view.run.runId !== runId);
    assert.equal(messages.at(-1).includes('Second'), !cancel);
    assert.deepEqual(runtime.released.map(item => item.runId), runtime.prepared.map(item => item.runId));
  } finally {
    resume.resolve();
    await actor.dispose(true);
  }
}

for (const cancel of [false, true]) {
  test(`queued input survives a lost receipt and concurrent resubmission (cancel=${cancel})`,
    { timeout: 20_000 }, async () => {
      await Promise.all(Array.from({ length: 8 }, (_, index) => interruptedQueuedInput(index, cancel)));
    });
}

for (const unavailable of [1, 2]) {
  test(`interaction admission interrupted after commit with ${unavailable} lost confirmation reads`, async () => {
    const journal = new InMemoryCommandJournal();
    const sessionId = 'session:interrupted-interaction';
    await createSession(journal, sessionId);
    const runtime = fakeRunPreparation();
    const calls = [];
    const actor = actorWith(journal, sessionId, {
      async *stream(request) {
        calls.push(request.runId);
        if (calls.length === 1) {
          const interaction = request.tools.find(tool => tool.inputSchema?.properties?.allowFreeform);
          yield providerEvent(request.requestId, 'tool.call', {
            callId: 'provider-call:question', name: interaction.name,
            input: { kind: 'question', prompt: 'Choose a direction', allowFreeform: true },
          });
        } else {
          yield providerEvent(request.requestId, 'text.delta', { text: 'Done' });
        }
        yield providerEvent(request.requestId, 'completed', {});
      },
    }, emptyKernel(), runtime.port, 'interrupted-interaction');

    await actor.submit(messageCommand(sessionId, 'command:start', 'Ask first'));
    const waiting = await waitForProjection(actor, view => view.run?.status === 'waiting' && view.pendingInteraction);
    const runId = waiting.run.runId;
    const response = { schemaVersion: 'achbit.command.v3', type: 'interaction.respond',
      commandId: 'command:answer', sessionId, runId, interactionId: waiting.pendingInteraction.interactionId, response: 'East' };
    const fault = interruptOnce(journal, response.commandId, 'after');
    const read = journal.readCommand.bind(journal);
    let remaining = unavailable;
    journal.readCommand = async (...args) => {
      const result = await read(...args);
      if (result && args[1] === response.commandId && remaining-- > 0) throw new Error('read_interrupted');
      return result;
    };
    if (unavailable === 1) assert.equal((await actor.submit(response)).status, 'accepted');
    else await assert.rejects(actor.submit(response), error => error.errors[0] === fault);
    assert.equal((await actor.submit(response)).status, 'replayed');
    const outcome = unavailable === 1 ? 'completed' : 'failed';
    await waitForProjection(actor, view => view.run?.status === outcome);
    const events = await readEvents(journal, sessionId);
    assert.equal(singleEvent(events, 'run.settled').payload.outcome, outcome);
    assert.equal(runtime.released.length, 1);
    assert.equal(calls.length, unavailable === 1 ? 2 : 1);
    await actor.submit(messageCommand(sessionId, 'command:after', 'Continue'));
    await waitForProjection(actor, view => view.run?.runId !== runId && view.run?.status === 'completed');
  });
}
