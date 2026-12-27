import test from 'node:test';
import assert from 'node:assert/strict';
import { projectSessionHistory } from '../dist/local-agent/reducer.js';
import { ArchiveReader } from '../dist/local-agent/service/archiveReader.js';
import { SessionActor } from '../dist/index.js';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import {
  createSession, fakeRunPreparation, emptyKernel, workspaceBinding, providerEvent, messageCommand,
  waitForProjection, readEvents, idFactory,
} from './local-agent-fixtures.mjs';

import { context, shell, shellReply } from './support/reviewerFixture.mjs';

const sessionId = 'session:approval-reassessment';
const prompt = 'Inspect the workspace. Preserve the original inputs.';
async function interrupted(t, options = {}) {
  const journal = new InMemoryCommandJournal();
  await createSession(journal, sessionId, [workspaceBinding]);
  const runtime = fakeRunPreparation({ tools: [shell] });
  const requests = [];
  const sends = [];
  const agents = options.send && {
    async execute(runId, callId, operation) { sends.push(operation); return { status: options.send }; },
    async cancel() {}, reattach() {},
  };
  if (agents) {
    const prepare = runtime.port.prepare;
    runtime.port.prepare = async request => {
      const result = await prepare(request);
      result.runtimeSnapshot.agentToolsEnabled = true;
      result.runtimeSnapshot.subagentSettings.enabled = true;
      return result;
    };
  }
  const provider = { async *stream(request) {
    requests.push(request);
    if (agents && (requests.length === 1 || requests.length === 3)) {
      yield providerEvent(request.requestId, 'tool.call', { callId: 'provider:send', name: 'agent',
        input: { action: 'send', agentId: 'session:member', text: 'Inspect the workspace.' } });
    } else if (requests.length === (agents ? 2 : 1)) {
      for (const id of ['first', 'second']) yield providerEvent(request.requestId, 'tool.call', {
        callId: 'provider:' + id, name: 'bash', input: { workspace: 'primary', command: 'echo ' + id } });
    } else yield providerEvent(request.requestId, 'assistant.message', { content: 'Rechecked.' });
    yield providerEvent(request.requestId, 'completed', {});
  } };
  const kernel = emptyKernel({ async execute(request) {
    if (request.input.command === 'echo first') {
      if (!options.grant || request.nonWorkspaceAuthority) return shellReply(request);
      return { schemaVersion: 'achbit.kernel-reply', type: 'tool.execution', requestId: request.requestId,
        callId: request.callId, status: 'approvalRequired', preview: { summary: 'Read file', effects: ['process'],
          logicalTargets: ['/references/notes.txt'], authorizationScope: 'sessionFiles', authorizationScopes: ['sessionFiles'],
          approvalReviewer: 'user', authorizationContext: { ...context, command: request.input.command,
            fileAccess: { read: ['/references/notes.txt'], write: [] } } } };
    }
    return { schemaVersion: 'achbit.kernel-reply', type: 'tool.execution', requestId: request.requestId,
      callId: request.callId, status: 'approvalRequired', preview: { summary: 'Inspect second', effects: ['process'],
        logicalTargets: ['.'], approvalReviewer: 'user' } };
  } });
  const open = name => new SessionActor(sessionId, journal, { provider, kernel, runPreparation: runtime.port, async dispose() {} },
    { agents, nextId: idFactory(name), approvalState: options.probe ?? (async () => 'previous') });
  const first = open('initial');
  await first.submit(messageCommand(sessionId, 'command:input', prompt));
  const waiting = s => s.run?.status === 'waiting' && s.pendingApproval;
  if (options.grant) {
    const { pendingApproval } = await waitForProjection(first, waiting);
    const { callId, approvalId, runId } = pendingApproval;
    const reply = await first.submit({ schemaVersion: 'achbit.command.v3', type: 'approval.respond',
      sessionId, runId, callId, approvalId, commandId: 'command:grant', decision: 'allow', authorizationScope: 'sessionFiles' });
    assert.equal(reply.status, 'accepted');
  }
  const view = await waitForProjection(first, s => waiting(s) && s.pendingApproval.preview.summary === 'Inspect second');
  if (options.queue) await first.submit(messageCommand(sessionId, 'command:queue', options.queue));
  await first.dispose();
  const actor = open('cold');
  t.after(() => actor.dispose());
  await actor.recover();
  const command = { schemaVersion: 'achbit.command.v3', type: 'run.reassess', sessionId,
    commandId: 'command:check', runId: view.run.runId };
  return { actor, command, view, kernel, runtime, open, requests, journal, sends, events: () => readEvents(journal, sessionId) };
}

test('an old approval stays readable, rejects stale decisions and starts only one fresh run', async t => {
  const { actor, command, view, runtime, requests, events } = await interrupted(t);
  assert.equal((await actor.snapshot()).run.approvalRecovery, 'reassess');
  assert.equal((await actor.transcriptRun()).run.approvalRecovery, 'reassess');
  const { callId, approvalId } = view.pendingApproval;
  for (const decision of ['deny', 'allow']) {
    const stale = await actor.submit({ ...command, commandId: 'command:' + decision, type: 'approval.respond', callId, approvalId, decision });
    assert.equal(stale.status, 'rejected');
  }
  assert.deepEqual((await actor.snapshot()).pendingApproval, view.pendingApproval);
  assert.equal(runtime.prepared.length, 1);
  const replies = await Promise.all([actor.submit(command), actor.submit(command), actor.submit({ ...command, commandId: 'command:other' })]);
  assert.deepEqual(replies.map(r => r.status), ['accepted', 'replayed', 'rejected']);
  const final = await waitForProjection(actor, s => s.run?.status === 'completed');
  assert.notEqual(final.run.runId, command.runId);
  assert.equal(final.run.approvalRecovery, undefined);
  assert.equal(requests.length, 2);
  assert.ok(requests[1].messages.some(m => m.role === 'tool' && m.content.includes('Passed')));
  assert.ok(requests[1].messages.some(m => m.role === 'tool' && m.content.includes('notExecuted')));
  const log = await events();
  assert.equal(log.filter(e => e.type === 'input.accepted').length, 1);
  assert.equal(log.filter(e => e.type === 'approval.resolved').length, 0);
  const runs = log.filter(e => e.type === 'run.started');
  assert.equal(runs[0].payload.inputMessageId, runs[1].payload.inputMessageId);
  assert.equal(runs[1].payload.reassessedRunId, command.runId);
  assert.ok(log.find(e => e.type === 'run.settled').sequence < runs[1].sequence);
  for (const type of ['run.finishing', 'run.runtime.released']) {
    const cut = log.find(e => e.type === type).sequence;
    const archived = projectSessionHistory(sessionId, log.slice(0, cut));
    assert.equal(archived.run.status, 'releasing');
    assert.equal(archived.run.approvalRecovery, 'retry');
  }
  assert.equal(runtime.released.length, 2);
  assert.ok(requests[1].messages.some(m => m.role === 'system' && m.content.includes('fresh assessment')));
  await actor.submit(messageCommand(sessionId, 'command:other-task', 'Start an unrelated task.'));
  await waitForProjection(actor, s => s.run?.status === 'completed' && s.run.runId !== final.run.runId);
  assert.ok(!requests[2].messages.some(m => m.role === 'system' && m.content.includes('fresh assessment')));
});

for (const fault of ['blocked', 'missing', 'record', 'malformed']) test('unconfirmed restart evidence preserves the gate: ' + fault, async t => {
  const { actor, command, kernel, runtime, view } = await interrupted(t, {
    probe: async request => fault === 'missing' ? 'missing' : request.checkEvidence && fault === 'blocked' ? 'blocked' : 'previous',
  });
  if (fault === 'malformed') kernel.readRecord = async () => undefined;
  if (fault === 'record') kernel.readRecord = async () => ({ outcome: 'completed' });
  assert.equal((await actor.submit(command)).status, 'rejected');
  assert.deepEqual((await actor.snapshot()).pendingApproval, view.pendingApproval);
  assert.equal(runtime.prepared.length, 1);
  assert.equal(runtime.released.length, 0);
});

test('failed preparation keeps the original input available after another restart without repeating cleanup', async t => {
  const { actor, command, open, runtime, requests } = await interrupted(t);
  const prepare = runtime.port.prepare;
  runtime.port.prepare = async () => { throw new Error('profile_unavailable'); };
  await assert.rejects(actor.submit(command), /profile_unavailable/);
  assert.equal((await actor.snapshot()).run.approvalRecovery, 'retry');
  await actor.dispose();
  runtime.port.prepare = prepare;
  const restored = open('retry');
  t.after(() => restored.dispose());
  await restored.recover();
  assert.equal((await restored.snapshot()).run.approvalRecovery, 'retry');
  assert.equal(requests.length, 1);
  assert.equal((await restored.submit(command)).status, 'accepted');
  await waitForProjection(restored, s => s.run?.status === 'completed');
  assert.equal(runtime.released.filter(r => r.runId === command.runId).length, 1);
});

test('an unapplied instruction cannot be silently bypassed by reassessment', async t => {
  const { actor, command, requests } = await interrupted(t, { queue: 'Wait for my confirmation.' });
  const state = await actor.snapshot();
  assert.equal(state.run.approvalRecovery, 'stop');
  assert.equal(state.queuedInputs[0].text, 'Wait for my confirmation.');
  assert.equal((await actor.submit(command)).status, 'rejected');
  assert.equal(requests.length, 1);
});

test('revoking a session grant while detached never resumes the old run', async t => {
  const { actor, command, view, requests } = await interrupted(t, { grant: true });
  const { runId, authorityId } = view.shellAuthorizations[0];
  assert.equal((await actor.submit({ ...command, type: 'approval.revoke', commandId: 'command:revoke', runId, authorityId })).status, 'accepted');
  const current = await actor.snapshot();
  assert.deepEqual(current.shellAuthorizations, []);
  assert.deepEqual(current.pendingApproval, view.pendingApproval);
  assert.equal(requests.length, 1);
  assert.equal((await actor.submit(command)).status, 'accepted');
  const final = await waitForProjection(actor, state => state.run?.status === 'completed');
  assert.deepEqual(final.shellAuthorizations, []);
});

test('an accepted stop wins over a competing reassessment', async t => {
  const { actor, command, requests, events } = await interrupted(t);
  const replies = await Promise.all([actor.submit({ ...command, type: 'run.cancel', commandId: 'command:stop' }), actor.submit(command)]);
  assert.deepEqual(replies.map(r => r.status), ['accepted', 'rejected']);
  assert.equal((await actor.snapshot()).run.approvalRecovery, undefined);
  assert.equal(requests.length, 1);
  assert.equal((await events()).filter(e => e.type === 'run.runtime.released').length, 1);
});

test('failed physical cleanup blocks reassessment until a restart confirms release', async t => {
  const { actor, command, runtime, requests, open, events } = await interrupted(t);
  const release = runtime.port.release;
  runtime.port.release = async () => { throw new Error('cleanup_still_pending'); };
  assert.equal((await actor.submit(command)).status, 'rejected');
  assert.equal((await actor.snapshot()).run.status, 'releaseFailed');
  assert.equal(runtime.prepared.length, 1);
  assert.equal(requests.length, 1);
  await actor.dispose();
  runtime.port.release = release;
  const restored = open('cleanup');
  t.after(() => restored.dispose());
  await restored.recover();
  assert.equal((await restored.snapshot()).run.approvalRecovery, 'retry');
  assert.equal((await restored.submit({ ...command, commandId: 'command:again' })).status, 'accepted');
  await waitForProjection(restored, s => s.run?.status === 'completed');
  const log = await events();
  assert.equal(log.filter(e => e.type === 'run.runtime.release_failed').length, 1);
  assert.equal(log.filter(e => e.type === 'run.runtime.released').length, 2);
});

test('a transient approval lookup failure preserves readable history without poisoning the cache', async t => {
  const { journal, view } = await interrupted(t);
  const error = new Error('original approval lookup error');
  const errors = [];
  journal.historyVersion = async () => '1';
  const reader = new ArchiveReader(journal, new AbortController().signal, { failed: (id, e) => errors.push(e) },
    async () => { if (!errors.length) throw error; return 'previous'; });
  t.after(() => reader.disposeHistory());
  const first = (await reader.snapshot(sessionId)).projection;
  assert.deepEqual(first.pendingApproval, view.pendingApproval);
  assert.equal(first.run.approvalRecovery, 'stop');
  assert.deepEqual(errors, [error]);
  assert.equal((await reader.snapshot(sessionId)).projection.run.approvalRecovery, 'reassess');
});

test('reassessment cannot duplicate a successful agent message', async t => {
  const { actor, command, sends } = await interrupted(t, { send: 'delivered' });
  assert.equal(sends.length, 1);
  assert.equal((await actor.submit(command)).status, 'accepted');
  const final = await waitForProjection(actor, s => s.run?.status === 'failed');
  assert.equal(final.terminalError.code, 'provider_tool_call_duplicate');
  assert.equal(sends.length, 1);
});

test('indeterminate agent delivery allows only stopping the original task', async t => {
  const { actor, command, sends } = await interrupted(t, { send: 'indeterminate' });
  assert.equal(sends.length, 1);
  assert.equal((await actor.snapshot()).run.approvalRecovery, 'stop');
  assert.equal((await actor.submit(command)).status, 'rejected');
  assert.equal(sends.length, 1);
});
