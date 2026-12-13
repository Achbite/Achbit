import assert from 'node:assert/strict';
import test from 'node:test';
import { InMemoryCommandJournal } from '../../../session-core/tests/support/memoryJournal.mjs';
import { decodeGuiProjection, loadGuiModule } from '../gui-projection-contract.mjs';
import {
  workspaceBinding,
  actorWith,
  fakeRunPreparation,
  emptyKernel,
  completedExecutionReply,
  providerEvent,
  messageCommand,
  createSession,
  readEvents,
  singleEvent,
  assertEventOrder,
  waitForProjection,
  waitUntil,
} from '../../../session-core/tests/local-agent-fixtures.mjs';

test('snapshot-scoped wire tool resolves to exact Kernel bindings, durable ToolRecord, and continuation', async (t) => {
  const { inputCacheMetric, lastCallInputCacheMetric } = await loadGuiModule(t, '/src/utils/providerUsage.ts');
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:tool-chain';
  await createSession(journal, sessionId, [workspaceBinding]);

  const preparedTool = {
    toolBindingRef: 'tool-binding:read:g1',
    name: 'fs.read',
    description: 'Read one fixture path.',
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
  const kernelRequests = [];
  let releaseTool;
  const toolGate = new Promise((resolve) => { releaseTool = resolve; });
  const kernel = emptyKernel({
    async execute(request) {
      kernelRequests.push(structuredClone(request));
      await toolGate;
      return completedExecutionReply(request, { content: 'fixture file contents' });
    },
  });
  const providerRequests = [];
  let wireToolName;
  const provider = {
    async *stream(request) {
      providerRequests.push(structuredClone(request));
      if (providerRequests.length === 1) {
        const definition = request.tools.find((candidate) => (
          candidate.inputSchema?.properties?.path !== undefined
        ));
        assert.ok(definition, 'prepared Kernel tool must be exposed to Provider');
        wireToolName = definition.name;
        assert.notEqual(wireToolName, preparedTool.name);
        assert.match(wireToolName, /^[A-Za-z0-9_-]{1,64}$/u);
        assert.deepEqual(definition.inputSchema.required, ['path']);
        assert.ok(definition.inputSchema.properties.workspace);
        assert.equal(definition.inputSchema.properties.workspaceId, undefined);
        yield providerEvent(request.requestId, 'text.delta', {
          text: 'I will inspect the fixture before answering.',
        });
        yield providerEvent(request.requestId, 'tool.call', {
          callId: 'provider-call:read',
          name: wireToolName,
          input: { workspace: 'primary', path: 'README.md' },
        });
        yield providerEvent(request.requestId, 'completed', {
          usage: {
            inputTokens: 100,
            outputTokens: 10,
            contextWindowTokens: 4_096,
            cacheReadInputTokens: 40,
            cacheMissInputTokens: 60,
          },
        });
        return;
      }

      const definition = request.tools.find((candidate) => (
        candidate.inputSchema?.properties?.path !== undefined
      ));
      assert.equal(definition?.name, wireToolName);
      const assistantToolCall = request.messages
        .flatMap((entry) => entry.toolCalls ?? [])
        .find((call) => call.name === wireToolName);
      assert.ok(assistantToolCall, 'continuation must include the previous tool call');
      assert.equal(assistantToolCall.input, '{"workspace":"primary","path":"README.md"}');
      assert.notEqual(assistantToolCall.callId, 'provider-call:read');
      assert.equal(assistantToolCall.providerCallId, 'provider-call:read');
      assert.ok(request.messages.some((entry) => (
        entry.role === 'tool'
        && entry.toolCallId === assistantToolCall.callId
        && entry.providerCallId === 'provider-call:read'
      )), 'continuation must include the ToolRecord result');

      yield providerEvent(request.requestId, 'assistant.message', {
        messageId: 'provider-message:tool-answer',
        content: 'Tool continuation completed.',
      });
      yield providerEvent(request.requestId, 'completed', {
        usage: {
          inputTokens: 50,
          outputTokens: 5,
          contextWindowTokens: 4_096,
        },
      });
    },
  };
  const actor = actorWith(
    journal,
    sessionId,
    provider,
    kernel,
    preparation.port,
    'tool-chain',
  );
  t.after(async () => { releaseTool(); await actor.dispose(); });

  await actor.submit(messageCommand(sessionId, 'command:tool', 'Use the available fixture tool.'));
  await waitUntil(() => kernelRequests.length === 1, 'pending tool execution');
  try {
    const pending = await actor.snapshot();
    const activity = pending.activities.find((item) => item.kind === 'tool');
    assert.equal(activity.status, 'requested');
    assert.equal(activity.tool, undefined, 'requested tools have no execution record yet');
    assert.deepEqual(await decodeGuiProjection(pending), pending);
  } finally {
    releaseTool();
  }
  const projection = await waitForProjection(
    actor,
    (value) => value.run?.status === 'completed',
  );
  await waitUntil(() => preparation.released.length === 1, 'tool runtime release');

  assert.equal(providerRequests.length, 2);
  assert.equal(kernelRequests.length, 1);
  assert.deepEqual(projection.tokenUsage, {
    providerCallCount: 2,
    reportedCallCount: 1,
    inputTokens: 150,
    outputTokens: 15,
    cacheReadInputTokens: 40,
    cacheMissInputTokens: 60,
    cacheAvailable: true,
    cacheComplete: false,
    cacheHitRatio: 40 / 150,
  });
  assert.deepEqual(await decodeGuiProjection(projection), projection);
  assert.equal(inputCacheMetric(projection.tokenUsage).inputTokens, 150);
  assert.equal(lastCallInputCacheMetric(projection.contextUsage), null);
  const missingToolRecord = structuredClone(projection);
  delete missingToolRecord.activities.find((item) => item.kind === 'tool').tool;
  await assert.rejects(decodeGuiProjection(missingToolRecord), /conversation_projection_invalid/u);
  assert.deepEqual(projection.timeline.map((item) => item.kind), [
    'message',
    'narrative',
    'toolGroup',
    'message',
  ]);
  assert.equal(projection.narratives[0].content, 'I will inspect the fixture before answering.');
  assert.deepEqual(projection.timeline[2].activityIds, [projection.activities
    .find((activity) => activity.kind === 'tool').activityId]);
  const execution = kernelRequests[0];
  const runtime = preparation.snapshots[0];
  assert.deepEqual({
    sessionId: execution.sessionId,
    runId: execution.runId,
    extensionGenerationRef: execution.extensionGenerationRef,
    kernelCatalogSnapshotRef: execution.kernelCatalogSnapshotRef,
    toolBindingRef: execution.toolBindingRef,
    toolName: execution.toolName,
    input: execution.input,
  }, {
    sessionId,
    runId: projection.run.runId,
    extensionGenerationRef: runtime.extensionGenerationRef,
    kernelCatalogSnapshotRef: runtime.kernelCatalogSnapshotRef,
    toolBindingRef: preparedTool.toolBindingRef,
    toolName: preparedTool.name,
    input: { workspaceId: workspaceBinding.workspaceId, path: 'README.md' },
  });

  const events = await readEvents(journal, sessionId);
  const requested = singleEvent(events, 'tool.requested');
  const toolCompleted = singleEvent(events, 'tool.completed');
  const completions = events.filter((event) => event.type === 'provider.turn.settled');
  assert.equal(completions.length, 2);
  assert.deepEqual(completions[0].payload.orderedCallIds, [requested.callId]);
  assert.notEqual(requested.callId, requested.payload.providerCallId);
  assert.equal(requested.payload.toolName, preparedTool.name);
  assert.deepEqual({
    extensionGenerationRef: toolCompleted.payload.record.extensionGenerationRef,
    kernelCatalogSnapshotRef: toolCompleted.payload.record.kernelCatalogSnapshotRef,
    toolBindingRef: toolCompleted.payload.record.toolBindingRef,
    callId: toolCompleted.payload.record.callId,
    attemptId: toolCompleted.payload.record.attemptId,
    toolName: toolCompleted.payload.record.toolName,
  }, {
    extensionGenerationRef: runtime.extensionGenerationRef,
    kernelCatalogSnapshotRef: runtime.kernelCatalogSnapshotRef,
    toolBindingRef: preparedTool.toolBindingRef,
    callId: requested.callId,
    attemptId: requested.payload.attemptId,
    toolName: preparedTool.name,
  });
  assertEventOrder(requested, completions[0], toolCompleted, completions[1]);
  assert.deepEqual(preparation.released, [{
    sessionId,
    runId: projection.run.runId,
    kernelCatalogSnapshotRef: runtime.kernelCatalogSnapshotRef,
  }]);
});
