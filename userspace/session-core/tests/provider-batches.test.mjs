import test from 'node:test';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import {
  createSession, workspaceBinding, emptyKernel, completedExecutionReply, providerEvent,
  jsonMessagePayload, fakeRunPreparation, actorWith, messageCommand, waitForProjection, readEvents,
} from './local-agent-fixtures.mjs';
import assert from 'node:assert/strict';


test('aggregate input admission preserves raw errors, permits correction, and never replays an executed peer', async (t) => {
  for (const [suffix, invalid, code] of [
    ['json', '{"workspace":"primary","path":', 'provider_tool_call_arguments_invalid'],
    ['workspace', '{"workspace":"unknown","path":"probe.txt"}', 'provider_workspace_handle_not_bound'],
    ['empty', '{"workspace":"","path":"probe.txt"}', 'provider_workspace_handle_required'],
    ['unknown', '{"workspace":"primary","path":"probe.txt"}', 'provider_tool_alias_unknown'],
  ]) {
    const journal = new InMemoryCommandJournal();
    const sessionId = `session:aggregate-input-${suffix}`;
    await createSession(journal, sessionId, [workspaceBinding]);
    const tool = { toolBindingRef: 'tool-binding:read:g1', name: 'fs.read', description: 'Read a file.',
      inputSchema: { type: 'object', required: ['path'], properties: { path: { type: 'string' } } },
      possibleEffects: ['workspaceRead'], availability: 'callable', origin: 'coreBuiltin' };
    const executions = [];
    const kernel = emptyKernel({ async execute(request) {
      executions.push(request); return completedExecutionReply(request, { content: 'Read result.' });
    } });
    const requests = [];
    const provider = { async *stream(request) {
      requests.push(structuredClone(request));
      assert.ok(requests.length <= 4);
      const name = request.tools.find((candidate) => candidate.inputSchema.properties?.path).name;
      if (requests.length === 1) {
        yield providerEvent(request.requestId, 'tool.call', { callId: 'native:ok', name, arguments: '{"workspace":"primary","path":"first.txt"}' });
        yield providerEvent(request.requestId, 'tool.call', { callId: 'native:bad', thoughtSignature: 'opaque-gemini-signature', name: suffix === 'unknown' ? 'undeclared_tool' : name, arguments: invalid });
      } else if (requests.length === 2) {
        assert.equal(executions.length, 1);
        const raw = request.messages.flatMap((message) => message.toolCalls ?? []).find((call) => call.providerCallId === 'native:bad');
        assert.equal(raw.thoughtSignature, 'opaque-gemini-signature');
        assert.equal(raw.input, invalid, 'the model sees its exact original arguments');
        assert.equal(raw.name, suffix === 'unknown' ? 'undeclared_tool' : name);
        const rejected = request.messages.map(jsonMessagePayload).find((value) => value?.status === 'inputRejected');
        assert.equal(rejected.executed, false);
        assert.equal(rejected.error.code, code);
        if (code.startsWith('provider_workspace_')) {
          assert.ok(rejected.error.message.includes('primary'), 'the rejection must name the bound logical handles');
        }
        assert.deepEqual(request.tools, requests[0].tools);
        assert.deepEqual(request.messages.slice(0, requests[0].messages.length), requests[0].messages);
        yield providerEvent(request.requestId, 'tool.call', { callId: 'native:corrected', name, arguments: '{"workspace":"primary","path":"probe.txt"}' });
      } else {
        if (requests.length === 4) {
          assert.equal(name, 'read_current_run');
          const historical = request.messages.flatMap((message) => message.toolCalls ?? []).find((call) => call.providerCallId === 'native:bad');
          assert.equal(historical.name, suffix === 'unknown' ? 'undeclared_tool' : requests[0].tools.find((candidate) => candidate.inputSchema.properties?.path).name);
          assert.equal(historical.thoughtSignature, 'opaque-gemini-signature', 'journal replay preserves provider signatures');
          assert.equal(historical.input, invalid, 'rejected history keeps the original owner alias and arguments');
        }
        yield providerEvent(request.requestId, 'assistant.message', { messageId: `native:answer:${requests.length}`, content: 'Both files read.' });
      }
      yield providerEvent(request.requestId, 'completed', {});
    } };
    const preparation = fakeRunPreparation({ contextWindowTokens: 8192, tools: [tool] });
    const actor = actorWith(journal, sessionId, provider, kernel, {
      ...preparation.port,
      async prepare(request) {
        const result = await preparation.port.prepare(request);
        if (preparation.prepared.length > 1) {
          result.runtimeSnapshot.providerToolAliases.find((alias) => alias.canonicalName === 'fs.read').wireName = 'read_current_run';
        }
        return result;
      },
    }, `aggregate-${suffix}`);
    t.after(() => actor.dispose());
    await actor.submit(messageCommand(sessionId, 'command:start', 'Read both files.'));
    const projection = await waitForProjection(actor, (value) => value.run?.status === 'completed');
    assert.deepEqual(executions.map((request) => request.input.path), ['first.txt', 'probe.txt']);
    const rejected = Object.values(projection.activities).filter((activity) => activity.status === 'rejected');
    assert.equal(rejected.length, 1);
    assert.equal(rejected[0].inputRejection.code, code);
    const timelineActivities = projection.timeline.flatMap((item) => item.kind === 'toolGroup' ? item.activityIds : []);
    assert.ok(timelineActivities.includes(rejected[0].activityId), 'a rejected activity must appear in the shared timeline');
    await actor.submit(messageCommand(sessionId, 'command:followup', 'Summarize the earlier result.'));
    await waitForProjection(actor, (value) => value.run?.runId !== projection.run.runId && value.run?.status === 'completed');
    assert.equal(executions.length, 2, 'a new run must not execute rejected historical calls');
  }
});

test('mixed Plan batches are rejected before any effect and can be corrected to an independently confirmed plan', async (t) => {
  for (const surface of ['aggregate', 'responses']) {
    const journal = new InMemoryCommandJournal();
    const sessionId = `session:plan-batch-${surface}`;
    await createSession(journal, sessionId, [workspaceBinding]);
    const plan = { title: 'Read a file', summary: 'Verify the file.', steps: [{ stepId: 'read', title: 'Read', details: 'Read the file.' }], mutationManifest: [] };
    const tool = { toolBindingRef: 'tool-binding:read:g1', name: 'fs.read', description: 'Read a file.',
      inputSchema: { type: 'object', required: ['path'], properties: { path: { type: 'string' } } },
      possibleEffects: ['workspaceRead'], availability: 'callable', origin: 'coreBuiltin' };
    let turns = 0;
    const provider = { async *stream(request) {
      assert.ok(++turns <= 2);
      const name = request.tools.find((candidate) => candidate.inputSchema.properties?.mutationManifest).name;
      const emit = (id, name, input, outputIndex) => surface === 'aggregate'
        ? providerEvent(request.requestId, 'tool.call', { callId: id, name, arguments: JSON.stringify(input) })
        : providerEvent(request.requestId, 'output.item.completed', { outputIndex, item: {
          type: 'function_call', call_id: id, name, arguments: JSON.stringify(input), status: 'completed' } });
      if (turns === 2) {
        const errors = request.messages.map(jsonMessagePayload).filter((value) => value?.status === 'inputRejected');
        assert.equal(errors.length, 2);
        assert.ok(errors.every((value) => value.executed === false && value.error.code === 'session_control_turn_conflict'));
      }
      yield emit(`native:plan-${turns}`, name, plan, 0);
      if (turns === 1) yield emit('native:read', request.tools.find((candidate) => candidate.inputSchema.properties?.path).name,
        { workspace: 'primary', path: 'probe.txt' }, 1);
      yield providerEvent(request.requestId, 'completed', {});
    } };
    const actor = actorWith(journal, sessionId, provider, emptyKernel(), fakeRunPreparation({ permissions: { 'agent.permissions.workspaceMutation': 'plan' }, tools: [tool], contextWindowTokens: 8192 }).port, `mixed-${surface}`);
    t.after(() => actor.dispose());
    await actor.submit(messageCommand(sessionId, 'command:start', 'Prepare a plan.'));
    const projection = await waitForProjection(actor, (value) => value.pendingPlan !== null);
    assert.equal(projection.activePlanRef, null);
    const events = await readEvents(journal, sessionId);
    assert.equal(events.filter((event) => event.type === 'plan.published').length, 1);
    assert.equal(events.some((event) => event.type === 'tool.requested' || event.type === 'plan.confirmed'), false);
  }
});

test('a Kernel input rejection can request confirmation and resume the same run', async (t) => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:input-confirmation';
  await createSession(journal, sessionId, [workspaceBinding]);
  const tool = { toolBindingRef: 'tool-binding:write:g1', name: 'fs.write', description: 'Write a file.',
    inputSchema: { type: 'object', required: ['path', 'content'], properties: { path: { type: 'string' }, content: { type: 'string' } } },
    possibleEffects: ['workspaceMutation'], availability: 'callable', origin: 'coreBuiltin' };
  let calls = 0, turns = 0;
  const originalError = { code: 'input_resource_read_only', message: 'Input snapshot is read-only. Choose a writable destination.',
    diagnostics: { source: 'kernel', phase: 'prepare', category: 'input', retryable: false, causes: [] },
    issues: [{ path: '$.workspaceId', rule: 'readOnlyInput', message: 'Input snapshot is read-only.' }] };
  const kernel = emptyKernel({ async execute(request) {
    calls++;
    const rejection = Object.fromEntries(['sessionId', 'runId', 'extensionGenerationRef', 'kernelCatalogSnapshotRef', 'toolBindingRef', 'callId', 'attemptId', 'toolName', 'input'].map(key => [key, request[key]]));
    return { schemaVersion: 'achbit.kernel-reply', type: 'tool.execution', requestId: request.requestId,
      callId: request.callId, status: 'inputRejected', rejection: { ...rejection, rejectedAt: '2026-09-18T00:00:00Z', error: originalError } };
  } });
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    turns++;
    if (turns === 1) {
      yield providerEvent(request.requestId, 'tool.call', { callId: 'native:write', name: 'fs_write', input: { path: 'preview.html', content: 'Draft' } });
    } else if (turns === 2) {
      const result = request.messages.map(jsonMessagePayload).find(value => value?.status === 'inputRejected');
      assert.deepEqual(result.error, { code: originalError.code, message: originalError.message, issues: originalError.issues });
      assert.equal(result.executed, false);
      yield providerEvent(request.requestId, 'tool.call', { callId: 'native:confirm', name: 'interaction_request', input: {
        kind: 'confirmation', prompt: 'Use a session working copy?', options: [{ id: 'draft', label: 'Use a working copy' }], allowFreeform: true,
      } });
    } else {
      assert.equal(turns, 3);
      assert.ok(request.messages.some(message => message.content?.includes('Use a working copy')));
      yield providerEvent(request.requestId, 'assistant.message', { messageId: 'native:done', content: 'The working-copy destination is confirmed.' });
    }
    yield providerEvent(request.requestId, 'completed', {});
  } }, kernel, fakeRunPreparation({ tools: [tool] }).port, 'input-confirmation');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:start', 'Prepare a preview.'));
  const waiting = await waitForProjection(actor, value => value.pendingInteraction !== null);
  assert.equal(waiting.pendingInteraction.kind, 'confirmation');
  assert.equal(waiting.pendingApproval, null);
  assert.equal(turns, 2);
  await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'interaction.respond', commandId: 'command:confirm',
    sessionId, runId: waiting.run.runId, interactionId: waiting.pendingInteraction.interactionId, response: 'Use a working copy' });
  const completed = await waitForProjection(actor, value => value.run?.status === 'completed');
  assert.equal(completed.run.runId, waiting.run.runId);
  assert.equal(calls, 1, 'confirmation must not replay the rejected write');
  const events = await readEvents(journal, sessionId);
  assert.deepEqual(events.find(event => event.type === 'tool.input-rejected').payload.rejection.error, originalError);
  assert.equal(events.some(event => event.type === 'run.settled' && event.payload.outcome === 'failed'), false);
});
