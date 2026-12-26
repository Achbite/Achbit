import test from 'node:test';
import assert from 'node:assert/strict';
import { isHostShellReceipt } from '@achbit/protocol';
import { decodeProviderUsage } from '../dist/local-agent/provider/events.js';
import { queuedInput } from '../dist/local-agent/reducer/session.js';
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

const command = { schemaVersion: 'achbit.command.v3', commandId: 'command:1', sessionId: 'session:1' };
const event = { schemaVersion: 'achbit.session-event.v5', sessionId: command.sessionId, runId: 'run:1',
  eventId: 'event:1', sequence: 3, occurredAt: '2026-01-01T00:00:00Z' };

test('message edits require a positive safe revision', () => {
  const edit = expectedRevision => assertRuntimeContract('ConversationCommand', {
    ...command, type: 'message.edit', messageId: 'message:1', text: 'Revised', expectedRevision,
  });
  edit(1);
  edit(Number.MAX_SAFE_INTEGER);
  for (const invalid of [0, -1, 1.5, Number.MAX_SAFE_INTEGER + 1]) {
    assert.throws(() => edit(invalid), /expectedRevision/);
  }
});

for (const type of ['approval.respond', 'approval.resolved']) {
  test(`${type} carries a scope only when granting access`, () => {
    const validate = fields => {
      const decision = { approvalId: 'approval:1', ...fields };
      if (type === 'approval.respond') {
        assertRuntimeContract('ConversationCommand', { ...command, type, runId: event.runId, callId: 'call:1', ...decision });
      } else {
        assertRuntimeContract('SessionEvent', { ...event, type, callId: 'call:1',
          payload: { ...decision, commandId: command.commandId, authorityId: 'authority:1' } });
      }
    };
    validate({ decision: 'deny' });
    validate({ decision: 'allow' });
    validate({ decision: 'allow', authorizationScope: 'sessionFiles' });
    assert.throws(() => validate({ decision: 'deny', authorizationScope: 'sessionFiles' }), /decision|authorizationScope/);
  });
}

test('queued events and their replayed projections agree on the file limit', async t => {
  const input = { ...event, type: 'input.queued', payload: {
    commandId: command.commandId, messageId: 'message:queued', text: 'Queued',
  } };
  const files = Array.from({ length: 9 }, (_, i) => ({
    referenceId: 'ref:' + i, workspaceId: 'workspace:1', logicalPath: i + '.txt',
    displayName: i + '.txt', kind: 'file', byteLength: 10, mediaType: 'text/plain',
  }));
  const withFiles = count => ({ ...input, payload: { ...input.payload, filesystemReferences: files.slice(0, count) } });
  await t.test('event', () => {
    assertRuntimeContract('SessionEvent', input);
    assertRuntimeContract('SessionEvent', withFiles(8));
    assert.throws(() => assertRuntimeContract('SessionEvent', withFiles(9)), /filesystemReferences/);
  });
  await t.test('projection', () => {
    const previous = queuedInput(input, 'notApplied');
    assert.deepEqual(previous.filesystemReferences, []);
    assertRuntimeContract('QueuedInputProjection', previous);
    assertRuntimeContract('QueuedInputProjection', queuedInput(withFiles(8), 'queued'));
    assert.throws(() => assertRuntimeContract('QueuedInputProjection', queuedInput(withFiles(9), 'queued')), /filesystemReferences/);
  });
});

test('provider completion reports cache counts together and checks their sum at runtime', () => {
  const validate = fields => {
    const data = { usage: { inputTokens: 5, outputTokens: 1, contextWindowTokens: 10, ...fields } };
    assertRuntimeContract('ProviderEvent', providerEvent('request:usage', 'completed', data));
    return data;
  };
  for (const fields of [{}, { cacheReadInputTokens: 0, cacheMissInputTokens: 5 }]) {
    const data = validate(fields);
    assert.deepEqual(decodeProviderUsage(data, false), data.usage);
  }
  const mismatch = validate({ cacheReadInputTokens: 1, cacheMissInputTokens: 5 });
  assert.throws(() => decodeProviderUsage(mismatch, false), /partition/);
  for (const partial of [{ cacheReadInputTokens: 0 }, { cacheMissInputTokens: 5 }]) {
    assert.throws(() => validate(partial), /cache(Read|Miss)InputTokens/);
  }
});

test('Host shell cleanup diagnostics only accompany failed cleanup', () => {
  const receipt = { executionScope: 'host', commandOutcome: 'exited', exitCode: 0 };
  const diagnostics = { cleanupOsError: 13, secondaryError: { code: 'shell_cleanup_failed' } };
  assertRuntimeContract('HostShellReceipt', { ...receipt, tempCleanup: 'removed' });
  assertRuntimeContract('HostShellReceipt', { ...receipt, tempCleanup: 'failed' });
  for (const fields of [{ cleanupOsError: 13 }, { secondaryError: diagnostics.secondaryError }, diagnostics]) {
    const failed = { ...receipt, tempCleanup: 'failed', ...fields };
    const removed = { ...failed, tempCleanup: 'removed' };
    assert.equal(isHostShellReceipt(failed), true);
    assertRuntimeContract('HostShellReceipt', failed);
    assert.equal(isHostShellReceipt(removed), false);
    assert.throws(() => assertRuntimeContract('HostShellReceipt', removed), /tempCleanup|cleanupOsError|secondaryError/);
  }
  assert.throws(() => assertRuntimeContract('HostShellReceipt', { ...receipt, tempCleanup: 'failed', exitCode: null }), /exitCode/);
});
