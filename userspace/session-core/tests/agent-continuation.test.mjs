import test from 'node:test';
import { serviceFixture, textOf, answer, call, done, completed, subagentSettingsCommand } from './support/agentWakeFixture.mjs';
import assert from 'node:assert/strict';
import { messageCommand, readEvents, providerEvent, forwardingJournal, waitUntil } from './local-agent-fixtures.mjs';
import { SessionService, createSessionCapabilities } from '../dist/index.js';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import { SessionCapabilityManager } from '../dist/local-agent/sessionCapabilities.js';


test('a retained child continues across parent runs with its original Session, model and conversation', async t => {
  const ownerId = 'session:retained-member';
  const attached = [
    { referenceId: 'ref:note', workspaceId: 'resource:note', logicalPath: 'note.txt', displayName: 'note.txt', kind: 'file', mediaType:'text/plain', byteLength:7, source:'pastedText' },
    { referenceId: 'ref:data', workspaceId: 'resource:data', logicalPath: '.', displayName: 'external-data', kind: 'directory' },
    { referenceId: 'ref:private', workspaceId: 'resource:private', logicalPath: 'other.txt', displayName: 'other.txt', kind: 'file', mediaType:'text/plain', byteLength:4 },
  ];
  const rootTurns = new Map();
  let childId, parentRuns = 0;
  const fixture = await serviceFixture(t, ownerId, async function* ({ sessionId, request, turn }) {
    if (sessionId !== ownerId) {
      childId = sessionId;
      assert.doesNotMatch(textOf(request), /ref:private/u);
      if (turn === 1) {
        assert.match(textOf(request), /ref:note/u);
        assert.doesNotMatch(textOf(request), /ref:data/u);
        yield answer(request, 'First frontend observation.');
      }
      else {
        assert.match(textOf(request), /First frontend observation\./u);
        assert.match(textOf(request), /Continue the frontend review\./u);
        assert.match(textOf(request), /ref:data/u);
        yield answer(request, 'Second frontend observation.');
      }
    } else {
      if (!rootTurns.has(request.runId)) { rootTurns.set(request.runId, 0); parentRuns += 1; }
      const runTurn = rootTurns.get(request.runId) + 1;
      rootTurns.set(request.runId, runTurn);
      if (parentRuns === 1 && runTurn === 1) yield call(request, 'retained:spawn', 'agent', {
        action: 'spawn', preset: 'collaboration', name: 'Frontend', task: 'Inspect the frontend.', referenceIds: ['ref:note'],
        profileId: 'profile:chosen', reasoningEffort: 'high', delivery: 'wait',
      });
      else if (parentRuns === 2 && runTurn === 1) yield call(request, 'retained:models', 'agent', { action: 'models' });
      else if (parentRuns === 2 && runTurn === 2) {
        const result = JSON.parse(request.messages.findLast(message => message.role === 'tool').content);
        assert.deepEqual(result.agents, [{ agentId: childId, name: 'Frontend', status: 'completed', acceptsMessages: false, acceptsTasks: true }]);
        yield call(request, 'retained:send', 'agent', { action: 'assign', agentId: childId, task: 'Continue the frontend review.', referenceIds: ['ref:data'] });
      } else if (parentRuns === 2 && !textOf(request).includes('Second frontend observation.')) {
        yield call(request, `retained:wait:${runTurn}`, 'agent', { action: 'wait' });
      } else yield answer(request, `Parent round ${parentRuns} is complete.`);
    }
    yield done(request);
  }, { settings: { allowFullConfiguration: true } });
  await fixture.service.submit({ ...messageCommand(ownerId, 'command:retained:first', 'Review the frontend.'), filesystemReferences: attached });
  const first = await completed(fixture.service, ownerId);
  const firstChild = await fixture.service.snapshot(childId);
  const firstRunId = first.run.runId;
  assert.equal((await fixture.service.submit(subagentSettingsCommand(ownerId, 'command:retained-default',
    { ...fixture.settings, profileId: 'profile:default', reasoningEffort: '' }))).status, 'accepted');
  await fixture.service.submit(messageCommand(ownerId, 'command:retained:second', 'Continue the existing frontend work.'));
  const second = await completed(fixture.service, ownerId);
  assert.notEqual(second.run.runId, firstRunId);
  assert.equal(second.agentChildren.length, 1);
  assert.equal(second.agentChildren[0].closed, false);
  assert.equal(second.agentTasks.length, 2);
  assert.deepEqual(second.agentTasks.map(task => task.agentSessionId), [childId, childId]);
  assert.deepEqual(second.agentTasks.map(task => task.parentRunId), [firstRunId, second.run.runId]);
  const childEvents = await readEvents(fixture.journal, childId);
  assert.equal(childEvents.filter(event => event.type === 'session.created').length, 1);
  const childRuns = childEvents.filter(event => event.type === 'run.started');
  assert.equal(childRuns.length, 2);
  assert.notEqual(childRuns[0].runId, childRuns[1].runId);
  assert.deepEqual(childRuns.map(event => event.payload.runtimeSnapshot.provider.profileId), ['profile:chosen', 'profile:chosen']);
  assert.deepEqual(childRuns.map(event => event.payload.runtimeSnapshot.provider.reasoningEffort), ['high', 'high']);
  assert.equal(fixture.disposed.get(childId), 2, 'each finished activation is released without discarding the reusable Session');
  const history = await fixture.service.snapshot(childId);
  assert.deepEqual(history.agentContext, firstChild.agentContext);
  assert.ok(history.messages.some(message => message.content === 'First frontend observation.'));
  assert.ok(history.messages.some(message => message.content === 'Second frontend observation.'));
  const assignments = childEvents.filter(e => e.type === 'message.committed' && e.payload.assignmentTaskId);
  assert.deepEqual(assignments.map(e => e.payload.filesystemReferences), [[attached[0]], [attached[1]]]);
  assert.ok(childRuns.every(e => e.payload.workspaceBindings.every(b => !b.workspaceId.startsWith('resource:'))));
  assert.equal(childEvents.some(e => e.type === 'session.directory-index.attached' && e.payload.workspaceBinding.workspaceId === 'resource:data'), false);
});

test('reopening the service restores child activity and closed-child history without opening Actors', async t => {
  const ownerId = 'session:restored-activity';
  const fixture = await serviceFixture(t, ownerId, async function* ({ sessionId, request, turn, service }) {
    if (sessionId !== ownerId) yield answer(request, 'Archived child evidence.');
    else if (turn === 1) {
      yield answer(request, 'Inspecting the child evidence.');
      yield call(request, 'history:spawn', 'agent', { action: 'spawn', name: 'Archive analyst',
        task: 'Return the archival evidence.', delivery: 'wait' });
    } else if (turn === 2) {
      const child = (await service.snapshot(ownerId)).agentChildren[0];
      assert.equal(child.closed, false, 'completing analysis leaves a dormant instance');
      yield call(request, 'history:close', 'agent', { action: 'close', agentId: child.agentSessionId });
    } else yield answer(request, 'The archived evidence is available.');
    yield done(request);
  });
  await fixture.service.submit(messageCommand(ownerId, 'command:history', 'Inspect and retain the child history.'));
  const live = await completed(fixture.service, ownerId);
  const childId = live.agentChildren[0].agentSessionId;
  assert.equal(live.agentChildren[0].closed, true);
  const liveAgentActivities = Object.values(live.activities).filter(activity => activity.agent);
  assert.deepEqual(liveAgentActivities.map(activity => activity.agent.phase), ['started', 'completed']);
  assert.ok(live.timeline.some(item => item.kind === 'toolGroup'
    && item.activityIds.some(id => liveAgentActivities.some(activity => activity.activityId === id))));
  await fixture.service.dispose();
  let opens = 0;
  const reopened = new SessionService(fixture.journal, { async create() {
    opens += 1;
    throw new Error('history_read_must_not_open_an_actor');
  } });
  t.after(() => reopened.dispose());
  const restored = await reopened.snapshot(ownerId);
  assert.deepEqual(restored.activities, live.activities);
  assert.deepEqual(restored.timeline, live.timeline);
  assert.deepEqual(restored.agentChildren, live.agentChildren);
  assert.deepEqual(restored.agentTasks, live.agentTasks);
  const childHistory = await reopened.snapshot(childId);
  assert.equal(childHistory.run.status, 'completed');
  assert.ok(childHistory.messages.some(message => message.content === 'Archived child evidence.'));
  assert.equal(childHistory.agentContext.parentSessionId, ownerId);
  assert.equal(opens, 0);
});

test('total usage includes nested and closed Agents once and updates without a parent journal event', async t => {
  const ownerId = 'session:descendant-usage';
  const journal = new InMemoryCommandJournal();
  let releaseChild, releaseChildFinal, releaseRoot;
  const childGate = new Promise(resolve => { releaseChild = resolve; });
  const childFinalGate = new Promise(resolve => { releaseChildFinal = resolve; });
  const rootGate = new Promise(resolve => { releaseRoot = resolve; });
  t.after(() => { releaseChild(); releaseChildFinal(); releaseRoot(); });
  let childId, grandchildId, rootWaiting = false, childWaiting = false;
  const fixture = await serviceFixture(t, ownerId, async function* ({ sessionId, request, turn, journal }) {
    let usage;
    if (sessionId === ownerId) {
      usage = { inputTokens: 100, outputTokens: 10, cacheReadInputTokens: 50, cacheMissInputTokens: 50 };
      if (turn === 1) yield call(request, 'usage:spawn', 'agent', { action: 'spawn', preset: 'collaboration',
        capabilities: { delegation: true }, name: 'Usage child', task: 'Delegate one detail, then report.', delivery: 'async' });
      else if (turn === 2) { rootWaiting = true; await rootGate; yield answer(request, 'Initial work complete.'); }
      else if (turn === 3) yield call(request, 'usage:continue', 'agent', { action: 'assign', agentId: childId, task: 'One follow-up.' });
      else if (turn === 4) yield call(request, 'usage:wait', 'agent', { action: 'wait' });
      else if (turn === 5) yield call(request, 'usage:close', 'agent', { action: 'close', agentId: childId });
      else yield answer(request, 'Archived work complete.');
    } else {
      const creation = (await readEvents(journal, sessionId))[0];
      if (creation.payload.agentContext.parentSessionId === ownerId) {
        childId = sessionId;
        if (turn === 1) {
          await childGate;
          yield call(request, 'usage:nested', 'agent', { action: 'spawn', name: 'Usage grandchild',
            task: 'Return the detail.', delivery: 'wait' });
          usage = { inputTokens: 300, outputTokens: 30, cacheReadInputTokens: 180, cacheMissInputTokens: 120 };
        } else if (turn === 2) {
          childWaiting = true; await childFinalGate;
          yield answer(request, 'Child work complete.');
          usage = { inputTokens: 120, outputTokens: 12 }; // Provider omitted cache detail.
        } else yield answer(request, 'Follow-up complete.'); // Provider omitted all usage.
      } else {
        grandchildId = sessionId;
        yield answer(request, 'Detail complete.');
        usage = { inputTokens: 200, outputTokens: 20, cacheReadInputTokens: 100, cacheMissInputTokens: 100 };
      }
    }
    yield providerEvent(request.requestId, 'completed', usage ? { usage: { ...usage, contextWindowTokens: 100_000 } } : {});
  }, { journal: forwardingJournal(journal, journal.read.bind(journal)), settings: { allowFullConfiguration: true } });
  await fixture.service.submit(messageCommand(ownerId, 'command:usage:first', 'Delegate the details.'));
  await waitUntil(() => rootWaiting && childId, 'parent Provider is held while its child runs');
  const before = await fixture.service.snapshot(ownerId);
  assert.equal(before.totalTokenUsage.inputTokens, 100);
  releaseChild();
  await waitUntil(() => childWaiting, 'nested result has arrived before child final response');
  const during = await fixture.service.snapshot(ownerId);
  assert.equal(during.revision, before.revision, 'child usage does not manufacture a parent journal event');
  assert.equal(during.tokenUsage.inputTokens, 100);
  assert.equal(during.totalTokenUsage.inputTokens, 600);
  assert.equal(during.totalTokenUsage.cacheReadInputTokens, 330);
  assert.equal(during.totalTokenUsage.cacheHitRatio, 330 / 600);
  assert.deepEqual(during.contextUsage, before.contextUsage);
  const childDuring = await fixture.service.snapshot(childId);
  assert.equal(childDuring.tokenUsage.inputTokens, 300);
  assert.equal(childDuring.totalTokenUsage.inputTokens, 500);
  releaseChildFinal();
  await completed(fixture.service, childId);
  releaseRoot();
  await completed(fixture.service, ownerId);
  await fixture.service.submit(messageCommand(ownerId, 'command:usage:again', 'Continue and archive the same member.'));
  const result = await completed(fixture.service, ownerId);
  assert.equal(result.agentChildren.length, 1);
  assert.equal(result.agentTasks.length, 2);
  assert.equal(result.agentChildren[0].closed, true);
  const child = await fixture.service.snapshot(childId), grandchild = await fixture.service.snapshot(grandchildId);
  assert.equal(child.tokenUsage.providerCallCount, 3);
  assert.equal(child.tokenUsage.reportedCallCount, 1);
  assert.equal(result.totalTokenUsage.inputTokens, result.tokenUsage.inputTokens + 420 + 200);
  assert.equal(result.totalTokenUsage.cacheReadInputTokens, result.tokenUsage.cacheReadInputTokens + 180 + 100);
  assert.equal(result.totalTokenUsage.providerCallCount, result.tokenUsage.providerCallCount + 3 + 1);
  assert.equal(result.totalTokenUsage.reportedCallCount, result.tokenUsage.reportedCallCount + 1 + 1);
  assert.equal(result.totalTokenUsage.cacheComplete, false);
  assert.equal(grandchild.totalTokenUsage.inputTokens, 200);
  await fixture.service.dispose();
  const reopened = new SessionService(fixture.journal, { async create() { throw new Error('history_must_not_open_actor'); } });
  t.after(() => reopened.dispose());
  assert.deepEqual((await reopened.snapshot(ownerId)).totalTokenUsage, result.totalTokenUsage,
    'closed descendants and their unknown usage remain included when history is read without Actors');
});

test('ordinary members select coordinator templates without overriding permissions or Loop policy', async t => {
  const ownerId = 'session:template-owner';
  const fixture = await serviceFixture(t, ownerId, async function* ({ sessionId, request, turn }) {
    if (sessionId === ownerId) {
      if (turn === 1) yield call(request, 'template:member', 'agent', { action: 'spawn', preset: 'collaboration',
        capabilities: { delegation: true }, name: 'Member', task: 'Inspect your configured templates.', delivery: 'wait' });
      else yield answer(request, 'Template control verified.');
    } else if (turn === 1) yield call(request, 'template:override', 'agent', { action: 'spawn', name: 'Unauthorized customization',
      task: 'Must not start.', delivery: 'wait', permissions: { 'agent.permissions.shell': 'ask' } });
    else if (turn === 2) {
      assert.match(textOf(request), /agent_coordinator_configuration_required/u);
      yield call(request, 'template:discover', 'agent', { action: 'models' });
    } else {
      const choices = JSON.parse(request.messages.findLast(message => message.role === 'tool').content);
      assert.deepEqual(choices.presets.map(p => p.id), ['analysis', 'collaboration']);
      assert.equal(choices.permissionPolicies, undefined);
      assert.equal(choices.runners, undefined);
      assert.equal(choices.fullConfiguration, false);
      yield answer(request, 'Configured templates available.');
    }
    yield done(request);
  }, { settings: { allowMemberAnalysis: true, allowFullConfiguration: true } });
  await fixture.service.submit(messageCommand(ownerId, 'command:templates', 'Check configured members.'));
  const parent = await completed(fixture.service, ownerId);
  const child = await fixture.service.snapshot(parent.agentTasks[0].agentSessionId);
  assert.deepEqual(child.agentChildren ?? [], []);
  assert.equal(child.run.status, 'completed');
});

test('capability replacement rejects active runs and transfers ownership only while idle', { timeout: 5_000 }, async t => {
  const ownerId = 'session:idle-capabilities';
  const output = Promise.withResolvers(), entered = Promise.withResolvers();
  t.after(() => output.resolve());
  let originalDisposed = 0, replacementDisposed = 0;
  const original = { ...createSessionCapabilities(), async dispose() { originalDisposed += 1; } };
  const replacement = { ...createSessionCapabilities(), async dispose() { replacementDisposed += 1; } };
  const fixture = await serviceFixture(t, ownerId, async function* ({ request }) {
    entered.resolve();
    await output.promise;
    yield answer(request, 'The run kept its original configuration.');
    yield done(request);
  }, { capabilities: original });
  await fixture.service.submit(messageCommand(ownerId, 'command:active-policy', 'Keep the admitted policy.'));
  await entered.promise;
  await assert.rejects(fixture.service.replaceCapabilities(ownerId, replacement), /session_capabilities_run_active/u);
  assert.equal(originalDisposed, 0);
  assert.equal(replacementDisposed, 0, 'rejected ownership stays with the caller');
  output.resolve();
  await completed(fixture.service, ownerId);
  // Drain the settled Loop's final microtasks before the idle operator action.
  await new Promise(resolve => setImmediate(resolve));
  await fixture.service.replaceCapabilities(ownerId, replacement);
  assert.equal(originalDisposed, 1);
  assert.equal(replacementDisposed, 0);
  await fixture.service.dispose();
  assert.equal(replacementDisposed, 1);
});

test('retiring a capability implementation still waits for its final request lease', async () => {
  let oldDisposed = 0, nextDisposed = 0;
  const manager = new SessionCapabilityManager({ ...createSessionCapabilities(), async dispose() { oldDisposed += 1; } });
  const lease = manager.acquire();
  await manager.replace({ ...createSessionCapabilities(), async dispose() { nextDisposed += 1; } });
  assert.equal(oldDisposed, 0);
  await lease.release();
  await lease.release();
  assert.equal(oldDisposed, 1, 'the old request lease releases its implementation once');
  await manager.dispose();
  assert.equal(nextDisposed, 1);
});

// T-052 coordination-v2/TCR.md — a disconnected project bus must never gate ordinary requests.
for (const mode of ['minimal', 'full']) test(`ordinary ${mode} Loop runs with the project bus unavailable`, async t => {
  const sessionId = 'session:ordinary-'+mode;
  const busCalls = [];
  const live = await serviceFixture(t, sessionId, async function* ({ request, turn }) {
    assert.ok(!request.messages.some(m=>m.role==='system' && m.content?.includes?.('projectPublish')));
    if (mode === 'full' && turn === 1) {
      yield call(request, 'ordinary-models', 'agent', { action: 'models' });
    } else if (mode === 'full' && turn === 2) {
      const output = JSON.parse(request.messages.find(message => message.providerCallId === 'ordinary-models' && message.role === 'tool').content);
      assert.ok(output.operations.some(operation => operation.action === 'spawn'));
      assert.equal(output.operations.some(operation => operation.action.startsWith('project')), false);
      // A model can repeat an operation name it saw in the project's earlier conversation.
      yield call(request, 'old-project-operation', 'agent', { action: 'projectMembers' });
    } else {
      if (mode === 'full') {
        const output = request.messages.find(message => message.providerCallId === 'old-project-operation' && message.role === 'tool');
        assert.match(output.content, /project_collaboration_unavailable/);
      } else {
        assert.equal(request.tools.some(tool => tool.name === 'agent'), false);
      }
      yield answer(request, 'Ordinary conversation complete.');
    }
    yield done(request);
  }, { collaboration: async action => { busCalls.push(action); throw new Error('disconnected project service'); } });
  const choose = role => live.service.submit({ schemaVersion: 'achbit.command.v3', type: 'session.collaboration.set', sessionId,
    commandId: 'role:'+role, role });
  // Return an existing coordinator to regular conversation, using the normal public commands.
  assert.equal((await choose('planner')).status, 'accepted');
  assert.equal((await choose('standard')).status, 'accepted');
  await live.service.submit({ schemaVersion: 'achbit.command.v3', type: 'session.mode.set', sessionId, commandId: 'mode', mode });
  await live.service.submit(messageCommand(sessionId, 'input:ordinary', 'Respond with the available conversation tools.'));
  await completed(live.service, sessionId);
  assert.equal(live.requests.get(sessionId).length, mode === 'full' ? 3 : 1);
  assert.deepEqual(busCalls, []);
  assert.equal((await readEvents(live.journal, sessionId)).some(event => event.type === 'agent.message.received'), false);
});
