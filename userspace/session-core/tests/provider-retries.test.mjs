import test from 'node:test';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import {
  createSession, workspaceBinding, actorWith, providerEvent, emptyKernel, fakeRunPreparation,
  messageCommand, waitForProjection, readEvents, completedExecutionReply, waitUntil,
} from './local-agent-fixtures.mjs';
import assert from 'node:assert/strict';
import { SessionService } from '../dist/index.js';
import { assertRuntimeContract } from './support/runtimeContract.mjs';


for (const failure of [
  { code: 'provider_transport_failed', message: 'Connection reset.', diagnostics: {
    source: 'providerTransport', phase: 'send', category: 'network', retryable: true,
    isConnect: true, isTimeout: false, causes: [{ message: 'Connection reset by peer', kind: 'ConnectionReset', osCode: 104 }],
  } },
  { code: 'provider_stream_read_failed', message: 'Provider stream interrupted.', diagnostics: {
    source: 'providerTransport', phase: 'responseBody', category: 'network', retryable: true,
    isConnect: false, isTimeout: false, isBody: false,
    causes: [{ message: 'unexpected EOF during chunk size line', kind: 'UnexpectedEof' }],
  } },
  { code: 'provider_stream_read_failed', message: 'Provider read timed out.', diagnostics: {
    source: 'providerTransport', phase: 'responseBody', category: 'network', retryable: true,
    isConnect: false, isTimeout: true, isBody: true,
    causes: [{ message: 'operation timed out' }],
  } },
]) test(`transient ${failure.code} attempts keep one request, discard partial output, and execute no partial tools`, async (t) => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:network-retry';
  await createSession(journal, sessionId, [workspaceBinding]);
  const requests = [];
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    requests.push(structuredClone(request));
    if (requests.length === 1) {
      yield providerEvent(request.requestId, 'text.delta', { text: 'Discard this incomplete answer.' });
      yield providerEvent(request.requestId, 'tool.call', { callId: 'partial:call', name: 'partial_tool', input: {} });
      yield providerEvent(request.requestId, 'failed', failure);
    } else {
      yield providerEvent(request.requestId, 'text.delta', { text: 'Recovered answer.' });
      yield providerEvent(request.requestId, 'completed', {});
    }
  } }, emptyKernel(), fakeRunPreparation().port, 'retry');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:retry', 'Continue despite a network fluctuation.'));
  const result = await waitForProjection(actor, (value) => value.run?.status === 'completed');
  assert.equal(requests.length, 2);
  assert.equal(requests[0].requestId, requests[1].requestId);
  assert.notEqual(requests[0].providerAttemptId, requests[1].providerAttemptId);
  assert.deepEqual(requests[0].messages, requests[1].messages);
  assert.deepEqual(requests[0].tools, requests[1].tools);
  assert.deepEqual(result.providerAttempts.map((value) => value.phase), ['retryWaiting', 'completed']);
  assert.equal(result.messages.at(-1).content, 'Recovered answer.');
  const events = await readEvents(journal, sessionId);
  assert.equal(events.some((event) => event.type === 'tool.requested'), false);
  assert.equal(events.filter((event) => event.type === 'context.composed').length, 1);
  assert.deepEqual(events.find((event) => event.type === 'provider.attempt.updated' && event.payload.phase === 'failed').payload.error, failure);
});

test('network recovery continues beyond five sends in the same run with capped cancellable waits', async (t) => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:persistent-retry';
  await createSession(journal, sessionId);
  const requests = [];
  const failure = { code: 'provider_transport_failed', message: 'Refused.', diagnostics: {
    source: 'providerTransport', phase: 'send', category: 'network', retryable: true,
    causes: [{ message: 'Connection refused', kind: 'ConnectionRefused' }],
  } };
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    requests.push(structuredClone(request));
    assert.equal((await actor.activity(true)).executing, true, 'each new send occupies the provider');
    if (requests.length <= 10) yield providerEvent(request.requestId, 'failed', failure);
    else {
      yield providerEvent(request.requestId, 'text.delta', { text: 'Recovered in the same run.' });
      yield providerEvent(request.requestId, 'completed', {});
    }
  } }, emptyKernel(), fakeRunPreparation().port, 'persistent');
  t.after(() => actor.dispose());
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'], now: Date.now() });
  const until = async predicate => {
    for (let n = 0; n < 200; n++) {
      if (await predicate()) return;
      await new Promise(resolve => setImmediate(resolve));
    }
    const snapshot = await actor.snapshot();
    assert.fail(`Provider recovery stalled: ${JSON.stringify({ sends: requests.length, run: snapshot.run, attempts: snapshot.providerAttempts, error: snapshot.terminalError })}`);
  };
  await actor.submit(messageCommand(sessionId, 'command:recover', 'Continue after the connection recovers.'));
  for (const [index, delay] of [1000, 2000, 4000, 8000, 16000, 32000, 60000, 60000, 60000, 60000].entries()) {
    await until(async () => (await actor.snapshot()).providerAttempts?.at(-1)?.phase === 'retryWaiting');
    const waiting = await actor.snapshot();
    assert.equal(waiting.run.status, 'running');
    assert.equal(waiting.failureSnapshot, undefined);
    assert.equal(requests.length, index + 1);
    assert.equal(Number(waiting.providerAttempts.at(-1).retryAt) - Date.now(), delay);
    assert.deepEqual(waiting.providerAttempts.at(-1).error, failure);
    // The journal fact is visible before its continuation installs the wait.
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(await actor.activity(), { active: true, keepAwake: true });
    assert.equal((await actor.activity(true)).executing, false, 'a retry timer leaves execution idle');
    t.mock.timers.tick(delay - 1);
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(requests.length, index + 1, 'a reconnect waits for the scheduled delay');
    t.mock.timers.tick(1);
    await until(() => requests.length === index + 2);
  }
  await until(async () => (await actor.snapshot()).run?.status === 'completed');
  const result = await actor.snapshot();
  assert.equal(requests.length, 11);
  assert.equal(new Set(requests.map(request => request.runId)).size, 1);
  assert.equal(new Set(requests.map(request => request.requestId)).size, 1);
  assert.equal(new Set(requests.map(request => request.providerAttemptId)).size, 11);
  assert.ok(requests.every(request => JSON.stringify(request.messages) === JSON.stringify(requests[0].messages)));
  assert.equal(result.messages.at(-1).content, 'Recovered in the same run.');
  assert.equal(result.failureSnapshot, undefined);
  const events = await readEvents(journal, sessionId);
  assert.equal(events.filter(event => event.type === 'run.started').length, 1);
  assert.equal(events.some(event => event.type === 'run.failure.recorded'), false);
  const reader = new SessionService(journal, { async create() { throw new Error('history_read_must_not_start_runtime'); } });
  t.after(() => reader.dispose());
  assert.deepEqual(await reader.snapshot(sessionId), result);
});

test('recovery starts a fresh stream clock after each disconnect, even beyond five retries', async t => {
  const sessionId = 'session:stream-clocks';
  const journal = new InMemoryCommandJournal();
  await createSession(journal, sessionId);
  const earlyEnd = {
    code: 'provider_stream_read_failed', message: 'Stream ended early.',
    diagnostics: { source: 'providerTransport', phase: 'responseBody', category: 'network',
      retryable: true, causes: [{ kind: 'UnexpectedEof', message: 'Early EOF.' }] },
  };
  const idleTimeout = {
    code: 'provider_stream_read_failed', message: 'Timed out waiting for the next complete provider stream event.',
    diagnostics: { source: 'providerTransport', phase: 'responseBody', category: 'network',
      retryable: true, isTimeout: true, causes: [{ kind: 'TimedOut', message: 'No complete event.' }] },
  };
  const failures = [earlyEnd, earlyEnd, ...Array(6).fill(idleTimeout)];
  const starts = [];
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    const draft = (await actor.snapshot()).assistantDraft;
    starts.push({ id: request.providerAttemptId, requestId: request.requestId, now: new Date().toISOString(), draft });
    const failure = failures[request.attempt - 1];
    if (failure) {
      yield providerEvent(request.requestId, 'text.delta', { text: 'partial' });
      t.mock.timers.tick(failure === earlyEnd ? 60_000 : 300_000);
      yield providerEvent(request.requestId, 'failed', failure);
    } else {
      yield providerEvent(request.requestId, 'text.delta', { text: 'Recovered.' });
      yield providerEvent(request.requestId, 'completed', {});
    }
  } }, emptyKernel(), fakeRunPreparation().port, 'clocks');
  t.after(() => actor.dispose());
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'], now: Date.now() });
  // Let the actor publish journal updates while the simulated clock is stopped.
  const waitForAttempt = async (attempt, phase) => {
    for (let step = 0; step < 200; step++) {
      await new Promise(resolve => setImmediate(resolve));
      const view = await actor.snapshot();
      const last = view.providerAttempts?.at(-1);
      if (view.run?.status === 'failed') assert.fail(JSON.stringify(view.failureSnapshot));
      if (last?.attempt === attempt && last.phase === phase
        && (phase !== 'completed' || view.run?.status === 'completed')) return view;
    }
    assert.fail(`Attempt ${attempt} did not reach ${phase}`);
  };
  await actor.submit(messageCommand(sessionId, 'command:clocks', 'Recover after repeated interruptions.'));
  const delays = [1000, 2000, 4000, 8000, 16000, 32000, 60000, 60000];
  for (const [index, delay] of delays.entries()) {
    const view = await waitForAttempt(index + 1, 'retryWaiting');
    const last = view.providerAttempts.at(-1);
    assert.equal(last.phase, 'retryWaiting');
    assert.deepEqual(last.error, failures[index]);
    assert.equal(Date.parse(last.timing.completedAt) - Date.parse(last.timing.startedAt), index < 2 ? 60_000 : 300_000);
    assert.equal(Number(last.retryAt) - Date.now(), delay);
    // The retry timer is installed after the journal publishes retryWaiting.
    await new Promise(resolve => setImmediate(resolve));
    t.mock.timers.tick(delay - 1);
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(starts.length, index + 1);
    t.mock.timers.tick(1);
  }
  const result = await waitForAttempt(failures.length + 1, 'completed');
  assert.equal(result.run.status, 'completed');
  assert.equal(result.messages.at(-1).content, 'Recovered.');
  assert.equal(starts.length, 9);
  assert.equal(result.messages.some(message => message.content === 'partial'), false);
  assert.equal(new Set(starts.map(item => item.requestId)).size, 1);
  assert.equal(new Set(starts.map(item => item.id)).size, starts.length);
  for (const [index, { id, now, draft }] of starts.entries()) {
    assert.equal(draft.providerAttemptId, id);
    assert.deepEqual(draft.blocks, []);
    assert.deepEqual(draft.activity, { purpose: 'agent', phase: 'waitingResponse', startedAt: now });
    assert.equal(result.providerAttempts[index].timing.startedAt, now);
    if (index) assert.equal(Number(result.providerAttempts[index - 1].retryAt), Date.parse(now));
  }
});

test('protocol failures and cancellation never enter a network retry loop', async (t) => {
  const { withProviderAttempts } = await import('../dist/local-agent/providerAttempts.js');
  const { ProviderReportedFailure } = await import('../dist/local-agent/loopFailure.js');
  for (const purpose of ['agent', 'contextCompaction']) {
    const controller = new AbortController(), events = [];
    let calls = 0;
    const request = { requestId: 'request:single', sessionId: 'session:single', runId: 'run:single', purpose };
    const deps = { nextId: () => 'attempt:single', updateAssistantDraft() {}, commit: async (event) => { events.push(event); } };
    await assert.rejects(withProviderAttempts(request, deps, controller.signal, async () => {
      calls++;
      throw new ProviderReportedFailure('provider_invalid_json', 'Malformed frame.');
    }), /Malformed frame/);
    assert.equal(calls, 1);
    assert.equal(events.some((event) => event.payload.phase === 'retryWaiting'), false);
    const original = new ProviderReportedFailure('provider_transport_failed', 'Reset.', {
      source: 'providerTransport', phase: 'send', category: 'network', retryable: true, causes: [],
    });
    calls = 0;
    deps.commit = async (event) => { if (event.payload.phase === 'retryWaiting') controller.abort(new Error('user_cancelled')); };
    await assert.rejects(withProviderAttempts(request, deps, controller.signal, async () => { calls++; throw original; }), /user_cancelled/);
    assert.equal(calls, 1);
  }
});


test('an upstream service error retains its directive and ends without a network retry', async (t) => {
  const { isLocalAgentErrorValue } = await import('@achbit/protocol');
  const journal = new InMemoryCommandJournal(), sessionId = 'session:service-unavailable';
  await createSession(journal, sessionId);
  const failure = { code: 'provider_error', message: 'Our servers are currently overloaded. Please try again later.', diagnostics: {
    source: 'providerTransport', phase: 'response', category: 'provider', retryable: false, causes: [],
    providerError: { code: 'server_is_overloaded', type: 'service_unavailable_error', retryDirective: 'NO_MORE_RETRY' },
  } };
  assert.equal(isLocalAgentErrorValue(failure), true);
  let sends = 0;
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    sends++;
    yield providerEvent(request.requestId, 'failed', failure);
  } }, emptyKernel(), fakeRunPreparation().port, 'service-unavailable');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:service-unavailable', 'Continue the task.'));
  const result = await waitForProjection(actor, (value) => value.run?.status === 'failed');
  assert.equal(sends, 1);
  assert.deepEqual(result.failureSnapshot.error, failure);
  const events = await readEvents(journal, sessionId);
  assert.equal(events.some((event) => event.type === 'provider.attempt.updated' && event.payload.phase === 'retryWaiting'), false);
  assert.equal(events.some((event) => event.type === 'tool.requested'), false);
});

test('a replay consults completed Kernel calls even when the context composer omits their results', async t => {
  const { createSessionCapabilities } = await import('../dist/local-agent/sessionCapabilities.js');
  const journal = new InMemoryCommandJournal(), sessionId = 'session:replay-compacted-tool';
  await createSession(journal, sessionId, [workspaceBinding]);
  const tool = { toolBindingRef: 'tool-binding:read:g1', name: 'fs.read', description: 'Read a file.',
    inputSchema: { type: 'object', required: ['path'], properties: { path: { type: 'string' } } },
    possibleEffects: ['workspaceRead'], availability: 'callable', origin: 'coreBuiltin' };
  let sends = 0, executions = 0, omitted = false;
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    sends++;
    if (sends === 2) {
      yield providerEvent(request.requestId, 'failed', { code: 'provider_error', message: 'Busy', diagnostics: {
        source: 'providerTransport', phase: 'response', category: 'provider', retryable: false, causes: [],
        providerError: { retryDirective: 'NO_MORE_RETRY' },
      } });
      return;
    }
    if (sends <= 3) {
      yield providerEvent(request.requestId, 'tool.call', { callId: 'native:already-done', name: 'fs_read', input: { path: 'sample.txt' } });
    } else yield providerEvent(request.requestId, 'text.delta', { text: 'Done.' });
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel({ async execute(request) {
    executions++;
    return completedExecutionReply(request, { content: 'Result.' });
  } }), fakeRunPreparation({ tools: [tool] }).port, 'replay-compacted-tool');
  t.after(() => actor.dispose());
  const installed = createSessionCapabilities();
  await actor.replaceCapabilities({ ...installed, context: { ...installed.context, async prepare(...args) {
    const prepared = await installed.context.prepare(...args);
    if (sends < 2) return prepared;
    const messages = prepared.request.messages.filter(message => message.role !== 'tool');
    omitted ||= messages.length < prepared.request.messages.length;
    return { ...prepared, request: { ...prepared.request, messages } };
  } } });
  await actor.submit(messageCommand(sessionId, 'command:first', 'Read the sample.'));
  const failed = await waitForProjection(actor, view => view.run?.status === 'failed');
  const reply = await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'provider.continue',
    sessionId, runId: failed.run.runId, commandId: 'command:restore' });
  assert.equal(reply.status, 'accepted');
  const final = await waitForProjection(actor, view => view.run?.runId !== failed.run.runId
    && ['failed', 'completed', 'indeterminate'].includes(view.run?.status));
  assert.equal(omitted, true);
  assert.equal(executions, 1);
  assert.equal(final.terminalError?.code, 'provider_tool_call_duplicate');
  assert.equal((await readEvents(journal, sessionId)).filter(event => event.type === 'tool.completed').length, 1);
});

test('one decision schedules a failed Provider run using its original input across GUI retries', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:user-continued';
  await createSession(journal, sessionId);
  const requests = [];
  let deadline;
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    requests.push({ at: Date.now(), request });
    if (requests.length === 1) {
      deadline = Date.now() + 200;
      yield providerEvent(request.requestId, 'failed', { code: 'provider_error', message: 'Busy', diagnostics: {
        source: 'providerTransport', phase: 'response', category: 'provider', retryable: false, causes: [],
        providerError: { code: 'server_is_overloaded', retryDirective: 'NO_MORE_RETRY', retryAt: deadline },
      } });
    } else {
      yield providerEvent(request.requestId, 'text.delta', { text: 'Finished.' });
      yield providerEvent(request.requestId, 'completed', {});
    }
  } }, emptyKernel(), fakeRunPreparation().port, 'continued');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:initial', 'Original task.'));
  const failed = await waitForProjection(actor, view => view.run?.status === 'failed');
  assert.equal(requests.length, 1);
  const command = { schemaVersion: 'achbit.command.v3', type: 'provider.continue', sessionId, runId: failed.run.runId };
  assertRuntimeContract('ConversationCommand', { ...command, commandId: 'command:continue' });
  for (const id of ['first', 'duplicate']) {
    const reply = await actor.submit({ ...command, commandId: 'command:' + id });
    assert.equal(reply.status, 'accepted', JSON.stringify(reply));
  }
  const final = await waitForProjection(actor, view => view.run?.status === 'completed');
  assert.equal(requests.length, 2);
  assert.ok(requests[1].at >= deadline);
  assert.equal(final.run.continuation.runId, failed.run.runId);
  assert.deepEqual(final.messages.filter(m => m.role === 'user').map(m => m.content), ['Original task.']);
  const events = await readEvents(journal, sessionId);
  assert.equal(events.filter(e => e.type === 'run.started').length, 2);
  assert.deepEqual(requests[1].request.messages, requests[0].request.messages);
});

test('continuing an unconfirmed manual Plan retains the plan stage on the successor run', async t => {
  const sessionId = 'session:continue-manual-plan', journal = new InMemoryCommandJournal();
  await createSession(journal, sessionId, [workspaceBinding]);
  const preparation = fakeRunPreparation({ permissions: { 'agent.permissions.workspaceMutation': 'allow' },
    tools: [{ name: 'fs.write', toolBindingRef: 'binding:write', description: 'Write a file.',
      availability: 'callable', origin: 'coreBuiltin', possibleEffects: ['workspaceMutation'],
      inputSchema: { type: 'object', properties: { path: { type: 'string' }, content: { type: 'string' } },
        required: ['path', 'content'] } }] });
  const requests = [];
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    requests.push(request);
    if (requests.length === 1) {
      yield providerEvent(request.requestId, 'failed', { code: 'provider_error', message: 'Busy', diagnostics: {
        source: 'providerTransport', phase: 'response', category: 'provider', retryable: false, causes: [],
        providerError: { retryDirective: 'NO_MORE_RETRY' },
      } });
      return;
    }
    yield providerEvent(request.requestId, 'tool.call', { name: 'plan_publish', callId: 'native:plan',
      input: { title: 'Review', summary: 'Review the guide.',
        steps: [{ stepId: 'review', title: 'Review', details: 'Read the guide.' }], mutationManifest: [] } });
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel(), preparation.port, 'manual-plan-continuation');
  t.after(() => actor.dispose());
  await actor.submit({ ...messageCommand(sessionId, 'command:plan', 'Review the guide.'), planMode: 'manual' });
  const failed = await waitForProjection(actor, view => view.run?.status === 'failed');
  const reply = await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'provider.continue', sessionId,
    commandId: 'command:continue-plan', runId: failed.run.runId });
  assert.equal(reply.status, 'accepted');
  await waitUntil(() => requests.length >= 2, 'successor Provider request');
  assert.ok(!requests[1].tools.some(tool => tool.name === 'fs_write'));
  assert.ok(requests[1].tools.some(tool => tool.name === 'plan_publish'));
  await waitForProjection(actor, view => view.run?.waitingReason === 'plan' && view.pendingPlan?.title === 'Review');
});

test('continuing a stopped focus retries the original summary before the next agent step', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:resume-focus';
  await createSession(journal, sessionId);
  const requests = [];
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    requests.push(request);
    if (requests.length === 2) {
      yield providerEvent(request.requestId, 'failed', { code: 'provider_error', message: 'Busy', diagnostics: {
        source: 'providerTransport', phase: 'response', category: 'provider', retryable: false, causes: [],
        providerError: { retryDirective: 'NO_MORE_RETRY' },
      } });
    } else {
      yield providerEvent(request.requestId, 'assistant.message', { messageId: 'provider:' + requests.length, content: 'Saved work.' });
      yield providerEvent(request.requestId, 'completed', {});
    }
  } }, emptyKernel(), fakeRunPreparation().port, 'focus-recovery');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:seed', 'Seed.'));
  await waitForProjection(actor, view => view.run?.status === 'completed');
  await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'context.focus', sessionId, commandId: 'command:focus', task: 'Preserve results.' });
  const failed = await waitForProjection(actor, view => view.run?.status === 'failed');
  const reply = await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'provider.continue', sessionId, commandId: 'command:continue-focus', runId: failed.run.runId });
  assert.equal(reply.status, 'accepted', JSON.stringify(reply));
  await waitForProjection(actor, view => view.run?.status === 'completed');
  assert.deepEqual(requests.map(request => request.purpose), ['agent', 'contextCompaction', 'contextCompaction', 'agent']);
  assert.deepEqual(requests[2].messages, requests[1].messages);
});
