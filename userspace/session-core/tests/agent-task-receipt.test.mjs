import test from 'node:test';
import assert from 'node:assert/strict';
import { serviceFixture, call, answer, done, completed, copyCommittedJournal } from './support/agentWakeFixture.mjs';
import { messageCommand, readEvents, singleEvent, waitUntil } from './local-agent-fixtures.mjs';

const handoff = ['agent.task.created', 'agent.task.started', 'agent.task.completed'];

for (const lost of handoff) {
  test(`lost acknowledgement for ${lost} preserves one complete child handoff`, async t => {
    const owner = 'session:owner';
    const { service, journal, requests, releases } = await serviceFixture(t, owner,
      async function* ({ sessionId, request, turn }) {
        if (sessionId === owner && turn === 1) {
          yield call(request, 'root:spawn', 'agent',
            { action: 'spawn', name: 'worker', task: 'Say hello.', delivery: 'wait' });
        } else yield answer(request, 'hello');
        yield done(request);
      });

    let interrupted = false;
    for (const method of ['append', 'appendBatch']) {
      const append = journal[method].bind(journal);
      journal[method] = async input => {
        const result = await append(input);
        const batch = Array.isArray(input) ? input : [input];
        if (!interrupted && batch.some(event => event.sessionId === owner && event.type === lost)) {
          interrupted = true;
          throw new Error('lost_response');
        }
        return result;
      };
    }
    await service.submit(messageCommand(owner, 'command:spawn', 'Delegate'));
    await completed(service, owner);
    assert.ok(interrupted);
    const parentEvents = await readEvents(journal, owner);
    const child = singleEvent(parentEvents, 'agent.task.created').payload.agentSessionId;
    assert.deepEqual(parentEvents.map(event => event.type).filter(type => handoff.includes(type)), handoff);
    assert.deepEqual([owner, child].map(id => requests.get(id)?.length), [2, 1]);
    for (const id of [owner, child]) {
      const events = await readEvents(journal, id);
      assert.equal(releases.get(id), 1);
      assert.deepEqual(events.map(event => event.type).filter(type => type === 'run.runtime.released' || type === 'run.settled'),
        ['run.runtime.released', 'run.settled']);
      assert.equal(singleEvent(events, 'run.settled').payload.outcome, 'completed');
    }
  });
}

test('cold cleanup reconciles ordinary assignments by task without repeating a dispatch', async t => {
  const owner = 'session:dispatch';
  const source = await serviceFixture(t, owner, async function* ({ sessionId, request, turn, service }) {
    if (sessionId !== owner) yield answer(request, 'Result ' + turn);
    else if (turn === 1) yield call(request, 'one', 'agent', { action: 'spawn', name: 'Reader', task: 'Read.', delivery: 'wait' });
    else if (turn === 2) yield call(request, 'two', 'agent', { action: 'assign',
      agentId: (await service.snapshot(owner)).agentTasks[0].agentSessionId, task: 'Read again.' });
    else if (turn === 3) yield call(request, 'wait', 'agent', { action: 'wait' });
    else yield answer(request, 'Done.');
    yield done(request);
  });
  await source.service.submit(messageCommand(owner, 'command:spawn', 'Read twice.'));
  const { agentTasks } = await completed(source.service, owner);
  assert.equal(agentTasks.length, 2);
  const parent = await readEvents(source.journal, owner);
  const child = await readEvents(source.journal, agentTasks[0].agentSessionId);
  const links = parent.filter(event => event.type === 'agent.task.started');
  const starts = child.filter(event => event.type === 'run.started');
  const settled = child.filter(event => event.type === 'run.settled');
  assert.equal(starts.length, 2);
  assert.equal(parent.some(event => event.type === 'agent.capacity.settled'), false);
  for (const [index, through, expected] of [
    [0, null, 'failed'], [0, starts[0], 'cancelled'], [1, settled[0], 'failed'],
    [1, starts[1], 'cancelled'], [1, settled[1], 'completed'], [0, settled[1], 'completed'],
    [1, starts[1], 'unknown'], [1, starts[1], 'duplicate'],
  ]) {
    const link = links[index];
    const history = structuredClone(child.slice(0, child.indexOf(through) + 1));
    const ambiguous = expected === 'unknown' || expected === 'duplicate';
    if (ambiguous) {
      const input = history.find(e => e.type === 'message.committed' && e.payload.assignmentTaskId === link.payload.taskId);
      if (expected === 'duplicate') input.payload.messageId = starts[0].payload.inputMessageId;
      else delete input.payload.assignmentTaskId;
    }
    const journal = await copyCommittedJournal([parent.slice(0, parent.indexOf(link)), ...(through ? [history] : [])]);
    const restored = await serviceFixture(t, owner, async function* () { assert.fail('unexpected provider replay'); },
      { journal, reopen: true, beforeCreate() { assert.fail('unexpected child creation'); } });
    await restored.service.recoverProjectRun(owner, link.runId);
    await waitUntil(async () => ['indeterminate', 'releaseFailed'].includes((await restored.service.snapshot(owner)).run.status),
      'interrupted parent cleanup');
    const after = await restored.service.snapshot(owner);
    assert.equal(restored.requests.size, 0);
    if (ambiguous) {
      assert.equal(after.run.status, 'releaseFailed');
      assert.equal(after.terminalError.message, 'agent_task_start_identity_mismatch');
      assert.equal(after.agentTasks[index].status, 'running');
      assert.equal(after.agentTasks[index].childRunId, undefined);
      continue;
    }
    assert.equal(after.run.status, 'indeterminate', JSON.stringify(after.terminalError));
    assert.equal(after.agentTasks[index].status, expected);
    assert.equal(after.agentTasks[index].childRunId, expected === 'failed' ? undefined : starts[index].runId);
    assert.equal(after.agentChildren[0].closed, !through);
    if (expected === 'failed') assert.equal(after.agentTasks[index].result.error.code, 'agent_task_not_started');
    if (expected === 'completed') assert.equal(after.agentTasks[index].result.content, 'Result ' + (index + 1));
    const events = await readEvents(journal, owner);
    assert.equal(events.filter(e => e.type === 'agent.task.completed' && e.payload.taskId === link.payload.taskId).length, 1);
    assert.equal(singleEvent(events, 'run.settled').payload.error.code, 'provider_turn_outcome_unknown');
  }
});
