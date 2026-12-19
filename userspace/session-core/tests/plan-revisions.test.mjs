import test from 'node:test';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import {
  createSession, workspaceBinding, fakeRunPreparation, providerEvent, jsonMessagePayload,
  todoUpdateEvents, actorWith, emptyKernel, messageCommand, waitForProjection, waitUntil, readEvents,
  singleEvent, assertEventOrder, completedExecutionReply, failedExecutionReply,
} from './local-agent-fixtures.mjs';
import assert from 'node:assert/strict';
import { decodeSessionControlCall } from '../dist/local-agent/sessionControls.js';
import { publishPlan } from '../dist/local-agent/planStage.js';
import { runtimeInstructions, sessionControlToolDefinitions } from '../dist/index.js';


test('unfinished Todo preserves final explanation and progress while the run ends normally', async () => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:confirmed-plan-answer-rejected';
  await createSession(journal, sessionId, [workspaceBinding]);
  const preparation = fakeRunPreparation({ permissions: { 'agent.permissions.workspaceMutation': 'plan' } });
  const providerRequests = [];
  const provider = {
    async *stream(request) {
      providerRequests.push(structuredClone(request));
      const planDefinition = request.tools.find((candidate) => (
        candidate.inputSchema?.properties?.mutationManifest !== undefined
      ));
      if (providerRequests.length === 1) {
        assert.equal(request.responseConstraint, 'normal');
        assert.ok(planDefinition, 'plan.publish must be available');
        yield providerEvent(request.requestId, 'tool.call', {
          callId: 'provider-call:plan',
          name: planDefinition.name,
          input: {
            title: 'Execute one confirmed step',
            summary: 'The confirmed step must enter an execution turn.',
            steps: [{
              stepId: 'execute-step',
              title: 'Execute the step',
              details: 'Use the available structured actions after confirmation.',
            }],
            mutationManifest: [],
          },
        });
        yield providerEvent(request.requestId, 'completed', {});
        return;
      }

      if (providerRequests.length === 2) {
        assert.equal(request.messages.some(message => jsonMessagePayload(message)?.type === 'todo.current'), false);
        yield* todoUpdateEvents(request, ['Execute the step'], 'pending');
        return;
      }
      assert.equal(providerRequests.length, 3);
      assert.equal(request.responseConstraint, 'normal');
      assert.ok(request.messages.map(jsonMessagePayload).some(payload => payload?.response?.kind === 'confirm'));
      yield providerEvent(request.requestId, 'assistant.message', {
        messageId: 'provider-message:invalid-execution-answer',
        content: 'Execution is blocked. The confirmed work has not been completed.',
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
    'confirmed-plan-answer-rejected',
  );

  await actor.submit(messageCommand(
    sessionId,
    'command:plan-start',
    'Publish and execute a confirmed plan.',
  ));
  const waiting = await waitForProjection(actor, (value) => (
    value.run?.status === 'waiting' && value.pendingPlan !== null
  ));
  const plan = waiting.pendingPlan;
  const confirmationReply = await actor.submit({
    schemaVersion: 'achbit.command.v3',
    type: 'plan.respond',
    commandId: 'command:plan-confirm',
    sessionId,
    runId: waiting.run.runId,
    planId: plan.planId,
    revision: plan.revision,
    response: { kind: 'confirm' },
  });
  assert.equal(confirmationReply.status, 'accepted');

  const failed = await waitForProjection(actor, (value) => value.run?.status === 'completed');
  await waitUntil(() => preparation.released.length === 1, 'completed run runtime release');
  assert.equal(providerRequests.length, 3);
  assert.equal(failed.plans[0].status, 'confirmed');
  assert.equal(failed.todoList.items[0].status, 'pending');
  assert.equal(failed.terminalError, null);
  assert.equal(failed.activePlanRef, null);

  const events = await readEvents(journal, sessionId);
  const confirmed = singleEvent(events, 'plan.confirmed');
  const progressed = singleEvent(events, 'todo.updated');
  assert.ok(progressed.callId, 'unfinished progress came from the model');
  const completions = events.filter((event) => event.type === 'provider.turn.settled');
  const settlement = singleEvent(events, 'run.settled');
  assert.equal(completions.length, 3);
  assert.equal(settlement.payload.outcome, 'completed');
  const finalMessage = events.find((event) => event.type === 'message.committed' && event.payload.role === 'assistant');
  assert.equal(finalMessage?.payload.content, 'Execution is blocked. The confirmed work has not been completed.');
  assert.equal(events.some((event) => event.type === 'plan.completed'), false);
  assert.equal(events.some((event) => event.type === 'tool.requested'), false);
  assertEventOrder(confirmed, progressed, completions[2], finalMessage, singleEvent(events, 'run.finishing'), singleEvent(events, 'run.runtime.released'), settlement);

  await actor.dispose();
});

test('scope-only proposals preserve phase definitions and cannot silently rewrite the Plan', () => {
  const previous = { planId: 'plan:scope', revision: 1, runId: 'run:scope', status: 'confirmed',
    title: 'Implement', summary: 'Approved work',
    steps: [{ stepId: 'core', title: 'Core', details: 'Implement the required behavior.', verification: ['--werror'] }],
    mutationManifest: [{ workspaceId: 'workspace:scope', operation: 'fs.edit', target: 'src', targetKind: 'directoryTree' }],
  };
  const input = { mode: 'extendScope', summary: 'Include test changes', mutationManifest: [
    { workspaceId: 'workspace:scope', operation: 'fs.write', target: 'tests', targetKind: 'directoryTree' },
  ] };
  const decoded = decodeSessionControlCall('call:scope', 'plan.publish', input);
  assert.throws(() => decodeSessionControlCall('call:operation', 'plan.publish', { ...input,
    mutationManifest: [{ ...input.mutationManifest[0], operation: ['fs.write'] }] }),
  error => error.code === 'session_control_plan_operation_unknown');
  const event = publishPlan({ plans: [previous] }, previous.runId, decoded.callId, 'provider:scope', decoded.draft, ['workspace:scope'], () => 'plan:new');
  assert.equal(event.type, 'plan.published');
  assert.equal(event.payload.planId, previous.planId);
  assert.equal(event.payload.revision, 2);
  assert.deepEqual(event.payload.steps, previous.steps);
  assert.equal(event.payload.summary, `${previous.summary}\n\n${input.summary}`);
  assert.deepEqual(event.payload.mutationManifest, [...previous.mutationManifest, ...input.mutationManifest]);
  assert.equal('mode' in event.payload, false, 'the journal keeps a complete Plan fact');
  assert.throws(() => decodeSessionControlCall('call:mixed', 'plan.publish', { ...input, steps: [] }),
    (error) => error.code === 'session_control_shape_invalid');
  const absent = publishPlan({ plans: [] }, previous.runId, decoded.callId, 'provider:scope', decoded.draft, ['workspace:scope'], () => 'plan:new');
  assert.equal(absent.type, 'session.control.rejected');
  assert.equal(absent.payload.error.code, 'plan_scope_extension_not_active');
  const repeated = publishPlan({ plans: [previous] }, previous.runId, decoded.callId, 'provider:scope',
    { ...input, mutationManifest: previous.mutationManifest }, ['workspace:scope'], () => 'plan:new');
  assert.equal(repeated.payload.error.code, 'plan_scope_extension_unchanged');
});

test('Plan revisions preserve independent Todo and completed Todo does not revoke approved scope', async (t) => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:plan-revision-progress';
  await createSession(journal, sessionId, [workspaceBinding]);
  const preparation = fakeRunPreparation({ permissions: { 'agent.permissions.workspaceMutation': 'plan' }, contextWindowTokens: 100_000, tools: [{
    toolBindingRef: 'tool-binding:write:g1', name: 'fs.write', description: 'Write an approved file.',
    inputSchema: { type: 'object', required: ['path', 'content'], properties: { path: { type: 'string' }, content: { type: 'string' } } },
    possibleEffects: ['workspaceMutation'], availability: 'callable', origin: 'coreBuiltin',
  }] });
  const initial = {
    title: 'Implement and verify', summary: 'Complete the approved work.',
    steps: [
      { stepId: 'implement', title: 'Implement', details: 'Write the implementation.' },
      { stepId: 'verify', title: 'Verify', details: 'Check the result.' },
    ],
    mutationManifest: [{ workspace: 'primary', operation: 'fs.write', target: 'README.md' }],
  };
  const cleanup = { stepId: 'cleanup', title: 'Clean up', details: 'Ignore generated files.' };
  const revised = {
    ...initial, title: 'Implement, verify and clean up',
    steps: [{ ...cleanup, title: 'Finish and verify cleanup' }],
    mutationManifest: [...initial.mutationManifest, { workspace: 'primary', operation: 'fs.write', target: '.gitignore' }],
  };
  const requests = [];
  const executions = [];
  let originalTodo;
  const kernel = emptyKernel({ async execute(request) {
    executions.push(structuredClone(request));
    const authority = request.planAuthorities[0];
    assert.equal(authority.revision, Math.min(executions.length, 2));
    assert.deepEqual(authority.coveredOperations.map((operation) => operation.target), executions.length === 1 ? ['README.md'] : ['README.md', '.gitignore']);
    return completedExecutionReply(request, { written: true });
  } });
  const provider = { async *stream(request) {
    requests.push(structuredClone(request));
    const turn = requests.length;
    assert.ok(turn <= 9);
    if (turn > 1) {
      const previous = requests.at(-2);
      assert.deepEqual(request.tools, previous.tools, 'Plan phases preserve tool definitions and ordering');
      assert.deepEqual(request.messages.slice(0, previous.messages.length), previous.messages, 'Plan phases append facts without rewriting the cached prefix');
    }
    assert.equal(request.responseConstraint, 'normal');
    const payloads = request.messages.map(jsonMessagePayload);
    const todo = (await actor.snapshot()).todoList;
    const planTool = request.tools.find((tool) => tool.inputSchema.properties?.mutationManifest);
    const progressTool = request.tools.find((tool) => tool.name === 'todo_update');
    const writeTool = request.tools.find((tool) => tool.inputSchema.properties?.content);
    let name, input;
    if (turn === 1) { name = planTool.name; input = initial; }
    else if (turn === 2) {
      assert.equal(todo, null);
      yield providerEvent(request.requestId, 'tool.call', { callId: 'provider-call:initial-progress', name: progressTool.name,
        input: { items: initial.steps.map(step => ({ text: step.title, status: 'pending' })) } });
      name = writeTool.name; input = { workspace: 'primary', path: 'README.md', content: 'Implemented.' };
    } else if (turn === 3) {
      originalTodo = structuredClone(todo);
      name = progressTool.name; input = { items: todo.items.map((item, index) => ({ text: item.text, status: index === 0 ? 'completed' : 'inProgress' })) };
    } else if (turn === 4) {
      name = planTool.name; input = revised;
    } else if (turn === 5) {
      assert.equal(todo.runId, originalTodo.runId);
      assert.equal(todo.revision, 2);
      assert.deepEqual(todo.items.map(item => item.text), originalTodo.items.map(item => item.text));
      assert.deepEqual(todo.items.map(item => item.status), ['completed', 'inProgress']);
      name = writeTool.name; input = { workspace: 'primary', path: '.gitignore', content: 'core\n' };
    } else if (turn === 6) {
      name = progressTool.name; input = { items: [
        { text: todo.items[0].text, status: 'completed' }, { text: 'Clean up', status: 'invented' },
      ] };
    } else if (turn === 7) {
      const error = payloads.findLast(payload => payload?.accepted === false).error;
      assert.equal(error.code, 'todo_update_invalid');
      assert.equal(todo.items[1].status, 'inProgress', 'invalid progress applies no partial update');
      name = progressTool.name; input = { items: [...todo.items.map(item => ({ text: item.text, status: 'completed' })), { text: 'Clean up', status: 'completed' }] };
    } else if (turn === 8) {
      assert.ok(todo.items.every(item => item.status === 'completed'));
      name = writeTool.name; input = { workspace: 'primary', path: '.gitignore', content: 'core\nbuild\n' };
    } else {
      yield providerEvent(request.requestId, 'assistant.message', { messageId: 'message:revision-finished', content: 'The revised work and cleanup are complete.' });
      yield providerEvent(request.requestId, 'completed', {});
      return;
    }
    yield providerEvent(request.requestId, 'tool.call', { callId: `provider-call:revision-${turn}`, name, input });
    yield providerEvent(request.requestId, 'completed', {});
  } };
  const actor = actorWith(journal, sessionId, provider, kernel, preparation.port, 'revision');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:revision-start', 'Implement and verify.'));
  let waiting = await waitForProjection(actor, (value) => value.pendingPlan?.revision === 1);
  const firstId = waiting.pendingPlan.planId;
  for (const revision of [1, 2]) {
    if (revision === 2) {
      waiting = await waitForProjection(actor, (value) => value.pendingPlan?.revision === 2);
      assert.equal(waiting.pendingPlan.planId, firstId);
      assert.deepEqual(waiting.pendingPlan.steps.map(step => step.stepId), ['cleanup'], 'execution phases can be merged without preserving obsolete step IDs');
      assert.equal(waiting.todoList.items.length, 2, 'the proposed revision cannot replace Todo before confirmation');
      assert.deepEqual(waiting.todoList.items.map((item) => ({ text: item.text, status: item.status })),
        originalTodo.items.map((item, index) => ({ text: item.text, status: index === 0 ? 'completed' : 'inProgress' })),
        'Plan proposals preserve the independent Todo labels and observed progress until the user decides');
      assert.equal(executions.length, 1, 'new scope must wait for user confirmation');
    }
    await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'plan.respond', commandId: `command:revision-confirm-${revision}`, sessionId,
      runId: waiting.run.runId, planId: firstId, revision, response: { kind: 'confirm' } });
  }
  const completed = await waitForProjection(actor, (value) => value.run?.status === 'completed');
  assert.deepEqual(completed.plans.map((plan) => plan.status), ['superseded', 'confirmed']);
  assert.ok(completed.todoList.items.every((item) => item.status === 'completed'));
  assert.equal(requests.length, 9);
  assert.equal(executions.length, 3);
  const events = await readEvents(journal, sessionId);
  assert.equal(events.filter(event => event.type === 'todo.updated').length, 3);
  assert.equal(completed.activePlanRef, null);
  assert.deepEqual(events.filter((event) => event.type === 'session.control.rejected').map((event) => event.payload.error.code),
    ['todo_update_invalid']);
  const final = events.find((event) => event.type === 'message.committed' && event.payload.role === 'assistant');
  assertEventOrder(events.findLast(event => event.type === 'todo.updated'), final, singleEvent(events, 'run.finishing'), singleEvent(events, 'run.runtime.released'), singleEvent(events, 'run.settled'));
  assert.equal(preparation.released.length, 1);
});

test('prepared instructions contain installed static slices and leave permission routes to the current request', () => {
  const stableCore = [{ id: 'achbit.coding-agent', text: 'Stable core instruction.' }];
  const instructions = runtimeInstructions(stableCore);
  assert.deepEqual(instructions, stableCore);
  assert.ok(Object.isFrozen(instructions) && Object.isFrozen(instructions[0]));
  assert.doesNotMatch(JSON.stringify(instructions), /plan_publish|interaction_request|Loaded plugin/u);
  const controls = sessionControlToolDefinitions();
  const publish = controls.find((tool) => tool.name === 'plan.publish');
  const progress = controls.find((tool) => tool.name === 'todo.update');
  assert.ok(controls.some((tool) => tool.name === 'interaction.request'));
  assert.deepEqual(progress.inputSchema.required, ['items']);
  const bashScope = publish.inputSchema.properties.mutationManifest.items.oneOf.find((branch) => branch.properties.operation.enum?.includes('bash'));
  assert.equal(bashScope.required.includes('command'), false);
  assert.ok(bashScope.required.includes('writablePaths'));
  assert.equal(bashScope.properties.workspaceMode, undefined);
  assert.equal(bashScope.properties.executionScope, undefined);
});

test('plan rejection names the invalid manifest field and preserves the Provider prefix for correction', async (t) => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:plan-field-diagnostic';
  await createSession(journal, sessionId, [workspaceBinding]);
  const input = {
    title: 'Create the project', summary: 'Write sources and build script.',
    steps: [{ stepId: 'write', title: 'Write files', details: 'Create the source files and build script.' }],
    mutationManifest: ['include/pool.hpp', 'src/main.cpp', 'build.sh', 'run.sh'].map((target) => ({
      workspace: 'primary', operation: 'fs.write', target,
    })),
  };
  const requests = [];
  const provider = { async *stream(request) {
    requests.push(structuredClone(request));
    assert.ok(requests.length <= 2);
    const plan = request.tools.find((tool) => tool.inputSchema.properties?.mutationManifest);
    const candidate = structuredClone(input);
    if (requests.length === 1) {
      candidate.mutationManifest[2].executable = true;
      candidate.mutationManifest[3].executable = true;
    }
    else {
      const rejection = request.messages.map(jsonMessagePayload).find((value) => value?.accepted === false);
      assert.equal(rejection.executed, false);
      assert.equal(rejection.error.code, 'session_control_shape_invalid');
      for (const field of ['mutationManifest[2]', 'mutationManifest[3]', 'executable', 'workspace', 'operation', 'target']) {
        assert.ok(rejection.error.message.includes(field), `the diagnostic must identify ${field}`);
      }
      assert.deepEqual(request.tools, requests[0].tools, 'correction must not change the cached tool definitions');
      assert.deepEqual(request.messages.slice(0, requests[0].messages.length), requests[0].messages);
    }
    yield providerEvent(request.requestId, 'tool.call', { callId: `call:plan-${requests.length}`, name: plan.name, input: candidate });
    yield providerEvent(request.requestId, 'completed', {});
  } };
  const actor = actorWith(journal, sessionId, provider, emptyKernel(), fakeRunPreparation({ permissions: { 'agent.permissions.workspaceMutation': 'plan' } }).port, 'plan-field-diagnostic');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:plan-field', 'Prepare the project.'));
  const waiting = await waitForProjection(actor, (value) => value.run?.status === 'waiting' && value.pendingPlan !== null);
  assert.equal(waiting.pendingPlan.mutationManifest.length, 4);
  assert.equal(waiting.activePlanRef, null, 'valid publication still requires user confirmation');
  const events = await readEvents(journal, sessionId);
  const rejected = singleEvent(events, 'session.control.rejected');
  assert.equal(rejected.payload.input.mutationManifest[2].executable, true, 'keep the original invalid input in the journal');
  assert.equal(events.filter((event) => event.type === 'plan.published').length, 1);
  assert.equal(events.some((event) => event.type === 'tool.requested' || event.type === 'plan.confirmed'), false);
});

test('phase plans and progress accept lists beyond the former item counts while retaining semantic validation', () => {
  const input = { title: 'Complete the requested phases', summary: 'One phase can affect many files.',
    steps: Array.from({ length: 13 }, (_, index) => ({ stepId: `phase-${index}`, title: `Phase ${index}`, details: 'Deliver the phase outcome.',
      verification: Array.from({ length: 9 }, (_, check) => `Verify outcome ${check}`) })),
    mutationManifest: Array.from({ length: 129 }, (_, index) => ({ workspaceId: 'workspace:primary', operation: 'fs.write', target: `src/file-${index}.ts` })),
  };
  input.mutationManifest.push({ workspaceId: 'workspace:primary', operation: 'bash',
    writablePaths: Array.from({ length: 129 }, (_, index) => ({ path: `build/output-${index}`, kind: 'directory' })) });
  const readOnlyShell = { ...input, mutationManifest: [{ workspaceId: 'workspace:primary', operation: 'bash', writablePaths: [] }] };
  assert.deepEqual(decodeSessionControlCall('call:read-only', 'plan.publish', readOnlyShell).draft, readOnlyShell);
  assert.throws(() => decodeSessionControlCall('call:missing-paths', 'plan.publish', { ...input,
    mutationManifest: [{ workspaceId: 'workspace:primary', operation: 'bash' }] }), /writablePaths/);
  assert.deepEqual(decodeSessionControlCall('call:large-plan', 'plan.publish', input).draft, input);
  const items = input.steps.map(step => ({ text: step.title, status: 'inProgress' }));
  assert.deepEqual(decodeSessionControlCall('call:large-progress', 'todo.update', { items }).items, items);
  const schema = sessionControlToolDefinitions().find((tool) => tool.name === 'plan.publish').inputSchema;
  assert.equal(schema.properties.steps.maxItems, undefined);
  assert.equal(schema.properties.mutationManifest.maxItems, undefined);
  assert.throws(() => decodeSessionControlCall('call:duplicate', 'plan.publish', { ...input, steps: [input.steps[0], input.steps[0]] }),
    (error) => error.code === 'session_control_plan_step_duplicate');
  assert.throws(() => decodeSessionControlCall('call:invalid-progress', 'todo.update', { items: [{ text: 'Task', status: 'invented' }] }),
    (error) => error.code === 'todo_update_invalid');
});

test('Plan title schema advertises the same single-line boundary enforced during publication', () => {
  const schema = sessionControlToolDefinitions().find((tool) => tool.name === 'plan.publish').inputSchema;
  const pattern = new RegExp(schema.properties.title.pattern, 'u');
  const input = { title: '保留 `Dockerfile`、`Makefile`', summary: '说明',
    steps: [{ stepId: 'inspect', title: '检查工作区', details: '读取目录' }], mutationManifest: [] };
  assert.ok(pattern.test(input.title));
  assert.equal(decodeSessionControlCall('call:title', 'plan.publish', input).draft.title, input.title);
  for (const title of ['计划\n\n', '计划\n第二行', ' 计划', '计划 ', '\u0000']) {
    assert.equal(pattern.test(title), false, 'the advertised schema must reject the actual failing input');
    assert.throws(() => decodeSessionControlCall('call:title', 'plan.publish', { ...input, title }),
      (error) => error.code === 'session_control_display_text_invalid' && /single-line title of at most 240 characters.*summary\/details/.test(error.message));
  }
  assert.equal(schema.properties.steps.items.properties.title.pattern, schema.properties.title.pattern);
});

test('Todo can start before tools without a Plan, preserve a failed record and end with blocked work', async (t) => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:independent-todo';
  await createSession(journal, sessionId, [workspaceBinding]);
  const preparation = fakeRunPreparation({ contextWindowTokens: 8192, tools: [{
    toolBindingRef: 'tool-binding:read:g1', name: 'fs.read', description: 'Read a file.',
    inputSchema: { type: 'object', required: ['path'], properties: { path: { type: 'string' } } },
    possibleEffects: ['workspaceRead'], availability: 'callable', origin: 'coreBuiltin',
  }] });
  let turn = 0;
  const kernel = emptyKernel({ async execute(request) {
    assert.equal(request.planAuthorities, undefined);
    return failedExecutionReply(request, null, { code: 'file_missing', message: 'The requested file does not exist.' });
  } });
  const provider = { async *stream(request) {
    turn += 1;
    const tool = request.tools.find(tool => tool.name === 'todo_update');
    assert.ok(tool, 'Todo must be available without Plan approval');
    if (turn === 1) {
      yield providerEvent(request.requestId, 'tool.call', { callId: 'provider:todo-start', name: tool.name,
        input: { items: [{ text: 'Investigate input', status: 'inProgress' }, { text: 'Process input', status: 'pending' }] } });
      const read = request.tools.find(tool => tool.inputSchema.properties?.path);
      yield providerEvent(request.requestId, 'tool.call', { callId: 'provider:read', name: read.name, input: { path: 'missing.txt' } });
    } else if (turn === 2) {
      const record = jsonMessagePayload(request.messages.find(message => message.providerCallId === 'provider:read'));
      assert.equal(record.error.code, 'file_missing');
      yield providerEvent(request.requestId, 'tool.call', { callId: 'provider:todo-blocked', name: tool.name,
        input: { items: [{ text: 'Process input', status: 'blocked' }, { text: 'Investigate input', status: 'completed' }] } });
    } else {
      assert.equal(turn, 3);
      assert.deepEqual(jsonMessagePayload(request.messages.findLast(message => message.role === 'tool')),
        { accepted: true });
      assert.equal(request.messages.map(jsonMessagePayload).some(payload => payload?.type === 'todo.current'), false);
      yield providerEvent(request.requestId, 'text.delta', { text: 'Input is missing; processing remains blocked.' });
    }
    yield providerEvent(request.requestId, 'completed', {});
  } };
  const actor = actorWith(journal, sessionId, provider, kernel, preparation.port, 'independent-todo');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:start', 'Inspect and process the input.'));
  const finished = await waitForProjection(actor, value => value.run?.status === 'completed');
  assert.equal(finished.plans.length, 0);
  assert.equal(finished.terminalError, null);
  assert.equal(finished.todoList.revision, 2);
  assert.deepEqual(finished.todoList.items.map(item => item.status), ['blocked', 'completed']);
  const events = await readEvents(journal, sessionId);
  assert.equal(events.filter(event => event.type === 'session.control.rejected').length, 0);
  const updates = events.filter(event => event.type === 'todo.updated');
  const failure = singleEvent(events, 'tool.completed');
  assert.equal(failure.payload.record.outcome, 'failed');
  assert.equal(failure.payload.record.error.code, 'file_missing');
  assertEventOrder(updates[0], singleEvent(events, 'tool.requested'), failure, updates[1], singleEvent(events, 'run.finishing'));
  assert.equal(preparation.released.length, 1);
});
