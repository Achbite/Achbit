import test from 'node:test';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { createInterface } from 'node:readline';
import assert from 'node:assert/strict';
import {
  messageCommand, waitUntil, createSession, workspaceBinding, fakeRunPreparation, providerEvent,
  actorWith, emptyKernel, waitForProjection, readEvents, completedExecutionReply, waitForAbort,
} from './local-agent-fixtures.mjs';
import { sessionControlToolDefinitions, projectSession, recoverSession } from '../dist/index.js';
import { decodeSessionControlCall } from '../dist/local-agent/sessionControls.js';


test('the Session bridge rejects non-string operations at the request boundary', async t => {
  const child = spawn(process.execPath, [fileURLToPath(new URL('../dist/sessionServiceBridge.js', import.meta.url))], {
    env: { ...process.env, ACHBIT_LOCAL_AGENT_API_BASE: 'http://127.0.0.1:1', ACHBIT_LOCAL_AGENT_TOKEN: 'fixture-token' },
    stdio: ['pipe', 'pipe', 'pipe'],
  });
  t.after(() => { if (child.exitCode === null) child.kill(); });
  let stderr = '';
  child.stderr.on('data', chunk => { stderr += chunk; });
  child.stdin.end(JSON.stringify({ protocolVersion: 'achbit.local-agent', requestId: 'bad-operation', operation: ['health'], data: {} }) + '\n');
  const [status] = await once(child, 'close');
  assert.equal(status, 1);
  assert.match(stderr, /session_service_request_invalid/);
});

test('the real Session bridge persists model commands and passes effort through message and focus preparation', { timeout: 15_000 }, async (t) => {
  const journal = new InMemoryCommandJournal();
  const prepared = [];
  let releaseHeldPreparation;
  const heldPreparation = new Promise((resolve) => { releaseHeldPreparation = resolve; });
  const server = createServer(async (request, response) => {
    try {
      const url = new URL(request.url, 'http://fixture');
      const parts = url.pathname.split('/').map(decodeURIComponent);
      let body = '';
      for await (const chunk of request) body += chunk;
      const input = body ? JSON.parse(body) : null;
      let data;
      if (url.pathname === '/api/local-agent/agents/settings' && request.method === 'GET') data = { enabled: false, profileId: '', reasoningEffort: '', maxConcurrent: 4, maxCallsPerRun: 10, maxMembersPerSession: 10, allowMemberAnalysis: false, allowFullConfiguration: true, presets: '[]' };
      else if (url.pathname === '/api/local-agent/journal/events') data = { value: await journal.append(input), permissions: {} };
      else if (url.pathname === '/api/local-agent/journal/sessions') data = await journal.createSession(input);
      else if (parts[6] === 'events') {
        data = [];
        for await (const event of journal.read(parts[5], Number(url.searchParams.get('after')))) data.push(event);
        data = { value: data, permissions: {} };
      } else if (parts[6] === 'commands') data = await journal.readCommand(parts[5], parts[7]);
      else if (url.pathname === '/api/local-agent/journal/commands') data = { value: await journal.commitCommand(input.command, input.events, input.reply), permissions: {} };
      else if (url.pathname === '/api/local-agent/runtime/prepare-run') {
        prepared.push(input);
        if (input.sessionId === 'session:bridge-held') await heldPreparation;
        response.writeHead(422, { 'content-type': 'application/json' });
        response.end(JSON.stringify({ ok: false, error: 'fixture_prepare_boundary', message: 'Preparation reached; no Provider is started.' }));
        return;
      } else throw new Error(`unexpected_http_path:${url.pathname}`);
      response.writeHead(200, { 'content-type': 'application/json' });
      response.end(JSON.stringify({ ok: true, data }));
    } catch (error) {
      response.writeHead(500, { 'content-type': 'application/json' });
      response.end(JSON.stringify({ ok: false, error: String(error) }));
    }
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const child = spawn(process.execPath, [fileURLToPath(new URL('../dist/sessionServiceBridge.js', import.meta.url))], {
    env: { ...process.env, ACHBIT_LOCAL_AGENT_API_BASE: `http://127.0.0.1:${server.address().port}`, ACHBIT_LOCAL_AGENT_TOKEN: 'fixture-token' },
    stdio: ['pipe', 'pipe', 'pipe'],
  });
  let stderr = '';
  child.stderr.on('data', (chunk) => { stderr += chunk; });
  const lines = createInterface({ input: child.stdout });
  const frames = lines[Symbol.asyncIterator]();
  const notifications = [];
  const nextReply = async () => {
    for (;;) {
      const frame = await frames.next();
      assert.equal(frame.done, false, stderr);
      const value = JSON.parse(frame.value);
      if (value.type !== 'session.notification') return value;
      assert.equal(value.protocolVersion, 'achbit.local-agent');
      notifications.push(value.notification);
    }
  };
  t.after(async () => {
    releaseHeldPreparation();
    if (child.exitCode === null) child.kill();
    lines.close();
    server.closeAllConnections();
    await new Promise((resolve) => server.close(resolve));
  });
  let next = 0;
  const send = async (operation, data) => {
    const requestId = `bridge-request:${++next}`;
    child.stdin.write(`${JSON.stringify({ protocolVersion: 'achbit.local-agent', requestId, operation, data })}\n`);
    const reply = await nextReply();
    assert.equal(reply.requestId, requestId);
    return reply;
  };
  // A request at the frame limit and another valid request may share a pipe write.
  // The limit belongs to each JSON line, not to an OS read or to the trailing LF.
  const fullRequest = { protocolVersion: 'achbit.local-agent', requestId: 'bridge-limit', operation: 'health', data: { padding: '' } };
  fullRequest.data.padding = 'x'.repeat(1024 * 1024 - Buffer.byteLength(JSON.stringify(fullRequest)));
  const encodedFull = JSON.stringify(fullRequest);
  assert.equal(Buffer.byteLength(encodedFull), 1024 * 1024);
  child.stdin.write(`${encodedFull}\n${JSON.stringify({ ...fullRequest, requestId: 'bridge-next', data: { padding: '下一个🙂' } })}\n`);
  const healthReplies = [await nextReply(), await nextReply()];
  assert.deepEqual(new Set(healthReplies.map((reply) => reply.requestId)), new Set(['bridge-limit', 'bridge-next']));
  assert.ok(healthReplies.every((reply) => reply.ok && reply.data.state === 'ready'));
  const sessionId = 'session:bridge-settings:' + '会话🙂'.repeat(48);
  assert.equal((await send('createSession', { sessionId, displayTitle: 'Bridge fixture', workspaceBindings: [] })).ok, true);
  const command = { schemaVersion: 'achbit.command.v3', type: 'session.model-settings.set', commandId: sessionId + ':command:wire-settings', sessionId, settings: { profileId: 'profile:wire', reasoningEffortOverride: 'medium' } };
  const saved = await send('submit', { command });
  assert.equal(saved.ok, true, JSON.stringify(saved));
  const projection = (await send('snapshot', { sessionId })).data;
  assert.equal(projection.sessionId, sessionId);
  assert.deepEqual((await send('submit', { command })).data, { ...saved.data, status: 'replayed' });
  const malformed = await send('submit', { command: { ...command, sessionId: sessionId + '\n' } });
  assert.equal(malformed.error.code, 'conversation_command_invalid');
  const invalidGuidance = await send('submit', { command: {
    ...messageCommand(sessionId, 'command:invalid-guidance', 'Read guidance.'),
    guidanceReferences: [{ referenceId: 'ref:guide', uri: 'skill://guide', label: 'Guide', name: 'guide', toolName: ['skill.read'] }],
  } });
  assert.equal(invalidGuidance.error.code, 'conversation_command_invalid');
  assert.deepEqual(projection.modelSettings, command.settings);
  assert.equal(projection.run, null);
  const team = { ...command, type: 'session.subagent-settings.set', commandId: 'command:wire-team', settings: { ...projection.subagentSettings, enabled: true } };
  const recorded = await send('submit', { command: team });
  assert.equal(recorded.data?.status, 'accepted', JSON.stringify(recorded));
  const pair = (await send('snapshot', { sessionId })).data;
  assert.deepEqual([pair.modelSettings, pair.subagentSettings], [command.settings, team.settings]);
  assert.equal(pair.revision, recorded.data.revision);
  assert.deepEqual((await send('submit', { command: team })).data, { ...recorded.data, status: 'replayed' });
  assert.ok(notifications.some(value => value.kind === 'change' && value.sessionId === sessionId),
    'the ordinary bridge pushes committed changes without a debug subscription');
  assert.ok(notifications.every(value => !('content' in value) && !('messages' in value)));
  assert.equal(prepared.length, 0);
  for (const mode of ['minimal', 'full']) {
    const choice = {schemaVersion:'achbit.command.v3',type:'session.mode.set',sessionId,commandId:`command:mode-${mode}`,mode};
    const result = await send('submit', {command:choice});
    assert.equal(result.ok, true, JSON.stringify(result));
    assert.equal((await send('snapshot', {sessionId})).data.mode, mode);
    assert.equal((await send('submit', {command:choice})).data.status, 'replayed');
  }
  const invalidMode = await send('submit', {command:{schemaVersion:'achbit.command.v3',type:'session.mode.set',sessionId,commandId:'command:bad-mode',mode:'fast'}});
  assert.equal(invalidMode.ok, false);
  assert.equal(invalidMode.error.code, 'conversation_command_invalid');
  assert.equal(prepared.length, 0, 'mode commands cross the bridge without preparing a run');
  for (const type of ['message.submit', 'context.focus']) {
    const reply = await send('submit', { command: { schemaVersion: 'achbit.command.v3', type, commandId: `command:${type}`, sessionId, [type === 'message.submit' ? 'text' : 'task']: 'Inspect source.', reasoningEffortOverride: 'low' } });
    assert.equal(reply.ok, false);
    assert.deepEqual(reply.error, { code: 'fixture_prepare_boundary', message: 'Preparation reached; no Provider is started.' });
  }
  assert.deepEqual(prepared.map((request) => [request.profileId, request.reasoningEffortOverride]), [['profile:wire', 'low'], ['profile:wire', 'low']]);
  const file = { referenceId: 'ref:emoji', workspaceId: 'workspace:emoji', kind: 'file',
    logicalPath: 'example.txt', displayName: '😀'.repeat(41) + 'a'.repeat(75) + '.txt', byteLength: 7, mediaType: 'text/plain' };
  const plugin = { selectionId: 'selection:emoji', uri: 'plugin://notes@local', label: '📓'.repeat(160) };
  const withInput = (commandId, extra) => send('submit', { command: { ...messageCommand(sessionId, commandId, 'Inspect.'), ...extra } });
  const valid = await withInput('unicode-valid', { filesystemReferences: [file], pluginSelections: [plugin] });
  assert.equal(valid.error?.code, 'fixture_prepare_boundary');
  assert.deepEqual(prepared.at(-1).pluginSelections, [plugin]);
  for (const [index, extra] of [
    { filesystemReferences: [{ ...file, displayName: 'a'.repeat(121) }] },
    { filesystemReferences: [{ ...file, source: 'guessed' }] },
    { pluginSelections: [{ ...plugin, label: plugin.label + 'x' }] },
  ].entries()) assert.equal((await withInput('invalid-' + index, extra)).error?.code, 'conversation_command_invalid');
  assert.equal(prepared.length, 3);
  const heldSessionId = 'session:bridge-held';
  assert.equal((await send('createSession', { sessionId: heldSessionId, displayTitle: 'Held preparation', workspaceBindings: [] })).ok, true);
  child.stdin.write(`${JSON.stringify({ protocolVersion: 'achbit.local-agent', requestId: 'bridge-held', operation: 'submit',
    data: { command: messageCommand(heldSessionId, 'command:bridge-held', 'Prepare this run.') } })}\n`);
  await waitUntil(() => prepared.some((request) => request.sessionId === heldSessionId), 'one Session holds its prepare request');
  // Independent Session reads and commands must finish before that preparation.
  assert.equal((await send('snapshot', { sessionId })).data.sessionId, sessionId);
  assert.equal((await send('submit', { command: { ...command, commandId: 'command:wire-concurrent',
    settings: { profileId: 'profile:wire', reasoningEffortOverride: 'high' } } })).ok, true);
  releaseHeldPreparation();
  const heldReply = await nextReply();
  assert.equal(heldReply.requestId, 'bridge-held');
  assert.deepEqual(heldReply.error, { code: 'fixture_prepare_boundary', message: 'Preparation reached; no Provider is started.' });
  assert.equal((await send('shutdown', {})).ok, true);
  await once(child, 'exit');
  assert.equal(child.exitCode, 0, stderr);
});

test('reopening a run waiting for Plan confirmation restores its original effort rather than newer Session settings', async () => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:plan-effort';
  await createSession(journal, sessionId, [workspaceBinding]);
  const preparation = fakeRunPreparation({ permissions: { 'agent.permissions.workspaceMutation': 'plan' }, reasoningEffort: 'high' });
  let turns = 0;
  const provider = { async *stream(request) {
    turns += 1;
    yield providerEvent(request.requestId, 'tool.call', {
      callId: 'provider-call:effort-plan', name: request.tools.find((tool) => tool.inputSchema.properties?.mutationManifest).name,
      input: { title: 'Inspect project', summary: 'Read the relevant sources.', steps: [{ stepId: 'inspect', title: 'Inspect', details: 'Read relevant files.' }], mutationManifest: [] },
    });
    yield providerEvent(request.requestId, 'completed', {});
  } };
  const actor = actorWith(journal, sessionId, provider, emptyKernel(), preparation.port, 'plan-effort');
  await actor.submit({ ...messageCommand(sessionId, 'command:plan-effort', 'Plan the inspection.', 'profile:one'), reasoningEffortOverride: 'max' });
  const waiting = await waitForProjection(actor, (value) => value.run?.status === 'waiting');
  assert.equal(waiting.run.reasoningEffort, 'max');
  await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'session.model-settings.set', sessionId, commandId: 'command:change-waiting', settings: { profileId: 'profile:one', reasoningEffortOverride: 'low' } });
  await actor.dispose();
  const reopened = actorWith(journal, sessionId, provider, emptyKernel(), preparation.port, 'plan-effort-reopened');
  await reopened.recover();
  const restored = await reopened.snapshot();
  assert.equal(restored.run.runId, waiting.run.runId);
  assert.equal(restored.run.status, 'waiting');
  assert.equal(restored.run.reasoningEffort, 'max');
  assert.equal(restored.modelSettings.reasoningEffortOverride, 'low');
  assert.equal(restored.pendingPlan.planId, waiting.pendingPlan.planId);
  assert.equal(turns, 1);
  assert.deepEqual(preparation.prepared.map((request) => request.reasoningEffortOverride), ['max', 'max']);
  await reopened.dispose();
});


test('first request reserves output budget before calling a Provider and preserves original input', async () => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:first-budget';
  await createSession(journal, sessionId, [workspaceBinding]);
  let calls = 0;
  const provider = { async *stream() { calls += 1; throw new Error('must not call Provider'); } };
  const preparation = fakeRunPreparation({ contextWindowTokens: 100, maxOutputTokens: 30 });
  const actor = actorWith(journal, sessionId, provider, emptyKernel(), preparation.port, 'first-budget');
  const original = 'Full original input '.repeat(500);
  await actor.submit(messageCommand(sessionId, 'command:first-budget', original));
  const projection = await waitForProjection(actor, (projection) => projection.run?.status === 'failed');
  assert.equal(calls, 0);
  assert.equal(projection.terminalError.code, 'context_input_budget_exceeded');
  assert.equal(projection.messages[0].content, original);
  assert.equal((await readEvents(journal, sessionId)).some((event) => event.type === 'context.compacted'), false);
  await actor.dispose();
});

test('direct Session input counts Unicode code points and replays the original attachment name', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:reference-boundary';
  await createSession(journal, sessionId, [workspaceBinding]);
  const provider = { async *stream(request) {
    yield providerEvent(request.requestId, 'assistant.message', { messageId: 'reply', content: 'OK' });
    yield providerEvent(request.requestId, 'completed', {});
  } };
  const actor = actorWith(journal, sessionId, provider, emptyKernel(), fakeRunPreparation().port, 'references');
  t.after(() => actor.dispose());
  const submit = (id, displayName) => actor.submit({ ...messageCommand(sessionId, id, 'Read this.'),
    filesystemReferences: [{ referenceId: 'ref:emoji', workspaceId: 'workspace:emoji', kind: 'file',
      logicalPath: 'example.txt', displayName, byteLength: 7, mediaType: 'text/plain' }] });
  const displayName = '😀'.repeat(41) + 'a'.repeat(75) + '.txt';
  assert.equal((await submit('valid', displayName)).status, 'accepted');
  await waitForProjection(actor, state => state.run?.status === 'completed');
  assert.equal((await submit('invalid', 'a'.repeat(121))).error?.code, 'message_filesystem_reference_invalid');
  const messages = projectSession(recoverSession(sessionId, await readEvents(journal, sessionId))).messages;
  assert.deepEqual(messages.filter(item => item.role === 'user').map(item => item.filesystemReferences[0].displayName), [displayName]);
});

test('new file inputs preserve the existing Provider prefix and keep historical files readable', async () => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:input-cache';
  await createSession(journal, sessionId, [workspaceBinding]);
  const requests = [];
  const provider = { async *stream(request) {
    requests.push(structuredClone(request));
    yield providerEvent(request.requestId, 'assistant.message', { messageId: `message:cache-${requests.length}`, content: 'Read the referenced input.' });
    yield providerEvent(request.requestId, 'completed', {});
  } };
  const preparation = fakeRunPreparation({ contextWindowTokens: 64000 });
  const actor = actorWith(journal, sessionId, provider, emptyKernel(), preparation.port, 'input-cache');
  for (let index = 0; index < 3; index += 1) {
    const command = messageCommand(sessionId, `command:cache-${index}`, index === 1 ? '' : `Original input ${index}`);
    if (index < 2) command.filesystemReferences = [{ referenceId: `reference:${index}`, workspaceId: `file-workspace:${index}`,
      logicalPath: 'user-input.txt', displayName: 'Pasted document', kind: 'file', mediaType: 'text/plain', byteLength: 100000, source: 'pastedText' }];
    await actor.submit(command);
    await waitForProjection(actor, (projection) => projection.run?.status === 'completed');
  }
  for (let index = 1; index < requests.length; index += 1) {
    assert.deepEqual(requests[index].tools, requests[0].tools);
    assert.deepEqual(requests[index].messages.slice(0, requests[index - 1].messages.length), requests[index - 1].messages);
  }
  assert.deepEqual(requests[2].workspaceBindings.map((binding) => binding.workspaceId), ['workspace:test', 'file-workspace:0', 'file-workspace:1']);
  const pastedMessage = (await actor.snapshot()).messages.find((message) => message.role === 'user' && message.content === '');
  assert.equal(pastedMessage.filesystemReferences[0].source, 'pastedText');
  const attachedText = requests[1].messages.at(-1).content;
  assert.match(attachedText, /Read the attached pasted text in full/);
  assert.doesNotMatch(attachedText, /fs[._]read|nextByte/, 'attachment instructions must also work with a Shell-only reader');
  await actor.dispose();
});

for (const shell of ['bash', 'powershell']) {
test(`workspace ${shell} Plan declares paths without locking its command text`, () => {
  const definition = sessionControlToolDefinitions().find((tool) => tool.inputSchema.properties?.mutationManifest);
  const input = { title: 'Build project', summary: 'Build in the allowed directory.',
    steps: [{ stepId: 'build', title: 'Build', details: 'Compile the project.' }],
    mutationManifest: [{ workspaceId: 'workspace:test', operation: shell, command: 'make build', writablePaths: [{ path: 'build', kind: 'directory' }] }] };
  const decoded = decodeSessionControlCall('call:plan-paths', definition.name, input);
  assert.deepEqual(decoded.draft.mutationManifest, input.mutationManifest);
  const projectFile = structuredClone(input);
  projectFile.mutationManifest[0].writablePaths = [{ path: 'src/main.cpp', kind: 'file' }];
  assert.throws(() => decodeSessionControlCall('call:project-file', definition.name, projectFile), /kind=directory/);
  const absentPaths = structuredClone(input);
  delete absentPaths.mutationManifest[0].writablePaths;
  assert.throws(() => decodeSessionControlCall('call:missing-paths', definition.name, absentPaths), /writablePaths/);
  const withoutCommand = structuredClone(input);
  delete withoutCommand.mutationManifest[0].command;
  assert.deepEqual(decodeSessionControlCall('call:scope-only', definition.name, withoutCommand).draft.mutationManifest,
    withoutCommand.mutationManifest);
  for (const [field, value] of [['workspaceMode', 'write'], ['executionScope', 'host']]) {
    const authorityField = structuredClone(input);
    authorityField.mutationManifest[0][field] = value;
    assert.throws(() => decodeSessionControlCall('call:authority-field', definition.name, authorityField), new RegExp(field));
  }
  const outside = structuredClone(input);
  outside.mutationManifest[0].writablePaths[0].path = '../outside';
  assert.throws(() => decodeSessionControlCall('call:outside', definition.name, outside), (error) => error.code === 'session_control_plan_target_invalid');
});

}


test('tool results use the originating handle before encoding and never reinterpret file text', async () => {
  const { toolResultContent } = await import('../dist/local-agent/modelToolResult.js');
  const { encodeProviderMessage } = await import('../dist/local-agent/providerToolCodec.js');
  const handles = new Map([['workspace:one', 'primary']]);
  const output = {workspaceId:'workspace:one', path:'src/main.cpp', paths:{workspace:'/project'}};
  const error = {code:'permission_denied', message:'Outside scope', workspaceId:'workspace:one'};
  const record = {toolName:'extension.read', input:{}, outcome:'failed', output, error, preparedEffect:{origin:'extension'}};
  const content = JSON.parse(toolResultContent(record, undefined, handles));
  assert.deepEqual(content.result, {workspace:'primary', path:'src/main.cpp', paths:{workspace:'/project'}});
  assert.equal(content.error.workspace, 'primary'); assert.equal(content.error.workspaceId, undefined);
  assert.equal(output.workspaceId, 'workspace:one');
  const file = '{"error":{"workspaceId":"literal data"}}';
  const message = {role:'tool', toolCallId:'call:old', content:file};
  assert.equal(encodeProviderMessage(message, {workspaceHandleById:new Map([['workspace:one','workspace2']])}).content,file);
});

test('explicit GUI rebind preserves waiting and uses the new catalog only for subsequent calls', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:host-rebind';
  await createSession(journal, sessionId, [workspaceBinding]);
  const oldBinding = { hostInstanceId: 'gui:old', windowLabel: 'main' };
  const newBinding = { hostInstanceId: 'gui:new', windowLabel: 'main' };
  const tool = { toolBindingRef: 'binding:status', name: 'computer.control', description: 'Read GUI status.',
    inputSchema: { type: 'object', properties: { action: { const: 'status' } }, required: ['action'] },
    possibleEffects: ['external'], availability: 'callable', origin: 'extension', pluginUri: 'plugin://computer-use@builtin' };
  const preparation = fakeRunPreparation({ apiSurface: 'responses', tools: [tool], contextWindowTokens: 32768 });
  const prepare = preparation.port.prepare;
  // The Kernel retains the active window across subsequent plugin refreshes for this run.
  let windowBinding = oldBinding;
  preparation.port.prepare = async request => {
    const result = await prepare(request);
    if (request.rebindHost) windowBinding = request.rebindHost.hostBinding;
    result.runtimeSnapshot.environment.hostBinding = windowBinding;
    if (windowBinding.hostInstanceId === newBinding.hostInstanceId) result.runtimeSnapshot.kernelCatalogSnapshotRef = 'catalog:new-gui';
    return result;
  };
  const requests = [], executions = [];
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    requests.push(request);
    if (requests.length === 1) yield providerEvent(request.requestId, 'output.item.completed', {
      outputIndex: 0, item: { type: 'function_call', call_id: 'native:question', name: 'interaction_request',
        arguments: JSON.stringify({ kind: 'question', prompt: 'Continue after reopening?', allowFreeform: true }), status: 'completed' },
    });
    else if (requests.length === 2) yield providerEvent(request.requestId, 'tool.call', {
      callId: 'native:status', name: 'computer_control', input: { action: 'status' },
    });
    else yield providerEvent(request.requestId, 'text.delta', { text: 'New GUI checked.' });
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel({ async execute(request) { executions.push(request); return completedExecutionReply(request, { status: 'ready' }); } }), preparation.port, 'host-rebind');
  t.after(() => actor.dispose());
  await actor.submit({ ...messageCommand(sessionId, 'command:start', 'Wait before using a new GUI.'), hostBinding: oldBinding,
    pluginSelections: [{ uri: tool.pluginUri, label: 'Computer', selectionId: 'selection:computer' }] });
  const waiting = await waitForProjection(actor, p => p.run?.status === 'waiting');
  const command = { schemaVersion: 'achbit.command.v3', type: 'run.host.rebind', commandId: 'command:rebind',
    sessionId, runId: waiting.run.runId, expectedHostBinding: oldBinding, hostBinding: newBinding };
  const stale = await actor.submit({ ...command, commandId: 'command:stale', expectedHostBinding: newBinding });
  assert.equal(stale.error.code, 'host_rebind_target_changed');
  assert.equal((await actor.submit(command)).status, 'accepted');
  assert.equal((await actor.submit(command)).status, 'replayed');
  const rebound = await actor.snapshot();
  assert.equal(rebound.run.status, 'waiting');
  assert.deepEqual(rebound.run.hostBinding, newBinding);
  assert.deepEqual(rebound.pendingInteraction, waiting.pendingInteraction);
  assert.equal(requests.length, 1, 'rebind does not answer, resume or replay');
  await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'interaction.respond', commandId: 'command:answer',
    sessionId, runId: waiting.run.runId, interactionId: waiting.pendingInteraction.interactionId, response: 'Continue.' });
  await waitForProjection(actor, p => p.run?.status === 'completed');
  assert.equal(executions.length, 1);
  assert.equal(executions[0].kernelCatalogSnapshotRef, 'catalog:new-gui');
  assert.ok(requests[1].tools.some(item => item.name === 'computer_control'));
  const resumed = requests[1].messages;
  const callIndex = resumed.findIndex(m => m.providerOutputBlocks?.some(b => b.providerCallId === 'native:question'));
  const resultIndex = resumed.findIndex(m => m.role === 'tool' && m.providerCallId === 'native:question');
  const noticeIndex = resumed.findIndex(m => m.content.includes('The user selected a new GUI target.')
    && m.content.includes('observationId') && m.content.includes('previewId'));
  assert.ok(callIndex >= 0 && resultIndex > callIndex && noticeIndex > resultIndex,
    'the GUI rebind notice must follow the pending native tool result, not split the call/result pair');
  assert.doesNotMatch(resumed[noticeIndex].content, /gui:new|hostInstanceId|windowLabel/u);
  assert.deepEqual(requests[2].messages.slice(0, resumed.length), resumed,
    'later requests retain the same binding-notice position in the completed history');
  assert.equal(requests[1].providerRuntimeRef, requests[0].providerRuntimeRef);
  const rebindEvents = (await readEvents(journal, sessionId)).filter(e => e.type === 'run.host.rebound');
  assert.equal(rebindEvents.length, 1);
  assert.deepEqual(rebindEvents[0].payload.hostBinding, newBinding);
  assert.equal(rebindEvents[0].payload.toolView.kernelCatalogSnapshotRef, 'catalog:new-gui');
  assert.equal((await actor.submit({ ...command, commandId: 'command:finished' })).error.code, 'host_rebind_not_waiting');
});


for (const mode of ['streaming', 'retrying', 'waiting']) test(`confirmed update shutdown settles ${mode} as cancelled`, async t => {
  const journal = new InMemoryCommandJournal(), sessionId = `session:update-${mode}`;
  await createSession(journal, sessionId);
  let sends = 0;
  const actor = actorWith(journal, sessionId, { async *stream(request, signal) {
    sends++;
    if (mode === 'retrying') yield providerEvent(request.requestId, 'failed', {
      code: 'provider_transport_failed', message: 'Reset', diagnostics: {
        source: 'providerTransport', phase: 'send', category: 'network', retryable: true, causes: [],
      },
    });
    else if (mode === 'waiting') {
      yield providerEvent(request.requestId, 'tool.call', { callId: 'question:update', name: 'interaction_request',
        input: { mode: 'wait', kind: 'question', prompt: 'Continue?', allowFreeform: true } });
      yield providerEvent(request.requestId, 'completed', {});
    } else { await waitForAbort(signal); throw signal.reason; }
  } }, emptyKernel(), fakeRunPreparation().port, `update-${mode}`);
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:start', 'Wait for the update.'));
  await waitForProjection(actor, p => mode === 'waiting' ? p.run?.status === 'waiting'
    : mode === 'retrying' ? p.providerAttempts?.at(-1)?.phase === 'retryWaiting' : sends === 1);
  await actor.dispose(true);
  const state = projectSession(recoverSession(sessionId, await readEvents(journal, sessionId)));
  assert.equal(state.run.status, 'cancelled');
  assert.equal(state.terminalError, null);
  const events = await readEvents(journal, sessionId);
  assert.equal(events.filter(event => event.type === 'run.settled').length, 1);
  assert.equal(events.filter(event => event.type === 'run.runtime.released').length, 1);
  assert.equal(sends, 1);
});
