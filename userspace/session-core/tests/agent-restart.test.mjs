import test from 'node:test';
import {
  serviceFixture, call, answer, done, acceptedWait, copyCommittedJournal, textOf, completed,
  occurrences,
} from './support/agentWakeFixture.mjs';
import { messageCommand, waitUntil, readEvents } from './local-agent-fixtures.mjs';
import assert from 'node:assert/strict';
import { createSessionCapabilities } from '../dist/index.js';


for (const overdue of [false, true]) test('an accepted session wait reloads with its original timer and deadline and no uncertain Provider result'
  + (overdue ? ' when both are already due' : ''), async t => {
  const ownerId = 'session:reload-scheduled-wait', reminder = 'Review the stored result after reloading.';
  const original = await serviceFixture(t, ownerId, async function* ({ request, turn }) {
    if (turn === 1) yield call(request, 'reload:schedule', 'session', { action: 'schedule', afterSeconds: 0.45, text: reminder });
    else if (turn === 2) yield call(request, 'reload:wait', 'session', { action: 'wait', timeoutSeconds: 1 });
    else yield answer(request, 'The original fixture should already have been stopped.');
    yield done(request);
  });
  await original.service.submit(messageCommand(ownerId, 'command:reload-wait', 'Review this result later.'));
  await waitUntil(async () => Boolean(acceptedWait(await readEvents(original.journal, ownerId), 'wait')), 'wait acceptance and Provider settlement');
  const captured = await readEvents(original.journal, ownerId);
  const wait = acceptedWait(captured, 'wait');
  const scheduled = captured.find(event => event.type === 'wake.scheduled');
  const sentPrefix = original.requests.get(ownerId).at(-1).messages;
  assert.equal(captured.some(event => event.type === 'wake.triggered'), false);
  assert.ok(wait.payload.result.wait.deadline > scheduled.payload.dueAt);
  const journal = await copyCommittedJournal([captured]);
  await original.service.dispose();
  // Reload may happen after both persisted deadlines. Advance only the clock;
  // do not run timer callbacks before recovery has reconciled the durable facts.
  if (overdue) t.mock.timers.enable({ apis: ['Date'], now: wait.payload.result.wait.deadline + 1 });
  const resumeRecovered = Promise.withResolvers();
  t.after(() => resumeRecovered.resolve());
  const reopened = await serviceFixture(t, ownerId, async function* ({ request }) {
    await resumeRecovered.promise;
    assert.deepEqual(request.messages.slice(0, sentPrefix.length), sentPrefix);
    assert.equal(request.messages.filter(message => message.role === 'user' && message.content === reminder).length, 1);
    assert.doesNotMatch(textOf(request), /"afterSequence"|"deadline"|provider_turn_outcome_unknown/u);
    yield answer(request, 'The scheduled review survived reloading.');
    yield done(request);
  }, { journal, reopen: true });
  await assert.rejects(reopened.service.replaceCapabilities(ownerId, createSessionCapabilities()), /session_capabilities_run_active/u);
  resumeRecovered.resolve();
  await completed(reopened.service, ownerId);
  const events = await readEvents(journal, ownerId);
  assert.equal(events.filter(event => event.type === 'wake.scheduled').length, 1);
  assert.equal(events.find(event => event.type === 'wake.scheduled').payload.dueAt, scheduled.payload.dueAt);
  assert.deepEqual(acceptedWait(events, 'wait').payload.result.wait, wait.payload.result.wait);
  const triggered = events.filter(event => event.type === 'wake.triggered');
  assert.equal(triggered.length, 1);
  assert.ok(Date.parse(triggered[0].occurredAt) >= scheduled.payload.dueAt,
    `wake occurred at ${triggered[0].occurredAt} before dueAt ${new Date(scheduled.payload.dueAt).toISOString()}`);
  assert.equal(reopened.requests.get(ownerId).length, 1);
});

for (const delivery of ['async', 'wait']) test(`reloading an accepted ${delivery === 'async' ? 'agent wait' : 'synchronous spawn'} delivers the actual child result once`, async t => {
  const ownerId = `session:reload-agent-${delivery}`, evidence = `Recovered ${delivery} child evidence.`;
  let childId;
  const original = await serviceFixture(t, ownerId, async function* ({ sessionId, request, turn }) {
    if (sessionId !== ownerId) {
      childId = sessionId;
      if (turn === 1) yield call(request, 'child:reload-wait', 'session', { action: 'wait', timeoutSeconds: 0.6 });
      else yield answer(request, evidence);
    } else if (turn === 1) yield call(request, 'owner:reload-spawn', 'agent', { action: 'spawn', name: 'Recoverable analyst',
      task: 'Wait briefly, then return the evidence.', delivery });
    else if (delivery === 'async' && turn === 2) yield call(request, 'owner:reload-wait', 'agent', { action: 'wait' });
    else yield answer(request, 'The original fixture should already have been stopped.');
    yield done(request);
  });
  await original.service.submit(messageCommand(ownerId, 'command:reload-agent', 'Obtain the child evidence.'));
  const action = delivery === 'async' ? 'wait' : 'spawn';
  await waitUntil(async () => childId && acceptedWait(await readEvents(original.journal, ownerId), action)
    && acceptedWait(await readEvents(original.journal, childId), 'wait'), 'parent and child waits are durably accepted');
  const parentEvents = await readEvents(original.journal, ownerId);
  const childEvents = await readEvents(original.journal, childId);
  assert.equal(parentEvents.some(event => event.type === 'agent.task.completed'), false);
  const journal = await copyCommittedJournal([parentEvents, childEvents]);
  await original.service.dispose();
  const resumeRecovered = Promise.withResolvers();
  t.after(() => resumeRecovered.resolve());
  const reopened = await serviceFixture(t, ownerId, async function* ({ sessionId, request }) {
    await resumeRecovered.promise;
    assert.doesNotMatch(textOf(request), /"afterSequence"|"deadline"|provider_turn_outcome_unknown/u);
    if (sessionId === ownerId) {
      assert.equal(occurrences(textOf(request), evidence), 1);
      yield answer(request, 'Recovered child evidence received.');
    } else {
      assert.equal(sessionId, childId);
      yield answer(request, evidence);
    }
    yield done(request);
  }, { journal, reopen: true });
  await assert.rejects(reopened.service.replaceCapabilities(ownerId, createSessionCapabilities()), /session_capabilities_run_active/u);
  resumeRecovered.resolve();
  const complete = await completed(reopened.service, ownerId);
  assert.equal(complete.agentTasks.length, 1);
  assert.equal(complete.agentTasks[0].status, 'completed');
  assert.equal(complete.agentTasks[0].agentSessionId, childId);
  assert.equal(reopened.requests.get(ownerId).length, 1);
  assert.equal(reopened.requests.get(childId).length, 1);
  assert.equal((await readEvents(journal, ownerId)).filter(event => event.type === 'agent.task.completed').length, 1);
});

test('reopening an ordinary inbox wait collects a child already settled before its result reached the parent', async t => {
  const owner = 'session:inbox-recovery', evidence = 'Child completed once.';
  const finishChild = Promise.withResolvers();
  let childId;
  t.after(() => finishChild.resolve());
  const original = await serviceFixture(t, owner, async function* ({ sessionId, request, turn }) {
    if (sessionId !== owner) { childId = sessionId; await finishChild.promise; yield answer(request, evidence); }
    else if (turn === 1) yield call(request, 'spawn', 'agent', { action: 'spawn', name: 'Worker', task: 'Return evidence.', delivery: 'async' });
    else if (turn === 2) yield call(request, 'wait', 'session', { action: 'wait' });
    else yield answer(request, 'Done.');
    yield done(request);
  });
  await original.service.submit(messageCommand(owner, 'command:start', 'Collect the delegated result.'));
  await waitUntil(async () => acceptedWait(await readEvents(original.journal, owner), 'wait'), 'ordinary wait committed');
  const parentCut = await readEvents(original.journal, owner);
  assert.ok(!parentCut.some(e => e.type === 'agent.task.completed'));
  finishChild.resolve();
  await completed(original.service, owner);
  const childCut = await readEvents(original.journal, childId);
  assert.equal(childCut.find(e => e.type === 'run.settled')?.payload.outcome, 'completed');
  const journal = await copyCommittedJournal([parentCut, childCut]);
  await original.service.dispose();
  const reopened = await serviceFixture(t, owner, async function* ({ sessionId, request }) {
    assert.equal(sessionId, owner, 'do not rerun the child');
    assert.equal(occurrences(textOf(request), evidence), 1);
    yield answer(request, 'Joined the original result.'); yield done(request);
  }, { journal, reopen: true });
  // Activate only the parent; no extra message, timer or explicit agent.wait.
  await assert.rejects(reopened.service.replaceCapabilities(owner, createSessionCapabilities()), /session_capabilities_run_active/u);
  await completed(reopened.service, owner);
  assert.equal(reopened.requests.get(owner).length, 1);
  assert.ok(!reopened.requests.has(childId));
  assert.equal((await readEvents(journal, owner)).filter(e => e.type === 'agent.task.completed').length, 1);
});
