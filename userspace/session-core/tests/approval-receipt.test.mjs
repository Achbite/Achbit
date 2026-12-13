import test from 'node:test';
import assert from 'node:assert/strict';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import { reviewerPreparation, shell, shellReply, context } from './support/reviewerFixture.mjs';
import {
  actorWith, assertEventOrder, createSession, emptyKernel, messageCommand, providerEvent, readEvents,
  singleEvent, waitForProjection, workspaceBinding,
} from './local-agent-fixtures.mjs';

function interruptConfirmation(journal, commandId) {
  const lost = new Error('fixture_journal_ack_lost');
  const unavailable = new Error('fixture_read_lost');
  const commit = journal.commitCommand.bind(journal);
  const lookup = journal.readCommand.bind(journal);
  let remaining = 2;
  journal.commitCommand = async (command, events, reply) => {
    const result = await commit(command, events, reply);
    if (command.commandId === commandId) throw lost;
    return result;
  };
  journal.readCommand = async (id, key) => {
    const stored = await lookup(id, key);
    if (stored && key === commandId && remaining-- > 0) throw unavailable;
    return stored;
  };
  return [lost, unavailable, unavailable];
}

function approve(gate, sessionId, commandId) {
  return { schemaVersion: 'achbit.command.v3', type: 'approval.respond', sessionId, commandId,
    runId: gate.runId, callId: gate.callId, approvalId: gate.approvalId, decision: 'allow' };
}

for (const keepWaiting of [true, false]) {
  const action = keepWaiting ? 'keeping the ask policy' : 'approving the first of two calls';
  test(`lost commit and confirmation replies do not block the next decision after ${action}`,
    { timeout: 20_000 }, async t => {
      const sessionId = 'session:approval-receipt';
      const journal = new InMemoryCommandJournal();
      await createSession(journal, sessionId, [workspaceBinding]);
      const runtime = reviewerPreparation({ tools: [shell], contextWindowTokens: 16_384,
        permissions: { 'agent.permissions.shell': 'ask', 'agent.permissions.shellAccess': 'full' } });
      const executed = [];
      const calls = keepWaiting ? 1 : 2;
      let turns = 0;
      const actor = actorWith(journal, sessionId, { async *stream(request) {
        if (++turns <= calls) yield providerEvent(request.requestId, 'tool.call', {
          callId: `provider:check-${turns}`, name: 'bash', input: { workspace: 'primary', command: 'make check' },
        });
        else yield providerEvent(request.requestId, 'text.delta', { text: 'Done.' });
        yield providerEvent(request.requestId, 'completed', {});
      } }, emptyKernel({ async execute(request) {
        if (request.nonWorkspaceAuthority?.decision === 'allow') {
          executed.push(request.callId);
          return shellReply(request);
        }
        return { schemaVersion: 'achbit.kernel-reply', type: 'tool.execution', requestId: request.requestId,
          callId: request.callId, status: 'approvalRequired', preview: { summary: 'Run make check',
            effects: ['process'], logicalTargets: ['.'], approvalReviewer: 'user', authorizationContext: context } };
      } }), runtime.port, 'approval-receipt');
      t.after(() => actor.dispose());

      await actor.submit(messageCommand(sessionId, 'cmd:start', 'Check the workspace.'));
      const waiting = view => view.run?.waitingReason === 'approval' && view.pendingApproval;
      const first = await waitForProjection(actor, waiting);
      const command = keepWaiting
        ? { schemaVersion: 'achbit.command.v3', type: 'session.permissions.set', sessionId,
          commandId: 'cmd:first', patches: { 'agent.permissions.shell': 'ask' } }
        : approve(first.pendingApproval, sessionId, 'cmd:first');
      const failures = interruptConfirmation(journal, command.commandId);
      // The mailbox must return this error while the same Loop still needs a human response.
      await assert.rejects(actor.submit(command), error => {
        assert.deepEqual(error.errors, failures);
        return true;
      });
      assert.equal((await actor.submit(command)).status, 'replayed');
      const next = await waitForProjection(actor, view => waiting(view) && view.revision > first.revision
        && (keepWaiting || view.pendingApproval.callId !== first.pendingApproval.callId));
      assert.deepEqual(executed, keepWaiting ? [] : [first.pendingApproval.callId]);
      assert.equal((await actor.submit(approve(next.pendingApproval, sessionId, 'cmd:next'))).status, 'accepted');
      const done = await waitForProjection(actor, view => view.run?.status === 'completed');
      assert.equal(done.run.runId, first.run.runId);
      assert.deepEqual(executed, keepWaiting ? [first.pendingApproval.callId]
        : [first.pendingApproval.callId, next.pendingApproval.callId]);
      assert.equal(turns, calls + 1);
      assert.equal(runtime.released.length, 1);
      const events = await readEvents(journal, sessionId);
      const settled = singleEvent(events, 'run.settled');
      assertEventOrder(singleEvent(events, 'run.started'), singleEvent(events, 'run.runtime.released'), settled);
      assert.equal(settled.payload.outcome, 'completed');
    });
}
