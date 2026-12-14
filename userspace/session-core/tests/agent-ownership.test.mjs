import test from 'node:test';
import { TestAgentManager, ALL_AGENT_CAPS, AGENT_SETTINGS, NO_AGENT_CAPS } from './support/agentManagerFixture.mjs';
import assert from 'node:assert/strict';
import { agentOperationDefinitions, decodeSessionControlCall } from '../dist/local-agent/sessionControls.js';
import { assertRuntimeContract } from './support/runtimeContract.mjs';
import { runtimeSnapshot } from './local-agent-fixtures.mjs';
import { emptySessionState, projectSession, reduceSession } from '../dist/index.js';


test('cancellation during delegation admission is observed without starting a child', async () => {
  const controller = new AbortController();
  const reason = new Error('parent_cancelled_during_admission');
  let hostCalls = 0;
  const manager = new TestAgentManager({
    async models() { hostCalls += 1; throw new Error('cancelled_admission_reached_host'); },
    async createSession() { hostCalls += 1; throw new Error('cancelled_admission_created_child'); },
  }, async sessionId => ({
    async agentCapabilities() { return ALL_AGENT_CAPS; },
    async snapshot() {
      controller.abort(reason);
      return { sessionId, run: { runId: 'run:cancel-admission', status: 'running' } };
    },
  }));
  try {
    await assert.rejects(manager.execute('session:cancel-admission', 'run:cancel-admission', 'call:cancel-admission',
      { action: 'spawn', task: 'Must not start.', name: 'Cancelled analysis', delivery: 'async' }, controller.signal),
    error => error === reason);
  } finally { await manager.dispose(); }
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(hostCalls, 0);
});

test('subagent model command overrides agree with the public schema', async () => {
  const definition = agentOperationDefinitions(ALL_AGENT_CAPS, { fullConfiguration: true }).find(operation => operation.action === 'spawn');
  assert.equal(agentOperationDefinitions(ALL_AGENT_CAPS).find(operation => operation.action === 'spawn').inputSchema.properties.reasoningEffort, undefined);
  assertRuntimeContract('AgentOperation', { action: 'models' });
  assert.deepEqual(decodeSessionControlCall('call:models', 'agent', { action: 'models' }).operation, { action: 'models' });
  assert.equal(definition.inputSchema.properties.profileId.type, 'string');
  assert.deepEqual(definition.inputSchema.properties.reasoningEffort.enum, ['low', 'medium', 'high', 'xhigh', 'max']);
  for (const preset of ['analysis', 'collaboration']) {
    const operation = { action: 'spawn', preset, capabilities: { messaging: false, continuation: true },
      task: 'Inspect the task evidence.', name: 'Researcher', delivery: 'async',
      profileId: 'profile:selected', reasoningEffort: 'high' };
    assertRuntimeContract('AgentOperation', operation);
    assert.deepEqual(decodeSessionControlCall('call:model-selection', 'agent', operation).operation, operation);
    for (const invalid of [{ ...operation, profileId: '' }, { ...operation, reasoningEffort: '' },
      { ...operation, action: 'analyze' }, { ...operation, capabilities: { messaging: 'yes' } },
      { ...operation, capabilities: { computerUse: true } }]) {
      assert.throws(() => assertRuntimeContract('AgentOperation', invalid));
      assert.throws(() => decodeSessionControlCall('call:model-selection', 'agent', invalid));
    }
  }
  const assignment = { action: 'assign', agentId: 'session:member:' + 'a'.repeat(160), task: 'Follow up in the original Session.' };
  assertRuntimeContract('AgentOperation', assignment);
  assert.deepEqual(decodeSessionControlCall('call:assign', 'agent', assignment).operation, assignment);
  for (const invalid of [{ ...assignment, task: '' }, { ...assignment, profileId: 'profile:other' },
    { action: 'assign', agentId: 'session:member', text: 'Not the task field.' }]) {
    assert.throws(() => assertRuntimeContract('AgentOperation', invalid));
    assert.throws(() => decodeSessionControlCall('call:invalid-assign', 'agent', invalid));
  }
  assert.throws(() => assertRuntimeContract('AgentOperation',
    { action: 'send', agentId: 'session:member', text: 'Follow up.', profileId: 'profile:selected' }));
  assert.throws(() => decodeSessionControlCall('call:send-model', 'agent',
    { action: 'send', agentId: 'session:member', text: 'Follow up.', profileId: 'profile:selected' }));
});

test('subagent model defaults and per-call overrides use the owner Run binding', async (t) => {
  const cases = [
    { name: 'main follows its bound Run, not the next GUI selection', expected: ['profile:owner-bound', 'medium'] },
    { name: 'member follows the owner Run, not its own model', member: true, expected: ['profile:owner-bound', 'medium'] },
    { name: 'following model permits an independent configured effort', settings: { reasoningEffort: 'high' }, expected: ['profile:owner-bound', 'high'] },
    { name: 'independent model uses its preset without owner effort', settings: { profileId: 'profile:default' }, expected: ['profile:default', null] },
    { name: 'independent model uses its configured effort', settings: { profileId: 'profile:default', reasoningEffort: 'high' }, expected: ['profile:default', 'high'] },
    { name: 'explicit model does not inherit another model effort', action: 'spawn', settings: { profileId: 'profile:default', reasoningEffort: 'high' },
      operation: { profileId: 'profile:override' }, expected: ['profile:override', null] },
    { name: 'explicit model and effort reach the child together', action: 'spawn', operation: { profileId: 'profile:override', reasoningEffort: 'max' }, expected: ['profile:override', 'max'] },
    { name: 'effort alone overrides the default', settings: { reasoningEffort: 'high' }, operation: { reasoningEffort: 'low' }, expected: ['profile:owner-bound', 'low'] },
    { name: 'missing owner Run rejects instead of using GUI selection', member: true, missingOwnerRun: true },
  ];
  for (const item of cases) await t.test(item.name, async () => {
    const ownerId = 'session:model-owner', memberId = 'session:model-member';
    const callerId = item.member ? memberId : ownerId;
    const ownerRuntime = runtimeSnapshot('run:owner-bound', { profileId: 'profile:owner-bound', reasoningEffort: 'medium' });
    const memberRuntime = { ...runtimeSnapshot('run:member-bound', { profileId: 'profile:member-bound', reasoningEffort: 'low' }),
      agentCapabilities: ALL_AGENT_CAPS, agentToolsEnabled: true };
    const states = new Map();
    states.set(ownerId, { ...emptySessionState(ownerId),
      run: item.missingOwnerRun ? undefined : { runId: 'run:owner-bound', status: 'running', workspaceBindings: [],
        profileId: 'profile:owner-bound', reasoningEffort: 'medium' },
      runRuntimeSnapshots: item.missingOwnerRun ? {} : { 'run:owner-bound': ownerRuntime },
      modelSettings: { profileId: 'profile:gui-next', reasoningEffortOverride: 'xhigh' },
      agentChildren: item.member ? [{ agentSessionId: memberId, displayName: 'Member', capabilities: ALL_AGENT_CAPS, closed: false }] : [] });
    if (item.member) states.set(memberId, { ...emptySessionState(memberId),
      agentContext: { capabilities: ALL_AGENT_CAPS, ownerSessionId: ownerId, parentSessionId: ownerId,
        parentRunId: 'run:owner-bound', parentCallId: 'call:member' },
      runRuntimeSnapshots: { 'run:member-bound': memberRuntime },
      run: { runId: 'run:member-bound', status: 'running', workspaceBindings: [], profileId: 'profile:member-bound', reasoningEffort: 'low' } });
    for (const state of states.values()) for (const runtime of Object.values(state.runRuntimeSnapshots)) {
      runtime.subagentSettings = { ...AGENT_SETTINGS, allowFullConfiguration: Boolean(item.operation), ...item.settings };
    }
    const actors = new Map([...states.keys()].map(sessionId => [sessionId, { sessionId,
      async agentCapabilities(runId) { return states.get(sessionId).runRuntimeSnapshots[runId].agentCapabilities; },
      async snapshot() { return projectSession(states.get(sessionId)); },
      async recordAgentEvents(events) {
        for (const event of events) {
          const state = states.get(sessionId);
          states.set(sessionId, reduceSession(state, { ...event, schemaVersion: 'achbit.session-event.v5',
            sequence: state.revision + 1, eventId: `event:${sessionId}:${state.revision + 1}`, occurredAt: '2026-10-12T00:00:00.000Z' }));
        }
      } }]));
    const created = [], submitted = [];
    const manager = new TestAgentManager({
      async models() { return ['profile:owner-bound', 'profile:default', 'profile:override'].map(profileId => ({
        profileId, name: profileId, model: `model:${profileId}`, parameters: { adapterId: 'openai', kind: 'responses', providerFlavor: null, contextWindowTokens: 100000, maxOutputTokens: 4096, imageInput: false, temperature: null, hostedWebSearch: null }, reasoningEfforts: ['low', 'medium', 'high', 'xhigh', 'max'],
      })); },
      async createSession(input) {
        created.push(structuredClone(input));
        let run;
        actors.set(input.sessionId, { sessionId: input.sessionId,
          async agentCapabilities() { return input.agentContext.capabilities; },
          async snapshot() { return { sessionId: input.sessionId, agentContext: input.agentContext, run }; },
          async submit(command) {
            if (command.type === 'message.submit') {
              submitted.push(structuredClone(command));
              run = { runId: 'run:new-child', status: 'completed' };
            }
            return { status: 'accepted' };
          },
          async waitForRunResult() { return { outcome: 'completed', content: 'Task evidence.', finalMessageId: 'message:child-final' }; } });
      },
    }, async id => { assert.ok(actors.has(id), `Unknown actor ${id}`); return actors.get(id); });
    try {
      const runId = states.get(callerId).run.runId;
      const operation = { action: item.action ?? 'spawn', task: 'Inspect the evidence.', name: 'Researcher', delivery: 'async', ...item.operation };
      const execution = manager.execute(callerId, runId, 'call:delegate', operation, new AbortController().signal);
      if (item.missingOwnerRun) {
        await assert.rejects(execution, /agent_owner_run_model_missing/);
        assert.deepEqual(created, []);
        assert.deepEqual(submitted, []);
        assert.equal(states.get(callerId).agentTasks.length, 0);
      } else {
        await execution;
        await manager.forSession(callerId).wait(runId, new AbortController().signal);
        assert.equal(created.length, 1);
        assert.equal(submitted.length, 1);
        assert.equal(created[0].profileId, item.expected[0]);
        assert.deepEqual([submitted[0].profileId, submitted[0].reasoningEffortOverride], item.expected);
        assert.equal(states.get(callerId).agentTasks[0].result.outcome, 'completed');
      }
    } finally { await manager.dispose(); }
  });
});

test('subagent models discovery uses the Host port without starting children', async () => {
  const { HttpAgentHostPort } = await import('../dist/local-agent/httpPorts.js');
  const models = [{ profileId: 'profile:configured', name: 'Configured model', model: 'model-id',
    parameters: { adapterId: 'openai', kind: 'responses', providerFlavor: null, contextWindowTokens: 100000, maxOutputTokens: 4096, imageInput: false, temperature: null, hostedWebSearch: null }, reasoningEfforts: ['low', 'high', 'max'], reasoningEffort: 'high' }];
  let requests = 0, memberships = 0, capabilities = ALL_AGENT_CAPS;
  const host = new HttpAgentHostPort({ apiBase: 'http://fixture', serviceToken: 'fixture', fetchImpl: async (url, init) => {
    assert.equal(new Headers(init.headers).get('x-achbit-session-service-token'), 'fixture');
    if (url === 'http://fixture/api/local-agent/collaboration') {
      memberships += 1;
      assert.deepEqual(JSON.parse(init.body), { action: 'project.context', sessionId: 'session:member', runId: 'run:models' });
      return new Response(JSON.stringify({ ok: true, data: { projectId: null, memberId: null, members: [], tasks: [] } }));
    }
    requests += 1;
    assert.equal(url, 'http://fixture/api/local-agent/agents/models');
    return new Response(JSON.stringify({ ok: true, data: models }), { status: 200 });
  } });
  host.settings = async () => ({ enabled: true, profileId: 'profile:configured', reasoningEffort: '',
    maxConcurrent: 4, maxCallsPerRun: 16, maxMembersPerSession: 4, allowMemberAnalysis: true });
  host.createSession = async () => { throw new Error('discovery_must_not_create_child'); };
  const manager = new TestAgentManager(host, async sessionId => ({
    async agentCapabilities() { return capabilities; },
    async snapshot() {
      if (sessionId === 'session:owner') return { sessionId, run: { runId: 'run:owner', status: 'running' },
        agentChildren: [{ agentSessionId: 'session:member', displayName: 'Member', capabilities, closed: false }],
        agentTasks: [{ taskId: 'agent-task:models', agentSessionId: 'session:member', capabilities, displayName: 'Member',
          text: 'Discover models.', delivery: 'async', parentRunId: 'run:owner', childRunId: 'run:models', status: 'running' }] };
      return { sessionId, subagentSettings: { ...AGENT_SETTINGS, profileId: 'profile:configured' }, agentContext: { capabilities, ownerSessionId: 'session:owner',
        parentSessionId: 'session:owner', parentRunId: 'run:owner', parentCallId: 'call:member' },
        run: { runId: 'run:models', status: 'running' } };
    },
  }));
  try {
    const discovered = await manager.execute('session:member', 'run:models', 'call:models',
      { action: 'models' }, new AbortController().signal);
    assert.deepEqual(discovered.models, models.map(model => ({ ...model,
      parameters: { ...model.parameters, fileInputMediaTypes: [] },
    })));
    assert.deepEqual(discovered.operations.map(operation => operation.action).sort(),
      ['cancel', 'compact', 'models', 'send', 'spawn', 'wait']);
    const spawnProperties = discovered.operations.find(operation => operation.action === 'spawn').inputSchema.properties;
    assert.deepEqual(spawnProperties.profileId.enum, ['profile:configured']);
    assert.deepEqual(spawnProperties.preset.enum, ['analysis', 'collaboration']);
    for (const field of ['permissions', 'permissionPolicy', 'runner', 'workspaceSandbox', 'loop', 'context', 'capabilities']) {
      assert.equal(spawnProperties[field], undefined, field);
    }
    assert.equal(discovered.parentAgentId, 'session:owner');
    assert.deepEqual(discovered.agents, []);
    assert.equal(discovered.fullConfiguration, false);
    assert.equal(discovered.configuration, undefined);
    assert.equal(requests, 1);
    capabilities = NO_AGENT_CAPS;
    await assert.rejects(manager.execute('session:analysis', 'run:models', 'call:models-analysis',
      { action: 'models' }, new AbortController().signal), /agent_capability_unavailable/);
    assert.equal(requests, 1);
    assert.equal(memberships, 0, 'ordinary subagent discovery has no dependency on project membership');
  } finally { await manager.dispose(); }
});

test('an idle member preparation failure cannot reuse its previous successful run', async (t) => {
  const sessionId = 'session:member-reuse', runId = 'run:parent-current', childId = 'session:existing-member';
  const runtime = runtimeSnapshot(runId);
  let state = { ...emptySessionState(sessionId),
    subagentSettings: { ...AGENT_SETTINGS, profileId: 'profile:member' },
    run: { runId, status: 'running', workspaceBindings: [], profileId: runtime.provider.profileId },
    runRuntimeSnapshots: { [runId]: runtime },
    agentChildren: [{ agentSessionId: childId, displayName: 'Researcher', capabilities: ALL_AGENT_CAPS, closed: false }],
    agentTasks: [{ taskId: 'agent-task:original', agentSessionId: childId, displayName: 'Researcher', capabilities: ALL_AGENT_CAPS,
      text: 'Original task.', delivery: 'async', parentRunId: 'run:parent-previous', childRunId: 'run:previous-success',
      status: 'completed', result: { outcome: 'completed', content: 'Original evidence.', finalMessageId: 'message:original' } }] };
  const facts = [], resultReads = [];
  const parent = { sessionId,
    async agentCapabilities() { return runtime.agentCapabilities; },
    async snapshot() { return projectSession(state); },
    async recordAgentEvents(events) {
      for (const event of events) {
        facts.push(structuredClone(event));
        state = reduceSession(state, { ...event, schemaVersion: 'achbit.session-event.v5',
          sequence: state.revision + 1, eventId: `event:${state.revision + 1}`, occurredAt: '2026-10-11T00:00:00.000Z' });
      }
    } };
  const prepareError = { code: 'model_prepare_failed', message: 'The selected member model cannot be prepared.' };
  let submissions = 0, childRunId = 'run:previous-success';
  const child = { sessionId: childId,
    async agentCapabilities() { return ALL_AGENT_CAPS; },
    async snapshot() { return { sessionId: childId, agentContext: { capabilities: ALL_AGENT_CAPS, ownerSessionId: sessionId, parentSessionId: sessionId, parentRunId: runId, parentCallId: 'call:create' }, run: { runId: childRunId, status: 'completed' } }; },
    async submit(command) {
      if (command.type === 'session.permissions.set') return { status: 'accepted' };
      assert.equal(command.type, 'message.submit');
      if (++submissions === 1) return { status: 'rejected', error: prepareError };
      childRunId = 'run:new-success';
      return { status: 'accepted' };
    },
    async waitForRunResult(requestedRunId) {
      resultReads.push(requestedRunId);
      return { outcome: 'completed', content: requestedRunId === 'run:previous-success' ? 'Stale prior evidence.' : 'New task evidence.',
        finalMessageId: `message:${requestedRunId}` };
    } };
  const manager = new TestAgentManager({
    async createSession() { throw new Error('existing_member_must_be_reused'); },
  }, async id => { assert.ok(id === sessionId || id === childId); return id === sessionId ? parent : child; });
  t.after(() => manager.dispose());
  const signal = new AbortController().signal;
  const first = await manager.execute(sessionId, runId, 'call:prepare-failure', { action: 'assign', agentId: childId, task: 'First follow-up.' }, signal);
  const failed = state.agentTasks.find(task => task.taskId === first.taskId);
  assert.equal(failed.status, 'failed');
  assert.deepEqual(failed.result, { outcome: 'failed', error: prepareError });
  assert.equal(failed.childRunId, undefined);
  assert.deepEqual(resultReads, [], 'a rejected prepare must not read the previous run result');
  assert.equal(state.agentChildren[0].closed, false);
  assert.equal(facts.some(event => event.type === 'agent.closed'), false);

  const second = await manager.execute(sessionId, runId, 'call:prepare-success', { action: 'assign', agentId: childId, task: 'Next follow-up.' }, signal);
  await manager.forSession(sessionId).wait(runId, signal);
  const completed = state.agentTasks.find(task => task.taskId === second.taskId);
  assert.equal(completed.status, 'completed');
  assert.equal(completed.childRunId, 'run:new-success');
  assert.equal(completed.result.content, 'New task evidence.');
  assert.deepEqual(resultReads, ['run:new-success']);
  assert.equal(state.agentChildren[0].closed, false);
  assert.equal(JSON.stringify(state.agentTasks).includes('Stale prior evidence.'), false);
});

test('unified agents preserve nested ownership, custom capabilities, continuation and cancellation', async (t) => {
  const ownerId = 'session:unified-owner';
  const states = new Map(), actors = new Map(), facts = [], submissions = [], results = new Map();
  let sequence = 0;
  const mixedCaps = { messaging: false, continuation: true, delegation: false };
  const globalSettings = { ...AGENT_SETTINGS, allowFullConfiguration: true, presets: JSON.stringify([
    { id: 'nested-reader', name: 'Nested reader', capabilities: mixedCaps, profileId: 'profile:selected-child', reasoningEffort: 'max' },
  ]) };
  const initialize = (sessionId, agentContext) => {
    states.set(sessionId, { ...emptySessionState(sessionId), ...(agentContext ? { agentContext } : {}) });
    const actor = { sessionId,
      async agentCapabilities(runId) { return states.get(sessionId).runRuntimeSnapshots[runId].agentCapabilities; },
      async snapshot() { return projectSession(states.get(sessionId)); },
      async recordAgentEvents(events) {
        for (const event of events) {
          facts.push(structuredClone(event));
          const state = states.get(sessionId);
          states.set(sessionId, reduceSession(state, { ...event, schemaVersion: 'achbit.session-event.v5',
            sequence: state.revision + 1, eventId: `event:${++sequence}`, occurredAt: '2026-10-12T00:00:00.000Z' }));
        }
      },
      async submit(command) {
        if (command.type === 'message.submit') {
          submissions.push(structuredClone(command));
          const settings = states.get(sessionId).modelSettings;
          startRun(sessionId, command.profileId ?? settings?.profileId,
            command.reasoningEffortOverride !== undefined ? command.reasoningEffortOverride : settings?.reasoningEffortOverride);
        }
        if (command.type === 'run.cancel') finish(sessionId, { outcome: 'cancelled' });
        return { status: 'accepted' };
      },
      async waitForRunResult(runId) { return results.get(runId).promise; },
    };
    actors.set(sessionId, actor);
    return actor;
  };
  const startRun = (sessionId, profileId = 'profile:owner', reasoningEffortOverride = null) => {
    const state = states.get(sessionId), runId = `run:unified:${++sequence}`;
    const runtime = runtimeSnapshot(runId, { profileId, reasoningEffort: reasoningEffortOverride,
      subagentSettings: globalSettings, agentCapabilities: state.agentContext?.capabilities ?? ALL_AGENT_CAPS });
    states.set(sessionId, { ...state, run: { runId, status: 'running', workspaceBindings: [], profileId },
      modelSettings: { profileId, reasoningEffortOverride },
      runRuntimeSnapshots: { ...state.runRuntimeSnapshots, [runId]: runtime } });
    let resolve;
    results.set(runId, { promise: new Promise(done => { resolve = done; }), resolve });
    return runId;
  };
  const finish = (sessionId, result = { outcome: 'completed', content: 'Task evidence.', finalMessageId: `message:${++sequence}` }) => {
    const state = states.get(sessionId);
    states.set(sessionId, { ...state, run: { ...state.run, status: result.outcome } });
    results.get(state.run.runId).resolve(result);
  };
  initialize(ownerId);
  let ownerRunId = startRun(ownerId);
  const manager = new TestAgentManager({
    async models() { return ['profile:owner', 'profile:selected-child', 'profile:new-global-default'].map(profileId => ({
      profileId, name: profileId, model: `model:${profileId}`, parameters: { adapterId: 'openai', kind: 'responses', providerFlavor: null, contextWindowTokens: 100000, maxOutputTokens: 4096, imageInput: false, temperature: null, hostedWebSearch: null }, reasoningEfforts: ['low', 'medium', 'high', 'xhigh', 'max'],
    })); },
    async createSession(input) { return await initialize(input.sessionId, input.agentContext).snapshot(); },
  }, async id => { assert.ok(actors.has(id), `Unknown actor ${id}`); return actors.get(id); });
  t.after(() => manager.dispose());
  const signal = new AbortController().signal;
  const execute = (sessionId, operation) => manager.execute(sessionId, states.get(sessionId).run.runId,
    `call:${++sequence}`, operation, signal);
  const spawn = (sessionId, extra = {}) => execute(sessionId,
    { action: 'spawn', name: 'Researcher', task: 'Inspect the evidence.', delivery: 'async', ...extra });
  const first = await spawn(ownerId, { preset: 'collaboration', capabilities: { delegation: true } });
  const firstId = first.agentId;
  const firstRunId = states.get(firstId).run.runId;
  assert.deepEqual(states.get(firstId).agentContext.capabilities, ALL_AGENT_CAPS);
  const nested = await spawn(firstId, { preset: 'nested-reader' });
  const nestedId = nested.agentId;
  const lineage = structuredClone(states.get(nestedId).agentContext);
  assert.equal(lineage.ownerSessionId, ownerId);
  assert.equal(lineage.parentSessionId, firstId);
  assert.deepEqual(lineage.capabilities, mixedCaps);
  await assert.rejects(spawn(nestedId), /agent_capability_unavailable/);
  assert.deepEqual(await execute(firstId, { action: 'send', agentId: nestedId, text: 'Live message.' }),
    { agentId: nestedId, delivered: true });
  const oneShot = await spawn(firstId);
  assert.deepEqual(states.get(oneShot.agentId).agentContext.capabilities, { messaging: 'parent', continuation: true, delegation: false });
  finish(nestedId);
  finish(oneShot.agentId);
  await manager.forSession(firstId).wait(firstRunId, signal);
  assert.equal(states.get(firstId).agentChildren.find(child => child.agentSessionId === oneShot.agentId).closed, false);
  assert.equal(states.get(firstId).agentChildren.find(child => child.agentSessionId === nestedId).closed, false);
  finish(firstId);
  await manager.forSession(ownerId).wait(ownerRunId, signal);

  globalSettings.profileId = 'profile:new-global-default';
  globalSettings.enabled = false;
  finish(ownerId); ownerRunId = startRun(ownerId);
  await assert.rejects(execute(ownerId, { action: 'assign', agentId: nestedId, task: 'Disabled assignment.' }), /agent_disabled/);
  globalSettings.enabled = true;
  finish(ownerId); ownerRunId = startRun(ownerId);
  const continued = await execute(ownerId, { action: 'assign', agentId: nestedId, task: 'Continue the shared task.' });
  assert.equal(submissions.at(-1).profileId, undefined);
  assert.equal(submissions.at(-1).reasoningEffortOverride, undefined);
  assert.deepEqual(states.get(nestedId).modelSettings, { profileId: 'profile:selected-child', reasoningEffortOverride: 'max' });
  assert.deepEqual(states.get(nestedId).agentContext, lineage);
  assert.deepEqual(states.get(ownerId).agentChildren.map(child => child.agentSessionId), [firstId]);
  assert.equal(states.get(firstId).agentChildren.filter(child => child.agentSessionId === nestedId).length, 1);
  assert.equal(facts.find(event => event.type === 'agent.task.created' && event.payload.taskId === continued.taskId).payload.createsAgent, false);
  await execute(ownerId, { action: 'cancel', taskId: continued.taskId });
  assert.equal(states.get(ownerId).agentTasks.find(task => task.taskId === continued.taskId).result.outcome, 'cancelled');
  assert.equal(states.get(firstId).agentChildren.find(child => child.agentSessionId === nestedId).closed, false);
  await execute(ownerId, { action: 'close', agentId: firstId });
  assert.equal(states.get(ownerId).agentChildren[0].closed, true);
  assert.equal(states.get(firstId).agentChildren.find(child => child.agentSessionId === oneShot.agentId).closed, true);
  assert.equal(states.get(firstId).agentChildren.find(child => child.agentSessionId === nestedId).closed, true);
  assert.equal(facts.some(event => event.type === 'agent.closed' && event.sessionId === ownerId && event.payload.agentSessionId === nestedId), false);
  globalSettings.allowMemberAnalysis = false;
  finish(ownerId); ownerRunId = startRun(ownerId);
  await assert.rejects(spawn(ownerId, { capabilities: { delegation: true } }), /agent_capability_not_grantable/);
  const limited = await spawn(ownerId, { preset: 'collaboration' });
  assert.deepEqual(states.get(limited.agentId).agentContext.capabilities, { ...ALL_AGENT_CAPS, delegation: false });
  finish(limited.agentId);
  await manager.forSession(ownerId).wait(ownerRunId, signal);
  globalSettings.allowMemberAnalysis = true;
  finish(ownerId); ownerRunId = startRun(ownerId);
  const restricted = await spawn(ownerId, { capabilities: { messaging: false, continuation: true, delegation: true } });
  await assert.rejects(execute(restricted.agentId, { action: 'send', agentId: limited.agentId, text: 'Peer message is unavailable.' }), /agent_messaging_disabled/);
  await assert.rejects(spawn(restricted.agentId, { capabilities: { messaging: true } }), /agent_coordinator_configuration_required/);
  const permitted = await spawn(restricted.agentId);
  assert.equal(states.get(permitted.agentId).agentContext.capabilities.messaging, false);
  finish(permitted.agentId);
  await manager.forSession(restricted.agentId).wait(states.get(restricted.agentId).run.runId, signal);
  finish(restricted.agentId);
  await manager.forSession(ownerId).wait(ownerRunId, signal);
});
