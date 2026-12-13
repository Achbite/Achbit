import test from 'node:test';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import {
  createSession, forwardingJournal, readEvents, runtimeSnapshot, workspaceBinding,
  completedExecutionReply, waitUntil, fakeRunPreparation, providerEvent, actorWith, emptyKernel,
  messageCommand, waitForProjection,
} from './local-agent-fixtures.mjs';
import assert from 'node:assert/strict';
import { SessionService, recoverSession, reduceSession, projectSession, loopSnapshot, emptySessionState } from '../dist/index.js';
import { ALL_AGENT_CAPS } from './support/agentManagerFixture.mjs';


test('compact statuses share canonical lifecycle transitions without full journal reads', async (t) => {
  const sessionId = 'session:compact-lifecycle', runId = 'run:compact-lifecycle';
  const journal = new InMemoryCommandJournal();
  await createSession(journal, sessionId);
  const reads = [];
  const narrow = forwardingJournal(journal, async function* () { throw new Error('status_read_loaded_full_payloads'); });
  narrow.readRunLifecycle = async (id, after = 0) => {
    reads.push(after);
    const result = await journal.readRunLifecycle(id, after);
    assert.equal(/runtimeSnapshot|Stored body|Stored result|Stored prompt/u.test(JSON.stringify(result)), false);
    return result;
  };
  const service = new SessionService(narrow, { async create() { throw new Error('status_read_opened_actor'); } });
  t.after(() => service.dispose());
  const events = await readEvents(journal, sessionId);
  let canonical = recoverSession(sessionId, events);
  const check = async expected => {
    const actual = (await service.statuses([sessionId]))[0];
    const run = canonical.run ? { runId: canonical.run.runId, status: canonical.run.status,
      ...(canonical.run.waitingReason ? { waitingReason: canonical.run.waitingReason } : {}) } : null;
    assert.deepEqual(actual, { sessionId, revision: canonical.revision, run });
    if (expected !== undefined) assert.equal(actual.run?.status ?? null, expected);
  };
  const append = async (type, payload, meta = {}, expected) => {
    const event = await journal.append({ type, sessionId, payload, ...meta });
    events.push(event);
    canonical = event.type === 'conversation.revised' ? recoverSession(sessionId, events) : reduceSession(canonical, event);
    await check(expected);
  };
  await check(null);
  const runtime = runtimeSnapshot(runId);
  await append('message.committed', { messageId: 'message:compact', role: 'user', content: 'Stored body' });
  await append('run.started', { inputMessageId: 'message:compact', workspaceBindings: [], runtimeSnapshot: runtime }, { runId }, 'running');
  for (const [id, mode] of [['first', 'wait'], ['second', 'wait'], ['continued', 'continue']]) {
    await append('interaction.requested', { interactionId: `interaction:${id}`, providerCallId: `provider:${id}`,
      kind: 'question', prompt: 'Stored prompt', allowFreeform: true, mode }, { runId, callId: `call:${id}` });
  }
  await append('run.waiting', { reason: 'userInput', detail: 'Stored prompt' }, { runId }, 'waiting');
  for (const id of ['first', 'second']) {
    await append('input.accepted', { commandId: `command:${id}`, messageId: `message:${id}`, text: 'Stored body' });
    await append('interaction.resolved', { interactionId: `interaction:${id}`, commandId: `command:${id}`, response: 'Stored body' },
      { runId }, id === 'first' ? 'waiting' : 'running');
  }
  for (const operation of ['confirmed', 'revision.requested', 'cancelled', 'invalidated']) {
    const planId = `plan:${operation}`, callId = `call:plan:${operation}`;
    await append('plan.published', { planId, revision: 1, providerCallId: `provider:plan:${operation}`, title: 'Plan', summary: 'Stored body',
      steps: [{ stepId: 'step:one', title: 'Step', details: 'Stored body' }], mutationManifest: [] }, { runId, callId });
    await append('run.waiting', { reason: 'plan' }, { runId }, 'waiting');
    const decision = operation === 'confirmed' ? { decisionId: 'decision:plan', authorities: [] }
      : operation === 'revision.requested' ? { text: 'Stored body' }
        : operation === 'invalidated' ? { reason: 'Changed', sourceFactRef: 'fact:changed' } : {};
    await append(`plan.${operation}`, { planId, revision: 1, ...(operation === 'invalidated' ? {} : { commandId: `command:${operation}` }), ...decision },
      { runId, ...(operation === 'invalidated' ? {} : { callId }) }, 'running');
  }
  const approval = async id => {
    await append('approval.requested', { approvalId: `approval:${id}`, preview: { summary: 'Stored prompt', effects: ['external'], logicalTargets: ['.'] } },
      { runId, callId: `call:approval:${id}` });
    await append('run.waiting', { reason: 'approval' }, { runId }, 'waiting');
  };
  await approval('permission');
  await append('session.permissions.updated', { commandId: 'command:permission', patches: { 'agent.permissions.external': 'allow' } }, {}, 'running');
  await append('approval.resolved', { approvalId: 'approval:permission', commandId: 'command:deny', decision: 'deny', authorityId: 'authority:denied' },
    { runId, callId: 'call:approval:permission' }, 'running');
  await approval('grant');
  await append('approval.resolved', { approvalId: 'approval:grant', commandId: 'command:grant', decision: 'allow', authorityId: 'authority:grant', authorizationScope: 'sessionFiles' },
    { runId, callId: 'call:approval:grant' }, 'running');
  const callId = 'call:approval:tool', attemptId = 'attempt:compact';
  await append('tool.requested', { providerCallId: 'provider:tool', attemptId, toolName: 'fs.read', input: { workspaceId: workspaceBinding.workspaceId, path: 'fixture.txt' } }, { runId, callId });
  await approval('tool');
  const record = completedExecutionReply({ sessionId, runId, callId, attemptId, requestId: 'request:tool', toolName: 'fs.read',
    toolBindingRef: 'binding:read', extensionGenerationRef: runtime.extensionGenerationRef, kernelCatalogSnapshotRef: runtime.kernelCatalogSnapshotRef,
    input: { workspaceId: workspaceBinding.workspaceId, path: 'fixture.txt' } }, { content: 'Stored result' }).record;
  await append('tool.completed', { record }, { runId, callId }, 'running');
  await append('run.finishing', { outcome: 'cancelled' }, { runId }, 'releasing');
  const release = { runRuntimeSnapshotRef: runtime.runRuntimeSnapshotRef, extensionGenerationRef: runtime.extensionGenerationRef,
    kernelCatalogSnapshotRef: runtime.kernelCatalogSnapshotRef, providerRuntimeRef: runtime.provider.providerRuntimeRef };
  await append('run.runtime.release_failed', { ...release, error: { code: 'fixture_release_failure', message: 'Release failed' } }, { runId }, 'releaseFailed');
  await append('run.runtime.released', { ...release, pluginInstanceRefs: [], alreadyReleased: false }, { runId }, 'releasing');
  await append('run.settled', { outcome: 'cancelled' }, { runId }, 'cancelled');
  await append('message.committed', { messageId: 'message:unselected', role: 'user', content: 'Stored body' });
  const beforeEdit = events.at(-1).sequence;
  await append('conversation.revised', { commandId: 'command:edit', messageId: 'message:compact', fromSequence: 2, throughSequence: beforeEdit }, {}, null);
  assert.ok(reads.slice(1, -1).every(after => after > 0), 'ordinary updates use the journal revision cursor');
  assert.equal(reads.at(-1), 0, 'an edit replays only the compact stream');
  assert.equal(canonical.pendingApproval, null, 'retained session grants do not revive an edited-away run');
  const fresh = new SessionService(narrow, { async create() { throw new Error('cold_read_opened_actor'); } });
  t.after(() => fresh.dispose());
  assert.deepEqual(await fresh.statuses([sessionId]), await service.statuses([sessionId]), 'cold and incremental edit reads agree');
});

test('compact status cache cannot be replaced by an older concurrent read', async (t) => {
  const sessionId = 'session:compact-concurrent', journal = new InMemoryCommandJournal();
  await createSession(journal, sessionId);
  let releaseOld;
  const gate = new Promise(resolve => { releaseOld = resolve; });
  t.after(() => releaseOld());
  let count = 0;
  const cursors = [];
  const port = forwardingJournal(journal, async function* () { throw new Error('unexpected_full_read'); });
  port.readRunLifecycle = async (id, after = 0) => {
    cursors.push(after);
    const result = await journal.readRunLifecycle(id, after);
    if (++count === 1) await gate;
    return result;
  };
  const service = new SessionService(port, { async create() { throw new Error('unexpected_actor'); } });
  t.after(() => service.dispose());
  const old = service.statuses([sessionId]);
  await waitUntil(() => count === 1, 'first compact read');
  await journal.append({ type: 'message.committed', sessionId, payload: { messageId: 'message:later', role: 'user', content: 'Later' } });
  assert.equal((await service.statuses([sessionId]))[0].revision, 2);
  releaseOld();
  assert.equal((await old)[0].revision, 1);
  await service.statuses([sessionId]);
  assert.deepEqual(cursors, [0, 0, 2]);
});

test('editing a settled message replaces active history while retaining journal facts and attachments', async (t) => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:message-edit';
  await createSession(journal, sessionId, [workspaceBinding]);
  const preparation = fakeRunPreparation();
  const requests = [];
  let releaseEdit;
  const editGate = new Promise((resolve) => { releaseEdit = resolve; });
  t.after(() => releaseEdit());
  const provider = { async *stream(request) {
    requests.push(structuredClone(request));
    if (requests.length === 4) await editGate;
    yield providerEvent(request.requestId, 'text.delta', { text: `Answer ${requests.length}.` });
    yield providerEvent(request.requestId, 'completed', { usage: {
      inputTokens: 100, outputTokens: 20, contextWindowTokens: 4_096,
      cacheReadInputTokens: 75, cacheMissInputTokens: 25,
    } });
  } };
  const actor = actorWith(journal, sessionId, provider, emptyKernel(), preparation.port, 'message-edit');
  t.after(() => actor.dispose());
  const reference = { referenceId: 'reference:original', workspaceId: workspaceBinding.workspaceId,
    logicalPath: 'notes.txt', displayName: 'notes.txt', kind: 'file', mediaType: 'text/plain', byteLength: 8 };
  for (const [index, text] of ['Keep this first question.', 'Replace this second question.', 'Remove this third question.'].entries()) {
    await actor.submit({ ...messageCommand(sessionId, `command:edit-seed:${index}`, text),
      ...(index === 1 ? { filesystemReferences: [reference] } : {}) });
    await waitForProjection(actor, (value) => value.run?.status === 'completed' && requests.length === index + 1);
  }
  const original = await actor.snapshot();
  const saved = await readEvents(journal, sessionId);
  const statusReader = new SessionService(journal, { async create() { throw new Error('status_read_must_not_open_an_actor'); } });
  t.after(() => statusReader.dispose());
  await statusReader.statuses([sessionId]);
  const command = { schemaVersion: 'achbit.command.v3', type: 'message.edit', sessionId,
    commandId: 'command:edit', messageId: original.messages[2].messageId, expectedRevision: original.revision, text: 'Revised second question.' };
  const stale = await actor.submit({ ...command, commandId: 'command:stale', expectedRevision: original.revision - 1 });
  assert.equal(stale.error.code, 'message_edit_stale');
  const invalid = await actor.submit({ ...command, commandId: 'command:invalid', messageId: original.messages[1].messageId });
  assert.equal(invalid.error.code, 'message_edit_target_invalid');
  const reply = await actor.submit(command);
  assert.equal(reply.status, 'accepted');
  await waitUntil(() => requests.length === 4, 'edited provider input');
  const active = await actor.submit({ ...command, commandId: 'command:active' });
  assert.equal(active.error.code, 'message_edit_run_active');
  releaseEdit();
  const edited = await waitForProjection(actor, (value) => value.run?.status === 'completed');
  assert.deepEqual(edited.messages.map((message) => message.content), ['Keep this first question.', 'Answer 1.', 'Revised second question.', 'Answer 4.']);
  assert.deepEqual(edited.messages[2].filesystemReferences, [reference]);
  assert.equal(edited.tokenUsage.providerCallCount, 4, 'superseded calls still consumed Provider usage');
  assert.equal(edited.tokenUsage.inputTokens, 400);
  assert.equal(edited.tokenUsage.cacheReadInputTokens, 300);
  const input = JSON.stringify(requests[3].messages);
  assert.ok(input.includes('Keep this first question.'));
  assert.ok(input.includes('Revised second question.'));
  assert.equal(/Replace this second|Remove this third|Answer 2\.|Answer 3\./u.test(input), false);
  const after = await readEvents(journal, sessionId);
  assert.deepEqual(after.slice(0, saved.length), saved, 'the original journal is never rewritten');
  assert.equal(after.filter((event) => event.type === 'conversation.revised').length, 1);
  assert.equal((await actor.submit(command)).status, 'replayed');
  assert.equal(requests.length, 4, 'replayed edits cannot start another run');
  assert.deepEqual((await statusReader.statuses([sessionId]))[0].run, { runId: edited.run.runId, status: 'completed' });
  const read = await statusReader.read({ sessionId, view: 'messages' });
  assert.equal(/Replace this second|Remove this third|Answer 2\.|Answer 3\./u.test(JSON.stringify(read)), false);
  assert.deepEqual(projectSession(loopSnapshot(sessionId, after).state), edited);
  await actor.dispose();
  const restored = actorWith(journal, sessionId, provider, emptyKernel(), preparation.port, 'message-edit-reopened');
  t.after(() => restored.dispose());
  await restored.recover();
  assert.deepEqual(await restored.snapshot(), edited);
  await restored.submit({ ...command, commandId: 'command:edit-again', messageId: edited.messages[2].messageId,
    expectedRevision: edited.revision, text: 'Second revision.' });
  const second = await waitForProjection(restored, (value) => value.run?.status === 'completed' && requests.length === 5);
  assert.deepEqual(second.messages.map((message) => message.content), ['Keep this first question.', 'Answer 1.', 'Second revision.', 'Answer 5.']);
  assert.equal(second.tokenUsage.inputTokens, 500);
});

for (const control of ['session', 'plugin_activate']) test(`editing settled controls removes their run-owned call facts (${control})`, async t => {
  const sessionId = `session:edit-control-${control}`, journal = new InMemoryCommandJournal();
  await createSession(journal, sessionId, [workspaceBinding]);
  const preparation = fakeRunPreparation({ contextWindowTokens: 16000, tools: [{
    toolBindingRef: 'binding:plugin-search', name: 'plugin.search', description: 'Discover plugins.',
    inputSchema: { type: 'object', properties: {} }, possibleEffects: ['localRead'], availability: 'callable', origin: 'coreBuiltin',
  }] });
  const requests = [];
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    requests.push(structuredClone(request));
    if (requests.length === 1) yield providerEvent(request.requestId, 'tool.call', {
      callId: 'provider:edited-control', name: control,
      input: control === 'session' ? { action: 'describe' } : { pluginUris: ['plugin://notes@local'] },
    });
    else yield providerEvent(request.requestId, 'text.delta', { text: requests.length === 2 ? 'Original answer.' : 'Revised answer.' });
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel(), preparation.port, `edit-control-${control}`);
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:original', 'Original request.'));
  const original = await waitForProjection(actor, value => value.run?.status === 'completed');
  const saved = await readEvents(journal, sessionId);
  assert.equal(saved.filter(event => event.type === (control === 'session' ? 'session.control.completed' : 'session.plugins.activated')).length, 1);
  const reply = await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'message.edit', sessionId,
    commandId: 'command:edit-control', messageId: original.messages[0].messageId,
    expectedRevision: original.revision, text: 'Revised request.' });
  assert.equal(reply.status, 'accepted');
  const edited = await waitForProjection(actor, value => value.run?.status === 'completed' && value.run.runId !== original.run.runId);
  assert.equal(requests.length, 3);
  assert.deepEqual(edited.messages.map(message => message.content), ['Revised request.', 'Revised answer.']);
  assert.equal(requests[2].messages.some(message => message.role === 'tool' || message.toolCalls?.length), false);
  const events = await readEvents(journal, sessionId);
  assert.deepEqual(events.slice(0, saved.length), saved, 'editing retains the original journal facts');
  assert.deepEqual(projectSession(loopSnapshot(sessionId, events).state), edited);
});

test('editing conversation history preserves member lineage without replaying superseded results', async (t) => {
  const sessionId = 'session:member-edit', journal = new InMemoryCommandJournal();
  await createSession(journal, sessionId);
  const requests = [];
  let actor;
  const provider = { async *stream(request) {
    requests.push(structuredClone(request));
    if (requests.length === 1) {
      await actor.recordAgentEvents([
        { type: 'agent.task.created', sessionId, runId: request.runId, callId: 'call:member',
          payload: { taskId: 'task:member', agentSessionId: 'session:member-child', capabilities: ALL_AGENT_CAPS, createsAgent: true,
            displayName: 'Researcher', text: 'Inspect the original request.', delivery: 'async' } },
        { type: 'agent.task.started', sessionId, runId: request.runId,
          payload: { taskId: 'task:member', childRunId: 'run:member-child' } },
        { type: 'agent.task.completed', sessionId, runId: request.runId,
          payload: { taskId: 'task:member', result: { outcome: 'completed', content: 'Superseded member evidence.', finalMessageId: 'message:member-result' } } },
      ]);
    }
    yield providerEvent(request.requestId, 'text.delta', { text: 'Task completed.' });
    yield providerEvent(request.requestId, 'completed', {});
  } };
  actor = actorWith(journal, sessionId, provider, emptyKernel(), fakeRunPreparation().port, 'member-edit');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:original', 'Original member request.'));
  const original = await waitForProjection(actor, value => value.run?.status === 'completed');
  assert.equal(requests.length, 2, 'new child evidence fences the first premature answer');
  const agentActivities = original.activities.filter(activity => activity.kind === 'agent');
  assert.deepEqual(agentActivities.map(activity => activity.agent.phase), ['started', 'completed']);
  assert.ok(agentActivities.every(activity => activity.agent.agentSessionId === 'session:member-child'));
  const timelineAgents = original.timeline.filter(item => item.kind === 'toolGroup').flatMap(item => item.activityIds);
  assert.deepEqual(timelineAgents, agentActivities.map(activity => activity.activityId));
  assert.ok(agentActivities[0].sequence < agentActivities[1].sequence);

  let replay = emptySessionState(sessionId);
  for (const event of await readEvents(journal, sessionId)) {
    const previous = replay;
    const activities = structuredClone(previous.activities);
    replay = reduceSession(previous, event);
    if (event.type === 'agent.task.created' || event.type === 'agent.task.completed') {
      assert.deepEqual(previous.activities, activities, 'agent history must not mutate a previous projection');
    }
  }

  assert.ok(JSON.stringify(requests[1].messages).includes('Superseded member evidence.'));
  const reply = await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'message.edit', sessionId,
    commandId: 'command:member-edit', messageId: original.messages[0].messageId,
    expectedRevision: original.revision, text: 'Revised request.' });
  assert.equal(reply.status, 'accepted');
  const edited = await waitForProjection(actor, value => value.run?.status === 'completed' && requests.length === 3);
  assert.deepEqual(edited.agentTasks, original.agentTasks);
  assert.deepEqual(edited.agentChildren, original.agentChildren);
  assert.equal(/Original member request|Superseded member evidence/u.test(JSON.stringify(requests[2].messages)), false);
  await actor.recordAgentEvents([{ type: 'agent.closed', sessionId, payload: { agentSessionId: 'session:member-child' } }]);
  const closed = await actor.snapshot();
  assert.equal(closed.agentChildren[0].closed, true);
  const rebuilt = projectSession(loopSnapshot(sessionId, await readEvents(journal, sessionId)).state);
  assert.deepEqual(rebuilt.agentTasks, original.agentTasks);
  assert.deepEqual(rebuilt.agentChildren, closed.agentChildren);
  assert.deepEqual(rebuilt.messages.map(message => message.content), ['Revised request.', 'Task completed.']);
});
