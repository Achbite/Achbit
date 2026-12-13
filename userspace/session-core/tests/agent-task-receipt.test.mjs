import test from 'node:test';
import assert from 'node:assert/strict';
import { serviceFixture, call, answer, done, completed } from './support/agentWakeFixture.mjs';
import { messageCommand, readEvents, singleEvent } from './local-agent-fixtures.mjs';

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
