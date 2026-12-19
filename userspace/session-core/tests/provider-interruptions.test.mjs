import test from 'node:test';
import { createServer } from 'node:http';
import {
  providerEvent, waitUntil, createSession, workspaceBinding, actorWith, emptyKernel,
  fakeRunPreparation, messageCommand, waitForProjection, readEvents, singleEvent, waitForAbort,
} from './local-agent-fixtures.mjs';
import { once } from 'node:events';
import { HttpProviderPort } from '../dist/local-agent/httpPorts.js';
import assert from 'node:assert/strict';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import { LoopFailure } from '../dist/local-agent/loopFailure.js';
import { assertRuntimeContract } from './support/runtimeContract.mjs';


test('local Provider streams resume after silence, cancel immediately and close their connection', async (t) => {
  let response;
  let connectionClosed = false;
  const server = createServer((request, outgoing) => {
    request.resume();
    response = outgoing;
    outgoing.on('close', () => { connectionClosed = true; });
    outgoing.writeHead(200, { 'content-type': 'text/event-stream' });
    outgoing.write(`data: ${JSON.stringify(providerEvent('request:local-idle', 'text.delta', { text: 'Before silence' }))}\n\n`);
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const controller = new AbortController();
  t.after(() => { controller.abort(); server.closeAllConnections(); server.close(); });
  const port = new HttpProviderPort({ apiBase: `http://127.0.0.1:${server.address().port}`, serviceToken: 'fixture' });
  const iterator = port.stream({ requestId: 'request:local-idle' }, controller.signal)[Symbol.asyncIterator]();
  assert.equal((await iterator.next()).value.data.text, 'Before silence');
  let received = false;
  const next = iterator.next().then((value) => { received = true; return value; });
  await new Promise((resolve) => setTimeout(resolve, 30));
  assert.equal(received, false, 'no progress or completion is fabricated while the server is silent');
  response.write(`data: ${JSON.stringify(providerEvent('request:local-idle', 'text.delta', { text: 'After silence' }))}\n\n`);
  assert.equal((await next).value.data.text, 'After silence');
  const pending = iterator.next();
  controller.abort(new Error('user_cancelled_idle_stream'));
  await assert.rejects(pending, /user_cancelled_idle_stream/);
  await waitUntil(() => connectionClosed, 'cancelled Provider connection closes');
});

test('the local Provider rejects array values in reasoning and output item enums', async () => {
  const requestId = 'request:invalid-enums';
  for (const event of [
    providerEvent(requestId, 'reasoning.delta', { text: 'Reason', kind: ['summary'] }),
    providerEvent(requestId, 'output.item.completed', { outputIndex: 0, item: { type: ['message'] } }),
  ]) {
    const port = new HttpProviderPort({ apiBase: 'http://fixture', serviceToken: 'fixture', fetchImpl: async () =>
      new Response('data: ' + JSON.stringify(event) + '\n\n', { headers: { 'content-type': 'text/event-stream' } }) });
    const stream = port.stream({ requestId }, new AbortController().signal);
    await assert.rejects(stream.next(), error => error.code === 'provider_event_invalid');
  }
});

test('an interrupted local Provider response preserves its transport cause without retry', async (t) => {
  let response;
  let requests = 0;
  const server = createServer((request, outgoing) => {
    requests += 1;
    request.resume();
    response = outgoing;
    outgoing.writeHead(200, { 'content-type': 'text/event-stream' });
    outgoing.write(`data: ${JSON.stringify(providerEvent('request:broken-local', 'text.delta', { text: 'Partial' }))}\n\n`);
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  t.after(() => { server.closeAllConnections(); server.close(); });
  const port = new HttpProviderPort({ apiBase: `http://127.0.0.1:${server.address().port}`, serviceToken: 'fixture' });
  const iterator = port.stream({ requestId: 'request:broken-local' }, new AbortController().signal)[Symbol.asyncIterator]();
  assert.equal((await iterator.next()).value.data.text, 'Partial');
  const pending = iterator.next();
  response.destroy();
  await assert.rejects(pending, (error) => error.code === 'provider_stream_failed' && /ECONNRESET/.test(error.message));
  assert.equal(requests, 1);
});

test('Provider error causes survive Session indeterminate settlement', async (t) => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:provider-cause';
  await createSession(journal, sessionId, [workspaceBinding]);
  const cause = Object.assign(new Error('Body Timeout Error'), { code: 'UND_ERR_BODY_TIMEOUT' });
  let requests = 0;
  const provider = new HttpProviderPort({ apiBase: 'http://fixture', serviceToken: 'fixture', fetchImpl: async () => {
    requests += 1;
    throw new TypeError('terminated', { cause });
  } });
  const actor = actorWith(journal, sessionId, provider, emptyKernel(), fakeRunPreparation().port, 'provider-cause');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:provider-cause', 'Continue.'));
  const projection = await waitForProjection(actor, (value) => value.run?.status === 'indeterminate');
  assert.equal(requests, 1);
  assert.equal(projection.terminalError.code, 'provider_turn_outcome_unknown');
  assert.match(projection.terminalError.message, /provider_stream_failed/);
  assert.match(projection.terminalError.message, /terminated; cause UND_ERR_BODY_TIMEOUT: Body Timeout Error/);
  assert.equal(projection.messages.some((message) => message.role === 'assistant'), false);
});

test('completed Provider cleanup failures preserve the original diagnostics and secondary errors', async (t) => {
  for (const purpose of ['agent', 'contextCompaction']) await t.test(purpose, async (t) => {
    const journal = new InMemoryCommandJournal(), sessionId = `session:completed-cleanup-${purpose}`;
    await createSession(journal, sessionId);
    const diagnostics = { source: 'sessionTransport', phase: 'localStream', category: 'transport', retryable: false,
      isBody: true, causes: [{ message: 'Stream closed before cleanup finished.', kind: 'ConnectionReset' }] };
    const primary = new LoopFailure('provider_stream_failed', 'The local stream failed.', diagnostics);
    const expected = { code: primary.code, message: primary.message, diagnostics: { ...diagnostics,
      secondary: [{ code: 'agent_loop_failed', message: 'Reader cleanup failed.' }] } };
    let sends = 0;
    const preparation = fakeRunPreparation();
    const actor = actorWith(journal, sessionId, { async *stream(request) {
      sends++;
      assert.equal(request.purpose, purpose);
      yield providerEvent(request.requestId, 'text.delta', { text: 'Completed content.' });
      yield providerEvent(request.requestId, 'completed', {});
      throw new AggregateError([primary, new Error('Reader cleanup failed.')], primary.message);
    } }, emptyKernel(), preparation.port, `completed-cleanup-${purpose}`);
    t.after(() => actor.dispose());
    await actor.submit(purpose === 'agent'
      ? messageCommand(sessionId, 'command:start', 'Answer the question.')
      : { schemaVersion: 'achbit.command.v3', type: 'context.focus', sessionId,
          commandId: 'command:focus', task: 'Summarize the known facts.' });
    const result = await waitForProjection(actor, value => ['failed', 'indeterminate'].includes(value.run?.status));
    assert.equal(result.run.status, 'failed');
    assert.deepEqual(result.terminalError, expected);
    assert.deepEqual(result.failureSnapshot.error, expected);
    assert.equal(sends, 1);
    assert.equal(preparation.released.length, 1);
    const events = await readEvents(journal, sessionId);
    assert.deepEqual(singleEvent(events, 'provider.turn.settled').payload.error, expected);
    assert.equal(result.providerAttempts[0].phase, 'failed');
  });
});

test('completed Provider cancellation preserves pure cancellation and independent failures', async (t) => {
  for (const purpose of ['agent', 'contextCompaction']) for (const kind of ['cancel', 'failure', 'secondary']) await t.test(`${purpose}:${kind}`, async (t) => {
    const journal = new InMemoryCommandJournal(), sessionId = `session:completed-cancel-${purpose}-${kind}`;
    await createSession(journal, sessionId);
    let completed = false, runId, sends = 0;
    const failure = new LoopFailure('provider_stream_failed', 'Independent cleanup failure.');
    const preparation = fakeRunPreparation();
    const actor = actorWith(journal, sessionId, { async *stream(request, signal) {
      sends++;
      runId = request.runId;
      yield providerEvent(request.requestId, 'text.delta', { text: 'Completed content.' });
      yield providerEvent(request.requestId, 'completed', {});
      completed = true;
      await waitForAbort(signal);
      if (kind === 'failure') throw failure;
      if (kind === 'secondary') throw new AggregateError([signal.reason, failure], String(signal.reason));
      throw signal.reason;
    } }, emptyKernel(), preparation.port, `completed-cancel-${purpose}-${kind}`);
    t.after(() => actor.dispose());
    await actor.submit(purpose === 'agent'
      ? messageCommand(sessionId, 'command:start', 'Answer the question.')
      : { schemaVersion: 'achbit.command.v3', type: 'context.focus', sessionId,
          commandId: 'command:focus', task: 'Summarize the known facts.' });
    await waitUntil(() => completed, 'Provider completion observed before cancellation');
    await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'run.cancel',
      commandId: 'command:cancel', sessionId, runId });
    const result = await waitForProjection(actor, value => ['failed', 'cancelled'].includes(value.run?.status));
    assert.equal(result.run.status, kind === 'cancel' ? 'cancelled' : 'failed');
    if (kind === 'cancel') {
      assert.equal(result.terminalError, null);
      assert.equal(result.failureSnapshot ?? null, null);
      assert.equal(singleEvent(await readEvents(journal, sessionId), 'provider.turn.settled').payload.outcome, 'cancelled');
    }
    if (kind === 'failure') assert.deepEqual(result.terminalError, { code: failure.code, message: failure.message });
    if (kind === 'secondary') assert.deepEqual(result.terminalError.diagnostics.secondary,
      [{ code: failure.code, message: failure.message }]);
    assert.equal(sends, 1);
    assert.equal(preparation.released.length, 1);
  });
});

test('stopping an active Provider cancels its turn and Run without executing incomplete calls or creating a failure snapshot', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:ordinary-provider-stop';
  await createSession(journal, sessionId, [workspaceBinding]);
  const started = Promise.withResolvers();
  const preparation = fakeRunPreparation({ tools: [{ toolBindingRef: 'binding:stop-read', name: 'fs.read',
    description: 'Read.', inputSchema: { type: 'object', properties: { path: { type: 'string' } }, required: ['path'] },
    origin: 'coreBuiltin', availability: 'callable', possibleEffects: ['workspaceRead'] }] });
  const actor = actorWith(journal, sessionId, { async *stream(request, signal) {
    yield providerEvent(request.requestId, 'tool.call', { callId: 'call:unfinished-read', name: 'fs_read', input: { path: 'fixture.txt' } });
    started.resolve(request.runId);
    await waitForAbort(signal);
    throw signal.reason;
  } }, emptyKernel({ async execute() { assert.fail('an unfinished Provider turn must not execute its tools'); } }), preparation.port, 'ordinary-stop');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:start', 'Begin inspection.'));
  const runId = await started.promise;
  await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'run.cancel', sessionId, runId, commandId: 'command:stop' });
  const state = await actor.snapshot();
  assert.equal(state.run.status, 'cancelled');
  assert.equal(state.terminalError, null);
  assert.equal(state.failureSnapshot ?? null, null);
  const events = await readEvents(journal, sessionId);
  const terminal = singleEvent(events, 'provider.turn.settled');
  assert.equal(terminal.payload.outcome, 'cancelled');
  assert.equal('error' in terminal.payload, false);
  const cancelledAttempt = events.find(event => event.type === 'provider.attempt.updated' && event.payload.phase === 'failed');
  assert.deepEqual(cancelledAttempt?.payload.error, { code: 'provider_cancelled', message: 'user_cancelled',
    diagnostics: { source: 'session', phase: 'provider', category: 'cancelled', retryable: false,
      causes: [{ message: 'user_cancelled' }] } });
  assert.equal(events.some(event => event.type === 'tool.requested'), false);
  assert.equal(events.some(event => event.type === 'run.failure.snapshot'), false);
  assert.ok(singleEvent(events, 'run.runtime.released').sequence < singleEvent(events, 'run.settled').sequence);
  assert.equal(preparation.released.length, 1);
  assertRuntimeContract('ProviderTurnSettledPayload', terminal.payload);
  assert.throws(() => assertRuntimeContract('ProviderTurnSettledPayload',
    { ...terminal.payload, error: { code: 'not-an-error', message: 'A normal stop has no error.' } }));
});

test('Provider HTTP cancellation does not replace an independent error or secondary cleanup failure', async () => {
  const { withProviderAttempts } = await import('../dist/local-agent/providerAttempts.js');
  const controller = new AbortController();
  controller.abort('user_cancelled');
  const failure = new LoopFailure('provider_event_json_invalid', 'Invalid Provider frame.');
  for (const error of [controller.signal.reason, failure, new AggregateError([controller.signal.reason, failure])]) {
    const port = new HttpProviderPort({ apiBase: 'http://fixture', serviceToken: 'fixture', fetchImpl: async () => { throw error; } });
    const iterator = port.stream({ requestId: 'request:cancel-error' }, controller.signal)[Symbol.asyncIterator]();
    await assert.rejects(iterator.next(), actual => {
      if (error === controller.signal.reason || error === failure) assert.equal(actual, error);
      else assert.deepEqual(actual.diagnostics.secondary, [{ code: failure.code, message: failure.message }]);
      return true;
    });
    const attemptController = new AbortController(), events = [];
    const request = { requestId: 'request:cancel-error', sessionId: 'session:cancel-error', runId: 'run:cancel-error', purpose: 'agent' };
    const deps = { nextId: () => 'attempt:cancel-error', updateAssistantDraft() {}, commit: async event => { events.push(event); } };
    await assert.rejects(withProviderAttempts(request, deps, attemptController.signal, async () => {
      attemptController.abort(controller.signal.reason);
      throw error;
    }), actual => actual === error);
    const recorded = events.find(event => event.payload.phase === 'failed').payload.error;
    if (error === controller.signal.reason) {
      assert.equal(recorded.code, 'provider_cancelled');
      assert.equal(recorded.diagnostics.category, 'cancelled');
    } else {
      assert.notEqual(recorded.diagnostics?.category, 'cancelled');
      if (error === failure) assert.deepEqual(recorded, { code: failure.code, message: failure.message });
      else assert.deepEqual(recorded.diagnostics.secondary, [{ code: failure.code, message: failure.message }]);
    }
    assert.equal(events.some(event => event.payload.phase === 'retryWaiting'), false);
  }
});

test('completed Provider persistence failures stay failed and never resend generation', async (t) => {
  for (const purpose of ['agent', 'contextCompaction']) for (const phase of ['attempt', 'settlement']) await t.test(`${purpose}:${phase}`, async (t) => {
    const journal = new InMemoryCommandJournal(), sessionId = `session:completed-journal-${purpose}-${phase}`;
    await createSession(journal, sessionId);
    const append = journal.append.bind(journal);
    const appendBatch = journal.appendBatch.bind(journal);
    const diagnostics = { source: 'session', phase: 'journal', category: 'transport', retryable: false,
      causes: [{ message: 'Journal write failed.', kind: 'ConnectionReset' }] };
    const failure = new LoopFailure('journal_append_failed', `Could not persist the completed ${phase}.`, diagnostics);
    journal.append = async event => {
      if (phase === 'attempt' && event.type === 'provider.attempt.updated' && event.payload.phase === 'completed') throw failure;
      return append(event);
    };
    journal.appendBatch = async events => {
      if (phase === 'settlement' && events.some(event => event.type === 'provider.turn.settled' && event.payload.outcome === 'completed')) throw failure;
      return appendBatch(events);
    };
    let sends = 0;
    const preparation = fakeRunPreparation();
    const actor = actorWith(journal, sessionId, { async *stream(request) {
      sends++;
      assert.equal(request.purpose, purpose);
      yield providerEvent(request.requestId, 'text.delta', { text: 'Completed content.' });
      yield providerEvent(request.requestId, 'completed', {});
    } }, emptyKernel(), preparation.port, `completed-journal-${purpose}`);
    t.after(() => actor.dispose());
    await actor.submit(purpose === 'agent'
      ? messageCommand(sessionId, 'command:start', 'Answer the question.')
      : { schemaVersion: 'achbit.command.v3', type: 'context.focus', sessionId,
          commandId: 'command:focus', task: 'Summarize the known facts.' });
    const result = await waitForProjection(actor, value => ['failed', 'indeterminate'].includes(value.run?.status));
    assert.equal(result.run.status, 'failed');
    assert.deepEqual(result.terminalError, { code: failure.code, message: failure.message, diagnostics });
    assert.equal(sends, 1);
    assert.equal(preparation.released.length, 1);
    const events = await readEvents(journal, sessionId);
    assert.equal(singleEvent(events, 'provider.turn.settled').payload.outcome, 'failed');
    assert.equal(events.some(event => event.type === 'context.compacted'), false);
  });
});
