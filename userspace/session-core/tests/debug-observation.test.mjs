import test from 'node:test';
import assert from 'node:assert/strict';
import { setImmediate as nextTick } from 'node:timers/promises';
import { DebugObservations } from '../dist/debug/observations.js';
import { SessionService } from '../dist/index.js';
import { isPublicResult } from '../dist/local-agent/observation.js';
import { observationMail } from '../dist/local-agent/observationDelivery.js';
import { providerTextStreamId } from '../dist/local-agent/streamIdentity.js';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import { createSession, emptyKernel, fakeRunPreparation, messageCommand, providerEvent } from './local-agent-fixtures.mjs';
import { completed } from './support/agentWakeFixture.mjs';

const sessionId = 'session:observe', runId = 'run:observe';
const draft = (attempt, content, request = 'request:one') => ({ kind: 'draft', sessionId, draft: {
  runId, turnId: request, providerAttemptId: attempt, blocks: [{ kind: 'message', content,
    streamId: providerTextStreamId(sessionId, runId, request) }],
} });
const event = (sequence, type, payload, extra = {}) => ({ kind: 'event', sessionId, event: {
  schemaVersion: 'achbit.session-event', eventId: `event:${sequence}`, sessionId, runId,
  sequence, type, payload, occurredAt: new Date().toISOString(), ...extra,
} });

test('bound subscriptions suppress private planner output and stop relaying once this run receives observations', async t => {
  const frames = [], hub = new DebugObservations(async frame => frames.push(frame));
  const journal = new InMemoryCommandJournal();
  await createSession(journal, sessionId);
  const started = Promise.withResolvers(), resume = Promise.withResolvers();
  let mode = 'planner';
  const service = new SessionService(journal, { async create() {
    return { composition: { kernel: emptyKernel(), runPreparation: fakeRunPreparation({ contextWindowTokens: 8192 }).port,
      provider: { async *stream(request) {
        if (mode === 'busy') { started.resolve(); await resume.promise; }
        yield providerEvent(request.requestId, 'text.delta', { text: mode + '.' });
        yield providerEvent(request.requestId, 'completed', {});
      } }, async dispose() {} } };
  } }, undefined, undefined, undefined, hub);
  t.after(async () => { resume.resolve(); await service.dispose(); hub.dispose(); });
  const sourceId = 'observation-' + 'a'.repeat(32);
  const mail = n => ({ sourceId, deliveryId: sourceId + ':' + n, budgetTokens: 512, text: 'Evidence' });
  for (mode of ['planner', 'idle', 'busy', 'public']) {
    frames.length = 0;
    hub.subscribe({ subscriptionId: mode + '-diagnostic', sessionId });
    if (mode !== 'busy') hub.subscribe({ subscriptionId: mode, sessionId, publicResultsOnly: true });
    if (mode === 'planner') {
      await service.submit({ schemaVersion: 'achbit.command.v3', sessionId, commandId: 'c:planner',
        type: 'session.collaboration.set', role: 'planner' });
      await service.submitProject(messageCommand(sessionId, 'c:project', 'Private work'), 'r:internal', false, true);
    } else if (mode === 'idle') {
      assert.equal((await service.receiveObservation(sessionId, mail(1))).status, 'accepted');
    } else {
      await service.submit(messageCommand(sessionId, 'c:' + mode, 'Run'));
      if (mode === 'busy') {
        await started.promise;
        assert.equal((await service.receiveObservation(sessionId, mail(2))).status, 'accepted');
        // A late subscription never saw the incoming observation.
        hub.subscribe({ subscriptionId: mode, sessionId, publicResultsOnly: true });
        resume.resolve();
      }
    }
    await completed(service, sessionId);
    await nextTick();
    const relay = frames.filter(frame => frame.subscriptionId === mode);
    assert.equal(relay.at(-1).status, 'settled');
    assert.deepEqual(relay.flatMap(frame => frame.items.map(item => item.text)), mode === 'public' ? ['public.'] : []);
    assert.ok(JSON.stringify(frames.filter(frame => frame.subscriptionId !== mode)).includes(mode + '.'));
  }
});

test('a binding uses the source turn for tool visibility even when it missed tool.requested', async t => {
  const frames = [], hub = new DebugObservations(async frame => frames.push(frame));
  t.after(() => hub.dispose());
  hub.subscribe({ subscriptionId: 'bound', sessionId, publicResultsOnly: true });
  const state = { run: { runId }, tokenUsageHistory: { [runId]: { sequence: 1, inputMessageId: 'user' } } };
  for (const [index, audience] of ['internal', 'user'].entries()) {
    const callId = 'call:' + audience;
    const journalEvents = [event(1, 'run.started', {}).event, event(2, 'provider.turn.settled', {
      outcome: 'completed', purpose: 'agent', orderedCallIds: [callId], outputAudience: audience,
    }).event];
    const input = { kind: 'toolProgress', sessionId, runId, callId,
      progress: { type: 'output', stream: 'stdout', offset: 0, bytes: [index] } };
    hub.accept(input, () => isPublicResult(input, { state, journalEvents }));
  }
  hub.accept(draft('no-origin', 'Unverified.'));
  hub.accept(event(3, 'run.settled', { outcome: 'completed' }));
  await nextTick();
  assert.deepEqual(frames.flatMap(frame => frame.items.map(item => item.bytes)), [[1]]);
});

test('a committed public answer with no draft is split into recoverable text instead of an opaque reference', async t => {
  const frames = [], hub = new DebugObservations(async frame => frames.push(frame));
  t.after(() => hub.dispose());
  hub.subscribe({ subscriptionId: 'bound', sessionId, publicResultsOnly: true, inputBudgetTokens: 256 });
  const content = '中🪴"\n'.repeat(400);
  hub.accept(event(1, 'message.committed', { role: 'assistant', messageId: 'msg', providerRequestId: 'request', content }),
    () => true);
  hub.accept(event(2, 'run.settled', { outcome: 'completed' }));
  await nextTick();
  const pieces = frames.flatMap(frame => frame.items);
  assert.ok(pieces.length > 1 && frames.every(frame => frame.estimatedTokens <= 256));
  assert.equal(frames.at(-1).status, 'settled');
  assert.equal(pieces.map(item => item.text).join(''), content);
  let start = 0;
  for (const item of pieces) {
    assert.ok(item.text.isWellFormed());
    assert.equal(item.kind, 'text');
    assert.equal(item.runId, runId);
    assert.equal(item.eventSequence, 1);
    assert.deepEqual(item.range, { unit: 'utf16', start, end: start + item.text.length });
    start = item.range.end;
  }
});

test('bound results fit the minimum receiver budget after JSON escaping', async t => {
  const frames = [], hub = new DebugObservations(async frame => frames.push(frame));
  t.after(() => hub.dispose());
  const subscriptionId = 'subscription-' + 'a'.repeat(32), sourceId = 'observation-' + 'b'.repeat(32);
  hub.subscribe({ subscriptionId, sessionId, runId, publicResultsOnly: true, inputBudgetTokens: 256 });
  const content = '"'.repeat(512) + '\\'.repeat(512) + '\0'.repeat(256) + '🪴甲\n\t"\\'.repeat(120);
  hub.accept(event(1, 'message.committed', { role: 'assistant', messageId: 'msg', providerRequestId: 'request', content }),
    () => true);
  hub.accept(event(2, 'run.settled', { outcome: 'completed' }));
  await nextTick();
  assert.ok(frames.length > 1);
  assert.equal(frames.at(-1).status, 'settled');
  let restored = '';
  for (const [index, frame] of frames.entries()) {
    assert.equal(frame.sequence, index + 1);
    assert.equal(frame.subscriptionId, subscriptionId);
    if (!frame.items.length) continue;
    const text = JSON.stringify({ sourceInstanceId: 'acinstance_' + 'c'.repeat(32), sourceSessionId: frame.sessionId,
      sourceRunId: frame.runId, subscriptionId, sequence: frame.sequence, items: frame.items });
    const deliveryId = sourceId + ':' + frame.sequence;
    const { payload, tokens } = observationMail({ sourceId, deliveryId, text, budgetTokens: 512 });
    assert.equal(payload.deliveryId, deliveryId);
    assert.ok(tokens <= 512);
    for (const item of JSON.parse(payload.text).items) {
      assert.ok(item.text.isWellFormed());
      assert.deepEqual(item.range, { unit: 'utf16', start: restored.length, end: restored.length + item.text.length });
      restored += item.text;
    }
  }
  assert.equal(restored, content);
});

test('first text, subsequent tools and next text are pushed as groups without duplicated draft bodies', async t => {
  const frames = [], hub = new DebugObservations(async frame => { frames.push(frame); });
  t.after(() => hub.dispose());
  hub.subscribe({ subscriptionId: 'sub', sessionId });
  hub.accept(event(1, 'provider.attempt.updated', { providerRequestId: 'request:one', providerAttemptId: 'attempt:one', phase: 'started' }));
  hub.accept(draft('attempt:one', 'Start.')); await nextTick();
  assert.equal(frames.length, 1); assert.equal(frames[0].trigger, 'firstText');
  hub.accept(draft('attempt:one', 'Start. More explanation'));
  hub.accept(event(2, 'message.committed', { role: 'assistant', providerRequestId: 'request:one', messageId: 'message:one', content: 'Start. More explanation' }));
  hub.accept(event(3, 'tool.requested', { attemptId: 'tool-attempt:one', toolName: 'fs.read', providerCallId: 'provider:one', input: { path: 'a' } }, { callId: 'call:one' }));
  hub.accept(event(4, 'tool.completed', { record: { recordId: 'record:one', attemptId: 'tool-attempt:one', output: { content: 'File A' } } }, { callId: 'call:one' }));
  await nextTick(); assert.equal(frames.length, 1, 'tools and ongoing prose remain grouped');
  hub.accept(event(5, 'provider.attempt.updated', { providerRequestId: 'request:two', providerAttemptId: 'attempt:two', phase: 'started' }));
  hub.accept(draft('attempt:two', 'Now understood.', 'request:two')); await nextTick();
  assert.equal(frames.length, 2); assert.equal(frames[1].trigger, 'textAfterTools');
  const all = frames.flatMap(frame => frame.items);
  assert.deepEqual(all.filter(item => item.kind === 'text').map(item => item.text), ['Start.', ' More explanation', 'Now understood.']);
  assert.ok(frames[1].items.some(item => item.eventType === 'tool.completed'));
  assert.equal(all.find(item => item.eventType === 'message.committed').payload.content, undefined);
  hub.accept(event(6, 'run.settled', { outcome: 'completed' })); await nextTick();
  assert.equal(frames.at(-1).status, 'settled'); assert.equal(hub.status('sub').status, 'closed');
});

test('tool output ranges survive grouping and retries remain distinct', async t => {
  const frames = [], hub = new DebugObservations(async frame => { frames.push(frame); }); t.after(() => hub.dispose());
  hub.subscribe({ subscriptionId: 'sub', sessionId, inputBudgetTokens: 256 });
  hub.accept(draft('failed-attempt', 'Partial.')); await nextTick();
  hub.accept(draft('retry-attempt', 'Retry.')); await nextTick();
  hub.accept(event(1, 'tool.requested', { attemptId: 'attempt:read', toolName: 'fs.read', input: {}, providerCallId: 'p' }, { callId: 'call:read' }));
  const progress = { kind: 'toolProgress', sessionId, runId, callId: 'call:read', progress: { type: 'output', stream: 'stdout', offset: 0, bytes: Array.from(Buffer.from('x'.repeat(2000))) } };
  hub.accept(progress); hub.accept(progress);
  hub.accept(event(2, 'run.settled', { outcome: 'completed' })); await nextTick();
  const items = frames.flatMap(frame => frame.items);
  assert.deepEqual(items.filter(item => item.kind === 'text').map(item => item.providerAttemptId), ['failed-attempt', 'retry-attempt']);
  assert.equal(items.filter(item => item.kind === 'toolOutput').reduce((n, item) => n + item.bytes.length, 0), 2000);
  assert.ok(frames.some(frame => frame.trigger === 'inputBudget'));
  assert.ok(frames.every(frame => frame.estimatedTokens <= 256));
});

test('one-second first response and 180-second maximum age use independent timers', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const frames = []; let time = 0;
  const hub = new DebugObservations(async frame => frames.push(frame), () => time); t.after(() => hub.dispose());
  hub.subscribe({ subscriptionId: 'sub', sessionId });
  hub.accept(draft('attempt', 'Incomplete sentence'));
  t.mock.timers.tick(1000); await nextTick(); assert.equal(frames.length, 1);
  hub.accept(event(1, 'tool.requested', { attemptId: 'a', toolName: 'fs.read', input: {} }, { callId: 'c' }));
  time = 180000; t.mock.timers.tick(180000); await nextTick();
  assert.equal(frames.at(-1).trigger, 'maxAge');
});

test('failed delivery reports partial observation without throwing into producers', async t => {
  const hub = new DebugObservations(async () => { throw new Error('receiver closed'); }); t.after(() => hub.dispose());
  hub.subscribe({ subscriptionId: 'sub', sessionId });
  assert.doesNotThrow(() => hub.accept(draft('attempt', 'Start.'))); await nextTick();
  const status = hub.status('sub'); assert.equal(status.status, 'failed'); assert.equal(status.coverage, 'partial');
  assert.equal(status.error.code, 'observation_send_failed');
  assert.doesNotThrow(() => hub.accept(event(1, 'run.settled', { outcome: 'completed' })));
});

test('child decisions push immediately to their task owners without changing parent journal cursors', async t => {
  const frames = [], hub = new DebugObservations(async frame => frames.push(frame)); t.after(() => hub.dispose());
  hub.subscribe({ subscriptionId: 'parent', sessionId, runId });
  hub.subscribe({ subscriptionId: 'other-run', sessionId, runId: 'run:other' });
  hub.subscribe({ subscriptionId: 'unrelated', sessionId: 'session:unrelated' });
  hub.accept(event(10, 'agent.task.created', { taskId: 'task:child', agentSessionId: 'session:child' }));
  const child = event(900, 'interaction.requested', { interactionId: 'question:child', prompt: 'Continue?', mode: 'wait' },
    { sessionId: 'session:child', runId: 'run:child', callId: 'call:question' });
  child.sessionId = 'session:child';
  hub.accept(child); await nextTick();
  assert.equal(frames.length, 0, 'a reserved task without a started child run cannot route decisions');
  hub.accept(event(11, 'agent.task.started', { taskId: 'task:child', childRunId: 'run:child' }));
  hub.accept(child); hub.accept(child); await nextTick();
  assert.equal(frames.length, 1); assert.equal(frames[0].trigger, 'decisionRequired');
  assert.equal(frames[0].subscriptionId, 'parent'); assert.equal(frames[0].lastEventSequence, 11);
  const question = frames[0].items.find(item => item.sourceSessionId === 'session:child');
  assert.equal(question.eventSequence, 900); assert.equal(question.payload.interactionId, 'question:child');
  assert.equal(question.agentRoute[0].taskId, 'task:child'); assert.equal(question.runId, 'run:child');
  hub.accept(event(12, 'agent.task.completed', { taskId: 'task:child' }));
  hub.accept({ ...child, event: { ...child.event, sequence: 901 } }); await nextTick();
  assert.equal(frames.length, 1, 'a completed task no longer routes decisions');
  assert.equal(hub.status('parent').lastEventSequence, 12);
});

test('initial running-task snapshots route nested decisions and preserve references under the input budget', async t => {
  const frames = [], hub = new DebugObservations(async frame => frames.push(frame)); t.after(() => hub.dispose());
  hub.subscribe({ subscriptionId: 'parent', sessionId, runId, inputBudgetTokens: 256 });
  hub.seedTasks({ sessionId, revision: 20, agentTasks: [{ taskId: 't1', agentSessionId: 'child', parentRunId: runId, childRunId: 'child-run', status: 'running' }] });
  hub.seedTasks({ sessionId: 'child', revision: 30, agentTasks: [{ taskId: 't2', agentSessionId: 'grandchild', parentRunId: 'child-run', childRunId: 'grandchild-run', status: 'running' }] });
  const question = event(1, 'approval.requested', { approvalId: 'approval:grandchild', description: 'x'.repeat(5000) },
    { sessionId: 'grandchild', runId: 'grandchild-run', callId: 'call:approval' });
  question.sessionId = 'grandchild'; hub.accept(question); await nextTick();
  assert.equal(frames.length, 1); assert.equal(frames[0].trigger, 'decisionRequired');
  assert.equal(frames[0].lastEventSequence, 0);
  const item = frames[0].items[0]; assert.equal(item.kind, 'eventReference');
  assert.equal(item.sourceSessionId, 'grandchild'); assert.equal(item.eventSequence, 1);
  assert.deepEqual(item.agentRoute.map(route => route.taskId), ['t2', 't1']);
  hub.accept({ ...question, event: { ...question.event, sequence: 2, runId: 'unrelated-run' } }); await nextTick();
  assert.equal(frames.length, 1);
});

test('terminal delivery backpressure reports the same failed outcome on unsubscribe and run settlement', async t => {
  for (const terminal of ['unsubscribe', 'settle', 'receiverCloses']) {
    const frames = [];
    const hub = new DebugObservations(async frame => {
      if (terminal === 'receiverCloses') throw new Error('receiver closed');
      frames.push(frame);
    });
    t.after(() => hub.dispose());
    hub.subscribe({ subscriptionId: terminal, sessionId });
    const content = 'a'.repeat(290_000);
    for (let sequence = 1; sequence <= 15; sequence++) {
      hub.accept(event(sequence, 'message.committed', {
        messageId: 'message:' + sequence, role: sequence < 15 ? 'assistant' : 'user', content,
      }));
    }
    if (terminal === 'settle') hub.accept(event(16, 'run.settled', { outcome: 'completed' }));
    const result = hub.close(terminal);
    await nextTick();
    const status = hub.status(terminal);
    assert.deepEqual([result.status, status.status, status.error.code], ['failed', 'failed', 'observation_receiver_backpressure']);
    if (terminal === 'receiverCloses') {
      assert.deepEqual(status.error.deliveryError, { code: 'observation_send_failed', message: 'Error: receiver closed' });
      assert.equal(status.error.notificationDelivered, false);
    } else {
      assert.equal(frames.at(-1)?.status, 'failed');
      assert.equal(status.error.notificationDelivered, true);
    }
  }
});

test('observation chunks account for long identities and preserve Unicode ranges', async t => {
  const frames = [], hub = new DebugObservations(async frame => frames.push(frame));
  t.after(() => hub.dispose());
  hub.subscribe({ subscriptionId: 'small', sessionId, inputBudgetTokens: 256 });
  const content = '长句🪴\n\u0000'.repeat(100);
  hub.accept(draft('attempt:' + 'a'.repeat(479), content));
  hub.close('small'); await nextTick();
  assert.equal(hub.status('small').status, 'closed');
  assert.ok(frames.length > 1 && frames.every(frame => frame.estimatedTokens <= 256));
  const pieces = frames.flatMap(frame => frame.items);
  assert.equal(pieces.map(p => p.text).join(''), content);
  let start = 0;
  for (const piece of pieces) {
    assert.ok(piece.text.isWellFormed());
    assert.deepEqual(piece.range, { unit: 'utf16', start, end: start + piece.text.length });
    start = piece.range.end;
  }
});

test('oversize observation metadata fails only the affected subscriber and reports a partial range', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  for (const input of [
    draft('attempt:' + 'a'.repeat(515), '长句🪴\n\u0000'.repeat(100)),
    draft('attempt:' + 'a'.repeat(800), 'One.'),
    event(1, 'approval.requested', { description: 'x'.repeat(2000) }, { callId: 'call:' + 'a'.repeat(800) }),
  ]) {
    const frames = [], hub = new DebugObservations(async frame => frames.push(frame));
    t.after(() => hub.dispose());
    hub.subscribe({ subscriptionId: 'small', sessionId, inputBudgetTokens: 256 });
    hub.subscribe({ subscriptionId: 'large', sessionId });
    assert.doesNotThrow(() => hub.accept(input));
    t.mock.timers.tick(1000); await nextTick();
    const small = hub.status('small');
    assert.equal(small.status, 'failed');
    assert.equal(small.error.code, 'observation_capture_budget_exceeded');
    assert.deepEqual(small.error.missingRange, { afterObservationSequence: 0, through: 'unknown' });
    assert.equal(small.coverage, 'partial');
    assert.equal(frames.filter(f => f.subscriptionId === 'small').length, 1);
    assert.equal(frames.find(f => f.subscriptionId === 'small').status, 'failed');
    assert.equal(frames.find(f => f.subscriptionId === 'large').status, 'active');
  }
});

test('idle observation and status polls never deliver model input', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const frames = [], hub = new DebugObservations(async frame => frames.push(frame));
  t.after(() => hub.dispose());
  hub.subscribe({ subscriptionId: 'idle', sessionId });
  for (let i = 0; i < 4; i++) {
    t.mock.timers.tick(180000); await nextTick();
    assert.equal(hub.status('idle').lastSentObservationSequence, 0);
  }
  hub.close('idle'); await nextTick();
  assert.deepEqual(frames, []);
});

test('missing ranges honor an in-flight send settled before the failure notification', async t => {
  for (const received of [true, false]) {
    const frames = [];
    const pending = Promise.withResolvers();
    const hub = new DebugObservations(async frame => {
      frames.push(structuredClone(frame));
      if (frame.sequence === 1) await pending.promise;
    });
    t.after(() => hub.dispose());
    hub.subscribe({ subscriptionId: 'slow', sessionId, inputBudgetTokens: 256 });
    hub.accept(draft('attempt', 'Start.'));
    await nextTick();
    assert.equal(frames.length, 1);
    hub.accept(event(1, 'approval.requested', { description: 'x'.repeat(2000) }, { callId: 'call:' + 'a'.repeat(800) }));
    assert.equal(hub.status('slow').error.missingRange.afterObservationSequence, 0);
    if (received) pending.resolve();
    else pending.reject(new Error('receiver closed'));
    await nextTick();
    const status = hub.status('slow');
    assert.equal(status.error.code, 'observation_capture_budget_exceeded');
    assert.equal(status.error.notificationDelivered, received);
    assert.equal(status.error.missingRange.afterObservationSequence, received ? 1 : 0);
    assert.deepEqual(frames.map(f => f.sequence), received ? [1, 2] : [1]);
    if (received) assert.deepEqual(frames[1].error.missingRange, status.error.missingRange);
    else assert.equal(status.error.deliveryError.code, 'observation_send_failed');
  }
});
