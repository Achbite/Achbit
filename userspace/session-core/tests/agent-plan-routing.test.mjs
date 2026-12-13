import test from 'node:test';
import { manualPlanService, call, writePlan, answer, done, completed, terminal, textOf, occurrences } from './support/agentWakeFixture.mjs';
import { emptyKernel, messageCommand, waitUntil, readEvents, completedExecutionReply } from './local-agent-fixtures.mjs';
import assert from 'node:assert/strict';
import { runAgentLoop } from '../dist/local-agent/loop.js';
import { createSessionCapabilities } from '../dist/index.js';
import { messagesFromJournal } from '../dist/local-agent/contextComposer.js';


test('a child workdir Plan continues without a decision or new authority and both runtimes finish', async t => {
  const ownerId = 'session:workdir-plan';
  let admissionStarted = false, releaseAdmission;
  const admissionGate = new Promise(resolve => { releaseAdmission = resolve; });
  t.after(() => releaseAdmission());
  const fixture = await manualPlanService(t, ownerId, async function* ({ sessionId, request, turn }) {
    if (sessionId === ownerId && turn === 1) yield call(request, 'workdir:spawn', 'agent', {
      action: 'spawn', name: 'Draft writer', task: 'Write a draft in your working directory.', delivery: 'wait',
    });
    else if (sessionId !== ownerId && turn === 1) yield call(request, 'workdir:plan', 'plan_publish', writePlan);
    else yield answer(request, sessionId === ownerId ? 'Draft delivered.' : 'Draft is ready.');
    yield done(request);
  }, { kernel: () => emptyKernel({ async planAdmission() {
    admissionStarted = true;
    await admissionGate;
    return { source: 'sessionWorkdir', authorities: [] };
  } }) });
  await fixture.service.submit(messageCommand(ownerId, 'command:workdir', 'Prepare a draft.'));
  await waitUntil(() => admissionStarted, 'Kernel is deciding existing workdir admission');
  const inFlight = await fixture.service.snapshot(ownerId);
  assert.deepEqual(inFlight.pendingAgentDecisions ?? [], [], 'no user decision is exposed before Kernel admission');
  assert.equal((await fixture.service.snapshot(inFlight.agentTasks[0].agentSessionId)).pendingPlan, null);
  releaseAdmission();
  const parent = await completed(fixture.service, ownerId);
  const childId = parent.agentTasks[0].agentSessionId;
  const child = await completed(fixture.service, childId);
  assert.equal(child.plans[0].confirmationSource, 'sessionWorkdir');
  const childEvents = await readEvents(fixture.journal, childId);
  assert.deepEqual(childEvents.find(event => event.type === 'plan.confirmed').payload.authorities, []);
  assert.equal(childEvents.some(event => event.type === 'run.waiting' && event.payload.reason === 'plan'), false);
  assert.deepEqual(parent.pendingAgentDecisions ?? [], []);
  for (const sessionId of [ownerId, childId]) {
    const events = await readEvents(fixture.journal, sessionId);
    assert.equal(fixture.releases.get(sessionId), 1);
    assert.ok(events.find(event => event.type === 'run.runtime.released').sequence < events.find(event => event.type === 'run.settled').sequence);
  }
});

test('cancelling a parent awaiting a child Plan drains child runtime before parent settlement', async t => {
  const ownerId = 'session:cancel-child-plan';
  let releaseChild, childReleasing = false;
  const cleanupGate = new Promise(resolve => { releaseChild = resolve; });
  t.after(() => releaseChild());
  const fixture = await manualPlanService(t, ownerId, async function* ({ sessionId, request, turn }) {
    if (sessionId === ownerId && turn === 1) yield call(request, 'cleanup:spawn', 'agent', {
      action: 'spawn', name: 'Writer', task: 'Request a report Plan.', delivery: 'async',
    });
    else if (sessionId !== ownerId) yield call(request, 'cleanup:plan', 'plan_publish', writePlan);
    else yield answer(request, 'The report needs confirmation.');
    yield done(request);
  }, { async beforeRelease({ sessionId }) {
    if (sessionId !== ownerId) { childReleasing = true; await cleanupGate; }
  } });
  await fixture.service.submit(messageCommand(ownerId, 'command:cleanup', 'Prepare the report.'));
  await waitUntil(async () => (await fixture.service.snapshot(ownerId)).pendingAgentDecisions?.some(item => item.plan)
    && (await readEvents(fixture.journal, ownerId)).some(event => event.type === 'message.committed' && event.payload.role === 'assistant'), 'parent answer and pending child Plan');
  const before = await fixture.service.snapshot(ownerId), childId = before.agentTasks[0].agentSessionId;
  assert.equal(terminal.has(before.run.status), false, 'an answer does not fabricate final settlement while a child owns work');
  const cancellation = fixture.service.submit({ schemaVersion: 'achbit.command.v3', type: 'run.cancel',
    sessionId: ownerId, commandId: 'command:stop-cleanup', runId: before.run.runId });
  await waitUntil(() => childReleasing, 'child runtime release begins');
  assert.equal((await fixture.service.snapshot(childId)).pendingPlan, null);
  for (const sessionId of [ownerId, childId]) assert.equal((await readEvents(fixture.journal, sessionId))
    .some(event => event.type === 'run.settled'), false, 'runtime release must complete before settlement');
  releaseChild();
  assert.equal((await cancellation).status, 'accepted');
  await waitUntil(async () => (await fixture.service.snapshot(ownerId)).run.status === 'cancelled', 'parent cancelled after release');
  for (const sessionId of [ownerId, childId]) {
    const events = await readEvents(fixture.journal, sessionId);
    assert.equal((await fixture.service.snapshot(sessionId)).run.status, 'cancelled');
    assert.equal(fixture.releases.get(sessionId), 1);
    assert.ok(events.find(event => event.type === 'run.runtime.released').sequence < events.find(event => event.type === 'run.settled').sequence);
  }
  assert.deepEqual((await fixture.service.snapshot(ownerId)).pendingAgentDecisions ?? [], []);
  assert.equal((await readEvents(fixture.journal, childId)).filter(event => event.type === 'plan.cancelled').length, 1);
});

test('parent decisions expose light child identities and route Plan, question and approval replies to their original Session', async t => {
  const ownerId = 'session:child-decisions';
  const tool = { toolBindingRef: 'binding:decision-read', name: 'web.fetch', description: 'Read one source.',
    origin: 'coreBuiltin', availability: 'callable', possibleEffects: ['network'],
    inputSchema: { type: 'object', properties: { url: { type: 'string' } }, required: ['url'] } };
  const fixture = await manualPlanService(t, ownerId, async function* ({ sessionId, request, turn }) {
    if (sessionId === ownerId) {
      if (turn === 1) yield call(request, 'decision:spawn', 'agent', { action: 'spawn', name: 'Reporter',
        task: 'Confirm the report scope, ask which station, then read the source.', delivery: 'async' });
      else if (!textOf(request).includes('The confirmed north report is ready.')) yield call(request, `decision:wait:${turn}`, 'agent', { action: 'wait' });
      else yield answer(request, 'The delegated report is complete.');
    } else if (turn === 1) yield call(request, 'child:plan', 'plan_publish', writePlan);
    else if (turn === 2) yield call(request, 'child:question', 'interaction_request', {
      kind: 'question', prompt: 'Which station should the report describe?', allowFreeform: true,
    });
    else if (turn === 3) {
      assert.match(textOf(request), /Use the north station\./u);
      yield call(request, 'child:source', 'web_fetch', { url: 'https://station.example.test/north' });
    } else yield answer(request, 'The confirmed north report is ready.');
    yield done(request);
  }, {
    preparation: { tools: [tool] },
    kernel: () => emptyKernel({ async execute(request) {
      if (!request.nonWorkspaceAuthority) return { schemaVersion: 'achbit.kernel-reply', type: 'tool.execution',
        requestId: request.requestId, callId: request.callId, status: 'approvalRequired', approvalId: 'approval:child-source',
        preview: { summary: 'Read the station source.', effects: ['external'], logicalTargets: ['https://station.example.test/north'] } };
      return completedExecutionReply(request, { content: 'Confirmed station source.' });
    } }),
  });
  const reads = { full: [], agents: [], runs: [] };
  let trace = false;
  const originalRead = fixture.journal.read.bind(fixture.journal);
  const originalAgents = fixture.journal.readAgentLifecycle.bind(fixture.journal);
  const originalRuns = fixture.journal.readRunLifecycle.bind(fixture.journal);
  fixture.journal.read = async function* (sessionId, afterSequence) {
    if (trace) reads.full.push(sessionId);
    yield* originalRead(sessionId, afterSequence);
  };
  fixture.journal.readAgentLifecycle = async sessionId => {
    const value = await originalAgents(sessionId);
    if (trace) {
      reads.agents.push(sessionId);
      assert.doesNotMatch(JSON.stringify(value), /Confirm the report scope|Archived child evidence|"text"|"content"/u);
    }
    return value;
  };
  fixture.journal.readRunLifecycle = async (sessionId, afterSequence) => {
    const value = await originalRuns(sessionId, afterSequence);
    if (trace) {
      reads.runs.push(sessionId);
      assert.doesNotMatch(JSON.stringify(value), /runtimeSnapshot|Which station|Read the station source|"prompt"|"content"/u);
    }
    return value;
  };
  await fixture.service.submit(messageCommand(ownerId, 'command:decisions', 'Delegate the report and show its decisions here.'));
  const pending = async kind => {
    await waitUntil(async () => ((await fixture.service.snapshot(ownerId)).pendingAgentDecisions ?? [])
      .some(decision => kind === 'question' ? decision.interactionIds.length : decision[kind]), `child ${kind} routing`);
    // The child is waiting; a parent projection only needs its compact pending references.
    await new Promise(resolve => setImmediate(resolve));
    reads.agents.length = 0;
    reads.runs.length = 0;
    trace = true;
    let snapshot;
    try { snapshot = await fixture.service.snapshot(ownerId); }
    finally { trace = false; }
    const route = snapshot.pendingAgentDecisions[0];
    assert.equal(reads.full.some(sessionId => sessionId !== ownerId), false);
    assert.deepEqual(reads.agents.filter(id => id === route.agentSessionId), [route.agentSessionId], 'read each child relationship once in this snapshot');
    assert.deepEqual(reads.runs.filter(id => id === route.agentSessionId), [route.agentSessionId], 'reuse the same lifecycle for routing');
    assert.equal(route.displayName, 'Reporter');
    return route;
  };
  const plan = await pending('plan');
  const childId = plan.agentSessionId;
  const childRunId = plan.runId;
  assert.equal((await fixture.service.snapshot(ownerId)).pendingPlan, null, 'a child decision is not copied into the parent Plan');
  assert.equal((await fixture.service.submit({ schemaVersion: 'achbit.command.v3', type: 'plan.respond',
    sessionId: childId, commandId: 'command:child-plan', runId: childRunId,
    ...plan.plan, response: { kind: 'confirm' } })).status, 'accepted');
  const question = await pending('question');
  assert.equal(question.agentSessionId, childId);
  assert.equal(question.runId, childRunId);
  assert.equal(question.plan, undefined);
  assert.equal((await fixture.service.submit({ schemaVersion: 'achbit.command.v3', type: 'interaction.respond',
    sessionId: childId, commandId: 'command:child-question', runId: childRunId,
    interactionId: question.interactionIds[0], response: 'Use the north station.' })).status, 'accepted');
  const approval = await pending('approval');
  assert.equal(approval.agentSessionId, childId);
  assert.equal(approval.runId, childRunId);
  assert.deepEqual(approval.interactionIds, []);
  assert.equal((await fixture.service.submit({ schemaVersion: 'achbit.command.v3', type: 'approval.respond',
    sessionId: childId, commandId: 'command:child-approval', runId: childRunId,
    ...approval.approval, decision: 'allow' })).status, 'accepted');
  const finished = await completed(fixture.service, ownerId);
  assert.deepEqual(finished.pendingAgentDecisions ?? [], []);
  const childEvents = await readEvents(fixture.journal, childId);
  const resolved = childEvents.filter(event => ['plan.confirmed', 'interaction.resolved', 'approval.resolved'].includes(event.type));
  assert.deepEqual(resolved.map(event => event.payload.commandId), ['command:child-plan', 'command:child-question', 'command:child-approval']);
  assert.ok(resolved.every(event => event.sessionId === childId && event.runId === childRunId));
  assert.equal(resolved[0].payload.source, 'user');
  assert.equal((await readEvents(fixture.journal, ownerId)).some(event =>
    ['command:child-plan', 'command:child-question', 'command:child-approval'].includes(event.payload.commandId)), false);
});

test('an ancestor continuing a descendant routes its Plan by the current task without changing archival ownership', async t => {
  const ownerId = 'session:descendant-decision';
  let memberId, descendantId;
  const fixture = await manualPlanService(t, ownerId, async function* ({ sessionId, request, turn, service }) {
    if (sessionId === ownerId) {
      if (turn === 1) yield call(request, 'root:create-member', 'agent', { action: 'spawn', preset: 'collaboration',
        capabilities: { delegation: true }, name: 'Coordinator', task: 'Create a reusable writer and obtain its initial report.', delivery: 'wait' });
      else if (turn === 2) {
        memberId = (await service.snapshot(ownerId)).agentChildren[0].agentSessionId;
        descendantId = (await service.snapshot(memberId)).agentChildren[0].agentSessionId;
        yield call(request, 'root:continue-descendant', 'agent', { action: 'assign', agentId: descendantId,
          task: 'Publish the new report scope for user confirmation.' });
      } else if (!textOf(request).includes('The descendant report is confirmed.')) {
        yield call(request, `root:wait:${turn}`, 'agent', { action: 'wait' });
      } else yield answer(request, 'The descendant continuation is complete.');
    } else {
      const creation = (await readEvents(fixture.journal, sessionId))[0];
      if (creation.payload.agentContext.parentSessionId === ownerId) {
        if (turn === 1) yield call(request, 'member:create-writer', 'agent', { action: 'spawn', preset: 'analysis',
          name: 'Writer', task: 'Return an initial report.', delivery: 'wait' });
        else yield answer(request, 'The reusable writer is ready.');
      } else if (turn === 1) yield answer(request, 'Initial writer report.');
      else if (turn === 2) yield call(request, 'descendant:contacts', 'agent', { action: 'models' });
      else if (turn === 3) {
        const contacts = JSON.parse(request.messages.findLast(message => message.role === 'tool').content);
        assert.equal(contacts.parentAgentId, ownerId);
        assert.equal(contacts.coordinatorAgentId, ownerId);
        yield call(request, 'descendant:owner-message', 'agent', { action: 'send', agentId: contacts.parentAgentId,
          text: 'Current task owner verified.' });
      } else if (turn === 4) yield call(request, 'descendant:plan', 'plan_publish', writePlan);
      else yield answer(request, 'The descendant report is confirmed.');
    }
    yield done(request);
  }, { settings: { allowFullConfiguration: true } });
  await fixture.service.submit(messageCommand(ownerId, 'command:descendant', 'Delegate, then continue the reusable descendant.'));
  await waitUntil(async () => (await fixture.service.snapshot(ownerId)).pendingAgentDecisions?.some(item => item.plan), 'continued descendant Plan');
  const root = await fixture.service.snapshot(ownerId);
  const route = root.pendingAgentDecisions[0];
  assert.equal(route.agentSessionId, descendantId);
  const task = root.agentTasks.find(item => item.agentSessionId === descendantId);
  assert.equal(route.runId, task.childRunId);
  assert.equal((await fixture.service.snapshot(descendantId)).agentContext.parentSessionId, memberId);
  assert.equal((await fixture.service.snapshot(memberId)).run.status, 'completed');
  const reply = await fixture.service.submit({ schemaVersion: 'achbit.command.v3', type: 'plan.respond',
    sessionId: route.agentSessionId, commandId: 'command:descendant-plan', runId: route.runId,
    ...route.plan, response: { kind: 'confirm' } });
  assert.equal(reply.status, 'accepted');
  assert.deepEqual((await completed(fixture.service, ownerId)).pendingAgentDecisions ?? [], []);
  const confirmation = (await readEvents(fixture.journal, descendantId)).find(event => event.type === 'plan.confirmed');
  assert.equal(confirmation.payload.commandId, 'command:descendant-plan');
  assert.equal(confirmation.payload.source, 'user');
});

test('a child Plan retains the original parent authority reference without inventing a user confirmation', async t => {
  const ownerId = 'session:parent-plan-reference';
  const tool = { toolBindingRef: 'binding:report-write', name: 'fs.write', description: 'Write the report.',
    origin: 'coreBuiltin', availability: 'callable', possibleEffects: ['workspaceMutation'],
    inputSchema: { type: 'object', additionalProperties: false, properties: { path: { type: 'string' }, content: { type: 'string' } }, required: ['path', 'content'] } };
  const scopeRequests = [], executions = [];
  let parentAuthority;
  const fixture = await manualPlanService(t, ownerId, async function* ({ sessionId, request, turn }) {
    if (sessionId === ownerId) {
      if (turn === 1) yield call(request, 'owner:plan', 'plan_publish', writePlan);
      else if (turn === 2) yield call(request, 'owner:reporter', 'agent', { action: 'spawn', name: 'Writer',
        task: 'Write the approved report.', delivery: 'wait' });
      else yield answer(request, 'The approved report has been written.');
    } else if (turn === 1) yield call(request, 'writer:plan', 'plan_publish', writePlan);
    else if (turn === 2) yield call(request, 'writer:write', 'fs_write', { workspace: 'primary', path: 'report.txt', content: 'North station report.' });
    else yield answer(request, 'The report file is ready.');
    yield done(request);
  }, {
    preparation: { tools: [tool] },
    kernel: ({ sessionId, journal }) => emptyKernel({
      async planAdmission(request) {
        if (sessionId === ownerId) return { source: 'user', authorities: [] };
        scopeRequests.push(structuredClone(request));
        const confirmed = (await readEvents(journal, ownerId)).find(event => event.type === 'plan.confirmed');
        assert.equal(confirmed.payload.source, 'user');
        parentAuthority = structuredClone(confirmed.payload.authorities[0]);
        assert.deepEqual(request.mutationManifest, parentAuthority.coveredOperations);
        return { source: 'parent', authorities: [parentAuthority] };
      },
      async execute(request) {
        executions.push(structuredClone(request));
        assert.deepEqual(request.planAuthorities, [parentAuthority]);
        return completedExecutionReply(request, { written: true });
      },
    }),
  });
  await fixture.service.submit(messageCommand(ownerId, 'command:parent-plan', 'Write report.txt through a child.'));
  await waitUntil(async () => (await fixture.service.snapshot(ownerId)).pendingPlan !== null, 'root Plan confirmation');
  const plan = (await fixture.service.snapshot(ownerId)).pendingPlan;
  assert.equal((await fixture.service.submit({ schemaVersion: 'achbit.command.v3', type: 'plan.respond',
    sessionId: ownerId, commandId: 'command:confirm-parent', runId: plan.runId,
    planId: plan.planId, revision: plan.revision, response: { kind: 'confirm' } })).status, 'accepted');
  const finished = await completed(fixture.service, ownerId);
  assert.equal(finished.agentTasks[0].status, 'completed');
  const childId = finished.agentTasks[0].agentSessionId;
  const childEvents = await readEvents(fixture.journal, childId);
  const confirmations = childEvents.filter(event => event.type === 'plan.confirmed');
  assert.equal(confirmations.length, 1);
  assert.equal(confirmations[0].payload.source, 'parent');
  assert.deepEqual(confirmations[0].payload.authorities, [parentAuthority]);
  assert.equal(parentAuthority.sessionId, ownerId);
  assert.equal(parentAuthority.runId, plan.runId);
  assert.notEqual(parentAuthority.sessionId, childId);
  assert.equal(scopeRequests.length, 1);
  assert.equal(scopeRequests[0].sessionId, childId);
  assert.equal(scopeRequests[0].runId, finished.agentTasks[0].childRunId);
  assert.equal(executions.length, 1);
  assert.equal(executions[0].sessionId, childId, 'the file effect keeps its actual child executor identity');
  assert.equal(childEvents.some(event => event.type === 'plan.confirmed' && event.payload.source === 'user'), false);
});

test('a visible Plan confirmation waits for the previous Loop to return before resuming', async t => {
  const ownerId = 'session:plan-release-race';
  let releaseOutput, releaseCleanup, enteredProvider = false, enteredCleanup = false;
  const outputGate = new Promise(resolve => { releaseOutput = resolve; });
  const cleanupGate = new Promise(resolve => { releaseCleanup = resolve; });
  t.after(() => { releaseOutput(); releaseCleanup(); });
  const runner = { async run(...args) {
    const result = await runAgentLoop(...args);
    if (result.status === 'waiting' && result.reason === 'plan') {
      enteredCleanup = true;
      await cleanupGate;
    }
    return result;
  } };
  const fixture = await manualPlanService(t, ownerId, async function* ({ request, turn }) {
    if (turn === 1) {
      enteredProvider = true;
      await outputGate;
      yield call(request, 'release-race:plan', 'plan_publish', writePlan);
    } else yield answer(request, 'Continued after the confirmed Plan.');
    yield done(request);
  }, { runner });
  await fixture.service.submit(messageCommand(ownerId, 'command:release-race', 'Confirm the report Plan.'));
  await waitUntil(() => enteredProvider, 'first request owns the active Loop');
  await assert.rejects(fixture.service.replaceCapabilities(ownerId, createSessionCapabilities()), /session_capabilities_run_active/u);
  releaseOutput();
  await waitUntil(() => enteredCleanup, 'previous Loop is returning after publishing the Plan');
  const waiting = await fixture.service.snapshot(ownerId);
  assert.equal(waiting.run.status, 'waiting');
  const plan = waiting.pendingPlan;
  assert.ok(plan);
  let replied = false;
  const response = fixture.service.submit({ schemaVersion: 'achbit.command.v3', type: 'plan.respond',
    sessionId: ownerId, commandId: 'command:confirm-during-release', runId: plan.runId,
    planId: plan.planId, revision: plan.revision, response: { kind: 'confirm' } }).then(reply => {
    replied = true;
    return reply;
  });
  await waitUntil(async () => (await readEvents(fixture.journal, ownerId))
    .some(event => event.type === 'plan.confirmed'), 'the accepted confirmation is durable');
  assert.equal(replied, false, 'confirmation joins the previous Loop instead of losing its resume request');
  assert.equal(fixture.requests.get(ownerId).length, 1);
  releaseCleanup();
  assert.equal((await response).status, 'accepted');
  await completed(fixture.service, ownerId);
  assert.equal(fixture.requests.get(ownerId).length, 2);
});

test('a cancel acknowledgement cannot consume an undelivered child result', () => {
  const sessionId = 'session:cancel-result', runId = 'run:cancel-result', taskId = 'task:cancel-result';
  const events = [];
  const add = (type, payload, callId) => events.push({ schemaVersion: 'achbit.session-event.v5', sessionId, runId,
    eventId: `event:cancel:${events.length + 1}`, sequence: events.length + 1, occurredAt: '2026-10-13T00:00:00.000Z',
    type, payload, ...(callId ? { callId } : {}) });
  const spawn = { action: 'spawn', preset: 'collaboration', name: 'Inspector', task: 'Inspect the source.', delivery: 'async' };
  add('agent.task.created', { taskId, agentSessionId: 'session:inspector', displayName: spawn.name, text: spawn.task,
    createsAgent: true, capabilities: { messaging: true, continuation: true, delegation: true }, delivery: 'async' }, 'call:spawn');
  add('agent.task.started', { taskId, childRunId: 'run:inspector' });
  add('agent.control.completed', { providerCallId: 'provider:spawn', operation: spawn,
    result: { taskId, agentId: 'session:inspector' } }, 'call:spawn');
  add('provider.turn.settled', { providerRequestId: 'request:spawn', purpose: 'agent',
    providerRuntimeRef: 'provider-runtime:test', outcome: 'completed', orderedCallIds: ['call:spawn'] });
  // The child finishes before a pending cancellation is handled. The cancellation
  // acknowledges its outcome, but has not delivered the child's evidence.
  add('agent.task.completed', { taskId, result: { outcome: 'completed', content: 'The source contains 29 entries.', finalMessageId: 'message:inspector' } });
  add('agent.control.completed', { providerCallId: 'provider:cancel', operation: { action: 'cancel', taskId },
    result: { taskId, outcome: 'completed' } }, 'call:cancel');
  add('provider.turn.settled', { providerRequestId: 'request:cancel', purpose: 'agent',
    providerRuntimeRef: 'provider-runtime:test', outcome: 'completed', orderedCallIds: ['call:cancel'] });
  const messages = messagesFromJournal(events, runId, []).map(contribution => contribution.message);
  assert.equal(occurrences(JSON.stringify(messages), 'The source contains 29 entries.'), 1);
  const result = messages.map(message => {
    try { return JSON.parse(message.content); } catch { return null; }
  }).find(payload => payload?.type === 'agent.result');
  assert.equal(result.taskId, taskId);
  assert.equal(result.result.outcome, 'completed');
  assert.deepEqual(JSON.parse(messages.find(message => message.toolCallId === 'call:cancel').content), { taskId, outcome: 'completed' });
});
