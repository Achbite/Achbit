import test from 'node:test';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import {
  createSession, workspaceBinding, actorWith, providerEvent, emptyKernel, readEvents, messageCommand,
  waitForProjection, completedExecutionReply, fakeRunPreparation, runtimeSnapshot,
} from './local-agent-fixtures.mjs';
import { reviewerPreparation, shell, context, shellReply } from './support/reviewerFixture.mjs';
import assert from 'node:assert/strict';
import { APPROVAL_REVIEW_SCHEMA, prepareApprovalReview } from '../dist/local-agent/approvalReview.js';
import { projectSession, loopSnapshot, emptySessionState } from '../dist/index.js';


for (const mode of ['ask', 'review', 'allow']) test(`Shell ${mode} has a distinct review lifecycle`, async t => {
  const journal = new InMemoryCommandJournal(), sessionId = `session:permissions-${mode}`;
  await createSession(journal, sessionId, [workspaceBinding]);
  let agentTurns = 0, reviews = 0, executions = 0;
  const preparation = reviewerPreparation({ tools: [shell], permissions: { 'agent.permissions.shell': mode, 'agent.permissions.shellAccess': 'full' } });
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    if (request.purpose === 'approvalReview') {
      reviews++;
      assert.deepEqual(request.tools, []); assert.deepEqual(request.hostedTools, []);
      assert.equal(request.responseConstraint, 'answerOnly');
      assert.deepEqual(request.responseFormat, { name: 'execution_permission_decision', schema: APPROVAL_REVIEW_SCHEMA });
      assert.equal(request.providerRuntimeRef, 'provider-runtime:reviewer');
      assert.equal(request.profileId, 'profile:reviewer');
      assert.match(request.messages[1].content, /make check/);
      yield providerEvent(request.requestId, 'assistant.message', { content: '{"decision":"allow","reason":"The user requested this test in the delegated environment."}' });
    } else if (++agentTurns === 1) yield providerEvent(request.requestId, 'tool.call', { callId: 'provider:build', name: 'bash', input: { workspace: 'primary', command: 'make check' } });
    else yield providerEvent(request.requestId, 'assistant.message', { messageId: 'message:done', content: 'Finished.' });
    yield providerEvent(request.requestId, 'completed', request.purpose === 'approvalReview'
      ? { usage: { inputTokens: 120, outputTokens: 24, contextWindowTokens: 8192 } }
      : { usage: { inputTokens: agentTurns * 1000, outputTokens: agentTurns * 10, contextWindowTokens: 4096 } });
  } }, emptyKernel({ async execute(request) {
    if (mode !== 'allow' && !request.nonWorkspaceAuthority) return { schemaVersion: 'achbit.kernel-reply', type: 'tool.execution', requestId: request.requestId,
      callId: request.callId, status: 'approvalRequired', preview: { summary: 'Run make check', effects: ['process'], logicalTargets: ['.'],
        authorizationScope: 'runCommand', authorizationScopes: ['runCommand', 'runHostShell'], authorizationContext: context,
        approvalReviewer: mode === 'review' ? 'agent' : 'user' } };
    if (mode === 'review') {
      const afterReview = await actor.snapshot();
      assert.equal(afterReview.contextUsage.inputTokens, 1000);
      const replayed = projectSession(loopSnapshot(sessionId, await readEvents(journal, sessionId)).state);
      assert.deepEqual(replayed.contextUsage, afterReview.contextUsage);
      assert.equal(replayed.contextCompositions.find(receipt => receipt.providerRequestId === replayed.contextUsage.providerRequestId).purpose, 'agent');
    }
    executions++; return shellReply(request);
  } }), preparation.port, `permission-${mode}`);
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:start', 'Run make check.'));
  if (mode === 'ask') {
    const pending = await waitForProjection(actor, state => state.run?.status === 'waiting');
    assert.equal(reviews, 0); assert.equal(executions, 0);
    const approval = pending.pendingApproval;
    await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'approval.respond', sessionId, commandId: 'command:approve', runId: approval.runId,
      callId: approval.callId, approvalId: approval.approvalId, decision: 'allow', authorizationScope: 'runCommand' });
  }
  const completed = await waitForProjection(actor, state => state.run?.status === 'completed');
  assert.equal(executions, 1); assert.equal(reviews, mode === 'review' ? 1 : 0);
  assert.deepEqual(completed.shellAuthorizations, []);
  const events = await readEvents(journal, sessionId);
  const resolved = events.find(event => event.type === 'approval.resolved');
  if (mode === 'review') {
    assert.equal(resolved.payload.source, 'agent'); assert.equal(resolved.payload.authorizationScope, undefined);
    const usage = events.find(event => event.type === 'context.updated' && event.payload.providerRuntimeRef === 'provider-runtime:reviewer');
    assert.ok(usage);
    assert.equal(completed.tokenUsage.inputTokens, 3120);
    assert.equal(completed.contextUsage.inputTokens, 2000);
    assert.equal(completed.tokenUsage.outputTokens, 54);
  }
  else if (mode === 'allow') assert.equal(resolved, undefined);
});

for (const [key, subject, name, input] of [
  ['agent.permissions.networkRead', 'network', 'web.fetch', { url: 'https://example.com/' }],
  ['agent.permissions.external', 'external', 'computer.control', { action: 'listApps' }],
]) test(`${subject} review uses the existing reviewer lifecycle while Shell remains ask`, async t => {
  const journal = new InMemoryCommandJournal(), sessionId = `session:${subject}-review`;
  await createSession(journal, sessionId, [workspaceBinding]);
  const tool = { ...shell, name, toolBindingRef: `binding:${subject}`, possibleEffects: [subject],
    inputSchema: { type: 'object', properties: {} } };
  const preparation = reviewerPreparation({ tools: [tool], permissions: { [key]: 'review', 'agent.permissions.shell': 'ask' } });
  let turns = 0, reviews = 0, executions = 0;
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    if (request.purpose === 'approvalReview') {
      reviews++;
      const packet = JSON.parse(request.messages[1].content);
      assert.equal(packet.reviewPolicy.subject, subject);
      assert.equal(packet.reviewPolicy.mode, 'review');
      assert.equal(packet.grant, 'thisCallOnly');
      yield providerEvent(request.requestId, 'assistant.message', { content: '{"decision":"allow","reason":"This operation is within the requested task."}' });
    } else if (++turns === 1) {
      yield providerEvent(request.requestId, 'tool.call', { callId: `provider:${subject}`, name: name.replace('.', '_'), input });
    } else yield providerEvent(request.requestId, 'assistant.message', { content: 'Finished.' });
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel({ async execute(request) {
    if (!request.nonWorkspaceAuthority) return { schemaVersion: 'achbit.kernel-reply', type: 'tool.execution',
      requestId: request.requestId, callId: request.callId, status: 'approvalRequired', preview: {
        summary: name, effects: [subject], logicalTargets: ['requested-target'], approvalReviewer: 'agent',
        reviewPolicy: { subject, mode: 'review', reviewGrant: 'thisCallOnly' }, operation: { toolName: name, arguments: input },
      } };
    executions++;
    return completedExecutionReply(request, { result: 'done' });
  } }), preparation.port, `${subject}-review`);
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:start', `Perform the requested ${subject} operation.`));
  const completed = await waitForProjection(actor, state => state.run?.status === 'completed');
  assert.equal(reviews, 1); assert.equal(executions, 1);
  assert.equal(completed.effectivePermissions['agent.permissions.shell'], 'ask');
  assert.deepEqual(completed.shellAuthorizations, []);
  const resolved = (await readEvents(journal, sessionId)).find(event => event.type === 'approval.resolved');
  assert.equal(resolved.payload.source, 'agent');
  assert.equal(resolved.payload.authorizationScope, undefined);
});

for (const needsReview of [false, true]) test(`a frozen reviewer configuration error affects only an actual review: ${needsReview}`, async t => {
  const journal = new InMemoryCommandJournal(), sessionId = `session:review-config-${needsReview}`;
  await createSession(journal, sessionId, [workspaceBinding]);
  const originalError = { code: 'approval_reviewer_configuration_invalid', message: 'The selected reviewer model is unavailable.',
    diagnostics: { source: 'kernel', phase: 'prepare', category: 'input', retryable: false, causes: [{ message: 'Reviewer profile does not exist.' }] } };
  const preparation = fakeRunPreparation({ tools: [shell], permissions: { 'agent.permissions.shell': 'review' } });
  const prepare = preparation.port.prepare;
  preparation.port.prepare = async request => {
    const prepared = await prepare(request);
    prepared.runtimeSnapshot.approvalReviewerError = originalError;
    return prepared;
  };
  const requests = [];
  let executions = 0;
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    requests.push(request);
    assert.equal(request.purpose, 'agent', 'invalid reviewer configuration must not use a replacement Provider');
    if (needsReview) yield providerEvent(request.requestId, 'tool.call', { callId: 'provider:review-config', name: 'bash',
      input: { workspace: 'primary', command: 'make check' } });
    else yield providerEvent(request.requestId, 'assistant.message', { messageId: 'message:ordinary', content: 'A normal answer.' });
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel({ async execute(request) {
    if (request.nonWorkspaceAuthority) { executions++; return shellReply(request); }
    return { schemaVersion: 'achbit.kernel-reply', type: 'tool.execution', requestId: request.requestId, callId: request.callId,
      status: 'approvalRequired', preview: { summary: 'Run make check', effects: ['process'], logicalTargets: ['.'],
        approvalReviewer: 'agent', authorizationContext: context } };
  } }), preparation.port, 'review-config');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:review-config', needsReview ? 'Run make check.' : 'Answer without tools.'));
  const state = await waitForProjection(actor, value => value.run?.status === (needsReview ? 'waiting' : 'completed'));
  assert.equal(requests.length, 1);
  assert.equal(executions, 0);
  const events = await readEvents(journal, sessionId);
  assert.equal(events.some(event => event.type === 'approval.resolved'), false);
  assert.equal(events.some(event => event.type === 'context.composed' && event.payload.purpose === 'approvalReview'), false);
  if (needsReview) {
    assert.equal(state.pendingApproval.preview.review.decision, 'ask');
    assert.ok(state.pendingApproval.preview.review.reason.includes(originalError.code));
    assert.ok(state.pendingApproval.preview.review.reason.includes(originalError.message));
    const snapshot = { state: { ...emptySessionState(sessionId), run: state.run }, events: [] };
    assert.throws(() => prepareApprovalReview(snapshot, { ...runtimeSnapshot(state.run.runId), approvalReviewerError: originalError },
      state.pendingApproval, 'provider:invalid-config'), error => {
        assert.equal(error.code, originalError.code);
        assert.equal(error.message, originalError.message);
        assert.deepEqual(error.diagnostics, originalError.diagnostics);
        return true;
      });
  } else {
    assert.equal(state.messages.at(-1).content, 'A normal answer.');
    assert.equal(preparation.released.length, 1);
  }
});

for (const malformedFirst of [false, true]) test(`cancelling an independent reviewer (format retry=${malformedFirst}) never executes the command`, async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:cancel-review';
  await createSession(journal, sessionId, [workspaceBinding]);
  let startedReview;
  const started = new Promise(resolve => { startedReview = resolve; });
  const preparation = reviewerPreparation({ tools: [shell], permissions: { 'agent.permissions.shell': 'review' } });
  let executions = 0, reviews = 0;
  const actor = actorWith(journal, sessionId, { async *stream(request, signal) {
    if (request.purpose === 'approvalReview') {
      if (++reviews === 1 && malformedFirst) {
        yield providerEvent(request.requestId, 'assistant.message', { content: '{"decision":"allow","reason":"bad "quote""}' });
        yield providerEvent(request.requestId, 'completed', {});
        return;
      }
      startedReview();
      await new Promise((resolve, reject) => {
        if (signal.aborted) reject(signal.reason);
        else signal.addEventListener('abort', () => reject(signal.reason), { once: true });
      });
      return;
    }
    yield providerEvent(request.requestId, 'tool.call', { callId: 'provider:cancelled-build', name: 'bash', input: { workspace: 'primary', command: 'make check' } });
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel({ async execute(request) {
    if (request.nonWorkspaceAuthority) { executions++; return shellReply(request); }
    return { schemaVersion: 'achbit.kernel-reply', type: 'tool.execution', requestId: request.requestId, callId: request.callId,
      status: 'approvalRequired', preview: { summary: 'Run make check', effects: ['process'], logicalTargets: ['.'],
        approvalReviewer: 'agent', authorizationContext: context } };
  } }), preparation.port, 'cancel-review');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:start', 'Run make check.'));
  await started;
  const running = await actor.snapshot();
  await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'run.cancel', sessionId,
    commandId: 'command:cancel-review', runId: running.run.runId });
  const stopped = await waitForProjection(actor, state => state.run?.status === 'cancelled');
  assert.equal(stopped.terminalError, null);
  assert.equal(stopped.failureSnapshot ?? null, null);
  assert.equal(stopped.pendingApproval, null);
  assert.equal(executions, 0);
  const events = await readEvents(journal, sessionId);
  assert.equal(reviews, malformedFirst ? 2 : 1);
  const review = events.filter(event => event.type === 'provider.turn.settled' && event.payload.purpose === 'approvalReview').at(-1);
  assert.equal(review.payload.providerRuntimeRef, 'provider-runtime:reviewer');
  assert.equal(review.payload.outcome, 'cancelled');
  assert.equal('error' in review.payload, false);
  assert.equal(events.some(event => event.type === 'approval.resolved'), false);
  assert.equal(preparation.released.length, 1);
});
