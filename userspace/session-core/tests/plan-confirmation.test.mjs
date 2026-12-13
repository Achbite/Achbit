import test from 'node:test';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import {
  createSession, workspaceBinding, fakeRunPreparation, providerEvent, actorWith, emptyKernel,
  messageCommand, waitForProjection, jsonMessagePayload, completedExecutionReply, todoUpdateEvents,
  waitUntil, readEvents, singleEvent, assertEventOrder,
} from './local-agent-fixtures.mjs';
import assert from 'node:assert/strict';


test('an explicit Plan uses read tools until user confirmation, then restores execution for that task only', async t => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:once';
  await createSession(journal, sessionId, [workspaceBinding]);
  const tools = [['fs.read', 'workspaceRead'], ['fs.write', 'workspaceMutation'], ['bash', 'process'],
    ['plugin.search', 'localRead'], ['artifact.preview', 'localRead'], ['artifact.prepare', 'workspaceRead']].map(([name, effect]) => ({
    name, toolBindingRef: `binding:${name}`, description: name, availability: 'callable', origin: 'coreBuiltin',
    possibleEffects: [effect], inputSchema: { type: 'object', properties: {}, required: [] },
  }));
  const preparation = fakeRunPreparation({ tools, contextWindowTokens: 100_000 });
  const requests = [];
  const provider = { async *stream(request) {
    requests.push(request);
    if (requests.length === 1) {
      yield providerEvent(request.requestId, 'tool.call', { name: 'plan_publish', callId: 'provider-call:plan',
        input: { title: 'Review the guide', summary: 'Read and summarize the guide.',
          steps: [{ stepId: 'read', title: 'Review', details: 'Read the guide.' }], mutationManifest: [] } });
    } else {
      yield providerEvent(request.requestId, 'assistant.message', { messageId: `answer:${requests.length}`, content: 'Reviewed.' });
    }
    yield providerEvent(request.requestId, 'completed', {});
  } };
  const actor = actorWith(journal, sessionId, provider, emptyKernel(), preparation.port, 'manual-plan');
  t.after(() => actor.dispose());
  const task = { ...messageCommand(sessionId, 'cmd:start', 'Review the guide.'), planMode: 'manual' };
  assert.equal((await actor.submit(task)).status, 'accepted');
  const waiting = await waitForProjection(actor, state => state.pendingPlan && state.run?.status === 'waiting');
  assert.deepEqual(requests[0].tools.map(tool => tool.name).sort(), ['fs_read', 'interaction_request', 'plan_publish']);
  assert.doesNotMatch(JSON.stringify(requests[0].messages), /planMode|preparingPlan|agent\.permissions|workspaceMutation|waitingReason|fs_write|\bbash\b|\/plan /u);
  assert.equal((await actor.submit({ ...task, commandId: 'cmd:second' })).error?.code, 'plan_run_active');
  await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'session.permissions.set', sessionId,
    commandId: 'cmd:off', patches: { 'agent.permissions.workspaceMutation': 'allow' } });
  assert.equal((await actor.snapshot()).pendingPlan.planId, waiting.pendingPlan.planId);
  const response = await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'plan.respond', sessionId,
    runId: waiting.run.runId, commandId: 'cmd:confirm', planId: waiting.pendingPlan.planId,
    revision: waiting.pendingPlan.revision, response: { kind: 'confirm' } });
  assert.equal(response.status, 'accepted');
  await waitForProjection(actor, state => state.run?.status === 'completed');
  assert.equal(requests[1].runId, requests[0].runId);
  assert.ok(requests[1].tools.some(tool => tool.name === 'fs_write'));
  assert.ok(requests[1].messages.some(message => jsonMessagePayload(message)?.response?.kind === 'confirm'));
  await actor.submit(messageCommand(sessionId, 'cmd:normal', 'Review the index.'));
  await waitForProjection(actor, state => state.run?.status === 'completed' && state.run.runId !== waiting.run.runId);
  assert.ok(requests[2].tools.some(tool => tool.name === 'fs_write'));
  assert.ok(!requests[2].tools.some(tool => tool.name === 'plan_publish'));
});

test('one Plan confirmation resumes the same run while progress remains an explicit model choice', async () => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:confirmed-plan-execution';
  await createSession(journal, sessionId, [workspaceBinding]);

  const preparedTool = {
    toolBindingRef: 'tool-binding:write:g1',
    name: 'fs.write',
    description: 'Replace one fixture file.',
    inputSchema: {
      type: 'object',
      additionalProperties: false,
      required: ['path', 'content'],
      properties: {
        path: { type: 'string' },
        content: { type: 'string' },
      },
    },
    possibleEffects: ['workspaceMutation'],
    availability: 'callable',
    origin: 'coreBuiltin',
  };
  const preparation = fakeRunPreparation({ permissions: { 'agent.permissions.workspaceMutation': 'plan' }, tools: [preparedTool], contextWindowTokens: 8_192 });
  const kernelRequests = [];
  const kernel = emptyKernel({
    async execute(request) {
      kernelRequests.push(structuredClone(request));
      assert.equal(request.planAuthorities?.length, 1);
      assert.equal(request.planAuthorities[0].runId, request.runId);
      assert.deepEqual(request.planAuthorities[0].coveredOperations, [{
        workspaceId: workspaceBinding.workspaceId,
        operation: 'fs.write',
        target: 'README.md',
      }]);
      return completedExecutionReply(request, { written: true });
    },
  });
  const providerRequests = [];
  const provider = {
    async *stream(request) {
      providerRequests.push(structuredClone(request));
      const planDefinition = request.tools.find((candidate) => (
        candidate.inputSchema?.properties?.mutationManifest !== undefined
      ));
      const writeDefinition = request.tools.find((candidate) => (
        candidate.inputSchema?.properties?.path !== undefined
        && candidate.inputSchema?.properties?.content !== undefined
      ));

      if (providerRequests.length === 1) {
        assert.equal(request.responseConstraint, 'normal');
        assert.ok(planDefinition, 'plan.publish must be available');
        yield providerEvent(request.requestId, 'tool.call', {
          callId: 'provider-call:plan',
          name: planDefinition.name,
          input: {
            title: 'Update fixture README',
            summary: 'Write the confirmed fixture content.',
            steps: [{
              stepId: 'write-readme',
              title: 'Write README',
              details: 'Replace README.md with the confirmed fixture content.',
            }],
            mutationManifest: [{
              workspace: 'primary',
              operation: 'fs.write',
              target: 'README.md',
            }],
          },
        });
        yield providerEvent(request.requestId, 'completed', {});
        return;
      }

      if (providerRequests.length === 2) {
        assert.equal(request.responseConstraint, 'normal');
        const preConfirmationRequest = providerRequests[0];
        assert.deepEqual(
          request.messages.slice(0, preConfirmationRequest.messages.length),
          preConfirmationRequest.messages,
          'Plan confirmation must preserve the preceding Provider message prefix',
        );
        const confirmationIndex = request.messages.findIndex(message => jsonMessagePayload(message)?.response?.kind === 'confirm');
        assert.ok(confirmationIndex >= preConfirmationRequest.messages.length,
          'Plan confirmation and its next action must be appended after the preceding Provider prefix');
        const confirmation = jsonMessagePayload(request.messages[confirmationIndex]);
        const todo = request.messages
          .map(jsonMessagePayload)
          .find((payload) => payload?.type === 'todo.current');
        assert.ok(confirmation, 'confirmed Plan must be projected as the plan call result');
        assert.equal('todoSeeded' in confirmation, false);
        assert.equal(confirmation.response.kind, 'confirm');
        assert.match(confirmation.nextAction, /continue.*approved scope.*this run/i);
        assert.equal(todo, undefined, 'Plan confirmation does not generate Todo');
        assert.ok(writeDefinition, 'confirmed execution tool must remain available');
        assert.equal(
          request.tools.some((candidate) => candidate.name.includes('todo')),
          true,
          'Todo is a Session control available independently of Plan approval',
        );

        yield providerEvent(request.requestId, 'tool.call', {
          callId: 'provider-call:write',
          name: writeDefinition.name,
          input: {
            workspace: 'primary',
            path: 'README.md',
            content: 'Confirmed fixture content.\n',
          },
        });
        yield providerEvent(request.requestId, 'completed', {});
        return;
      }

      if (providerRequests.length === 3) {
        yield* todoUpdateEvents(request, ['Write README'], 'completed', true);
        return;
      }
      assert.equal(providerRequests.length, 4);
      assert.equal(request.responseConstraint, 'normal');
      const todoStates = request.messages
        .map(jsonMessagePayload)
        .filter((payload) => payload?.type?.startsWith('todo.'));
      assert.equal(todoStates.length, 0, 'explicit progress retains the tool-call fact without a duplicate Todo snapshot');
      assert.deepEqual(jsonMessagePayload(request.messages.findLast(message => message.role === 'tool')),
        { accepted: true });
      for (let index = 1; index < providerRequests.length; index += 1) {
        assert.deepEqual(providerRequests[index].messages.slice(0, providerRequests[index - 1].messages.length), providerRequests[index - 1].messages);
      }
      yield providerEvent(request.requestId, 'assistant.message', {
        messageId: 'provider-message:plan-complete',
        content: 'Confirmed plan executed.',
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
    'confirmed-plan-execution',
  );

  await actor.submit(messageCommand(
    sessionId,
    'command:plan-start',
    'Update the fixture through a confirmed plan.',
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
  const stalePlanReply = await actor.submit({
    schemaVersion: 'achbit.command.v3',
    type: 'plan.respond',
    commandId: 'command:plan-stale',
    sessionId,
    runId: waiting.run.runId,
    planId: plan.planId,
    revision: plan.revision,
    response: { kind: 'cancel' },
  });
  assert.equal(stalePlanReply.status, 'rejected');
  assert.equal(stalePlanReply.error?.code, 'plan_not_pending');
  assert.equal(
    (await journal.readCommand(sessionId, 'command:plan-stale'))?.reply.status,
    'rejected',
  );

  const completed = await waitForProjection(actor, (value) => value.run?.status === 'completed');
  await waitUntil(() => preparation.released.length === 1, 'confirmed Plan runtime release');
  assert.equal(providerRequests.length, 4);
  assert.equal(kernelRequests.length, 1);
  assert.equal(completed.plans[0].status, 'confirmed');
  assert.equal(completed.activePlanRef, null);
  assert.equal(completed.todoList.items[0].status, 'completed');

  const events = await readEvents(journal, sessionId);
  assert.equal(events.filter((event) => event.type === 'input.accepted').length, 1);
  const published = singleEvent(events, 'plan.published');
  const confirmed = singleEvent(events, 'plan.confirmed');
  const seeded = events.find(event => event.type === 'todo.updated' && !event.callId);
  const requested = singleEvent(events, 'tool.requested');
  const progressed = events.find(event => event.type === 'todo.updated' && event.callId);
  assert.equal(seeded, undefined, 'only model-authored progress is committed');
  assert.equal(progressed.payload.items[0].status, 'completed');
  const toolCompleted = singleEvent(events, 'tool.completed');
  const finalMessage = events.find((event) => (
    event.type === 'message.committed' && event.payload.role === 'assistant'
  ));
  const finishing = singleEvent(events, 'run.finishing');
  const released = singleEvent(events, 'run.runtime.released');
  const settlement = singleEvent(events, 'run.settled');
  assert.ok(finalMessage, 'same run must finish with one final assistant message');
  assertEventOrder(
    published,
    confirmed,
    requested,
    toolCompleted,
    progressed,
    finalMessage,
    finishing,
    released,
    settlement,
  );

  await actor.dispose();
});
