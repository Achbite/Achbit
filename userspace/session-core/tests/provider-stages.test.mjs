import assert from 'node:assert/strict';
import test from 'node:test';
import { runtimeSnapshot, workspaceBinding } from './local-agent-fixtures.mjs';
import { buildAgentProviderRequest } from '../dist/local-agent/contextComposer.js';
import { prepareContextCompaction } from '../dist/local-agent/compaction.js';
import { createSessionCapabilities, stageForRequest } from '../dist/local-agent/sessionCapabilities.js';
import { emptySessionState } from '../dist/local-agent/reducer.js';
import { loopSnapshot } from '../dist/local-agent/loop.js';
import { admitSessionEvents } from '../dist/local-agent/admission.js';

const tool = (name, effect) => ({ name, toolBindingRef: `binding:${name}`, description: name,
  origin: 'coreBuiltin', availability: 'callable', possibleEffects: [effect],
  inputSchema: { type: 'object', properties: {}, required: [] } });

for (const owner of ['providerHosted', 'kernelAdapter', 'unavailable']) {
  for (const stage of ['ordinary', 'collaboration', 'handoff', 'plan', 'confirmed-plan']) {
    test(`Provider stage ${stage} only narrows ${owner}, including compaction`, async () => {
      const sessionId = 'session:stage', runId = 'run:stage';
      const webSearch = owner === 'providerHosted' ? { owner, providerToolType: 'web_search' }
        : owner === 'kernelAdapter' ? { owner, toolName: 'web.search' } : { owner };
      const runtime = runtimeSnapshot(runId, { apiSurface: 'responses',
        hostedWebSearch: owner === 'providerHosted' ? 'web_search' : 'none', webSearch,
        tools: [tool('session.read', 'localRead'), tool('fs.read', 'workspaceRead'), tool('bash', 'process'), tool('web.fetch', 'network'),
          ...(owner === 'kernelAdapter' ? [tool('web.search', 'network')] : [])] });
      runtime.instructions.push({ id:'achbit.conversation-format', text:'Conversation layout fixture.' });
      const state = emptySessionState(sessionId);
      if (stage === 'collaboration') runtime.collaborationRole = 'planner';
      if (stage.includes('plan')) runtime.planMode = 'manual';
      if (stage === 'confirmed-plan') state.activePlanRef = { planId: 'plan:stage', runId, revision: 1 };
      const contextStart = { historyThroughSequence: 1, previousProfileId: 'profile:previous' };
      if (stage === 'handoff') state.contextHandoff = { ...contextStart, runId, status: 'reading' };
      const events = [
        { type: 'session.created', sessionId, sequence: 1,
          payload: { displayTitle: 'Stage fixture', workspaceBindings: [workspaceBinding] } },
        { type: 'message.committed', sessionId, sequence: 2,
          payload: { messageId: 'message:stage', role: 'user', content: 'Read session:reference and continue.' } },
        { type: 'run.started', sessionId, runId, sequence: 3,
          payload: { inputMessageId: 'message:stage', workspaceBindings: [workspaceBinding], runtimeSnapshot: runtime,
            ...(stage === 'handoff' ? { contextStart } : {}) } },
      ];
      const frozen = structuredClone(runtime);
      const toolStage = stageForRequest(createSessionCapabilities(), runtime, state);
      const input = { sessionId, runId, runtime, events, workspaceBindings: [workspaceBinding], toolStage };
      const agent = await buildAgentProviderRequest({ ...input, providerRequestId: 'request:agent', responseConstraint: 'normal' });
      const requestEvent = { type: 'context.compaction.requested', sessionId, runId, sequence: 4,
        payload: { compactionId: 'compaction:stage', providerRequestId: 'request:summary',
          trigger: 'pressure', coveredThroughSequence: 3 } };
      const compaction = prepareContextCompaction({ ...input, requestEvent });
      const narrowed = stage === 'handoff' || stage === 'plan';
      const layout = response => response.request.messages.filter(item => item.content === 'Conversation layout fixture.');
      assert.equal(layout(agent).length, narrowed ? 0 : 1);
      assert.equal(layout(compaction).length, 0);
      for (const { request, receipt } of [agent, compaction]) {
        assert.deepEqual(request.hostedTools, owner === 'providerHosted' && !narrowed
          ? [{ type: 'webSearch', providerToolType: 'web_search' }] : []);
        assert.equal(request.tools.some(item => item.name === 'bash'), !narrowed);
        assert.equal(request.tools.some(item => item.name === 'web_fetch'), !narrowed);
        assert.equal(request.tools.some(item => item.name === 'web_search'), owner === 'kernelAdapter' && !narrowed);
        assert.equal(receipt.tools.some(item => item.origin === 'providerHosted'), owner === 'providerHosted' && !narrowed);
        if (stage === 'handoff') assert.deepEqual(request.tools.map(item => item.name), ['session_read']);
      }
      const admit = (receipt, facts = events) => admitSessionEvents(loopSnapshot(sessionId, facts),
        [{ type: 'context.composed', sessionId, runId, payload: receipt }]);
      assert.doesNotThrow(() => admit(agent.receipt), 'production journal admission must accept the projected stage');
      if (stage === 'handoff') {
        assert.throws(() => admit(compaction.receipt, [...events, requestEvent]), /model_handoff_read_required/,
          'unread history cannot be compacted even when a request can be composed');
      } else assert.doesNotThrow(() => admit(compaction.receipt, [...events, requestEvent]));
      if (stage !== 'handoff') {
        const expanded = structuredClone(agent.receipt);
        const hostedTool = { itemId: 'web.search', label: 'web_search', canonicalName: 'web.search',
          wireName: 'web_search', origin: 'providerHosted', availability: 'callable' };
        expanded.tools.push(hostedTool, hostedTool);
        assert.throws(() => admit(expanded), /context_composition_search_owner_mismatch/);
        if (owner !== 'providerHosted') {
          expanded.tools.pop();
          assert.throws(() => admit(expanded), /context_composition_search_owner_mismatch/);
        }
      }
      assert.equal(compaction.request.responseConstraint, 'answerOnly');
      assert.deepEqual(runtime, frozen, 'stage projection must not mutate the frozen run capability');
    });
  }
}

test('selected Skill references survive handoff message freezing without widening the stage tools', async () => {
  const sessionId = 'session:skill-handoff', runId = 'run:skill-handoff';
  const uri = 'plugin://selected-notes@skill', path = '/fixture/selected-notes/SKILL.md';
  const runtime = runtimeSnapshot(runId, { tools: [tool('session.read', 'localRead'), tool('fs.read', 'workspaceRead')] });
  runtime.selectedPlugins.plugins = [{ uri, pluginArtifactRef: 'artifact:notes', pluginInstanceRef: 'instance:notes',
    extensionGenerationRef: runtime.extensionGenerationRef, capabilityRefs: [], skillEntryPath: path }];
  async function handoff(prepared, workspaceBindings) {
    const state = emptySessionState(sessionId);
    const contextStart = { historyThroughSequence: 1, previousProfileId: 'profile:previous' };
    state.contextHandoff = { ...contextStart, runId, status: 'reading' };
    const events = [
      { type: 'session.created', sessionId, sequence: 1, payload: { displayTitle: 'Skill handoff', workspaceBindings } },
      { type: 'message.committed', sessionId, sequence: 2,
        payload: { messageId: 'message:skill-handoff', role: 'user', content: 'Continue with the selected Skill.' } },
      { type: 'run.started', sessionId, runId, sequence: 3,
        payload: { inputMessageId: 'message:skill-handoff', workspaceBindings, runtimeSnapshot: prepared, contextStart } },
    ];
    const input = { sessionId, runId, runtime: prepared, events, workspaceBindings, responseConstraint: 'normal' };
    const capabilities = createSessionCapabilities();
    const first = await buildAgentProviderRequest({ ...input, providerRequestId: 'request:skill-handoff',
      toolStage: stageForRequest(capabilities, prepared, state) });
    state.contextHandoff = { ...state.contextHandoff, status: 'ready' };
    const second = await buildAgentProviderRequest({ ...input, providerRequestId: 'request:skill-work',
      events: [...events, { type: 'context.composed', sessionId, runId, sequence: 4, payload: first.receipt }],
      toolStage: stageForRequest(capabilities, prepared, state) });
    return { input, first, second };
  }
  const frozen = structuredClone(runtime);
  const { input, first, second } = await handoff(runtime, [workspaceBinding]);
  assert.deepEqual(first.request.tools.map(item => item.name), ['session_read']);
  const user = first.request.messages.find(message => message.role === 'user');
  assert.ok(user.content.includes(JSON.stringify({ uri, path })), 'the selected reference must exist before its input message is frozen');

  assert.ok(second.request.tools.some(item => item.name === 'fs_read'));
  assert.deepEqual(second.request.messages.find(message => message.role === 'user'), user,
    'normal work retains the exact already-sent input, rather than patching its missing reference');
  assert.deepEqual(runtime, frozen, 'reference publication grants no new tool or permission');

  const withoutReader = structuredClone(runtime);
  withoutReader.tools = withoutReader.tools.filter(item => item.name !== 'fs.read');
  const unavailable = await buildAgentProviderRequest({ ...input, runtime: withoutReader, providerRequestId: 'request:no-file-reader',
    events: input.events.map(event => event.type === 'run.started'
      ? { ...event, payload: { ...event.payload, runtimeSnapshot: withoutReader } } : event) });
  assert.ok(unavailable.request.messages.every(message => !message.content.includes(path)),
    'a run with no callable file reader must not advertise mounted Skill entries');

  const shellOnly = runtimeSnapshot(runId, { tools: [tool('session.read', 'localRead'), tool('bash', 'process')] });
  shellOnly.selectedPlugins = structuredClone(runtime.selectedPlugins);
  // Empty bindings are a composer input, not a claim about a projectless Host session's working directory.
  for (const [prepared, bindings, expectedReaders] of [
    [runtime, [], []], [shellOnly, [workspaceBinding], ['bash']], [shellOnly, [], []],
  ]) {
    const { first: reading, second: ready } = await handoff(prepared, bindings);
    assert.deepEqual(reading.request.workspaceBindings, bindings);
    assert.deepEqual(reading.request.tools.map(item => item.name), ['session_read']);
    const selected = reading.request.messages.find(message => message.role === 'user');
    assert.ok(selected.content.includes(JSON.stringify({ uri, path })), 'the prepared reader qualifies the location, not a declaration');
    assert.deepEqual(ready.request.messages.find(message => message.role === 'user'), selected);
    assert.deepEqual(ready.request.workspaceBindings, bindings);
    const fileReaders = ready.request.tools.map(item => item.name).filter(name => ['fs_read', 'bash', 'powershell'].includes(name));
    assert.deepEqual(fileReaders, expectedReaders);
  }
});
