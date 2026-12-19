import test from 'node:test';
import { serviceFixture, answer, call, textOf, done, completed, subagentSettingsCommand, occurrences } from './support/agentWakeFixture.mjs';
import assert from 'node:assert/strict';
import { messageCommand, readEvents, workspaceBinding, emptyKernel, completedExecutionReply } from './local-agent-fixtures.mjs';
import { createSessionCapabilities } from '../dist/index.js';
import { messagesFromJournal } from '../dist/local-agent/contextComposer.js';


test('nested spawn input errors return correction results before a valid child task starts', async t => {
  const ownerId = 'session:spawn-input-correction';
  const invalid = [
    { fields: { loop: { controls: { id: '' } } }, message: 'agent_contribution_invalid' },
    { fields: { runner: { id: '' } }, message: 'agent_contribution_invalid' },
    { fields: { permissions: { 'agent.permissions.shell': 'invalid' } }, message: 'permission_setting_invalid:agent.permissions.shell' },
  ];
  const fixture = await serviceFixture(t, ownerId, async function* ({ sessionId, request, turn, service }) {
    if (sessionId !== ownerId) yield answer(request, 'Child correction completed.');
    else if (turn <= invalid.length + 1) {
      assert.deepEqual((await service.snapshot(ownerId)).agentTasks ?? [], [], 'invalid inputs cannot start a child');
      if (turn > 1) {
        const rejection = JSON.parse(request.messages.findLast(message => message.role === 'tool').content);
        assert.equal(rejection.error.code, 'agent_configuration_invalid');
        assert.equal(rejection.error.message, invalid[turn - 2].message);
      }
      yield call(request, `spawn:correction:${turn}`, 'agent', {
        action: 'spawn', name: 'Worker', task: 'Complete the corrected task.', delivery: 'wait',
        ...(invalid[turn - 1]?.fields ?? {}),
      });
    } else {
      assert.equal(turn, invalid.length + 2);
      assert.ok(textOf(request).includes('Child correction completed.'));
      yield answer(request, 'Parent correction completed.');
    }
    yield done(request);
  });
  await fixture.service.submit(messageCommand(ownerId, 'command:spawn-correction', 'Delegate this task.'));
  const projection = await completed(fixture.service, ownerId);
  assert.equal(projection.agentTasks.length, 1);
  assert.equal(projection.agentTasks[0].status, 'completed');
  const events = await readEvents(fixture.journal, ownerId);
  assert.equal(events.filter(event => event.type === 'run.started').length, 1);
  assert.deepEqual(events.filter(event => event.type === 'session.control.rejected').map(event => event.payload.error.message),
    invalid.map(item => item.message));
  assert.equal(events.filter(event => event.type === 'agent.task.created').length, 1);
  assert.equal(projection.messages.at(-1).content, 'Parent correction completed.');
});

test('one contribution registry validates, describes and restores supported instance choices', async () => {
  const { SessionConfigurationRegistry, builtinSessionContributions } = await import('../dist/index.js');
  const { agentPresets } = await import('../dist/local-agent/agentConfiguration.js');
  const registry = new SessionConfigurationRegistry();
  const controls = { id: 'standard', parameters: { optionalTools: [] } };
  const saved = registry.resolve(undefined, { controls });
  assert.deepEqual(saved.controls, controls);
  assert.equal(registry.describe(false).context, undefined);
  assert.deepEqual(registry.describe(false).compaction[0].parametersSchema.properties, {});
  assert.throws(() => registry.resolve(undefined, { context: { id: 'journal' } }), /agent_full_configuration_required/);
  assert.throws(() => registry.resolve(undefined, { compaction: { id: 'summary', parameters: { pressureRatio: 0.8 } } }), /agent_full_configuration_required/);
  const advanced = registry.resolve(undefined, { context: { id: 'journal' }, compaction: { id: 'summary', parameters: { pressureRatio: 0.8 } } }, true);
  assert.equal(advanced.compaction.parameters.pressureRatio, 0.8);
  assert.throws(() => registry.resolve(undefined, { controls: { id: 'missing' } }, true), /agent_contribution_unavailable/);
  assert.throws(() => registry.resolve(undefined, { controls: { id: 'standard', parameters: { optionalTools: ['unknown'] } } }, true), /agent_controls_parameters_invalid/);
  let created = 0, disposed = 0;
  const base = createSessionCapabilities();
  const custom = new SessionConfigurationRegistry([...builtinSessionContributions(), {
    kind: 'context', id: 'registered-context', description: 'Registered context contribution.',
    parametersSchema: { type: 'object', additionalProperties: false, properties: {} },
    validate(parameters) { assert.deepEqual(parameters, {}); },
    create() { created += 1; return { implementation: base.context, async dispose() { disposed += 1; } }; },
  }]);
  const configuration = custom.resolve(saved, { context: { id: 'registered-context' } }, true);
  for (let activation = 0; activation < 2; activation += 1) {
    const ports = await custom.create(structuredClone(configuration));
    assert.deepEqual(ports.controls.optionalTools, []);
    assert.throws(() => ports.controls.decode('call:disabled', 'todo.update', { items: [] }), /session_control_unavailable/);
    await ports.dispose();
  }
  assert.deepEqual([created, disposed], [2, 2]);
  const presets = agentPresets({ presets: JSON.stringify([{ id: 'custom', name: 'Custom', capabilities: { messaging: false, continuation: true, delegation: false }, configuration }]) });
  assert.equal(presets[2].configuration.context.id, 'registered-context');
});

test('the standard loop accepts omitted or explicit execution modes and rejects array lookalikes', async () => {
  const { AgentLoopRegistry } = await import('../dist/index.js');
  const loops = new AgentLoopRegistry();
  for (const parameters of [{}, { toolExecution: 'ordered' }, { toolExecution: 'parallel' }]) {
    const selection = { id: 'standard', parameters };
    assert.deepEqual(loops.validate(selection), selection);
  }
  assert.throws(() => loops.create({ id: 'standard', parameters: { toolExecution: ['parallel'] } }),
    /agent_loop_parameters_invalid/);
});

test('recipes select registered drivers for root and model-composed child sessions and restore them', async t => {
  const { AgentLoopRegistry, builtinAgentLoops, runAgentLoop } = await import('../dist/index.js');
  const ownerId = 'session:composed-drivers';
  const runs = [], disposed = [];
  const loops = new AgentLoopRegistry([...builtinAgentLoops(), {
    id: 'instrumented', description: 'Host-installed instrumented driver.',
    parametersSchema: { type: 'object', required: ['label'], properties: { label: { type: 'string' } } },
    validate(parameters) { if (typeof parameters.label !== 'string') throw new Error('label_required'); },
    create({ label }) { return {
      label,
      async run(...args) { runs.push(this.label); return runAgentLoop(...args); },
      async dispose() { disposed.push(this.label); },
    }; },
  }]);
  const fixture = await serviceFixture(t, ownerId, async function* ({ sessionId, request, turn }) {
    if (sessionId !== ownerId) {
      assert.equal(request.tools.some(tool => tool.name === 'todo_update'), false);
      yield answer(request, 'Composed worker finished.');
    } else if (turn === 1) yield call(request, 'compose:discover', 'agent', { action: 'models' });
    else if (turn === 2) {
      const choices = JSON.parse(request.messages.findLast(message => message.role === 'tool').content);
      assert.deepEqual(choices.presets.map(preset => preset.id), ['analysis', 'collaboration']);
      assert.ok(choices.runners.some(runner => runner.id === 'instrumented'));
      assert.ok(choices.permissionPolicies.some(policy => policy.id === 'workspace-only'));
      assert.equal(choices.workspaceSandbox.defaultBackendId, 'platform-default');
      yield call(request, 'compose:spawn', 'agent', { action: 'spawn', task: 'Inspect with a task-specific driver.',
        name: 'Dependency investigator', delivery: 'wait', profileId: 'profile:chosen', reasoningEffort: 'high',
        capabilities: { messaging: false, continuation: false, delegation: false },
        runner: { id: 'instrumented', parameters: { label: 'child' } },
        context: { id: 'journal' }, loop: { controls: { id: 'standard', parameters: { optionalTools: [] } },
          compaction: { id: 'summary', parameters: { pressureRatio: 0.75 } } },
        permissionPolicy: { id: 'workspace-only' }, workspaceSandbox: { backendId: 'platform-default' },
      });
    } else yield answer(request, 'Composed task complete.');
    yield done(request);
  }, { loops, settings: { allowFullConfiguration: true }, recipe: {
    runner: { id: 'instrumented', parameters: { label: 'root' } }, permissionPolicy: { id: 'workspace-only' },
  } });
  await fixture.service.submit(messageCommand(ownerId, 'command:composition', 'Compose a worker.'));
  const parent = await completed(fixture.service, ownerId);
  const childId = parent.agentTasks[0].agentSessionId;
  const child = await fixture.service.snapshot(childId);
  assert.equal(child.run.status, 'completed');
  assert.equal(child.recipe.runner.parameters.label, 'child');
  assert.equal(child.recipe.profileId, 'profile:chosen');
  assert.equal(child.recipe.configuration.compaction.parameters.pressureRatio, 0.75);
  assert.equal(child.recipe.permissionPolicy.id, 'workspace-only');
  assert.equal(child.agentContext.configuration, undefined, 'one creation owner for new configuration');
  await fixture.service.dispose();
  assert.deepEqual(runs.sort(), ['child', 'root']);
  assert.deepEqual(disposed.sort(), ['child', 'root']);
  const restored = await serviceFixture(t, ownerId, async function* ({ request }) {
    yield answer(request, 'Restored driver completed.'); yield done(request);
  }, { journal: fixture.journal, reopen: true, loops });
  await restored.service.submit(messageCommand(ownerId, 'command:restored-driver', 'Continue.'));
  await completed(restored.service, ownerId);
  await restored.service.dispose();
  assert.equal(runs.filter(label => label === 'root').length, 2);
  assert.equal(disposed.filter(label => label === 'root').length, 2);
});

test('unknown drivers and child policy escalation are rejected before child creation', async t => {
  const ownerId = 'session:recipe-denials';
  const fixture = await serviceFixture(t, ownerId, async function* ({ sessionId, request, turn }) {
    assert.equal(sessionId, ownerId);
    if (turn <= 2) yield call(request, `deny:${turn}`, 'agent', {
      action: 'spawn', name: 'Rejected worker', task: 'Must not start.', delivery: 'wait',
      ...(turn === 1 ? { runner: { id: 'uninstalled' } } : { permissionPolicy: { id: 'local-standard' } }),
    });
    else {
      assert.match(textOf(request), /agent_loop_unavailable/u);
      assert.match(textOf(request), /agent_policy_not_grantable/u);
      yield answer(request, 'All invalid compositions were rejected.');
    }
    yield done(request);
  }, { settings: { allowFullConfiguration: true }, recipe: { permissionPolicy: { id: 'workspace-only' }, permissions: { 'agent.permissions.workspaceMutation': 'plan' } } });
  await assert.rejects(fixture.service.createSession({ sessionId: 'session:bad-runner', displayTitle: 'Bad',
    workspaceBindings: [workspaceBinding], recipe: { runner: { id: 'uninstalled' } } }), /agent_loop_unavailable/);
  await assert.rejects(readEvents(fixture.journal, 'session:bad-runner'), /session_not_found/);
  await fixture.service.submit(messageCommand(ownerId, 'command:deny-recipes', 'Try invalid compositions.'));
  assert.deepEqual((await completed(fixture.service, ownerId)).agentTasks ?? [], []);
});

test('saved Session delegation changes do not rewrite a running task declaration or inject settings into messages', async t => {
  const ownerId = 'session:delegation-toggle';
  let fixture;
  fixture = await serviceFixture(t, ownerId, async function* ({ sessionId, request, turn, service }) {
    assert.equal(sessionId, ownerId, 'disabled delegation must not start a child');
    assert.equal(request.tools.some(tool => tool.name === 'agent'), false, 'unstarted delegation has no model tool');
    if (turn === 1) {
      for (const [i, enabled] of [true, false, true, true, false].entries()) {
        const edit = subagentSettingsCommand(ownerId, `command:toggle:${i}`, { ...fixture.settings, enabled });
        assert.equal((await service.submit(edit)).status, 'accepted');
      }
      yield call(request, 'toggle:discover', 'agent', { action: 'models' });
    } else if (turn === 2) {
      const first = fixture.requests.get(ownerId)[0];
      assert.deepEqual(request.tools, first.tools);
      assert.deepEqual(request.messages.slice(0, first.messages.length), first.messages);
      assert.equal(occurrences(textOf(request), 'stop delegating new tasks'), 0);
      assert.equal(occurrences(textOf(request), 'new agent delegation is enabled'), 0);
      yield call(request, 'toggle:rejected', 'agent', { action: 'spawn', name: 'Disabled', task: 'Must not start', delivery: 'async' });
    } else {
      assert.equal(turn, 3);
      assert.match(textOf(request), /provider_tool_alias_unknown/u);
      yield answer(request, 'Continued without delegating.');
    }
    yield done(request);
  }, { settings: { enabled: false } });
  await fixture.service.submit(messageCommand(ownerId, 'command:toggle', 'Inspect available agent operations.'));
  const state = await completed(fixture.service, ownerId);
  assert.deepEqual(state.agentTasks ?? [], []);
  const events = await readEvents(fixture.journal, ownerId);
  assert.equal(events[0].payload.subagentSettings.enabled, false, 'creation captured the original selection');
  assert.equal(events.find(event => event.type === 'run.started').payload.runtimeSnapshot.subagentSettings.enabled, false);
  assert.deepEqual(events.filter(event => event.type === 'session.subagent-settings.updated').map(e => e.payload.settings.enabled), [true, false, true, true, false]);
  const last = events.at(-1);
  const compacted = [...events, { ...last, eventId: 'event:toggle-compacted', sequence: last.sequence + 1,
    type: 'context.compacted', payload: { compactionId: 'compact:toggle', coveredThroughSequence: last.sequence,
      summary: 'The task inspected available agent operations.' } }];
  const retained = messagesFromJournal(compacted, state.run.runId, [workspaceBinding]);
  const policies = retained.filter(item => item.contributionId.startsWith('agent-delegation:'));
  assert.equal(policies.length, 0, 'settings remain journal facts and do not become model text');
  const before = fixture.requests.get(ownerId).length;
  assert.equal((await fixture.service.submit(subagentSettingsCommand(ownerId, 'command:toggle-idle', { ...fixture.settings, enabled: true }))).status, 'accepted');
  assert.equal(fixture.requests.get(ownerId).length, before, 'a setting change does not start a model request');
});

test('delegation changes during execution preserve the provider call and result group', async t => {
  const ownerId = 'session:delegation-in-flight';
  let fixture;
  const tool = { toolBindingRef: 'binding:toggle-read', name: 'fs.read', description: 'Read one file.',
    origin: 'coreBuiltin', availability: 'callable', possibleEffects: [],
    inputSchema: { type: 'object', properties: { path: { type: 'string' } }, required: ['path'] } };
  fixture = await serviceFixture(t, ownerId, async function* ({ request, turn }) {
    if (turn === 1) yield call(request, 'toggle:read', 'fs_read', { path: 'example.txt' });
    else {
      assert.equal(turn, 2);
      const callIndex = request.messages.findIndex(message => message.role === 'assistant' && message.toolCalls?.length);
      assert.ok(callIndex >= 0);
      const result = request.messages[callIndex + 1];
      assert.equal(result.role, 'tool', 'runtime notices must not split the call/result group');
      assert.equal(result.providerCallId, 'toggle:read');
      const notices = request.messages.slice(callIndex + 2).filter(message => message.role === 'user' && message.content.startsWith('Runtime setting changed:'));
      assert.equal(notices.length, 0);
      assert.ok(request.tools.some(tool => tool.name === 'agent'), 'the in-flight run keeps its captured declaration');
      yield answer(request, 'Read complete.');
    }
    yield done(request);
  }, { preparation: { tools: [tool] }, kernel: () => emptyKernel({ async execute(request) {
    assert.equal((await fixture.service.submit(subagentSettingsCommand(ownerId, 'command:read-toggle',
      { ...fixture.settings, enabled: false }))).status, 'accepted');
    return completedExecutionReply(request, { content: 'Read evidence.' });
  } }) });
  await fixture.service.submit(messageCommand(ownerId, 'command:in-flight-toggle', 'Read example.txt.'));
  await completed(fixture.service, ownerId);
});

test('A and B retain independent settings and C journals the whole creation selection supplied by its Host', async t => {
  const a = 'session:settings-a', ownerId = 'session:settings-b', c = 'session:settings-c';
  const fixture = await serviceFixture(t, ownerId, async function* ({ sessionId, request, turn }) {
    if (sessionId === ownerId && turn === 1) {
      assert.match(request.tools.find(tool => tool.name === 'agent').description, /Proactively delegate useful independent work/u);
      assert.doesNotMatch(textOf(request), /new agent delegation is enabled|stop delegating new tasks/u);
      yield call(request, 'settings:spawn', 'agent', { action: 'spawn', name: 'Inspector', task: 'Inspect independently.', delivery: 'wait' });
    } else {
      if ([a, c].includes(sessionId)) assert.equal(request.tools.some(tool => tool.name === 'agent'), sessionId === c);
      yield answer(request, 'Independent evidence.');
    }
    yield done(request);
  });
  const aModel = { profileId: 'profile:default', reasoningEffortOverride: 'medium' };
  const bModel = { profileId: 'profile:chosen', reasoningEffortOverride: 'high' };
  await fixture.service.createSession({ sessionId: a, displayTitle: 'A', workspaceBindings: [workspaceBinding],
    profileId: aModel.profileId, recipe: { reasoningEffort: aModel.reasoningEffortOverride } });
  const aChoice = { ...fixture.settings, enabled: false, profileId: 'profile:default', reasoningEffort: 'medium', maxConcurrent: 1 };
  const bChoice = { ...fixture.settings, enabled: true, profileId: 'profile:chosen', reasoningEffort: 'high', allowFullConfiguration: true };
  assert.equal((await fixture.service.submit(subagentSettingsCommand(a, 'command:save-a', aChoice))).status, 'accepted');
  assert.equal((await fixture.service.submit(subagentSettingsCommand(ownerId, 'command:save-b', bChoice))).status, 'accepted');
  const modelEdit = { schemaVersion: 'achbit.command.v3', type: 'session.model-settings.set', sessionId: ownerId,
    commandId: 'command:save-b-model', settings: bModel };
  assert.equal((await fixture.service.submit(modelEdit)).status, 'accepted');
  assert.equal((await fixture.service.submit(modelEdit)).status, 'replayed');
  const b = await fixture.service.snapshot(ownerId);
  assert.deepEqual([b.modelSettings, b.subagentSettings], [bModel, bChoice], 'editing the model retains the other half for the Host');
  // Host chooses the default tuple. Session must persist exactly its supplied creation fields, not reread a different default.
  await fixture.service.createSession({ sessionId: c, displayTitle: 'C', workspaceBindings: [], profileId: b.modelSettings.profileId,
    recipe: { reasoningEffort: b.modelSettings.reasoningEffortOverride }, subagentSettings: b.subagentSettings });
  assert.equal(fixture.defaultReads, 2, 'only A and B needed a Host seed; commands and explicitly seeded C did not');
  const creation = (await readEvents(fixture.journal, c))[0].payload;
  assert.deepEqual([creation.profileId, creation.recipe.reasoningEffort, creation.subagentSettings], [bModel.profileId, bModel.reasoningEffortOverride, bChoice]);
  for (const id of [a, ownerId, a, c, ownerId]) {
    const view = await fixture.service.snapshot(id);
    assert.deepEqual([view.modelSettings, view.subagentSettings], id === a ? [aModel, aChoice] : [bModel, bChoice]);
  }
  assert.equal(fixture.requests.size, 0, 'saving and switching between views starts no Provider');
  for (const [id, choice] of [[a, aChoice], [c, bChoice]]) {
    await fixture.service.submit(messageCommand(id, `command:${id}`, 'Start with this conversation selection.'));
    await completed(fixture.service, id);
    assert.deepEqual((await readEvents(fixture.journal, id)).find(e => e.type === 'run.started').payload.runtimeSnapshot.subagentSettings, choice);
  }
  await fixture.service.submit(messageCommand(ownerId, 'command:settings-run', 'Inspect the evidence.'));
  const finished = await completed(fixture.service, ownerId);
  const child = await fixture.service.snapshot(finished.agentChildren[0].agentSessionId);
  assert.deepEqual(child.subagentSettings, bChoice);
  assert.equal(child.agentContext.capabilities.delegation, false, 'inherited configuration cannot elevate analysis capability');
  assert.equal(child.run.profileId, 'profile:chosen');
  assert.equal(child.run.reasoningEffort, 'high');
  assert.deepEqual((await fixture.service.snapshot(a)).subagentSettings, aChoice);
  assert.equal(fixture.defaultReads, 2, 'assignments inherit their caller’s captured selection instead of reading Host defaults');
  await fixture.service.dispose();
  const reopened = await serviceFixture(t, ownerId, async function* ({ request, turn }) {
    if (turn === 1) yield call(request, 'disabled:discover', 'agent', { action: 'models' });
    else {
      const discovery = JSON.parse(request.messages.findLast(message => message.role === 'tool').content);
      assert.ok(discovery.operations.every(operation => !['spawn', 'assign'].includes(operation.action)));
      yield answer(request, 'Next task captured the newly saved owner selection.');
    }
    yield done(request);
  }, { journal: fixture.journal, reopen: true, settings: fixture.settings });
  for (const id of [a, ownerId, c, child.sessionId]) {
    const view = await reopened.service.snapshot(id);
    assert.deepEqual([view.modelSettings, view.subagentSettings], id === a ? [aModel, aChoice] : [bModel, bChoice]);
  }
  assert.equal(reopened.requests.size, 0, 'opening history starts no Provider');
  assert.equal((await reopened.service.submit(subagentSettingsCommand(ownerId, 'command:settings-b-off', aChoice))).status, 'accepted');
  const updated = await reopened.service.snapshot(ownerId);
  assert.deepEqual([updated.modelSettings, updated.subagentSettings], [bModel, aChoice], 'editing subagents retains the saved model and effort');
  await reopened.service.submit(messageCommand(ownerId, 'command:settings-after-reopen', 'Use this Session’s new selection.'));
  assert.deepEqual((await completed(reopened.service, ownerId)).subagentSettings, aChoice);
  assert.deepEqual((await readEvents(reopened.journal, ownerId)).filter(e => e.type === 'run.started').map(e => e.payload.runtimeSnapshot.subagentSettings), [bChoice, aChoice]);
  assert.deepEqual((await reopened.service.snapshot(c)).subagentSettings, bChoice);
});

test('disabling the parent selection preserves its active run and subsequent assignment until its next task', async t => {
  const ownerId = 'session:settings-running';
  let firstChild;
  const started = Promise.withResolvers(), release = Promise.withResolvers();
  t.after(() => release.resolve());
  const fixture = await serviceFixture(t, ownerId, async function* ({ sessionId, request, turn, service }) {
    if (sessionId !== ownerId) {
      firstChild ??= sessionId;
      started.resolve(sessionId);
      await release.promise;
      const captured = (await service.snapshot(sessionId)).subagentSettings;
      assert.equal(captured.enabled, true, 'both assignments inherit the active parent run, not its latest saved value');
      yield answer(request, 'Child finished after parent settings changed.');
    } else if (turn === 1) yield call(request, 'running:first', 'agent', { action: 'spawn', name: 'Running', task: 'Finish the inspection.', delivery: 'wait' });
    else if (turn === 2) yield call(request, 'running:second', 'agent', { action: 'spawn', name: 'New', task: 'Use the parent task snapshot.', delivery: 'wait' });
    else if (turn === 4) yield call(request, 'disabled:models', 'agent', { action: 'models' });
    else if (turn === 5) {
      const discovery = JSON.parse(request.messages.findLast(message => message.role === 'tool').content);
      assert.ok(discovery.operations.every(operation => !['spawn', 'assign'].includes(operation.action)));
      yield call(request, 'disabled:spawn', 'agent', { action: 'spawn', name: 'Forbidden', task: 'Must not start.', delivery: 'async' });
    } else {
      if (turn === 6) assert.match(textOf(request), /agent_disabled/u);
      yield answer(request, 'Existing child evidence retained.');
    }
    yield done(request);
  });
  await fixture.service.submit(messageCommand(ownerId, 'command:settings-running', 'Delegate an inspection.'));
  const childId = await started.promise;
  assert.equal((await fixture.service.submit(subagentSettingsCommand(ownerId, 'command:disable-running-parent',
    { ...fixture.settings, enabled: false }))).status, 'accepted');
  assert.equal((await fixture.service.snapshot(ownerId)).subagentSettings.enabled, false);
  assert.equal((await fixture.service.snapshot(childId)).run.status, 'running');
  release.resolve();
  const finished = await completed(fixture.service, ownerId);
  assert.equal(finished.agentTasks.length, 2);
  assert.ok(finished.agentTasks.every(task => task.status === 'completed'));
  assert.equal(finished.agentChildren[0].closed, false);
  await fixture.service.submit(messageCommand(ownerId, 'command:disabled-next-task', 'Start after changing this Session.'));
  const next = await completed(fixture.service, ownerId);
  assert.equal(next.subagentSettings.enabled, false);
  assert.equal(next.agentTasks.length, 2);
});

test('Session settings validation and replays keep the canonical command reply with exactly one saved fact', async t => {
  const id = 'session:settings-journal';
  const fixture = await serviceFixture(t, id, async function* () { throw new Error('settings_must_not_start_provider'); });
  const original = structuredClone(fixture.settings), bad = { ...original, maxConcurrent: 0 };
  const invalid = subagentSettingsCommand(id, 'command:invalid-write', bad);
  const rejected = await fixture.service.submit(invalid);
  assert.equal(rejected.status, 'rejected'); assert.equal(rejected.error.code, 'agent_settings_invalid');
  const rejectedReplay = await fixture.service.submit(invalid);
  assert.equal(rejectedReplay.status, 'replayed'); assert.deepEqual(rejectedReplay.error, rejected.error);
  assert.equal(fixture.defaultReads, 1, 'invalid commands do not reread creation settings');
  assert.deepEqual((await fixture.service.snapshot(id)).subagentSettings, original);
  await assert.rejects(fixture.service.createSession({ sessionId: 'session:invalid-settings-copy', displayTitle: 'Invalid copy',
    workspaceBindings: [], subagentSettings: bad }), /agent_settings_invalid/);
  await assert.rejects(readEvents(fixture.journal, 'session:invalid-settings-copy'), /session_not_found/);

  const selected = { ...original, enabled: false }, command = subagentSettingsCommand(id, 'command:settings-write', selected);
  const accepted = await fixture.service.submit(command);
  assert.equal(accepted.status, 'accepted');
  const view = await fixture.service.snapshot(id);
  assert.equal(view.revision, accepted.revision);
  assert.deepEqual(view.subagentSettings, selected);
  assert.deepEqual(await fixture.service.submit(command), { ...accepted, status: 'replayed' });
  assert.equal(fixture.defaultReads, 1, 'the Session never rereads defaults for edits/replays');
  assert.deepEqual(fixture.settings, original, 'only the external Host command owner updates creation defaults');
  assert.deepEqual((await readEvents(fixture.journal, id)).filter(e => e.type === 'session.subagent-settings.updated')
    .map(e => [e.payload.commandId, e.payload.settings]), [[command.commandId, selected]]);
  assert.equal(fixture.requests.size, 0);
});
