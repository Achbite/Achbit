import test from 'node:test';
import assert from 'node:assert/strict';
import { DEFAULT_USER_SETTINGS, permissionSettings, validatePermissionPatches } from '@achbit/protocol';
import {
  runtimeSnapshot, workspaceBinding, createSession, actorWith, providerEvent, emptyKernel,
  completedExecutionReply, messageCommand, waitForProjection, readEvents, fakeRunPreparation,
} from './local-agent-fixtures.mjs';
import { emptySessionState, projectSession, loopSnapshot, reduceSession } from '../dist/index.js';
import { context, reviewerPreparation, shell, shellReply } from './support/reviewerFixture.mjs';
import { prepareApprovalReview } from '../dist/local-agent/approvalReview.js';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';


test('runtime read roots use shared defaults and validate their setting shape', () => {
  assert.deepEqual(DEFAULT_USER_SETTINGS['agent.permissions.runtimeReadRoots'], []);
  assert.deepEqual(permissionSettings({})['agent.permissions.runtimeReadRoots'], []);
  assert.deepEqual(permissionSettings({ 'agent.permissions.runtimeReadRoots': ['/opt/toolchain'] })['agent.permissions.runtimeReadRoots'], ['/opt/toolchain']);
  assert.throws(() => validatePermissionPatches({ 'agent.permissions.runtimeReadRoots': '/opt/toolchain' }), /runtime_read_roots_invalid/);
  assert.throws(() => validatePermissionPatches({ 'agent.permissions.runtimeReadRoots': [42] }), /runtime_read_roots_invalid/);
  assert.throws(() => validatePermissionPatches({ 'agent.permissions.commandDenylist': [''] }), /command_denylist_invalid/);
});

test('network and external permissions accept independent review without changing other domains', () => {
  for (const key of ['agent.permissions.networkRead', 'agent.permissions.external']) {
    const defaults = permissionSettings({});
    for (const mode of ['ask', 'review', 'allow', 'deny']) {
      assert.deepEqual(permissionSettings({ [key]: mode }), { ...defaults, [key]: mode });
    }
    assert.throws(() => validatePermissionPatches({ [key]: 'invalid' }), /permission_setting_invalid/);
  }
});

test('approval review retains original user constraints without main-model summaries', () => {
  const sessionId = 'session:review-context', runId = 'run:review-context';
  const runtime = runtimeSnapshot(runId);
  const events = [
    { type: 'message.committed', payload: { messageId: 'message:old', role: 'user', content: 'Obsolete task details.' } },
    { type: 'message.committed', payload: { messageId: 'message:current', role: 'user', content: 'Run make check.' } },
    { type: 'run.started', runId, payload: { inputMessageId: 'message:current', workspaceBindings: [workspaceBinding], runtimeSnapshot: runtime } },
    { type: 'context.compacted', runId, payload: { compactionId: 'compaction:review', providerRequestId: 'provider:compaction', trigger: 'pressure', coveredThroughSequence: 3, summary: 'Keep project changes within the approved scope.' } },
    { type: 'message.committed', runId, payload: { messageId: 'message:guidance', role: 'user', content: 'Use the existing build directory.' } },
  ].map((event, index) => ({ schemaVersion: 'achbit.session-event.v5', eventId: `event:${index + 1}`, sessionId,
    sequence: index + 1, occurredAt: '2026-09-20T00:00:00.000Z', ...event }));
  const attachment = { workspaceId: 'workspace:review-attachment', displayName: 'review-notes.md' };
  const snapshot = { events, state: { ...emptySessionState(sessionId), workspaceBindings: [workspaceBinding],
    run: { runId, workspaceBindings: [workspaceBinding, attachment] } } };
  const approval = { approvalId: 'approval:review-context', runId, callId: 'call:build',
    preview: { summary: 'Run make check', effects: ['process'], logicalTargets: ['.'], authorizationContext: context } };
  const { request, receipt } = prepareApprovalReview(snapshot, runtime, approval, 'provider:review-context');
  assert.deepEqual(request.workspaceBindings, [workspaceBinding, attachment]);
  assert.deepEqual(receipt.workspaceBindings, request.workspaceBindings.map(binding => ({ itemId: binding.workspaceId, label: binding.displayName })));
  assert.throws(() => prepareApprovalReview(snapshot, runtime, { ...approval, runId: 'run:other' }, 'provider:wrong'), /approval_review_run_mismatch/);
  assert.deepEqual(receipt.reviewInput, { instructions: request.messages[0].content, content: request.messages[1].content });
  const input = JSON.parse(request.messages[1].content);
  assert.equal(input.plan, undefined);
  assert.doesNotMatch(input.contextSelection, /confirmed Plan/i);
  assert.deepEqual(input.userMessages, [
    { messageId: 'message:current', content: 'Run make check.' },
    { messageId: 'message:guidance', content: 'Use the existing build directory.' },
  ]);
  assert.deepEqual(request.tools, []);
  const { workspaceId, ...boundContext } = context;
  assert.deepEqual(input.operation, { ...boundContext, workspace: 'primary' });
  assert.deepEqual(input.requestedAccess.environment, input.operation);
  assert.equal(approval.preview.authorizationContext.workspaceId, workspaceId, 'canonical grant is unmodified');
  assert.equal(input.grant, 'thisCallOnly');
  assert.equal(request.messages[1].content.includes('Keep project changes within the approved scope.'), false);
  const longInput = structuredClone(snapshot);
  longInput.events[0].payload.content = 'Unrelated previous context. '.repeat(1000);
  const bounded = prepareApprovalReview(longInput, runtime, approval, 'provider:bounded');
  assert.equal(bounded.request.messages[1].content.includes('Unrelated previous context.'), false);
  longInput.events[1].payload.content = 'Important user constraints. '.repeat(1000);
  assert.throws(() => prepareApprovalReview(longInput, runtime, approval, 'provider:oversized'), /approval_review_context_too_large/);
});

test('review preserves corrections from the preceding and confirmed Plan source runs without selecting other runs', () => {
  const sessionId = 'session:review-history', runId = 'run:current';
  const runtime = runtimeSnapshot(runId);
  const events = [];
  const addRun = (id, input, guidance) => {
    events.push(
      { type: 'message.committed', payload: { messageId: `message:${id}`, role: 'user', content: input } },
      { type: 'run.started', runId: `run:${id}`, payload: { inputMessageId: `message:${id}` } },
      { type: 'message.committed', runId: `run:${id}`, payload: { messageId: `guidance:${id}`, role: 'user', content: guidance } },
    );
  };
  addRun('plan', 'Inspect the available data and prepare a report.', 'Use only public data in this Plan.');
  addRun('unrelated', 'An unrelated earlier task.', 'Unrelated earlier details. '.repeat(1000));
  addRun('previous', 'Prepare the report.', 'Do not access /private/customer.csv.');
  addRun('current', 'Continue the report.', 'Keep the report in the existing draft.');
  const plan = { planId: 'plan:report', revision: 1, runId: 'run:plan', title: 'Prepare a report',
    summary: 'Inspect the data.', mutationManifest: [] };
  const snapshot = { events: events.map((event, index) => ({ schemaVersion: 'achbit.session-event.v5',
    sessionId, eventId: `event:${index + 1}`, sequence: index + 1, occurredAt: '2026-09-24T00:00:00.000Z', ...event })),
    state: { ...emptySessionState(sessionId), run: { runId, workspaceBindings: [workspaceBinding] },
      plans: [plan], activePlanRef: { planId: plan.planId, revision: plan.revision } } };
  const approval = { approvalId: 'approval:history', runId, callId: 'call:read', preview: {
    summary: 'Read report data', effects: ['process'], logicalTargets: ['.'],
    operation: { toolName: 'bash', arguments: { command: 'cat /private/customer.csv' } } } };
  const before = structuredClone(snapshot);
  const packet = JSON.parse(prepareApprovalReview(snapshot, runtime, approval, 'provider:history').request.messages[1].content);
  assert.deepEqual(packet.userMessages, [
    { messageId: 'message:plan', content: 'Inspect the available data and prepare a report.' },
    { messageId: 'guidance:plan', content: 'Use only public data in this Plan.' },
    { messageId: 'message:previous', content: 'Prepare the report.' },
    { messageId: 'guidance:previous', content: 'Do not access /private/customer.csv.' },
    { messageId: 'message:current', content: 'Continue the report.' },
    { messageId: 'guidance:current', content: 'Keep the report in the existing draft.' },
  ]);
  assert.equal(packet.plan.confirmed, true);
  assert.match(packet.contextSelection, /confirmed Plan/i);
  assert.deepEqual(snapshot, before);
  const oversized = structuredClone(snapshot);
  oversized.events.find(event => event.payload.messageId === 'guidance:plan').payload.content = 'Required Plan restriction. '.repeat(1000);
  assert.throws(() => prepareApprovalReview(oversized, runtime, approval, 'provider:oversized-history'), /approval_review_context_too_large/);
});

test('review reasons survive canonical permission metadata removal without changing the operation', () => {
  const runId = 'run:reason', callId = 'call:reason';
  const operation = { toolName: 'bash', arguments: { command: 'ls /Applications' }, executionScope: 'workspace', workspaceRoot: '/workspace' };
  const original = { command: 'ls /Applications', requestNetworkPermission: 'Inspect the task service.',
    requestFileAccess: { read: ['/Applications'], reason: 'Locate the installed application.' },
    requestHostPermission: 'Inspect the host environment.' };
  const snapshot = { state: { ...emptySessionState('session:reason'), run: { runId, workspaceBindings: [workspaceBinding] } },
    events: [{ type: 'tool.requested', runId, callId, payload: { toolName: 'bash', input: original } }] };
  const approval = { approvalId: 'approval:reason', runId, callId, preview: {
    summary: 'Read application metadata', effects: ['process'], logicalTargets: ['.'], operation,
    fileAccess: { read: ['/Applications'], write: [] }, authorizationContext: context } };
  const { request } = prepareApprovalReview(snapshot, runtimeSnapshot(runId), approval, 'provider:reason');
  const packet = JSON.parse(request.messages[1].content);
  assert.deepEqual(packet.requestReason, { host: original.requestHostPermission, network: original.requestNetworkPermission,
    files: original.requestFileAccess.reason });
  assert.deepEqual(packet.operation, { ...operation, workspace: 'primary' });
  assert.deepEqual(packet.requestedAccess.fileAccess, approval.preview.fileAccess);
  assert.equal(packet.grant, 'thisCallOnly');
  assert.deepEqual(request.tools, []);
});

test('read-scope review declares the Kernel-selected lifetime without expanding its paths', () => {
  const runId = 'run:read-scope', sessionId = 'session:read-scope';
  const snapshot = { events: [], state: { ...emptySessionState(sessionId), run: { runId, workspaceBindings: [workspaceBinding] } } };
  const fileAccess = { read: ['/references/public'], write: [] };
  const approval = { approvalId: 'approval:read-scope', runId, callId: 'call:read-scope', preview: {
    summary: 'Read the supplied reference directory', effects: ['workspaceRead'], logicalTargets: ['/references/public/one.txt'],
    authorizationScope: 'runFiles', authorizationScopes: ['runFiles', 'sessionFiles'],
    reviewPolicy: { subject: 'files', mode: 'review', reviewGrant: 'runFiles' }, fileAccess,
    authorizationContext: { fileEnvironment: { workspaceId: workspaceBinding.workspaceId }, fileAccess },
  } };
  const { request } = prepareApprovalReview(snapshot, runtimeSnapshot(runId), approval, 'provider:read-scope');
  const packet = JSON.parse(request.messages[1].content);
  assert.equal(packet.grant, 'runFiles');
  assert.deepEqual(packet.requestedAccess.fileAccess, fileAccess);
  assert.match(request.messages[0].content, /exact requested read-only file scope reusable within this run and file environment/);
  assert.match(request.messages[0].content, /until revoked or the run ends/);
});

for (const decision of ['allow', 'deny', 'ask']) test(`delegated read-scope ${decision} preserves grant, receipt and settlement facts`, async t => {
  const journal = new InMemoryCommandJournal(), sessionId = `session:read-grant-${decision}`;
  await createSession(journal, sessionId, [workspaceBinding]);
  const fileAccess = { read: ['/references/public'], write: [] };
  const fileContext = { ...context, environment: { shell: '/bin/bash', executionScope: 'workspace' }, fileAccess,
    fileEnvironment: { workspaceId: workspaceBinding.workspaceId, shell: '/bin/bash' } };
  let turns = 0, reviews = 0;
  const preparation = reviewerPreparation({ tools: [shell], permissions: { 'agent.permissions.shell': 'review' } });
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    if (request.purpose === 'approvalReview') {
      reviews++;
      assert.equal(JSON.parse(request.messages[1].content).grant, 'runFiles');
      yield providerEvent(request.requestId, 'assistant.message', { content: JSON.stringify({ decision, reason: 'Review the exact read scope.' }) });
    } else if (++turns === 1) {
      yield providerEvent(request.requestId, 'tool.call', { callId: 'provider:read', name: 'bash', input: { command: 'cat /references/public/one.txt' } });
    } else {
      const current = await actor.snapshot();
      const [grant] = current.shellAuthorizations;
      if (decision === 'allow') {
        assert.equal(grant.scope, 'runFiles');
        assert.deepEqual(grant.context.fileAccess, fileAccess);
        const result = JSON.parse(request.messages.findLast(message => message.role === 'tool').content);
        assert.equal(result.grantedScope, 'runFiles');
      } else assert.equal(grant, undefined);
      yield providerEvent(request.requestId, 'assistant.message', { content: 'Read-scope check complete.' });
    }
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel({ async execute(request) {
    if (request.nonWorkspaceAuthority) {
      const reply = completedExecutionReply(request, { stdout: 'reference', stderr: '', exitCode: 0, executionScope: 'workspace' });
      if (request.nonWorkspaceAuthority.decision === 'deny') {
        reply.status = reply.record.outcome = 'denied';
        reply.record.error = { code: 'tool_effect_denied', message: 'Read scope denied.' };
        delete reply.record.output;
      }
      return reply;
    }
    return { schemaVersion: 'achbit.kernel-reply', type: 'tool.execution', requestId: request.requestId, callId: request.callId,
      status: 'approvalRequired', preview: { summary: 'Read reference files', effects: ['process'], logicalTargets: ['.'],
        approvalReviewer: 'agent', authorizationScope: 'runFiles', authorizationScopes: ['runFiles', 'sessionFiles'],
        authorizationContext: fileContext, fileAccess, reviewPolicy: { subject: 'shell', mode: 'review', reviewGrant: 'runFiles' } } };
  } }), preparation.port, `read-grant-${decision}`);
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:start', 'Read the supplied reference directory.'));
  if (decision === 'ask') {
    const state = await waitForProjection(actor, value => value.run?.status === 'waiting');
    assert.deepEqual(state.shellAuthorizations, []);
    assert.equal((await readEvents(journal, sessionId)).some(event => event.type === 'approval.resolved'), false);
    const approval = state.pendingApproval;
    await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'approval.respond', sessionId, commandId: 'command:deny',
      runId: approval.runId, callId: approval.callId, approvalId: approval.approvalId, decision: 'deny' });
  }
  const done = await waitForProjection(actor, value => value.run?.status === 'completed');
  assert.equal(reviews, 1);
  assert.deepEqual(done.shellAuthorizations, []);
  const events = await readEvents(journal, sessionId);
  const resolved = events.find(event => event.type === 'approval.resolved');
  assert.equal(resolved.payload.authorizationScope, decision === 'allow' ? 'runFiles' : undefined);
  assert.equal(resolved.payload.source, decision === 'ask' ? 'user' : 'agent');
  assert.deepEqual(projectSession(loopSnapshot(sessionId, events).state).shellAuthorizations, []);
});

test('concurrent read approvals are re-admitted after another call grants their files', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:parallel-read-grants';
  await createSession(journal, sessionId, [workspaceBinding]);
  const read = { ...shell, toolBindingRef: 'binding:read', name: 'fs.read', possibleEffects: ['workspaceRead'],
    inputSchema: { type: 'object', required: ['path'], properties: { path: { type: 'string' } } } };
  const fileAccess = { read: ['/references'], write: [] };
  let turns = 0, reviews = 0, executions = 0, deniedAdmissions = 0;
  const preparation = reviewerPreparation({ tools: [read], permissions: { 'agent.permissions.shell': 'review' } });
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    if (request.purpose === 'approvalReview') {
      reviews++;
      yield providerEvent(request.requestId, 'assistant.message', { content: '{"decision":"allow","reason":"Read this directory during the task."}' });
    } else if (++turns === 1) {
      for (const file of ['one', 'two']) yield providerEvent(request.requestId, 'tool.call', {
        callId: `provider:${file}`, name: 'fs_read', input: { path: `/references/${file}.txt` } });
    } else yield providerEvent(request.requestId, 'assistant.message', { content: 'Both references read.' });
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel({ async execute(request) {
    if ((await actor.snapshot()).shellAuthorizations.length) {
      executions++;
      return completedExecutionReply(request, { content: 'reference', truncated: false });
    }
    deniedAdmissions++;
    return { schemaVersion: 'achbit.kernel-reply', type: 'tool.execution', requestId: request.requestId, callId: request.callId,
      status: 'approvalRequired', preview: { summary: 'Read reference directory', effects: ['workspaceRead'], logicalTargets: [request.input.path],
        approvalReviewer: 'agent', authorizationScope: 'runFiles', authorizationScopes: ['runFiles', 'sessionFiles'], fileAccess,
        authorizationContext: { fileEnvironment: { workspaceId: workspaceBinding.workspaceId }, fileAccess },
        reviewPolicy: { subject: 'files', mode: 'review', reviewGrant: 'runFiles' } } };
  } }), preparation.port, 'parallel-read-grants');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:start', 'Read both supplied references.'));
  const done = await waitForProjection(actor, value => value.run?.status === 'completed');
  assert.equal(deniedAdmissions, 2, 'both initial calls reached Kernel before the first scope grant');
  assert.equal(reviews, 1, 'a stale concurrent approval must not start another review');
  assert.equal(executions, 2, 're-admission must not repeat an executed read');
  assert.deepEqual(done.shellAuthorizations, []);
  assert.equal((await readEvents(journal, sessionId)).filter(event => event.type === 'approval.requested').length, 1);
});

test('file resources preserve external targets without assigning a workspace logical path', () => {
  const sessionId = 'session:file-resources', runId = 'run:file-resources', callId = 'call:read';
  const base = { schemaVersion: 'achbit.session-event.v5', sessionId, runId, callId, occurredAt: '2026-09-20T00:00:00.000Z' };
  const requested = reduceSession(emptySessionState(sessionId), { ...base, type: 'tool.requested', eventId: 'event:request', sequence: 1,
    payload: { providerCallId: 'provider:read', toolName: 'fs.read', input: { path: '/references/notes.txt' } } });
  const reply = completedExecutionReply({ sessionId, runId, callId, input: { workspaceId: workspaceBinding.workspaceId, path: '/references/notes.txt' }, toolName: 'fs.read' }, {});
  reply.record.preparedEffect.logicalTargets = ['src/index.ts', '.', '/references/notes.txt', 'C:\\references\\notes.txt', 'https://example.com/notes'];
  const completed = reduceSession(requested, { ...base, type: 'tool.completed', eventId: 'event:completed', sequence: 2, payload: { record: reply.record } });
  assert.deepEqual(projectSession(completed).activities[0].tool.resources, [
    { kind: 'workspacePath', label: 'src/index.ts', workspaceId: workspaceBinding.workspaceId, logicalPath: 'src/index.ts' },
    { kind: 'workspacePath', label: '.', workspaceId: workspaceBinding.workspaceId, logicalPath: '.' },
    { kind: 'logicalTarget', label: '/references/notes.txt' },
    { kind: 'logicalTarget', label: 'C:\\references\\notes.txt' },
    { kind: 'url', label: 'https://example.com/notes', uri: 'https://example.com/notes' },
  ]);
});

for (const scope of ['sessionFiles', 'sessionHostShell', 'sessionNetwork', 'sessionContainer']) test(`${scope} grants and revocations survive message edits and journal recovery`, async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:file-grant-history';
  await createSession(journal, sessionId, [workspaceBinding]);
  const requests = [];
  const preparation = fakeRunPreparation({ tools: [shell], permissions: { 'agent.permissions.shell': 'ask' } });
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    requests.push(structuredClone(request));
    if (requests.length === 1) yield providerEvent(request.requestId, 'tool.call', { callId: 'provider:read', name: 'bash', input: { workspace: 'primary', command: 'cat /references/notes.txt' } });
    else yield providerEvent(request.requestId, 'assistant.message', { messageId: `message:done:${requests.length}`, content: 'Finished.' });
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel({ async execute(request) {
    if (request.nonWorkspaceAuthority) return shellReply(request);
    return { schemaVersion: 'achbit.kernel-reply', type: 'tool.execution', requestId: request.requestId, callId: request.callId,
      status: 'approvalRequired', preview: { summary: 'Read reference files', effects: ['process'], logicalTargets: ['/references/notes.txt'],
        authorizationScope: scope, authorizationScopes: [scope], approvalReviewer: 'user',
        authorizationContext: { ...context, command: request.input.command, fileAccess: { read: ['/references/notes.txt'], write: [] } } } };
  } }), preparation.port, 'file-grant-history');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:start', 'Read the original reference file.'));
  const { pendingApproval: approval } = await waitForProjection(actor, state => state.run?.status === 'waiting');
  await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'approval.respond', sessionId, commandId: 'command:approve',
    runId: approval.runId, callId: approval.callId, approvalId: approval.approvalId, decision: 'allow', authorizationScope: scope });
  const original = await waitForProjection(actor, state => state.run?.status === 'completed');
  const [grant] = original.shellAuthorizations;
  assert.equal(grant.scope, scope);
  const saved = await readEvents(journal, sessionId);
  await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'message.edit', sessionId, commandId: 'command:edit',
    messageId: original.messages[0].messageId, expectedRevision: original.revision, text: 'Use the revised reference question.' });
  const edited = await waitForProjection(actor, state => state.run?.status === 'completed' && state.run.runId !== original.run.runId);
  assert.deepEqual(edited.shellAuthorizations, [grant]);
  assert.equal(edited.activities.some(activity => activity.kind === 'run' && activity.runId === original.run.runId), false);
  assert.equal(JSON.stringify(requests.at(-1).messages).includes('Read the original reference file.'), false);
  assert.equal(requests.at(-1).messages.some(message => message.role === 'tool' || message.toolCalls?.length), false);
  assert.deepEqual((await readEvents(journal, sessionId)).slice(0, saved.length), saved);
  const revoke = await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'approval.revoke', sessionId,
    commandId: 'command:revoke', runId: grant.runId, authorityId: grant.authorityId });
  assert.equal(revoke.status, 'accepted');
  const revoked = await actor.snapshot();
  assert.deepEqual(revoked.shellAuthorizations, []);
  await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'message.edit', sessionId, commandId: 'command:edit-again',
    messageId: revoked.messages[0].messageId, expectedRevision: revoked.revision, text: 'Keep the permission revoked.' });
  const revisedAgain = await waitForProjection(actor, state => state.run?.status === 'completed' && state.run.runId !== edited.run.runId);
  assert.deepEqual(revisedAgain.shellAuthorizations, []);
  assert.deepEqual(projectSession(loopSnapshot(sessionId, await readEvents(journal, sessionId)).state), revisedAgain);
});
