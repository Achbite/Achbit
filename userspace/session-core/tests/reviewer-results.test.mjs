import test from 'node:test';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import assert from 'node:assert/strict';
import {
  createSession, workspaceBinding, actorWith, providerEvent, emptyKernel, messageCommand,
  waitForProjection, readEvents,
} from './local-agent-fixtures.mjs';
import { reviewerPreparation, shell, shellReply, context } from './support/reviewerFixture.mjs';
import { projectSession, loopSnapshot } from '../dist/index.js';
import { decodeApprovalReview } from '../dist/local-agent/approvalReview.js';


for (const result of ['not JSON', '{"decision":"ask","reason":"Script contents are unknown."}',
  ...['allow', 'deny', 'ask'].map(decision => JSON.stringify({ decision: [decision], reason: 'Malformed decision type.' })),
]) test(`unresolved review retains a user decision: ${result}`, async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:review-uncertain';
  const appendBatch = journal.appendBatch.bind(journal);
  journal.appendBatch = async events => {
    assert.ok(events.length > 0, 'the Session store rejects empty event batches');
    return await appendBatch(events);
  };
  await createSession(journal, sessionId, [workspaceBinding]);
  let executions = 0, reviews = 0;
  const prep = reviewerPreparation({ tools: [shell], permissions: { 'agent.permissions.shell': 'review', 'agent.permissions.shellAccess': 'full' } });
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    if (request.purpose === 'approvalReview') {
      reviews++;
      yield providerEvent(request.requestId, 'assistant.message', { content: result });
    }
    else yield providerEvent(request.requestId, 'tool.call', { callId: 'provider:script', name: 'bash', input: { workspace: 'primary', command: 'make check' } });
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel({ async execute(request) {
    if (request.nonWorkspaceAuthority) { executions++; return shellReply(request); }
    return { schemaVersion: 'achbit.kernel-reply', type: 'tool.execution', requestId: request.requestId, callId: request.callId,
      status: 'approvalRequired', preview: { summary: 'Script request', effects: ['process'], logicalTargets: ['.'], approvalReviewer: 'agent', authorizationContext: context } };
  } }), prep.port, 'uncertain');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:start', 'Run the script.'));
  const waiting = await waitForProjection(actor, state => state.run?.status === 'waiting');
  assert.equal(waiting.pendingApproval.preview.review.decision, 'ask');
  assert.ok(waiting.pendingApproval.preview.review.reason); assert.equal(executions, 0);
  const events = await readEvents(journal, sessionId);
  assert.equal(events.some(event => event.type === 'approval.resolved'), false);
  const validAsk = result.startsWith('{"decision":"ask"');
  assert.equal(reviews, validAsk ? 1 : 2, 'only invalid format gets one further review');
  if (!validAsk) {
    const failures = events.filter(event => event.type === 'approval.reviewed');
    assert.equal(failures.length, 2);
    for (const event of failures) {
      assert.equal(event.payload.decision, 'ask');
      assert.match(event.payload.reason, /approval_review_invalid/);
      assert.ok(event.payload.reason.endsWith(result));
    }
  }
});

for (const decision of ['allow', 'deny', 'ask']) test(`one malformed review recovers to ${decision} without changing the operation`, async t => {
  const journal = new InMemoryCommandJournal(), sessionId = `session:format-recovery-${decision}`;
  await createSession(journal, sessionId, [workspaceBinding]);
  const prep = reviewerPreparation({ tools: [shell], permissions: { 'agent.permissions.shell': 'review' } });
  const requests = [];
  let agentTurns = 0, executions = 0, denied = 0;
  const invalid = '{"decision":"allow","reason":"Click "Name""}';
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    if (request.purpose === 'approvalReview') {
      requests.push(request);
      yield providerEvent(request.requestId, 'assistant.message', { content: requests.length === 1 ? invalid
        : JSON.stringify({ decision, reason: 'Reviewed the original operation.' }) });
    } else if (++agentTurns === 1) {
      yield providerEvent(request.requestId, 'tool.call', { callId: 'provider:format', name: 'bash', input: { workspace: 'primary', command: 'make check' } });
    } else yield providerEvent(request.requestId, 'assistant.message', { messageId: 'message:done', content: 'Finished.' });
    yield providerEvent(request.requestId, 'completed', { usage: { inputTokens: 100, outputTokens: 20,
      contextWindowTokens: request.purpose === 'approvalReview' ? 8192 : 4096 } });
  } }, emptyKernel({ async execute(request) {
    if (!request.nonWorkspaceAuthority) return { schemaVersion: 'achbit.kernel-reply', type: 'tool.execution', requestId: request.requestId,
      callId: request.callId, status: 'approvalRequired', preview: { summary: 'Run make check', effects: ['process'], logicalTargets: ['.'],
        approvalReviewer: 'agent', authorizationContext: context } };
    const reply = shellReply(request);
    if (request.nonWorkspaceAuthority.decision === 'deny') {
      denied++;
      reply.record.outcome = 'denied';
      reply.record.error = { code: 'permission_denied', message: 'Review denied the operation.' };
    } else executions++;
    return reply;
  } }), prep.port, 'format-recovery');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:start', 'Run make check, without changing the command.'));
  const state = await waitForProjection(actor, state => state.run?.status === (decision === 'ask' ? 'waiting' : 'completed'));
  assert.equal(requests.length, 2);
  assert.notEqual(requests[0].requestId, requests[1].requestId);
  assert.deepEqual(requests[0].messages[1], requests[1].messages[1], 'original user, operation, evidence and permissions remain identical');
  assert.deepEqual(requests[0].responseFormat, requests[1].responseFormat);
  assert.deepEqual(requests[1].tools, []);
  assert.match(requests[1].messages[0].content, /previous response did not satisfy/);
  assert.equal(executions, decision === 'allow' ? 1 : 0);
  assert.equal(denied, decision === 'deny' ? 1 : 0);
  const events = await readEvents(journal, sessionId);
  const reviews = events.filter(event => event.type === 'provider.turn.settled' && event.payload.purpose === 'approvalReview');
  assert.deepEqual(reviews.map(event => event.payload.outcome), ['completed', 'completed'], 'format failure does not falsify a completed Provider request');
  const verdicts = events.filter(event => event.type === 'approval.reviewed');
  assert.deepEqual(verdicts.map(event => event.payload.decision), ['ask', decision]);
  assert.ok(verdicts[0].payload.reason.endsWith(invalid));
  assert.equal(events.filter(event => event.type === 'context.updated' && requests.some(request => request.requestId === event.payload.providerRequestId)).length, 2);
  assert.equal(verdicts.at(-1).payload.providerRequestId, requests[1].requestId);
  const review = { decision, reason: 'Reviewed the original operation.' };
  assert.deepEqual(state.activities.find(activity => activity.kind === 'approval').approvalReview, review,
    'the latest reason remains in history after automatic resolution or user handoff');
  const replayed = projectSession(loopSnapshot(sessionId, events).state);
  assert.deepEqual(replayed.activities.find(activity => activity.kind === 'approval').approvalReview, review);
  assert.equal(events.some(event => event.type === 'run.waiting'), decision === 'ask', 'format recovery does not enter a human wait');
  if (decision === 'ask') assert.equal(state.pendingApproval.preview.review.decision, 'ask');
});

test('format diagnostics retain the parser error and a bounded original response', () => {
  const invalid = '{"decision":"allow","reason":"' + 'x'.repeat(6000);
  assert.throws(() => decodeApprovalReview(invalid), error => {
    assert.equal(error.code, 'approval_review_invalid');
    assert.equal(error.diagnostics.phase, 'approvalReview');
    assert.ok(error.diagnostics.causes[0].message.length > 0);
    assert.ok(error.diagnostics.causes[1].message.startsWith(invalid.slice(0, 4096)));
    assert.match(error.diagnostics.causes[1].message, /response truncated/);
    assert.ok(error.diagnostics.causes[1].message.length < 4200);
    return true;
  });
});

for (const nextMode of ['ask', 'allow']) for (const malformed of [false, true]) test(`changing Shell to ${nextMode} during review (malformed=${malformed}) applies before execution`, async t => {
  const journal = new InMemoryCommandJournal(), sessionId = `session:change-${nextMode}`;
  await createSession(journal, sessionId, [workspaceBinding]);
  let startReview, releaseReview;
  const started = new Promise(resolve => { startReview = resolve; });
  const released = new Promise(resolve => { releaseReview = resolve; });
  let turns = 0, reviews = 0, executions = 0;
  const preparation = reviewerPreparation({ tools: [shell], permissions: { 'agent.permissions.shell': 'review', 'agent.permissions.shellAccess': 'full' } });
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    if (request.purpose === 'approvalReview') {
      reviews++; startReview(); await released;
      yield providerEvent(request.requestId, 'assistant.message', { content: malformed ? 'not JSON'
        : '{"decision":"allow","reason":"The requested command fits the delegated scope."}' });
    } else if (++turns === 1) yield providerEvent(request.requestId, 'tool.call', { callId: 'provider:change', name: 'bash', input: { workspace: 'primary', command: 'make check' } });
    else yield providerEvent(request.requestId, 'assistant.message', { messageId: 'message:done', content: 'Done.' });
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel({ async execute(request) {
    const changes = (await readEvents(journal, sessionId)).filter(event => event.type === 'session.permissions.updated');
    const mode = changes.at(-1)?.payload.patches['agent.permissions.shell'] ?? 'review';
    if (mode === 'allow' || mode === 'review' && request.nonWorkspaceAuthority) { executions++; return shellReply(request); }
    return { schemaVersion: 'achbit.kernel-reply', type: 'tool.execution', requestId: request.requestId, callId: request.callId,
      status: 'approvalRequired', preview: { summary: 'Run make check', effects: ['process'], logicalTargets: ['.'],
        approvalReviewer: mode === 'review' ? 'agent' : 'user', authorizationContext: context,
        ...(request.nonWorkspaceAuthority ? { revalidation: { authorityId: request.nonWorkspaceAuthority.authorityId, reason: 'revoked' } } : {}) } };
  } }), preparation.port, 'change');
  t.after(() => { releaseReview(); actor.dispose(); });
  await actor.submit(messageCommand(sessionId, 'command:start', 'Run make check.'));
  await started;
  await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'session.permissions.set', sessionId,
    commandId: 'command:change', patches: { 'agent.permissions.shell': nextMode } });
  releaseReview();
  const state = await waitForProjection(actor, state => state.run?.status === (nextMode === 'ask' ? 'waiting' : 'completed'));
  assert.equal(reviews, 1); assert.equal(executions, nextMode === 'ask' ? 0 : 1);
  assert.equal((await readEvents(journal, sessionId)).some(event => event.type === 'approval.resolved' && event.payload.source === 'agent'), false,
    'A permission change stops the obsolete review; current Kernel admission decides whether execution is allowed.');
  if (nextMode === 'ask') {
    assert.equal(state.pendingApproval.preview.approvalReviewer, 'user');
    assert.equal(state.activities.filter(activity => activity.kind === 'approval' && activity.status === 'waiting').length, 1);
  }
});
