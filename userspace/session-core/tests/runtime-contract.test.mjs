import test from 'node:test';
import assert from 'node:assert/strict';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import { assertRuntimeContract } from './support/runtimeContract.mjs';
import { actorWith, createSession, fakeRunPreparation, emptyKernel, workspaceBinding,
  providerEvent, messageCommand, waitForProjection, readEvents, runtimeSnapshot } from './local-agent-fixtures.mjs';

test('runtime snapshots keep project roles and reviewer outcomes mutually exclusive', () => {
  const runtime = runtimeSnapshot('run:exclusions');
  const validate = fields => assertRuntimeContract('RunRuntimeSnapshot', { ...runtime, ...fields });
  validate({});
  for (const role of [{ classicWorker: true }, { dutyReadOnly: true }]) {
    validate({ projectAssignment: true, ...role });
    assert.throws(() => validate(role), /projectAssignment/u);
  }
  const approvalReviewer = runtime.provider;
  const approvalReviewerError = { code: 'reviewer_unavailable', message: 'Reviewer unavailable' };
  validate({ approvalReviewer });
  validate({ approvalReviewerError });
  validate({ projectAssignment: true, classicWorker: true, approvalReviewer });
  validate({ projectAssignment: true, dutyReadOnly: true, approvalReviewerError });
  assert.throws(() => validate({ approvalReviewer, approvalReviewerError }), /must NOT be valid/u);
  assert.throws(() => validate({ projectAssignment: true, classicWorker: true, dutyReadOnly: true }), /must NOT be valid/u);
});

test('run and prepared tool views carry the same skill references', () => {
  const runtime = runtimeSnapshot('run:skills');
  const { extensionGenerationRef, kernelCatalogSnapshotRef, instructions, tools,
    toolPromptContributions, providerToolAliases, selectedPlugins } = runtime;
  const view = { extensionGenerationRef, kernelCatalogSnapshotRef, instructions, tools,
    toolPromptContributions, providerToolAliases, selectedPlugins };
  const skill = { uri: 'plugin://guide@local', displayName: 'Guide', shortDescription: 'Read a guide' };
  for (const [name, base] of [['RunRuntimeSnapshot', runtime], ['PreparedRequestToolView', view]]) {
    const validate = (...skillReferences) => assertRuntimeContract(name, { ...base, skillReferences });
    validate(skill, { ...skill, uri: 'plugin://plan@local', workspaceId: 'workspace:one', path: 'plan/SKILL.md' });
    for (const extra of [{ path: 'SKILL.md' }, { workspaceId: 'workspace:one' }, { uri: 'invalid' }, { unexpected: true }]) {
      assert.throws(() => validate({ ...skill, ...extra }), /skillReferences/u);
    }
  }
});

test('only Windows MXC diagnostics accept a complete MXC probe', () => {
  const mxcProbe = { tier: null, denyPaths: true, enumeratePaths: false, hostLoopbackIngress: false, nativeCapture: true };
  const validate = fields => assertRuntimeContract('SandboxDiagnostic', { v: 1, phase: 'policy', operation: 'probe',
    selectedBackend: 'windows-mxc', commandStarted: 'no', networkGranted: false, mxcProbe, ...fields });
  validate({});
  validate({ actualBackend: 'windows-mxc', mxcProbe: { ...mxcProbe, tier: 'standard' } });
  for (const fields of [{ selectedBackend: 'windows-lpac' }, { actualBackend: 'sandbox-exec' },
    { mxcProbe: { ...mxcProbe, tier: 1 } }, { mxcProbe: { ...mxcProbe, extra: true } }, { mxcProbe: {} }]) {
    assert.throws(() => validate(fields));
  }
});

test('input rejection has no execution timing', () => {
  const rejection = { sessionId: 's', runId: 'r', extensionGenerationRef: 'e', kernelCatalogSnapshotRef: 'k',
    toolBindingRef: 'b', callId: 'c', attemptId: 'a', toolName: 'fs.read', input: {}, rejectedAt: '2026-01-01T00:00:00Z',
    error: { code: 'invalid', message: 'Invalid input', issues: [] } };
  assertRuntimeContract('ToolInputRejection', rejection);
  assert.throws(() => assertRuntimeContract('ToolInputRejection', { ...rejection, timing: {} }), /timing/u);
});

test('the public schema validates Session producers and rejects missing execution identities', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:public-contract';
  await createSession(journal, sessionId, [workspaceBinding]);
  let sent;
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    sent = request;
    const text = providerEvent(request.requestId, 'text.delta', { text: 'Current contract.' });
    const completed = providerEvent(request.requestId, 'completed', {});
    assertRuntimeContract('ProviderEvent', text);
    assertRuntimeContract('ProviderEvent', completed);
    yield text; yield completed;
  } }, emptyKernel(), fakeRunPreparation().port, 'public-contract');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:public-contract', 'Inspect the current contract.'));
  const projection = await waitForProjection(actor, value => value.run?.status === 'completed');
  for (const event of await readEvents(journal, sessionId)) {
    if (event.runId) {
      const missingRun = structuredClone(event);
      delete missingRun.runId;
      assert.throws(() => assertRuntimeContract('SessionEvent', missingRun), /runId/);
    }
  }
  const missingHostedTools = structuredClone(sent);
  delete missingHostedTools.hostedTools;
  assert.throws(() => assertRuntimeContract('ProviderRequest', missingHostedTools), /hostedTools/);
  const unknownProjectionFact = { ...projection, inferredSuccess: true };
  assert.throws(() => assertRuntimeContract('SessionProjection', unknownProjectionFact), /inferredSuccess/);
});

test('message edits require a positive safe revision and can keep attachments without text', () => {
  const edit = { ...messageCommand('session:edit', 'command:edit', ''), type: 'message.edit', messageId: 'message:1' };
  const validate = expectedRevision => assertRuntimeContract('ConversationCommand', { ...edit, expectedRevision });
  validate(1);
  validate(Number.MAX_SAFE_INTEGER);
  for (const revision of [0, Number.MAX_SAFE_INTEGER + 1]) assert.throws(() => validate(revision), /expectedRevision/u);
});

test('only approval grants can carry an authorization scope', () => {
  const respond = fields => assertRuntimeContract('ConversationCommand', {
    schemaVersion: 'achbit.command.v3', type: 'approval.respond', sessionId: 's', commandId: 'c',
    runId: 'r', callId: 'call', approvalId: 'approval', ...fields,
  });
  respond({ decision: 'deny' });
  respond({ decision: 'allow' });
  respond({ decision: 'allow', authorizationScope: 'sessionFiles' });
  assert.throws(() => respond({ decision: 'deny', authorizationScope: 'sessionFiles' }), /decision/u);
});

test('submission, queued events and queued projections share the eight-reference limit', () => {
  const refs = Array.from({ length: 9 }, (_, i) => ({
    referenceId: 'ref:' + i, workspaceId: 'workspace:' + i, logicalPath: '.', displayName: 'Folder ' + i, kind: 'directory',
  }));
  const command = messageCommand('session:queue', 'command:queue', 'Queue files');
  const event = { schemaVersion: 'achbit.session-event.v5', type: 'input.queued', sessionId: command.sessionId,
    eventId: 'event:queue', runId: 'run:queue', occurredAt: '2026-01-01T00:00:00Z', sequence: 1 };
  const payload = { commandId: command.commandId, messageId: 'message:queue', text: command.text };
  const projection = { ...payload, runId: event.runId, sequence: event.sequence, createdAt: event.occurredAt,
    status: 'queued', pluginSelections: [] };
  for (const validate of [
    filesystemReferences => assertRuntimeContract('ConversationCommand', { ...command, filesystemReferences }),
    filesystemReferences => assertRuntimeContract('SessionEvent', { ...event, payload: { ...payload, filesystemReferences } }),
    filesystemReferences => assertRuntimeContract('QueuedInputProjection', { ...projection, filesystemReferences }),
  ]) {
    validate(refs.slice(0, 8));
    assert.throws(() => validate(refs), /filesystemReferences/u);
  }
});

test('provider cache counters are optional as a pair', () => {
  const validate = fields => assertRuntimeContract('ProviderTokenUsage',
    { inputTokens: 100, outputTokens: 1, contextWindowTokens: 1024, ...fields });
  validate({});
  validate({ cacheReadInputTokens: 40, cacheMissInputTokens: 60 });
  assert.throws(() => validate({ cacheReadInputTokens: 40 }), /cacheMissInputTokens/u);
  assert.throws(() => validate({ cacheMissInputTokens: 60 }), /cacheReadInputTokens/u);
});

test('host shell cleanup errors require a failed cleanup independently of the command outcome', () => {
  const validate = (tempCleanup, fields) => assertRuntimeContract('HostShellReceipt',
    { executionScope: 'host', commandOutcome: 'exited', exitCode: 1, tempCleanup, ...fields });
  validate('removed', {});
  validate('failed', {});
  for (const error of [{ cleanupOsError: 5 }, { secondaryError: { code: 'shell_cleanup_failed' } }]) {
    validate('failed', error);
    assert.throws(() => validate('removed', error), /tempCleanup/u);
  }
});
