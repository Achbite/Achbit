import test from 'node:test';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import {
  createSession, fakeRunPreparation, providerEvent, actorWith, emptyKernel, messageCommand, waitUntil,
  waitForProjection, readEvents, singleEvent, assertEventOrder, waitForAbort, workspaceBinding,
  indeterminateExecutionRecord,
} from './local-agent-fixtures.mjs';
import assert from 'node:assert/strict';


test('cancel and service disposal close their owned runtime boundaries in order', async () => {
  await verifyWaitingCancelRelease();
  await verifyComposedDisposeRelease();
  await verifyExecutingToolDisposeCleanup();
});

test('an escaped Loop fault remains Session-local and releases its runtime', async () => {
  const baseJournal = new InMemoryCommandJournal();
  const failingSessionId = 'session:contained-loop-failure';
  const healthySessionId = 'session:healthy-after-loop-failure';
  const journal = {
    subscribePermissions: (...args) => baseJournal.subscribePermissions(...args),
    createSession: (input) => baseJournal.createSession(input),
    assertSessionsDeletable: ids => baseJournal.assertSessionsDeletable(ids),
    deleteSession: (sessionId) => baseJournal.deleteSession(sessionId),
    append: (event) => baseJournal.append(event),
    appendBatch(events) {
      if (events.some((event) => (
        event.sessionId === failingSessionId && event.type === 'provider.turn.settled'
      ))) throw new Error('fixture_journal_settlement_failed');
      return baseJournal.appendBatch(events);
    },
    read: (sessionId, afterSequence) => baseJournal.read(sessionId, afterSequence),
    readCommand: (sessionId, commandId) => baseJournal.readCommand(sessionId, commandId),
    commitCommand: (command, events, reply) => baseJournal.commitCommand(command, events, reply),
  };
  await createSession(journal, failingSessionId);
  await createSession(journal, healthySessionId);

  const failingPreparation = fakeRunPreparation();
  const answerProvider = {
    async *stream(request) {
      yield providerEvent(request.requestId, 'assistant.message', {
        messageId: `provider-message:${request.sessionId}`,
        content: `answer for ${request.sessionId}`,
      });
      yield providerEvent(request.requestId, 'completed', {});
    },
  };
  const failingActor = actorWith(
    journal,
    failingSessionId,
    answerProvider,
    emptyKernel(),
    failingPreparation.port,
    'contained-loop-failure',
  );
  await failingActor.submit(messageCommand(
    failingSessionId,
    'command:contained-loop-failure',
    'Trigger the fixture failure.',
  ));
  await waitUntil(() => failingActor.hasLoopFailure(), 'contained Loop failure');
  assert.equal(failingPreparation.released.length, 1);
  const failedHistory = await failingActor.snapshot();
  assert.equal(failedHistory.failureSnapshot.error.message, 'fixture_journal_settlement_failed');
  assert.ok(failedHistory.messages.length > 0, 'saved history stays readable after an escaped failure');
  await assert.rejects(failingActor.submit(messageCommand(failingSessionId, 'command:failed-actor', 'Continue.')),
    /session_loop_failed:fixture_journal_settlement_failed/u);

  const healthyPreparation = fakeRunPreparation();
  const healthyActor = actorWith(
    journal,
    healthySessionId,
    answerProvider,
    emptyKernel(),
    healthyPreparation.port,
    'healthy-after-loop-failure',
  );
  await healthyActor.submit(messageCommand(
    healthySessionId,
    'command:healthy-after-loop-failure',
    'Complete after the other Session failed.',
  ));
  const healthy = await waitForProjection(
    healthyActor,
    (projection) => projection.run?.status === 'completed',
  );
  assert.equal(healthy.terminalError, null);
  assert.equal(healthyPreparation.released.length, 1);

  await failingActor.dispose();
  await healthyActor.dispose();
});

async function verifyWaitingCancelRelease() {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:cancel-chain';
  await createSession(journal, sessionId);
  const preparation = fakeRunPreparation();
  const provider = {
    async *stream(request) {
      const interactionDefinition = request.tools.find((candidate) => (
        candidate.inputSchema?.properties?.prompt !== undefined
        && candidate.inputSchema?.properties?.allowFreeform !== undefined
      ));
      assert.ok(interactionDefinition, 'interaction control must be available');
      yield providerEvent(request.requestId, 'tool.call', {
        callId: 'provider-call:interaction',
        name: interactionDefinition.name,
        input: {
          kind: 'question',
          prompt: 'Fixture decision?',
          allowFreeform: true,
        },
      });
      yield providerEvent(request.requestId, 'completed', {});
    },
  };
  const actor = actorWith(
    journal,
    sessionId,
    provider,
    emptyKernel(),
    preparation.port,
    'cancel-chain',
  );

  await actor.submit(messageCommand(sessionId, 'command:cancel-start', 'Enter a waiting boundary.'));
  const waiting = await waitForProjection(actor, (value) => (
    value.run?.status === 'waiting' && value.pendingInteraction !== null
  ));
  assert.equal(preparation.released.length, 0);
  assert.equal(await actor.hasActiveWork(), true, 'waiting retains the Host that owns the run bindings');
  const cancelReply = await actor.submit({
    schemaVersion: 'achbit.command.v3',
    type: 'run.cancel',
    commandId: 'command:cancel',
    sessionId,
    runId: waiting.run.runId,
  });
  assert.equal(cancelReply.status, 'accepted');
  const cancelled = await waitForProjection(actor, (value) => value.run?.status === 'cancelled');
  await waitUntil(() => preparation.released.length === 1, 'cancelled run release');
  assert.equal(cancelled.pendingInteraction, null);
  await waitUntil(async () => !await actor.hasActiveWork(), 'settled Session releases Host activity');

  const events = await readEvents(journal, sessionId);
  const completion = singleEvent(events, 'provider.turn.settled');
  const interaction = singleEvent(events, 'interaction.requested');
  const settlement = singleEvent(events, 'run.settled');
  assert.deepEqual(completion.payload.orderedCallIds, [interaction.callId]);
  assert.equal(settlement.payload.outcome, 'cancelled');
  assertEventOrder(interaction, completion, settlement);
  assert.deepEqual(preparation.released, [{
    sessionId,
    runId: waiting.run.runId,
    kernelCatalogSnapshotRef: preparation.snapshots[0].kernelCatalogSnapshotRef,
  }]);

  await actor.dispose();
}

async function verifyComposedDisposeRelease() {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:dispose-chain';
  await createSession(journal, sessionId);
  const preparation = fakeRunPreparation();
  let streamStartedResolve;
  const streamStarted = new Promise((resolve) => { streamStartedResolve = resolve; });
  let compositionDisposed = false;
  const provider = {
    async *stream(request, signal) {
      streamStartedResolve(request.requestId);
      await waitForAbort(signal);
      throw new Error('fixture_provider_interrupted');
    },
  };
  const actor = actorWith(
    journal,
    sessionId,
    provider,
    emptyKernel(),
    preparation.port,
    'dispose-chain',
    () => { compositionDisposed = true; },
  );

  await actor.submit(messageCommand(sessionId, 'command:dispose', 'Begin an active Provider turn.'));
  const providerRequestId = await streamStarted;
  await actor.dispose();

  assert.equal(compositionDisposed, true);
  assert.equal(preparation.released.length, 1);
  const events = await readEvents(journal, sessionId);
  const composition = singleEvent(events, 'context.composed');
  const providerSettlement = singleEvent(events, 'provider.turn.settled');
  const settlement = singleEvent(events, 'run.settled');
  assert.equal(composition.payload.providerRequestId, providerRequestId);
  assert.equal(providerSettlement.payload.outcome, 'indeterminate');
  assert.equal(providerSettlement.payload.error.code, 'provider_turn_outcome_unknown');
  assert.match(providerSettlement.payload.error.message, /fixture_provider_interrupted/u);
  assert.equal(settlement.payload.outcome, 'indeterminate');
  assert.equal(settlement.payload.error.code, 'provider_turn_outcome_unknown');
  assert.match(settlement.payload.error.message, /fixture_provider_interrupted/u);
  assertEventOrder(composition, providerSettlement, settlement);
  assert.deepEqual(preparation.released, [{
    sessionId,
    runId: settlement.runId,
    kernelCatalogSnapshotRef: preparation.snapshots[0].kernelCatalogSnapshotRef,
  }]);
}

async function verifyExecutingToolDisposeCleanup() {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:executing-tool-dispose';
  await createSession(journal, sessionId, [workspaceBinding]);
  const preparedTool = {
    toolBindingRef: 'tool-binding:read:g1',
    name: 'fs.read',
    description: 'Read one fixture file.',
    inputSchema: {
      type: 'object',
      additionalProperties: false,
      required: ['path'],
      properties: {
        path: { type: 'string' },
      },
    },
    possibleEffects: ['workspaceRead'],
    availability: 'callable',
    origin: 'coreBuiltin',
  };
  const preparation = fakeRunPreparation({ tools: [preparedTool] });
  const provider = {
    async *stream(request) {
      const readDefinition = request.tools.find((candidate) => (
        candidate.inputSchema?.properties?.path !== undefined
      ));
      assert.ok(readDefinition, 'read tool must be available');
      yield providerEvent(request.requestId, 'tool.call', {
        callId: 'provider-call:dispose-read',
        name: readDefinition.name,
        input: { workspace: 'primary', path: 'README.md' },
      });
      yield providerEvent(request.requestId, 'completed', {});
    },
  };
  let request;
  let resolveExecution;
  let executionStartedResolve;
  const executionStarted = new Promise((resolve) => { executionStartedResolve = resolve; });
  let physicalCleanupComplete = false;
  const kernel = emptyKernel({
    async execute(candidate) {
      request = structuredClone(candidate);
      executionStartedResolve();
      return await new Promise((resolve) => { resolveExecution = resolve; });
    },
    async cancel(callId, attemptId) {
      assert.equal(callId, request.callId);
      assert.equal(attemptId, request.attemptId);
      physicalCleanupComplete = true;
      const record = indeterminateExecutionRecord(request);
      resolveExecution({
        schemaVersion: 'achbit.kernel-reply',
        type: 'tool.execution',
        requestId: request.requestId,
        callId,
        status: 'indeterminate',
        record,
      });
      return {
        schemaVersion: 'achbit.kernel-reply',
        type: 'tool.cancelled',
        requestId: 'kernel-cancel:dispose-read',
        callId,
        attemptId,
        status: 'indeterminate',
        record,
      };
    },
  });
  const actor = actorWith(
    journal,
    sessionId,
    provider,
    kernel,
    preparation.port,
    'executing-tool-dispose',
    () => assert.equal(physicalCleanupComplete, true),
  );

  await actor.submit(messageCommand(sessionId, 'command:dispose-read', 'Read the fixture.'));
  await executionStarted;
  await actor.dispose();

  assert.equal(physicalCleanupComplete, true);
  assert.equal(preparation.released.length, 0);
  const events = await readEvents(journal, sessionId);
  const completed = singleEvent(events, 'tool.completed');
  assert.equal(completed.payload.record.outcome, 'indeterminate');
  assert.equal(events.some((event) => event.type === 'run.settled'), false);
}
