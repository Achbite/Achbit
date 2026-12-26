import test from 'node:test';
import assert from 'node:assert/strict';
import { answer, call, completed, copyCommittedJournal, done, serviceFixture } from './support/agentWakeFixture.mjs';
import { messageCommand, readEvents, waitUntil } from './local-agent-fixtures.mjs';

test('recover ordinary child dispatches from both journals without replaying an assignment', async t => {
  const owner = 'session:dispatch-recovery';
  let member;
  const live = await serviceFixture(t, owner, async function* ({ sessionId, request, turn }) {
    if (sessionId !== owner) {
      member = sessionId;
      yield answer(request, 'Evidence ' + turn);
    } else if (turn === 1) {
      yield call(request, 'spawn', 'agent', { action: 'spawn', name: 'Worker', task: 'Check.', delivery: 'wait' });
    } else if (turn === 2) {
      yield call(request, 'assign', 'agent', { action: 'assign', agentId: member, task: 'Check.' });
    } else if (turn === 3) yield call(request, 'wait', 'agent', { action: 'wait' });
    else yield answer(request, 'Received.');
    yield done(request);
  });
  await live.service.submit(messageCommand(owner, 'command:delegate', 'Check twice.'));
  await completed(live.service, owner);
  const parent = await readEvents(live.journal, owner), child = await readEvents(live.journal, member);
  const [spawn, assign] = parent.filter(e => e.type === 'agent.task.created');
  const [first, second] = child.filter(e => e.type === 'run.started');
  const prior = child.slice(0, child.find(e => e.type === 'run.settled').sequence);
  const through = event => parent.slice(0, event.sequence);
  const facts = (history, task) => history.filter(e => e.payload.taskId === task.payload.taskId);
  const reopen = async (t, history, evidence, { stop, unreadable, wait } = {}) => {
    const journal = await copyCommittedJournal(evidence ? [history, evidence] : [history]);
    if (unreadable) {
      const read = journal.read.bind(journal);
      journal.read = async function* (id, ...args) {
        if (id === member) throw new Error('child evidence unavailable');
        yield* read(id, ...args);
      };
    }
    const { service, requests } = await serviceFixture(t, owner, async function* ({ request }) {
      yield answer(request, 'Received.');
      yield done(request);
    }, { journal, reopen: true, beforeCreate() { assert.fail('must not repeat dispatch'); } });
    const command = stop ? { type: 'run.cancel', runId: spawn.runId } : { type: 'session.mode.set', mode: 'full' };
    await service.submit({ schemaVersion: 'achbit.command.v3', sessionId: owner, commandId: 'command:recover', ...command });
    await waitUntil(async () => (await readEvents(journal, owner)).some(e =>
      e.type === 'run.settled' || e.type === 'run.runtime.release_failed'), 'parent recovery');
    assert.deepEqual([...requests.keys()], wait ? [owner] : []);
    return { history: await readEvents(journal, owner), journal, requests };
  };

  for (const [label, task, evidence] of [
    ['spawn before creation', spawn], ['spawn before input', spawn, child.slice(0, 1)], ['assign before input', assign, prior],
  ]) await t.test(label, async t => {
    const { history } = await reopen(t, through(task), evidence);
    const events = facts(history, task);
    assert.deepEqual(events.map(e => e.type), ['agent.task.created', 'agent.task.completed']);
    assert.equal(events[1].payload.result.outcome, 'failed');
    assert.equal(events[1].payload.result.error.code, 'agent_task_not_started');
    assert.equal(history.some(e => e.type === 'agent.closed'), task === spawn);
    assert.equal(history.at(-1).type, 'run.settled');
  });

  for (const [label, task, run, evidence] of [
    ['spawn', spawn, first, prior], ['assign', assign, second, child], ['spawn followed by a later assignment', spawn, first, child],
  ]) await t.test(label + ' recovers the matching result across two restarts', async t => {
    const { history } = await reopen(t, through(task), evidence);
    const events = facts(history, task);
    assert.deepEqual(events.map(e => e.type), ['agent.task.created', 'agent.task.started', 'agent.task.completed']);
    assert.equal(events[1].payload.childRunId, run.runId);
    assert.equal(events[2].payload.result.content, run === first ? 'Evidence 1' : 'Evidence 2');
    assert.equal(history.at(-1).payload.outcome, 'indeterminate', 'the interrupted parent turn remains unknown');
    const next = await reopen(t, history.slice(0, events[1].sequence), evidence);
    assert.deepEqual(facts(next.history, task).map(e => e.payload), events.map(e => e.payload));
    assert.equal(next.history.filter(e => e.type === 'run.runtime.released').length, 1);
  });

  await t.test('cold cancellation targets only the assigned run', async t => {
    const { history, journal } = await reopen(t, through(assign), child.slice(0, second.sequence), { stop: true });
    assert.equal(facts(history, assign).at(-1).payload.result?.outcome, 'cancelled');
    const settlements = (await readEvents(journal, member)).filter(e => e.type === 'run.settled');
    assert.deepEqual(settlements.map(e => [e.runId, e.payload.outcome]), [[first.runId, 'completed'], [second.runId, 'cancelled']]);
    assert.equal(history.at(-1).type, 'run.settled');
  });

  for (const [label, evidence] of [
    ['idle', prior], ['busy on a later assignment', child.slice(0, second.sequence)],
  ]) await t.test('a recorded wait reads the original result when the member is ' + label, async t => {
    const settled = parent.find(e => e.type === 'provider.turn.settled' && e.sequence > spawn.sequence);
    const waiting = through(settled).filter(e => !['agent.task.started', 'agent.task.completed'].includes(e.type));
    const { history, journal, requests } = await reopen(t, waiting, evidence, { wait: true });
    assert.equal((await readEvents(journal, member)).length, evidence.length);
    assert.equal(history.at(-1).payload.outcome, 'completed');
    const reply = requests.get(owner)[0].messages.find(m => m.role === 'tool' && m.providerCallId === 'spawn');
    assert.match(reply.content, /Evidence 1/);
  });

  for (const [label, messageId] of [
    ['a previous reply', child.find(e => e.type === 'run.settled').payload.finalMessageId],
    ['the task input', second.payload.inputMessageId],
  ]) await t.test('a settlement pointing to ' + label + ' cannot deliver the result', async t => {
    const evidence = structuredClone(child);
    for (const event of evidence) {
      if (event.runId === second.runId && ['run.finishing', 'run.settled'].includes(event.type)) {
        event.payload.finalMessageId = messageId;
      }
    }
    const { history } = await reopen(t, through(assign), evidence);
    assert.equal(history.at(-1).type, 'run.runtime.release_failed');
    assert.deepEqual(facts(history, assign).map(e => e.type), ['agent.task.created', 'agent.task.started']);
    const next = await reopen(t, history, child);
    assert.equal(facts(next.history, assign).at(-1).payload.result.content, 'Evidence 2');
    assert.equal(next.history.at(-1).type, 'run.settled');
  });

  for (const issue of ['unreadable', 'missing start', 'ambiguous input', 'duplicate message', 'already assigned run',
    'legacy input', 'wrong owner']) await t.test(issue + ' retains unconfirmed cleanup', async t => {
    const evidence = structuredClone(child);
    const input = evidence.find(e => e.payload.assignmentTaskId === assign.payload.taskId);
    if (issue === 'duplicate message') {
      const other = structuredClone(input);
      other.payload.assignmentTaskId = 'task:other';
      evidence.splice(evidence.indexOf(input), 0, other);
    }
    if (issue === 'already assigned run') {
      evidence.find(e => e.payload.assignmentTaskId === spawn.payload.taskId).payload.assignmentTaskId = assign.payload.taskId;
      delete input.payload.assignmentTaskId;
    }
    if (issue === 'missing start') evidence.length = second.sequence - 1;
    if (issue === 'ambiguous input') evidence.find(e => e.type === 'message.committed' && e.payload.role === 'user').payload.assignmentTaskId = assign.payload.taskId;
    if (issue === 'legacy input') delete input.payload.assignmentTaskId;
    if (issue === 'wrong owner') evidence[0].payload.agentContext.ownerSessionId = 'session:other';
    const { history } = await reopen(t, through(assign), evidence, { unreadable: issue === 'unreadable' });
    assert.equal(history.at(-1).type, 'run.runtime.release_failed');
    assert.deepEqual(facts(history, assign).map(e => e.type), ['agent.task.created']);
    const next = await reopen(t, history, child);
    assert.equal(facts(next.history, assign).at(-1).payload.result?.content, 'Evidence 2');
    assert.equal(next.history.at(-1).type, 'run.settled');
  });
});
