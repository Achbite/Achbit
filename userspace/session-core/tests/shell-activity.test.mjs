import test from 'node:test';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import {
  createSession, workspaceBinding, fakeRunPreparation, actorWith, providerEvent, jsonMessagePayload,
  emptyKernel, completedExecutionReply, messageCommand, waitForProjection, singleEvent, readEvents,
  waitUntil, assertEventOrder, failedExecutionReply,
} from './local-agent-fixtures.mjs';
import assert from 'node:assert/strict';
import { readConversation } from '../dist/local-agent/conversationRead.js';
import { SessionService, projectSession, loopSnapshot } from '../dist/index.js';


test('explicit run approvals are journaled and only accepted for a Kernel candidate', async (t) => {
  for (const mode of ['once', 'run', 'cancel']) {
    const candidate = mode === 'run';
    const journal = new InMemoryCommandJournal(), sessionId = `session:run-approval-${mode}`;
    await createSession(journal, sessionId, [workspaceBinding]);
    const preparation = fakeRunPreparation({ tools: [{
      toolBindingRef: 'binding:approval', name: 'web.fetch', description: 'Read URL', origin: 'coreBuiltin', availability: 'callable',
      possibleEffects: ['network'], inputSchema: { type: 'object', properties: { url: { type: 'string' } }, required: ['url'] },
    }] });
    const preview = { summary: 'Approval fixture', effects: ['external'], logicalTargets: ['.'],
      ...(candidate ? { authorizationScope: 'runHostShell', authorizationContext: { workspaceId: workspaceBinding.workspaceId, shell: '/bin/bash' } } : {}) };
    let calls = 0;
    const actor = actorWith(journal, sessionId, { async *stream(request) {
      if (++calls === 1) yield providerEvent(request.requestId, 'tool.call', { callId: 'provider:approval', name: request.tools.find((tool) => tool.inputSchema.properties?.url).name, input: { url: 'https://example.test' } });
      else {
        const result = jsonMessagePayload(request.messages.find(message => message.providerCallId === 'provider:approval'));
        assert.deepEqual(result, candidate ? { result: { content: 'Result' }, grantedScope: 'runHostShell' } : { content: 'Result' });
        yield providerEvent(request.requestId, 'assistant.message', { messageId: 'message:done', content: 'Done.' });
      }
      yield providerEvent(request.requestId, 'completed', {});
    } }, emptyKernel({ async execute(request) {
      if (!request.nonWorkspaceAuthority) return { schemaVersion: 'achbit.kernel-reply', type: 'tool.execution', requestId: request.requestId, callId: request.callId, status: 'approvalRequired', approvalId: 'approval:run', preview };
      return completedExecutionReply(request, { content: 'Result' });
    } }), preparation.port, 'run-approval');
    t.after(() => actor.dispose());
    await actor.submit(messageCommand(sessionId, 'command:start', 'Exercise approval.'));
    const waiting = await waitForProjection(actor, (state) => state.pendingApproval !== null);
    const approval = waiting.pendingApproval;
    if (mode === 'cancel') {
      await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'run.cancel', commandId: 'command:cancel-before-effect', sessionId, runId: approval.runId });
      await waitForProjection(actor, state => state.run?.status === 'cancelled');
      const held = singleEvent(await readEvents(journal, sessionId), 'tool.not-executed');
      const { items } = await readConversation(journal, { sessionId, view: 'tools' });
      const row = items.find(item => item.callId === approval.callId);
      assert.equal(row?.eventId, held.eventId);
      assert.equal(row.attemptId, held.payload.attemptId);
      assert.equal(row.outcome, 'notExecuted');
      assert.equal(row.reason, 'cancelled');
      assert.equal(Object.hasOwn(row, 'recordId'), false);
      continue;
    }
    const command = { schemaVersion: 'achbit.command.v3', type: 'approval.respond', commandId: 'command:allow-run', sessionId,
      runId: approval.runId, callId: approval.callId, approvalId: approval.approvalId, decision: 'allow', authorizationScope: 'runHostShell' };
    const reply = await actor.submit(command);
    assert.equal(reply.status, candidate ? 'accepted' : 'rejected');
    if (!candidate) {
      assert.equal((await actor.snapshot()).pendingApproval.approvalId, approval.approvalId);
      await actor.submit({ ...command, commandId: 'command:allow-once', authorizationScope: undefined });
    }
    await waitForProjection(actor, (state) => state.run?.status === 'completed');
    const resolved = singleEvent(await readEvents(journal, sessionId), 'approval.resolved');
    assert.equal(resolved.payload.authorizationScope, candidate ? 'runHostShell' : undefined);
    assert.equal(resolved.payload.decision, 'allow');
  }
});

test('read-only bash result projects its real write scope and continues the Loop', async () => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:bash-read-chain';
  await createSession(journal, sessionId, [workspaceBinding]);

  const preparedTool = {
    toolBindingRef: 'tool-binding:bash:g1',
    name: 'bash',
    description: 'Execute one bounded Bash command.',
    inputSchema: {
      type: 'object',
      additionalProperties: false,
      required: ['command'],
      properties: {
        command: { type: 'string' },
        timeout: { type: 'integer' },
      },
    },
    possibleEffects: ['process', 'workspaceMutation', 'external'],
    availability: 'callable',
    origin: 'coreBuiltin',
  };
  const preparation = fakeRunPreparation({ tools: [preparedTool] });
  const kernelRequests = [];
  const kernel = emptyKernel({
    async execute(request) {
      kernelRequests.push(structuredClone(request));
      const reply = completedExecutionReply(request, {
        workspaceId: workspaceBinding.workspaceId,
        command: request.input.command,
        cwd: '.',
        workspaceMode: 'read',
        executionScope: 'workspace',
        terminal: false,
        stdout: 'probe-ok',
        stderr: '',
        exitCode: 0,
        success: true,
        timedOut: false,
        truncated: false,
        capturedBytes: 8,
        durationMs: 1,
        environment: {
          shell: '/bin/bash',
          interactive: false,
          executionScope: 'workspace',
          terminal: false,
          pathSource: 'hostPlusStandardDeveloperPaths',
          writeScope: 'authorizedResources',
          homeWritable: true,
          networkAccess: false,
        },
      });
      reply.record.preparedEffect.logicalTargets = ['.'];
      Object.assign(reply.record.preparedEffect.canonicalInvocation.arguments, { workspaceMode: 'read', executionScope: 'workspace' });
      reply.record.preparedEffect.processWorkspaceMode = 'read';
      reply.record.preparedEffect.processExecutionScope = 'workspace';
      return reply;
    },
  });
  const providerRequests = [];
  const provider = {
    async *stream(request) {
      providerRequests.push(structuredClone(request));
      if (providerRequests.length === 1) {
        const definition = request.tools.find((candidate) => (
          candidate.inputSchema?.properties?.command !== undefined
        ));
        assert.ok(definition, 'bash must be exposed to the Provider');
        yield providerEvent(request.requestId, 'tool.call', {
          callId: 'provider-call:bash-read',
          name: definition.name,
          input: {
            workspace: 'primary',
            command: "printf 'probe-ok'",
          },
        });
        yield providerEvent(request.requestId, 'completed', {});
        return;
      }

      const toolResult = jsonMessagePayload(request.messages.find(message => message.providerCallId === 'provider-call:bash-read'));
      assert.deepEqual(toolResult, { stdout: 'probe-ok', exitCode: 0 });
      yield providerEvent(request.requestId, 'assistant.message', {
        messageId: 'provider-message:bash-read-answer',
        content: 'Read-only shell continuation completed.',
      });
      yield providerEvent(request.requestId, 'completed', {});
    },
  };
  const actor = actorWith(
    journal,
    sessionId,
    provider,
    kernel,
    preparation.port,
    'bash-read-chain',
  );

  await actor.submit(messageCommand(
    sessionId,
    'command:bash-read',
    'Run the read-only shell probe.',
  ));
  const projection = await waitForProjection(
    actor,
    (value) => value.run?.status === 'completed',
  );
  await waitUntil(() => preparation.released.length === 1, 'process shell runtime release');

  assert.equal(providerRequests.length, 2);
  assert.equal(kernelRequests.length, 1);
  assert.equal('workspaceMode' in kernelRequests[0].input, false);
  assert.equal('executionScope' in kernelRequests[0].input, false);
  const shellActivity = projection.activities.find((activity) => (
    activity.callId === kernelRequests[0].callId
  ));
  assert.equal(shellActivity?.status, 'completed');
  assert.equal(shellActivity?.tool?.shell?.result?.environment.writeScope, 'authorizedResources');
  assert.equal(shellActivity?.tool?.shell?.result?.environment.homeWritable, true);
  assert.equal(shellActivity?.tool?.shell?.result?.environment.networkAccess, false);
  const events = await readEvents(journal, sessionId);
  const requested = singleEvent(events, 'tool.requested');
  const completed = singleEvent(events, 'tool.completed');
  const providerCompletions = events.filter((event) => event.type === 'provider.turn.settled');
  assert.equal(providerCompletions.length, 2);
  assertEventOrder(requested, completed, providerCompletions[1]);

  await actor.dispose();

  for (const writeScope of ['workspaceAndKernelTemporary', 'kernelTemporaryOnly', 'recordedScope']) {
    const history = structuredClone(events);
    const environment = history.find((event) => event.type === 'tool.completed').payload.record.output.environment;
    Object.assign(environment, { writeScope, homeWritable: false, networkAccess: false });
    const beforeRead = structuredClone(history);
    const service = new SessionService({ async *read() { yield* history; } }, {
      async create() { throw new Error('Reading history must not prepare or execute a run'); },
    });
    const restored = await service.snapshot(sessionId);
    const result = restored.activities.find((activity) => activity.callId === kernelRequests[0].callId).tool.shell.result;
    assert.deepEqual(result.environment, environment);
    assert.deepEqual(history, beforeRead);
    assert.deepEqual(restored.shellAuthorizations, []);
    environment.homeWritable = 'false';
    const invalidHistory = structuredClone(history);
    const readable = await service.snapshot(sessionId);
    const invalidTool = readable.activities.find((activity) => activity.callId === kernelRequests[0].callId);
    assert.equal(invalidTool.status, 'completed');
    assert.equal(invalidTool.tool.shell, undefined);
    assert.equal(invalidTool.tool.projectionError.code, 'bash_projection_environment_invalid');
    assert.deepEqual(readable.messages, restored.messages);
    assert.deepEqual(readable.run, restored.run);
    assert.deepEqual(history, invalidHistory);
  }
  for (const [detail, expectedCode] of [
    [{ fileChanges: [{ workspaceId: workspaceBinding.workspaceId, path: 'output.txt', kind: ['create'],
      before: { exists: false }, after: { exists: true, contentRef: 'content:one' } }] }, 'kernel_file_changes_invalid'],
    [{ artifacts: [{ artifactId: 'artifact:mode', label: 'Output', contentType: 'text/plain',
      contentMode: ['fixed'], logicalPath: 'output.txt' }] }, 'tool_artifact_invalid'],
    [{ fileChanges: [{ workspaceId: workspaceBinding.workspaceId, path: 'output.txt', kind: 'create',
      before: { exists: false }, after: { exists: true, contentRef: 'content:one', sizeBytes: '12' } }] }, 'kernel_file_changes_invalid'],
    [{ artifacts: [{ artifactId: 'artifact:bad', label: 'Output', contentType: 'text/plain', contentMode: 'fixed' }] }, 'tool_artifact_resource_invalid'],
  ]) {
    const history = structuredClone(events);
    Object.assign(history.find((event) => event.type === 'tool.completed').payload.record.output, detail);
    const original = structuredClone(history);
    const service = new SessionService({ async *read() { yield* history; } }, {
      async create() { throw new Error('History must not start a run'); },
    });
    const readable = await service.snapshot(sessionId);
    const tool = readable.activities.find((activity) => activity.callId === kernelRequests[0].callId).tool;
    assert.equal(tool.projectionError.code, expectedCode);
    assert.equal(tool.shell.result.exitCode, 0);
    assert.equal(readable.run.status, 'completed');
    assert.deepEqual(readable.messages, projection.messages);
    assert.deepEqual(history, original);
  }
  for (const extra of [{ operation: 'fs.delete', targets: ['logs'], workspaceId: workspaceBinding.workspaceId }, { rule: 'example' }]) {
    const history = structuredClone(events);
    const record = history.find((event) => event.type === 'tool.completed').payload.record;
    record.outcome = 'denied';
    record.error = { code: 'operation_denied', message: 'Original refusal.', ...extra };
    const original = structuredClone(history);
    const readable = projectSession(loopSnapshot(sessionId, history).state);
    const activity = readable.activities.find((item) => item.callId === record.callId);
    assert.equal(activity.status, 'denied');
    assert.deepEqual(activity.tool.error, { code: 'operation_denied', message: 'Original refusal.' });
    assert.equal(activity.tool.projectionError, undefined);
    assert.equal(readable.run.status, 'completed');
    assert.deepEqual(history, original);
  }
  assert.equal(kernelRequests.length, 1);
  assert.equal(providerRequests.length, 2);
  assert.equal(preparation.prepared.length, 1);
});

for (const toolName of ['bash', 'powershell']) {
for (const output of [null, { stage: 'execution', details: { toolId: toolName } }]) {
  test(`pre-spawn shell failure settles and replays without invented process output (${toolName}, ${output === null ? 'null' : 'diagnostic'})`, async (t) => {
    const journal = new InMemoryCommandJournal();
    const sessionId = 'session:shell-unavailable';
    await createSession(journal, sessionId, [workspaceBinding]);
    const preparation = fakeRunPreparation({ tools: [{
      toolBindingRef: `tool-binding:${toolName}:g1`, name: toolName, description: 'Run the selected shell.',
      inputSchema: { type: 'object', required: ['command'], properties: {
        command: { type: 'string' },
      } }, possibleEffects: ['process', 'workspaceMutation', 'external'], availability: 'callable', origin: 'coreBuiltin',
    }] });
    const error = { code: `${toolName}_unavailable`, message: 'No Bash executable is available for the bound workspace.' };
    let calls = 0;
    const kernel = emptyKernel({ async execute(request) {
      calls += 1;
      const reply = failedExecutionReply(request, output, error);
      reply.record.preparedEffect.logicalTargets = ['.'];
      Object.assign(reply.record.preparedEffect.canonicalInvocation.arguments, { workspaceMode: 'read', executionScope: 'workspace' });
      reply.record.preparedEffect.processWorkspaceMode = 'read';
      reply.record.preparedEffect.processExecutionScope = 'workspace';
      return reply;
    } });
    let turns = 0;
    const provider = { async *stream(request) {
      if (++turns === 1) {
        yield providerEvent(request.requestId, 'tool.call', { callId: 'provider:shell-unavailable', name: request.tools[0].name,
          input: { workspace: 'primary', command: 'git status -sb' } });
      } else {
        const result = jsonMessagePayload(request.messages.find(message => message.providerCallId === 'provider:shell-unavailable'));
        assert.deepEqual(result, output ? { error, result: { details: output.details } } : { error });
        yield providerEvent(request.requestId, 'assistant.message', { messageId: `provider:answer:${turns}`, content: 'The shell could not start.' });
      }
      yield providerEvent(request.requestId, 'completed', {});
    } };
    let actor = actorWith(journal, sessionId, provider, kernel, preparation.port, 'shell-unavailable');
    t.after(() => actor.dispose());
    await actor.submit(messageCommand(sessionId, 'command:shell-unavailable', 'Check the branch.'));
    const projection = await waitForProjection(actor, (value) => value.run?.status === 'completed');
    const activity = projection.activities.find((item) => item.tool?.shell);
    assert.equal(activity?.status, 'failed');
    assert.equal(activity?.tool?.shell?.result, undefined);
    assert.equal(activity?.tool?.shell?.command, 'git status -sb');
    const events = await readEvents(journal, sessionId);
    assert.equal(singleEvent(events, 'tool.completed').payload.record.error.code, `${toolName}_unavailable`);
    singleEvent(events, 'run.runtime.released');
    singleEvent(events, 'run.settled');
    assert.equal(preparation.released.length, 1);
    await actor.dispose();
    actor = actorWith(journal, sessionId, provider, kernel, preparation.port, 'shell-reopened');
    await actor.recover();
    await actor.submit(messageCommand(sessionId, 'command:shell-after-restart', 'Explain the error.'));
    await waitForProjection(actor, (value) => value.run?.status === 'completed' && preparation.released.length === 2);
    assert.equal(calls, 1);
  });
}
}

test('a run without workspace bindings never exposes workspace-scoped tools', async () => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:no-workspace-tools';
  await createSession(journal, sessionId);
  const tools = [
    {
      toolBindingRef: 'tool-binding:list:no-workspace',
      name: 'fs.read',
      description: 'Read one workspace file.',
      inputSchema: {
        type: 'object',
        required: ['path'],
        properties: {
          path: { type: 'string' },
        },
      },
      possibleEffects: ['workspaceRead'],
      availability: 'callable',
      origin: 'coreBuiltin',
    },
    {
      toolBindingRef: 'tool-binding:shell:no-workspace',
      name: 'bash',
      description: 'Run one workspace process.',
      inputSchema: {
        type: 'object',
        required: ['command'],
        properties: {
          command: { type: 'string' },
        },
      },
      possibleEffects: ['process', 'workspaceMutation', 'external'],
      availability: 'callable',
      origin: 'coreBuiltin',
    },
    {
      toolBindingRef: 'tool-binding:web:no-workspace',
      name: 'web.search',
      description: 'Search a non-workspace source.',
      inputSchema: { type: 'object' },
      possibleEffects: ['network'],
      availability: 'callable',
      origin: 'coreBuiltin',
    },
    {
      toolBindingRef: 'tool-binding:mcp:no-workspace',
      name: 'mcp.echo',
      description: 'Call a non-workspace external tool.',
      inputSchema: { type: 'object' },
      possibleEffects: ['external'],
      availability: 'callable',
      origin: 'extension',
      pluginUri: 'plugin://echo@test',
    },
  ];
  const preparation = fakeRunPreparation({
    tools,
    toolPromptContributions: tools.filter((tool) => tool.origin === 'coreBuiltin').map((tool) => ({
      contributionRef: `tool-prompt-contribution:${tool.name}`,
      canonicalToolName: tool.name,
      preparedToolBindingRef: tool.toolBindingRef,
      origin: tool.origin,
      promptSnippet: tool.description,
      usageGuidelines: [],
    })),
  });
  let capturedRequest;
  const actor = actorWith(
    journal,
    sessionId,
    {
      async *stream(request) {
        capturedRequest = structuredClone(request);
        yield providerEvent(request.requestId, 'assistant.message', {
          messageId: 'provider-message:no-workspace',
          content: 'No workspace is required for this answer.',
        });
        yield providerEvent(request.requestId, 'completed', {});
      },
    },
    emptyKernel(),
    preparation.port,
    'no-workspace-tools',
  );

  await actor.submit({ ...messageCommand(sessionId, 'command:no-workspace', 'Report your status.'),
    pluginSelections: [{ uri: 'plugin://echo@test', label: 'Echo', selectionId: 'selection:echo' }] });
  const projection = await waitForProjection(
    actor,
    (value) => value.run?.status === 'completed',
  );
  assert.deepEqual(capturedRequest.workspaceBindings, []);
  assert.deepEqual(capturedRequest.tools.map((tool) => tool.name), [
    'web_search',
    'artifact_present',
    'interaction_request',
    'session',
    'mcp_echo',
  ]);
  const searchDescription = tools.find(tool => tool.name === 'web.search').description;
  assert.equal(capturedRequest.tools.find(tool => tool.name === 'web_search').description, searchDescription);
  assert.equal(capturedRequest.messages.some(message => (
    message.role === 'system' && message.content.includes(searchDescription)
  )), false, 'the tool description is not duplicated in system guidance');
  assert.deepEqual(capturedRequest.hostedTools, []);
  assert.equal(capturedRequest.tools.some((tool) => (
    tool.inputSchema?.properties?.workspaceId !== undefined || tool.inputSchema?.properties?.workspace !== undefined
  )), false);
  assert.deepEqual(
    projection.contextCompositions.at(-1).tools.map((tool) => tool.itemId),
    ['web.search', 'artifact.present', 'interaction.request', 'session', 'mcp.echo'],
  );
  await actor.dispose();
});
