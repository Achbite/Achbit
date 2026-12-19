import test from 'node:test';
import {
  waitUntil, runtimeSnapshot, createSession, workspaceBinding, fakeRunPreparation, emptyKernel,
  completedExecutionReply, providerEvent, actorWith, messageCommand, waitForProjection, readEvents,
  assertEventOrder, singleEvent, jsonMessagePayload,
} from './local-agent-fixtures.mjs';
import assert from 'node:assert/strict';
import { buildAgentProviderRequest, messagesFromJournal } from '../dist/local-agent/contextComposer.js';
import { NO_AGENT_CAPS, ALL_AGENT_CAPS } from './support/agentManagerFixture.mjs';
import { agentOperationDefinitions } from '../dist/local-agent/sessionControls.js';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import { readConversation } from '../dist/local-agent/conversationRead.js';


test('Kernel stream delivers progress before the terminal reply and rejects a missing reply', async () => {
  const { HttpKernelPort } = await import('../dist/local-agent/httpPorts.js');
  const { LiveToolOutput } = await import('../dist/local-agent/liveToolOutput.js');
  const request = { requestId: 'request:progress', callId: 'call:progress', attemptId: 'attempt:progress' };
  let stream;
  const response = new Response(new ReadableStream({ start(controller) { stream = controller; } }), {
    headers: { 'content-type': 'application/x-ndjson' },
  });
  const port = new HttpKernelPort({ apiBase: 'http://fixture', serviceToken: 'fixture', fetchImpl: async () => response });
  const output = new LiveToolOutput();
  let observed = 0; let settled = false;
  const result = port.execute(request, async (progress) => { output.update(request.callId, progress); observed += 1; });
  void result.then(() => { settled = true; });
  const frame = (progress) => stream.enqueue(new TextEncoder().encode(JSON.stringify({ type: 'progress',
    callId: request.callId, attemptId: request.attemptId, progress }) + '\n'));
  frame({ type: 'started', startedAt: '1789298353986' });
  const bytes = [...new TextEncoder().encode('中文🙂')];
  frame({ type: 'output', stream: 'stdout', offset: 0, bytes: bytes.slice(0, 2) });
  frame({ type: 'output', stream: 'stdout', offset: 2, bytes: bytes.slice(2) });
  await waitUntil(() => observed === 3);
  assert.equal(settled, false);
  assert.equal(output.get(request.callId).stdout, '中文🙂');
  assert.equal(output.get(request.callId).stdoutBytes, bytes.length);
  stream.enqueue(new TextEncoder().encode(JSON.stringify({ type: 'reply', reply: { ...request, status: 'completed' } }) + '\n'));
  await result;
  const missing = new HttpKernelPort({ apiBase: 'http://fixture', serviceToken: 'fixture', fetchImpl: async () =>
    new Response('', { headers: { 'content-type': 'application/x-ndjson' } }) });
  await assert.rejects(missing.execute(request), /kernel_execution_reply_missing/u);
  const invalidFrame = { type: 'progress', callId: request.callId, attemptId: request.attemptId,
    progress: { type: 'output', stream: ['stdout'], offset: 0, bytes: [65] } };
  const invalid = new HttpKernelPort({ apiBase: 'http://fixture', serviceToken: 'fixture', fetchImpl: async () =>
    new Response(JSON.stringify(invalidFrame) + '\n', { headers: { 'content-type': 'application/x-ndjson' } }) });
  await assert.rejects(invalid.execute(request, () => assert.fail('invalid output must not reach the reader')),
    /kernel_execution_output_invalid/);
});

test('agent discovery appends contracts while preserving tool definitions and the ordinary model prefix', async () => {
  const runtime = runtimeSnapshot('run:agent-directory');
  const input = { sessionId: 'session:agent-directory', runId: 'run:agent-directory', runtime,
    events: [{ type: 'session.created', payload: { subagentSettings: { enabled: true } } }], workspaceBindings: [], providerRequestId: 'request:directory', responseConstraint: 'normal' };
  const disabled = await buildAgentProviderRequest(input);
  const analysis = await buildAgentProviderRequest({ ...input, runtime: { ...runtime, agentToolsEnabled: true, agentCapabilities: NO_AGENT_CAPS } });
  assert.equal(disabled.request.tools.some(tool => tool.name === 'agent'), false);
  assert.deepEqual(analysis.request.messages, disabled.request.messages);
  assert.deepEqual(analysis.request.tools, disabled.request.tools);
  const memberRuntime = { ...runtime, agentToolsEnabled: true, agentCapabilities: ALL_AGENT_CAPS };
  const member = await buildAgentProviderRequest({ ...input, runtime: memberRuntime });
  const control = member.request.tools.find(tool => tool.name === 'agent');
  assert.equal(control.inputSchema.properties.action.type, 'string');
  assert.equal(control.inputSchema.additionalProperties, true);
  assert.deepEqual(member.request.messages, disabled.request.messages);
  const header = { schemaVersion: 'achbit.session-event.v5', sessionId: input.sessionId,
    runId: input.runId, occurredAt: '2026-10-12T00:00:00.000Z' };
  const preparedEvents = [
    ...input.events,
    { ...header, eventId: 'event:models-run', sequence: 1, type: 'run.started',
      payload: { inputMessageId: 'message:models-input', workspaceBindings: [], runtimeSnapshot: memberRuntime } },
    { ...header, eventId: 'event:models-context', sequence: 2, type: 'context.composed', payload: member.receipt },
  ];
  const event = { schemaVersion: 'achbit.session-event.v5', eventId: 'event:models', sessionId: input.sessionId,
    runId: input.runId, callId: 'call:models', sequence: 3, occurredAt: '2026-10-12T00:00:00.000Z' };
  const completed = { ...event, type: 'agent.control.completed', payload: { providerCallId: 'provider:models',
    operation: { action: 'models' }, result: { models: [] } } };
  const settled = { schemaVersion: event.schemaVersion, eventId: 'event:models-settled', sessionId: input.sessionId,
    runId: input.runId, sequence: 4, occurredAt: event.occurredAt, type: 'provider.turn.settled',
    payload: { providerRequestId: member.request.requestId, providerRuntimeRef: runtime.provider.providerRuntimeRef,
      purpose: 'agent', outcome: 'completed', orderedCallIds: [event.callId] } };
  const discovered = await buildAgentProviderRequest({ ...input, events: [...preparedEvents, completed, settled], runtime: memberRuntime });
  assert.deepEqual(discovered.request.tools, member.request.tools);
  assert.deepEqual(discovered.request.messages.slice(0, member.request.messages.length), member.request.messages);
  assert.deepEqual(discovered.request.messages.filter(message => message.role === 'system'), disabled.request.messages);
  const limitedMember = await buildAgentProviderRequest({ ...input, events: [...preparedEvents, completed, settled].map(event => event.type === 'session.created' ? { ...event, payload: { ...event.payload, agentContext: {} } } : event),
    runtime: { ...memberRuntime, agentCapabilities: { ...ALL_AGENT_CAPS, delegation: false } } });
  assert.deepEqual(limitedMember.request.tools.filter(tool => tool.name !== 'agent'), member.request.tools.filter(tool => tool.name !== 'agent'));
  assert.match(limitedMember.request.tools.find(tool => tool.name === 'agent').description, /Coordinate with available teammates/u);
  assert.doesNotMatch(limitedMember.request.tools.find(tool => tool.name === 'agent').description, /spawns|presets|configuration/u);
  assert.deepEqual(agentOperationDefinitions({ ...ALL_AGENT_CAPS, delegation: false }).map(operation => operation.action), ['models', 'send']);
  assert.deepEqual(limitedMember.request.messages, discovered.request.messages);
  const rejected = { ...event, type: 'session.control.rejected', payload: { providerCallId: 'provider:models',
    toolName: 'agent', input: { action: 'models' }, error: { code: 'model_catalog_failed', message: 'Original catalog failure.' } } };
  const failed = await buildAgentProviderRequest({ ...input, events: [...preparedEvents, rejected, settled], runtime: memberRuntime });
  assert.deepEqual(failed.request.tools, member.request.tools);
  assert.match(JSON.stringify(failed.request.messages), /Original catalog failure\./u);
});

test('requests without workspaces omit workspace tools and unavailable-capability reminders', async () => {
  const tools = ['fs.read', 'bash'].map((name, index) => ({ name, toolBindingRef: `binding:${name}`,
    description: name, inputSchema: { type: 'object', properties: {} },
    possibleEffects: [index === 0 ? 'workspaceRead' : 'process'], availability: 'callable', origin: 'coreBuiltin' }));
  const prepared = await buildAgentProviderRequest({ sessionId: 'session:no-workspace', runId: 'run:no-workspace',
    runtime: runtimeSnapshot('run:no-workspace', { tools }), events: [], workspaceBindings: [],
    providerRequestId: 'request:no-workspace', responseConstraint: 'normal' });
  assert.deepEqual(prepared.request.tools.map(tool => tool.name).sort(), ['artifact_present', 'interaction_request', 'session']);
  assert.equal(prepared.receipt.messages.some(message => message.contributionId === 'session:workspace-bindings'), false);
  assert.doesNotMatch(JSON.stringify(prepared.request.messages), /unavailable|No workspace is bound/u);
});

test('delegation evidence is delivered once, keeps call pairs intact and reuses frozen history', () => {
  const sessionId = 'session:agent-evidence', runId = 'run:agent-evidence';
  const events = [];
  const add = (type, payload, callId) => {
    const sequence = events.length + 1;
    events.push({ schemaVersion: 'achbit.session-event.v5', eventId: `event:${sequence}`, sessionId, runId,
      sequence, occurredAt: '2026-10-11T00:00:00.000Z', type, payload, ...(callId ? { callId } : {}) });
  };
  for (const delivery of ['async', 'wait']) {
    const taskId = `task:${delivery}`, callId = `call:${delivery}`, agentSessionId = `session:${delivery}`;
    const capabilities = delivery === 'async' ? ALL_AGENT_CAPS : NO_AGENT_CAPS;
    const operation = { action: 'spawn', preset: delivery === 'async' ? 'collaboration' : 'analysis', task: 'Check the evidence.', name: delivery, delivery };
    add('agent.task.created', { taskId, agentSessionId, capabilities, createsAgent: true, displayName: delivery, text: operation.task, delivery }, callId);
    add('agent.task.started', { taskId, childRunId: `run:${delivery}` });
    const result = { outcome: 'completed', content: `Evidence from ${delivery}.`, finalMessageId: `message:${delivery}` };
    add('agent.task.completed', { taskId, result });
    add('agent.control.completed', { providerCallId: `provider:${delivery}`, operation,
      result: { taskId, agentId: agentSessionId, ...(delivery === 'wait' ? result : {}) } }, callId);
    add('provider.turn.settled', { providerRequestId: `request:${delivery}`, purpose: 'agent',
      providerRuntimeRef: 'provider-runtime:test', outcome: 'completed', orderedCallIds: [callId] });
  }
  add('agent.closed', { agentSessionId: 'session:async' });
  add('agent.message.received', { sourceSessionId: 'session:member', text: 'A related business finding.' });
  const contributions = messagesFromJournal(events, runId, []);
  const messages = contributions.map(value => value.message);
  const text = JSON.stringify(messages);
  for (const delivery of ['async', 'wait']) {
    assert.equal(text.split(`Evidence from ${delivery}.`).length - 1, 1);
    const callIndex = messages.findIndex(value => value.toolCalls?.some(call => call.callId === `call:${delivery}`));
    assert.equal(messages[callIndex + 1].toolCallId, `call:${delivery}`);
  }
  assert.equal(/agent\.task\.(created|started)|agent\.member\.closed|childRunId|displayName|"status"/u.test(text), false);
  assert.deepEqual(JSON.parse(messages.at(-1).content), { type: 'agent.message', agentId: 'session:member', text: 'A related business finding.' });
  const priorBoundary = events.length;
  add('context.composed', { purpose: 'agent', modelView: { throughSequence: priorBoundary, additions: structuredClone(contributions) } });
  events.find(event => event.type === 'agent.task.completed').payload.result.content = 'A newer renderer must not replace frozen evidence.';
  add('agent.message.received', { sourceSessionId: 'session:member', text: 'New evidence.' });
  const replayed = messagesFromJournal(events, runId, []);
  assert.deepEqual(replayed.slice(0, contributions.length), contributions);
  assert.equal(replayed.length, contributions.length + 1);
  add('agent.message.received', { sourceMemberId: 'worker-id', sourceMemberName: 'Worker', messageId: 'current-question',
    deliveryId: 'delivery', messageType: 'question', replyTo: 'previous-message', text: 'What did the user decide?' });
  const question = JSON.parse(messagesFromJournal(events, runId, []).at(-1).message.content);
  assert.deepEqual(question.replyWith, { action: 'projectSend', to: [], type: 'answer', replyTo: 'current-question' });
  for (const key of ['agentId','fromName','messageId','deliveryId','tags']) assert.equal(key in question,false);
  assert.match(question.replyInstruction, /add your answer in text/u);
  add('agent.message.received', { sourceMemberId: 'worker-id', messageId: 'answer', deliveryId: 'other',
    messageType: 'answer', replyTo: 'current-question', text: 'Ready.' });
  assert.equal(JSON.parse(messagesFromJournal(events, runId, []).at(-1).message.content).replyWith, undefined);
});

for (const lateRecord of [false, true]) test(`lost Kernel reply closes tool history after release (late record: ${lateRecord})`, async (t) => {
  const journal = new InMemoryCommandJournal();
  const sessionId = `session:lost-reply-${lateRecord}`;
  await createSession(journal, sessionId, [workspaceBinding]);
  const tool = { toolBindingRef: 'tool-binding:read:g1', name: 'fs.read', description: 'Read a file.',
    inputSchema: { type: 'object', required: ['path'], properties: { path: { type: 'string' } } },
    possibleEffects: ['workspaceRead'], availability: 'callable', origin: 'coreBuiltin' };
  const preparation = fakeRunPreparation({ tools: [tool], apiSurface: 'responses' });
  const executions = [];
  const records = new Map();
  let released = false;
  const kernel = emptyKernel({
    async execute(request, onProgress) {
      executions.push(request);
      assert.equal(request.input.workspaceId, workspaceBinding.workspaceId, 'omitted workspace means primary');
      if (executions.length === 1) {
        const reply = completedExecutionReply(request, { content: 'first result' });
        records.set(request.callId, reply.record);
        return reply;
      }
      if (!lateRecord) await onProgress?.({ type: 'started', startedAt: '1789298353986' });
      throw new Error('fetch failed: execution response disconnected');
    },
    async readRecord(callId) {
      if (released && lateRecord && executions.at(-1)?.callId === callId) {
        return completedExecutionReply(executions.at(-1), { content: 'late result' }).record;
      }
      return records.get(callId) ?? null;
    },
  });
  const requests = [];
  const provider = { async *stream(request) {
    requests.push(structuredClone(request));
    if (requests.length === 1) {
      const read = request.tools.find((item) => item.name === 'fs_read');
      assert.equal(read.inputSchema.required.includes('workspace'), false);
      for (const outputIndex of [0, 1]) yield providerEvent(request.requestId, 'output.item.completed', {
        outputIndex, item: { type: 'function_call', call_id: `native:read-${outputIndex}`, name: read.name,
          arguments: JSON.stringify({ path: `${outputIndex}.txt` }), status: 'completed' },
      });
    } else {
      assert.equal(executions.length, 2, 'unknown effects and completed peers must not be replayed');
      assert.deepEqual(request.tools, requests[0].tools);
      assert.deepEqual(request.messages.slice(0, requests[0].messages.length), requests[0].messages);
      const results = request.messages.filter((message) => message.role === 'tool');
      assert.deepEqual(results.map((message) => message.providerCallId), ['native:read-0', 'native:read-1']);
      if (lateRecord) assert.equal(results.at(-1).content, 'late result');
      else {
        const last = JSON.parse(results.at(-1).content);
        assert.equal(last.status, 'indeterminate');
        assert.match(last.error.message, /fetch failed: execution response disconnected/);
        assert.equal(Object.hasOwn(last, 'executed'), false, 'absence of a record is not proof of nonexecution');
      }
      yield providerEvent(request.requestId, 'assistant.message', { messageId: 'native:next', content: 'History is complete.' });
    }
    yield providerEvent(request.requestId, 'completed', {});
  } };
  const actor = actorWith(journal, sessionId, provider, kernel, {
    ...preparation.port,
    async release(request) { released = true; return preparation.port.release(request); },
  }, `lost-${lateRecord}`);
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:first', 'Read two files.'));
  const failed = await waitForProjection(actor, (value) => value.run?.status === 'failed');
  assert.match(failed.terminalError.message, /fetch failed/);
  const events = await readEvents(journal, sessionId);
  const terminal = events.find((event) => event.callId === executions[1].callId && event.type === (lateRecord ? 'tool.completed' : 'tool.interrupted'));
  assert.ok(terminal);
  assertEventOrder(singleEvent(events, 'run.runtime.released'), terminal, singleEvent(events, 'run.settled'));
  assert.equal(failed.activities.find((item) => item.callId === executions[1].callId).status, lateRecord ? 'completed' : 'indeterminate');
  const query = { sessionId, view: 'tools' };
  const page = await readConversation(journal, { ...query, limit: 1 });
  const [last] = page.items;
  assert.equal(last?.eventId, terminal.eventId, 'tools history must include the released attempt, even without a Kernel record');
  const previous = await readConversation(journal, { ...query, before: page.nextBefore, limit: 1 });
  assert.equal(previous.items[0].recordId, records.get(executions[0].callId).recordId);
  if (lateRecord) {
    assert.equal(last.outcome, 'completed');
    assert.equal(last.recordId, terminal.payload.record.recordId);
    assert.equal(JSON.parse(last.output.content).content, 'late result');
  } else {
    assert.equal(last.outcome, 'indeterminate');
    assert.equal(last.callId, executions[1].callId);
    assert.equal(last.attemptId, executions[1].attemptId);
    assert.deepEqual(JSON.parse(last.error.content), terminal.payload.error);
    for (const field of ['recordId', 'executed', 'output']) assert.equal(Object.hasOwn(last, field), false);
    await assert.rejects(readConversation(journal, { ...query, recordId: terminal.callId }), /tool_record_not_found/);
    // Reproduce the stored failure that predates a tool terminal event. Reading
    // it must expose both original facts without appending a synthetic result.
    const history = events.filter((event) => event !== terminal)
      .map((event, index) => ({ ...event, sequence: index + 1 }));
    const beforeRead = structuredClone(history);
    const { recoverSession, projectSession } = await import('../dist/local-agent/reducer.js');
    const projection = projectSession(recoverSession(sessionId, history));
    assert.equal(projection.run.status, 'failed');
    assert.match(projection.terminalError.message, /fetch failed/);
    const unfinished = projection.activities.find((item) => item.callId === executions[1].callId);
    assert.equal(unfinished.status, 'active', 'a started call stays active until its interruption fact');
    assert.equal(unfinished.interruption, undefined);
    assert.equal(unfinished.tool, undefined);
    const read = await readConversation({ async *read() { yield* history; } }, { sessionId, view: 'summary' });
    assert.equal(read.sessionId, sessionId);
    assert.equal(read.revision, history.length);
    assert.deepEqual(history, beforeRead);
  }
  await actor.submit(messageCommand(sessionId, 'command:next', 'Continue with the known state.'));
  await waitForProjection(actor, (value) => value.run?.status === 'completed');
  assert.equal(requests.length, 2);
});

test('missing completion stays indeterminate; a completed unknown alias returns an unexecuted rejection', async () => {
  for (const completed of [false, true]) {
    const journal = new InMemoryCommandJournal();
    const sessionId = `session:native-terminal-${completed}`;
    await createSession(journal, sessionId);
    const preparation = fakeRunPreparation({ apiSurface: 'responses' });
    let turns = 0;
    const actor = actorWith(journal, sessionId, { async *stream(request) {
      turns += 1;
      assert.ok(turns <= 2);
      if (turns === 2) {
        const rejected = request.messages.map(jsonMessagePayload).find((value) => value?.status === 'inputRejected');
        assert.equal(rejected.executed, false);
        assert.equal(rejected.error.code, 'provider_tool_alias_unknown');
        const raw = request.messages.flatMap((message) => message.providerOutputBlocks ?? []).find((block) => block.kind === 'toolCallRejected');
        assert.equal(raw.item.name, 'undeclared_tool');
        assert.equal(raw.item.arguments, '{');
        assert.ok(request.tools.every((tool) => tool.name !== 'undeclared_tool'));
        yield providerEvent(request.requestId, 'assistant.message', { messageId: 'native:corrected-answer', content: 'This tool is unavailable.' });
        yield providerEvent(request.requestId, 'completed', {});
        return;
      }
      yield providerEvent(request.requestId, 'output.item.completed', { outputIndex: 0,
        item: { type: 'function_call', call_id: 'native-terminal', name: completed ? 'undeclared_tool' : request.tools[0].name, arguments: '{', status: 'completed' } });
      if (completed) yield providerEvent(request.requestId, 'completed', {});
      else throw new Error('fixture_connection_closed');
    } }, emptyKernel(), preparation.port, `terminal-${completed}`);
    await actor.submit(messageCommand(sessionId, 'command:terminal', 'Inspect.'));
    const result = await waitForProjection(actor, (value) => value.run?.status === (completed ? 'completed' : 'indeterminate'));
    if (!completed) {
      assert.equal(result.terminalError.code, 'provider_turn_outcome_unknown');
      assert.match(result.terminalError.message, /fixture_connection_closed/);
    }
    assert.equal(turns, completed ? 2 : 1);
    const events = await readEvents(journal, sessionId);
    assert.equal(events.some((event) => event.type === 'tool.requested' || event.type === 'tool.input-rejected'), false);
    const settlement = events.find((event) => event.type === 'provider.turn.settled');
    assert.equal(settlement.payload.outcome, completed ? 'completed' : 'indeterminate');
    if (completed) {
      assert.deepEqual(settlement.payload.orderedCallIds, []);
      assert.equal(settlement.payload.orderedOutputBlocks[0].kind, 'toolCallRejected');
      assert.equal(result.activities.find((activity) => activity.status === 'rejected').inputRejection.code, 'provider_tool_alias_unknown');
    } else {
      assert.equal('orderedOutputBlocks' in settlement.payload, false);
    }
    await actor.dispose();
  }
});

test('Kernel infrastructure errors remain run failures rather than correctable input results', async () => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:kernel-infrastructure';
  await createSession(journal, sessionId, [workspaceBinding]);
  const preparation = fakeRunPreparation({ tools: [{
    toolBindingRef: 'binding:read', name: 'fs.read', description: 'Read source.',
    inputSchema: { type: 'object', required: ['path'], properties: { path: { type: 'string' } } },
    possibleEffects: ['workspaceRead'], availability: 'callable', origin: 'coreBuiltin',
  }] });
  let turns = 0;
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    turns += 1;
    yield providerEvent(request.requestId, 'tool.call', { callId: 'provider-call:read', name: request.tools.find((tool) => tool.inputSchema.properties?.path).name, input: { workspace: 'primary', path: 'README.md' } });
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel({ async execute() { throw new Error('tool_record_store_read_failed: fixture disk error'); } }), preparation.port, 'infrastructure');
  await actor.submit(messageCommand(sessionId, 'command:infra', 'Read source.'));
  const projection = await waitForProjection(actor, (value) => value.run?.status === 'failed');
  assert.equal(turns, 1);
  assert.match(projection.terminalError.message, /fixture disk error/);
  assert.equal((await readEvents(journal, sessionId)).some((event) => event.type === 'tool.input-rejected'), false);
  await actor.dispose();
});
