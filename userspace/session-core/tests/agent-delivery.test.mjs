import test from 'node:test';
import { serviceFixture, answer, call, done, completed, textOf, occurrences } from './support/agentWakeFixture.mjs';
import assert from 'node:assert/strict';
import { messageCommand, readEvents, waitUntil } from './local-agent-fixtures.mjs';
import { SessionService } from '../dist/index.js';


test('accepted child task records the parent tool first response before child start and preserves later text timing', async t => {
  const ownerId = 'session:child-first-response';
  const childStarted = Promise.withResolvers(), releaseChild = Promise.withResolvers();
  t.after(() => releaseChild.resolve());
  const fixture = await serviceFixture(t, ownerId, async function* ({ sessionId, request, turn, service }) {
    if (sessionId !== ownerId) {
      childStarted.resolve(await service.snapshot(ownerId));
      await releaseChild.promise;
      yield answer(request, 'Child evidence.');
    } else if (turn === 1) {
      yield call(request, 'root:spawn', 'agent', { action: 'spawn', name: 'Inspector', task: 'Return the evidence.', delivery: 'wait' });
    } else {
      assert.equal(turn, 2);
      yield answer(request, 'Parent report after child evidence.');
    }
    yield done(request);
  });
  await fixture.service.submit(messageCommand(ownerId, 'command:child-first-response', 'Delegate the inspection.'));
  const during = await childStarted.promise;
  releaseChild.resolve();
  const finished = await completed(fixture.service, ownerId);
  const events = await readEvents(fixture.journal, ownerId);
  const created = events.find(event => event.type === 'agent.task.created');
  const childId=created.payload.agentSessionId;
  const input=(await readEvents(fixture.journal,childId)).find(event=>event.type==='message.committed' && event.payload.role==='user');
  assert.equal(input.payload.assignmentTaskId, created.payload.taskId);
  assert.equal(input.payload.content, 'Task from agent '+ownerId+':\nReturn the evidence.');
  assert.equal((await fixture.service.snapshot(childId)).messages.find(m=>m.messageId===input.payload.messageId).assignmentTaskId,created.payload.taskId);
  assert.equal(events.find(event=>event.type==='message.committed' && event.payload.role==='user').payload.assignmentTaskId,undefined);
  const started = events.find(event => event.type === 'agent.task.started');
  const first = events.find(event => event.type === 'run.timing.updated' && event.payload.firstResponseAt);
  assert.equal(first.payload.firstResponseKind, 'tool');
  assert.ok(created.sequence < first.sequence && first.sequence < started.sequence,
    'accepted tool response must be recorded before child execution, not after child submission');
  assert.equal(during.runTimings[0].firstResponseAt, first.payload.firstResponseAt);
  assert.equal(during.runTimings[0].firstTextAt, undefined, 'child text is not parent visible text');
  const timing = finished.runTimings[0];
  assert.equal(timing.firstResponseAt, first.payload.firstResponseAt);
  assert.equal(timing.firstResponseKind, 'tool');
  assert.ok(timing.firstTextMs > timing.firstResponseMs);
  assert.ok(timing.responseElapsedMs >= timing.firstTextMs - timing.firstResponseMs);
  assert.equal(timing.coverage, 'complete');
});

test('a child question interrupts synchronous delivery while an independent reminder still fires once', async t => {
  const ownerId = 'session:independent-wake';
  const question = 'Which station should I inspect?';
  const response = 'Inspect the north station.';
  const evidence = 'North station evidence is 29.';
  const reminder = 'Review the station result again.';
  let childId;
  const fixture = await serviceFixture(t, ownerId, async function* ({ sessionId, request, turn, service }) {
    if (sessionId !== ownerId) {
      childId = sessionId;
      if (turn === 1) {
        yield call(request, 'child:question', 'agent', { action: 'send', agentId: ownerId, text: question });
      } else if (!textOf(request).includes(response)) {
        yield call(request, `child:wait:${turn}`, 'session', { action: 'wait', timeoutSeconds: 2 });
      } else {
        assert.equal(occurrences(textOf(request), response), 1);
        yield answer(request, evidence);
      }
    } else if (turn === 1) {
      yield call(request, 'root:schedule', 'session', { action: 'schedule', afterSeconds: 1.5, text: reminder });
    } else if (turn === 2) {
      yield call(request, 'root:spawn', 'agent', { action: 'spawn', name: 'Analyst', task: 'Ask which station to inspect, then report its evidence.', delivery: 'wait' });
    } else if (turn === 3) {
      assert.equal(occurrences(textOf(request), question), 1, 'the question must interrupt delivery before the child completes');
      assert.equal(textOf(request).includes(evidence), false);
      const live = await service.snapshot(ownerId);
      const task = live.agentTasks[0];
      assert.equal(task.status, 'running');
      assert.equal(task.capabilities.messaging, 'parent');
      const notification = live.activities.find(activity => activity.agent?.phase === 'updated');
      assert.equal(notification.agent.agentSessionId, childId);
      assert.equal(notification.agent.taskId, undefined, 'a member message is not a task settlement');
      yield call(request, 'root:reply', 'agent', { action: 'send', agentId: childId, text: response });
    } else if (!textOf(request).includes(evidence) || !request.messages.some(message => message.role === 'user' && message.content === reminder)) {
      yield call(request, `root:wait:${turn}`, 'session', { action: 'wait', timeoutSeconds: 2 });
    } else {
      assert.equal(occurrences(textOf(request), evidence), 1, 'interrupted synchronous delivery must later publish exactly one result');
      yield answer(request, 'The station check and scheduled review are complete.');
    }
    yield done(request);
  });
  await fixture.service.submit(messageCommand(ownerId, 'command:independent', 'Review one station and check it again later.'));
  const projection = await completed(fixture.service, ownerId);
  assert.equal(projection.agentTasks.length, 1);
  assert.equal(projection.agentTasks[0].status, 'completed');
  const events = await readEvents(fixture.journal, ownerId);
  const received = events.find(event => event.type === 'agent.message.received');
  const receipt = events.find(event => event.type === 'agent.control.completed' && event.payload.operation.action === 'send');
  assert.equal(receipt.payload.result.delivered, true);
  assert.equal(receipt.payload.result.agentId, childId);
  const sent = projection.activities.find(activity => activity.activityId === `agent:sent:${receipt.sequence}`);
  assert.equal(sent.agent.agentSessionId, childId);
  assert.equal(sent.callId, receipt.callId);
  assert.ok(projection.timeline.some(row => row.activityIds?.includes(sent.activityId)));
  const updates = projection.activities.filter(activity => activity.agent?.phase === 'updated' && !activity.callId);
  assert.equal(updates.length, 1);
  assert.equal(updates[0].sequence, received.sequence);
  assert.ok(projection.timeline.some(item => item.kind === 'toolGroup' && item.sequence === received.sequence
    && item.activityIds.includes(updates[0].activityId)));
  const archived = new SessionService(fixture.journal, { async create() { throw new Error('history_must_not_open_actor'); } });
  t.after(() => archived.dispose());
  assert.deepEqual((await archived.snapshot(ownerId)).activities.filter(activity => activity.agent),
    projection.activities.filter(activity => activity.agent), 'received updates and task completion survive journal replay');
  const fired = events.filter(event => event.type === 'wake.triggered');
  assert.equal(fired.length, 1);
  assert.ok(received.sequence < fired[0].sequence, 'an earlier message does not consume the scheduled follow-up');
  assert.equal(events.some(event => event.type === 'wake.cancelled'), false);
  const requests = fixture.requests.get(ownerId);
  for (let index = 1; index < requests.length; index += 1) {
    assert.deepEqual(requests[index].tools, requests[0].tools);
    assert.deepEqual(requests[index].messages.slice(0, requests[index - 1].messages.length), requests[index - 1].messages,
      'later evidence appends to the previously sent model view');
    assert.doesNotMatch(textOf(requests[index]), /wake\.scheduled|wake\.triggered|childRunId|"dueAt"|providerRuntimeRef/u);
  }
  assert.equal(requests.at(-1).messages.filter(message => message.role === 'user' && message.content === reminder).length, 1);
  const childCreation = (await readEvents(fixture.journal, childId))[0];
  assert.deepEqual(childCreation.payload.agentContext.capabilities, { messaging: 'parent', continuation: true, delegation: false });
});

test('cancelled and task-ended schedules do not produce late follow-up input', async t => {
  const ownerId = 'session:cancel-wake';
  let cancelledId;
  const fixture = await serviceFixture(t, ownerId, async function* ({ request, turn }) {
    if (turn === 1) yield call(request, 'schedule:cancel', 'session', { action: 'schedule', afterSeconds: 0.3, text: 'Cancelled review.' });
    else if (turn === 2) {
      cancelledId = JSON.parse(request.messages.findLast(message => message.role === 'tool').content).scheduleId;
      yield call(request, 'cancel:review', 'session', { action: 'cancelSchedule', scheduleId: cancelledId });
    } else if (turn === 3) yield call(request, 'schedule:end', 'session', { action: 'schedule', afterSeconds: 0.3, text: 'Review belonging to a finished task.' });
    else yield answer(request, 'No further review is needed.');
    yield done(request);
  });
  await fixture.service.submit(messageCommand(ownerId, 'command:cancel-wake', 'Finish the review.'));
  await completed(fixture.service, ownerId);
  const settled = await readEvents(fixture.journal, ownerId);
  await new Promise(resolve => setTimeout(resolve, 350));
  const afterDeadline = await readEvents(fixture.journal, ownerId);
  assert.equal(afterDeadline.length, settled.length, 'finished tasks release remaining timer handles');
  assert.equal(afterDeadline.filter(event => event.type === 'wake.scheduled').length, 2);
  assert.deepEqual(afterDeadline.filter(event => event.type === 'wake.cancelled').map(event => event.payload.scheduleId), [cancelledId]);
  assert.equal(afterDeadline.some(event => event.type === 'wake.triggered'), false);
});

for (const maxConcurrent of [2, 1]) test(`one response admits async child spawns independently with Todo (limit ${maxConcurrent})`, async t => {
  const ownerId = `session:spawn-batch:${maxConcurrent}`;
  let releaseChildren;
  const release = new Promise(resolve => { releaseChildren = resolve; });
  const entered = new Set(), finished = new Set();
  const fixture = await serviceFixture(t, ownerId, async function* ({ sessionId, request, turn, service, signal }) {
    if (sessionId !== ownerId) {
      entered.add(sessionId);
      await Promise.race([release, new Promise(resolve => signal.addEventListener('abort', resolve, { once: true }))]);
      signal.throwIfAborted();
      finished.add(sessionId);
      yield answer(request, `Evidence from ${sessionId}.`);
    } else if (turn === 1) {
      yield call(request, 'batch:todo', 'todo_update', { items: [{ text: 'Inspect both stations.', status: 'inProgress' }] });
      for (const name of ['North', 'South']) yield call(request, `batch:${name}`, 'agent', {
        action: 'spawn', name, task: `Read ${name} evidence.`, delivery: 'async',
      });
    } else if (turn === 2) {
      await waitUntil(() => entered.size === maxConcurrent, 'all admitted child Provider calls overlap');
      assert.equal(finished.size, 0, 'all admitted children are active before either can complete');
      const state = await service.snapshot(ownerId);
      assert.equal(state.agentTasks.length, maxConcurrent);
      if (maxConcurrent === 1) assert.match(textOf(request), /agent_concurrency_limit/u);
      releaseChildren();
      yield call(request, 'batch:wait', 'agent', { action: 'wait' });
    } else {
      const state = await service.snapshot(ownerId);
      if (state.agentTasks.some(task => task.status === 'running')) yield call(request, `batch:wait:${turn}`, 'agent', { action: 'wait' });
      else yield answer(request, 'All admitted station work is complete.');
    }
    yield done(request);
  }, { settings: { maxConcurrent } });
  t.after(() => releaseChildren());
  await fixture.service.submit(messageCommand(ownerId, 'command:batch', 'Inspect both stations in parallel.'));
  const projection = await completed(fixture.service, ownerId);
  assert.equal(projection.agentTasks.length, maxConcurrent);
  assert.ok(projection.agentTasks.every(task => task.status === 'completed'));
  assert.equal(projection.todoList.items.length, 1);
  assert.equal(projection.todoList.items[0].status, 'inProgress', 'Todo progress remains the submitted fact, not an end-of-run gate');
  const events = await readEvents(fixture.journal, ownerId);
  const controls = events.filter(event => event.type === 'agent.control.completed' || event.type === 'session.control.rejected');
  for (const providerCallId of ['batch:North', 'batch:South']) assert.equal(controls.filter(event => event.payload.providerCallId === providerCallId).length, 1);
  const errors = controls.filter(event => event.type === 'session.control.rejected');
  assert.equal(errors.length, 2 - maxConcurrent);
  if (errors.length) assert.equal(errors[0].payload.error.message, 'agent_concurrency_limit');
  const rootInput = textOf(fixture.requests.get(ownerId).at(-1));
  for (const childId of entered) assert.equal(occurrences(rootInput, `Evidence from ${childId}.`), 1);
});

for (const failCreation of [false, true]) test(`reserved child projections wait for ${failCreation ? 'failed creation' : 'the first committed run'}`,
  { timeout: 5000 }, async t => {
    const ownerId = `session:child-publication-${failCreation}`;
    const creating = Promise.withResolvers(), release = Promise.withResolvers();
    t.after(() => release.resolve());
    const { service, journal } = await serviceFixture(t, ownerId, async function* ({ sessionId, request, turn }) {
      if (sessionId === ownerId && turn === 1) {
        yield call(request, 'root:inspect', 'agent', { action: 'spawn', name: 'Inspector', task: 'Inspect one entry.', delivery: 'wait' });
      } else yield answer(request, sessionId === ownerId ? 'Inspection over.' : 'Entry inspected.');
      yield done(request);
    }, { async beforeCreate(input) {
      creating.resolve(input.sessionId);
      await release.promise;
      if (failCreation) throw new Error('host_child_creation_failed');
    } });
    // The Host also reads the unstarted child after binding its workdir, before returning from createSession.
    const create = service.createSession.bind(service);
    service.createSession = async input => {
      await create(input);
      const initial = await service.snapshot(input.sessionId);
      assert.equal(initial.run, null);
      return initial;
    };
    const append = journal.append.bind(journal);
    const acknowledging = Promise.withResolvers(), acknowledge = Promise.withResolvers();
    t.after(() => acknowledge.resolve());
    journal.append = async event => {
      if (event.type === 'agent.task.started') {
        acknowledging.resolve();
        await acknowledge.promise;
      }
      return append(event);
    };
    await service.submit(messageCommand(ownerId, 'command:child-publication', 'Delegate one check.'));
    const childId = await creating.promise;
    const reservation = (await readEvents(journal, ownerId)).find(event => event.type === 'agent.task.created');
    assert.equal(reservation.payload.agentSessionId, childId);
    const reads = Promise.allSettled(Array.from({ length: 64 }, (_, i) => i % 2
      ? service.desktopSnapshot(childId) : service.snapshot(childId, { waitForChildStart: true })));
    let settled = false;
    reads.then(() => { settled = true; });
    try {
      await assert.rejects(service.snapshot('session:unrelated-missing', { waitForChildStart: true }), /session_not_found/);
      const owner = await service.snapshot(ownerId, { waitForChildStart: true });
      assert.equal(owner.agentTasks[0].taskId, reservation.payload.taskId);
      assert.equal(settled, false, 'the child does not yet have a journal');
    } finally {
      release.resolve();
    }
    if (!failCreation) {
      await acknowledging.promise;
      try {
        await new Promise(setImmediate);
        assert.equal(settled, true, 'the child run is readable before the parent acknowledges it');
      } finally {
        acknowledge.resolve();
      }
    }
    const results = await reads;
    const task = (await completed(service, ownerId)).agentTasks[0];
    if (failCreation) {
      assert.equal(task.result.error.message, 'host_child_creation_failed');
      for (const result of results) assert.match(result.reason.message, /session_not_found/);
    } else {
      const starts = (await readEvents(journal, childId)).filter(event => event.type === 'run.started');
      assert.equal(starts.length, 1);
      assert.equal(task.childRunId, starts[0].runId);
      for (const result of results) {
        if (result.status === 'rejected') throw result.reason;
        assert.equal((result.value.projection ?? result.value).run.runId, task.childRunId);
      }
    }
  });
