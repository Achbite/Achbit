import assert from 'node:assert/strict';
import test from 'node:test';
import { DEFAULT_USER_SETTINGS, decodeContextManagementSettings } from '../../protocol/dist/index.js';
import { SessionActor, SessionService } from '../dist/index.js';
import { SessionConfigurationRegistry } from '../dist/local-agent/sessionConfiguration.js';
import { conversationFormat } from '../dist/local-agent/productInstructions.js';
import { buildConversationProviderRequest } from '../dist/local-agent/contextComposer.js';
import { prepareContextCompaction } from '../dist/local-agent/compaction.js';
import { agentOperationDefinitions, decodeSessionControlCall } from '../dist/local-agent/sessionControls.js';
import { ownOverview } from '../dist/local-agent/transcriptOverview.js';
import { readConversation } from '../dist/local-agent/conversationRead.js';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import { actorWith, createSession, emptyKernel, fakeRunPreparation, completedExecutionReply,
  messageCommand, providerEvent, readEvents, runtimeSnapshot, waitForAbort, waitForProjection, waitUntil, workspaceBinding } from './local-agent-fixtures.mjs';

const answer = (request, text) => providerEvent(request.requestId, 'text.delta', { text });
const done = request => providerEvent(request.requestId, 'completed', {});
const call = (request, input) => providerEvent(request.requestId, 'tool.call', { callId: `native:${request.requestId}`, name: 'agent', input });
const terminal = projection => ['completed', 'failed', 'indeterminate', 'cancelled'].includes(projection.run?.status);
const oldText = 'Historical inspection details. '.repeat(3000);
const readTool = { toolBindingRef: 'binding:context-read', name: 'fs.read', description: 'Read a file.',
  inputSchema: { type: 'object', required: ['path'], properties: { path: { type: 'string' } } },
  possibleEffects: ['workspaceRead'], origin: 'coreBuiltin', availability: 'callable' };

async function completed(actor) {
  const projection = await waitForProjection(actor, terminal);
  assert.equal(projection.run.status, 'completed', JSON.stringify(projection.terminalError));
  return projection;
}

test('context settings default off at 500k; optional child overrides preserve unspecified inherited rules', async t => {
  assert.equal(DEFAULT_USER_SETTINGS['agent.contextManagement.enabled'], false);
  assert.equal(DEFAULT_USER_SETTINGS['agent.contextManagement.thresholdTokens'], 500_000);
  assert.deepEqual(decodeContextManagementSettings({ enabled: false, thresholdTokens: 500_000 }), { enabled: false, thresholdTokens: 500_000 });
  assert.throws(() => decodeContextManagementSettings({ enabled: true, thresholdTokens: 0 }), /context_management_settings_invalid/);
  assert.throws(() => decodeContextManagementSettings({ enabled: true, thresholdTokens: 1.5 }), /context_management_settings_invalid/);
  const registry = new SessionConfigurationRegistry();
  const base = registry.resolve(undefined, { context: { id: 'journal', parameters: { maxTokens: 200_000 } },
    compaction: { id: 'summary', parameters: { enabled: true, thresholdTokens: 100_000, pressureRatio: 0.9 } } }, true);
  const configured = registry.resolve(base, { compaction: { id: 'summary', parameters: { thresholdTokens: 80_000 } } }, true);
  assert.deepEqual(configured.compaction.parameters, { enabled: true, thresholdTokens: 80_000, pressureRatio: 0.9 });
  assert.equal(configured.context.parameters.maxTokens, 200_000);
  const ports = await registry.create(configured);
  t.after(() => ports.dispose());
  const runtime = (await fakeRunPreparation({ contextWindowTokens: 128_000 }).port.prepare({ runId: 'run:budget' })).runtimeSnapshot;
  assert.equal(ports.context.windowTokens(runtime), 128_000, 'model capacity bounds inherited budgets');
  assert.deepEqual(ports.compaction.settings(runtime), { enabled: true, thresholdTokens: 80_000 });
  const operations = agentOperationDefinitions({ messaging: true, continuation: true, delegation: true }, { fullConfiguration: true });
  const spawn = operations.find(item => item.action === 'spawn');
  assert.deepEqual(spawn.inputSchema.required, ['action', 'task', 'name', 'delivery']);
  assert.match(spawn.description, /inherit from the parent/);
  assert.match(spawn.description, /model-services.md in productDocsPath/);
  assert.equal(decodeSessionControlCall('call:compact', 'agent', { action: 'compact', agentId: 'session:child' }).operation.focus, undefined);
});

test('a new run and journal replay keep sub-500k calibration without issuing a summary request', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:calibrated-next-run', requests = [];
  await createSession(journal, sessionId);
  const preparation = fakeRunPreparation({ contextWindowTokens: 1_050_000, maxOutputTokens: 128_000,
    contextManagement: { enabled: true, thresholdTokens: 500_000 } });
  const port = { ...preparation.port, async prepare(input) {
    const prepared = await preparation.port.prepare(input);
    prepared.runtimeSnapshot.provider.providerRuntimeRef = `provider-runtime:${input.runId}`;
    prepared.runtimeSnapshot.provider.inputTokenCalibrationKey = 'input-token-calibration:same-model';
    return prepared;
  } };
  const provider = { async *stream(request) {
    requests.push(request);
    assert.equal(request.purpose, 'agent', 'neither run is allowed to request a summary');
    yield answer(request, 'Fixture answer.');
    yield providerEvent(request.requestId, 'completed', { usage: {
      inputTokens: 286_771, outputTokens: 10, contextWindowTokens: 1_050_000,
      cacheReadInputTokens: 280_000, cacheMissInputTokens: 6_771,
    } });
  } };
  let actor = actorWith(journal, sessionId, provider, emptyKernel(), port, 'calibrated-first');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:calibrated-first', oldText.repeat(18)));
  const first = await completed(actor);
  const firstShape = first.contextCompositions.find(item => item.providerRequestId === first.contextUsage.providerRequestId)
    .partitions.reduce((sum, item) => sum + item.requestShapeUnits, 0);
  assert.ok(Math.ceil(firstShape / 3) > 500_000, 'fixture must reproduce the conservative estimate above the threshold');
  await actor.dispose();
  actor = actorWith(journal, sessionId, provider, emptyKernel(), port, 'calibrated-restored');
  await actor.submit(messageCommand(sessionId, 'command:calibrated-next', 'Continue the next fixture task.'));
  await completed(actor);
  const events = await readEvents(journal, sessionId);
  const runs = events.filter(event => event.type === 'run.started');
  assert.equal(runs.length, 2);
  assert.notEqual(runs[0].payload.runtimeSnapshot.provider.providerRuntimeRef, runs[1].payload.runtimeSnapshot.provider.providerRuntimeRef);
  assert.equal(runs[0].payload.runtimeSnapshot.provider.inputTokenCalibrationKey, runs[1].payload.runtimeSnapshot.provider.inputTokenCalibrationKey);
  assert.equal(events.filter(event => event.type === 'context.compaction.requested').length, 0);
  assert.deepEqual(requests.map(request => request.purpose), ['agent', 'agent']);
});

test('unmeasured turns retain compatible input calibration through cancellation and replay until a pressure checkpoint', async t => {
  const sessionId = 'session:resume-budget', journal = new InMemoryCommandJournal();
  await createSession(journal, sessionId);
  const contextWindowTokens = 872_000;
  const preparation = fakeRunPreparation({ apiSurface: 'responses', contextWindowTokens, maxOutputTokens: 128_000,
    contextManagement: { enabled: false, thresholdTokens: 500_000 } });
  const port = { ...preparation.port, async prepare(input) {
    const prepared = await preparation.port.prepare(input);
    Object.assign(prepared.runtimeSnapshot.provider, {
      providerRuntimeRef: 'provider-runtime:' + input.runId, contextTargetTokens: 512_000,
      minimumOutputTokens: 128_000, inputTokenCalibrationKey: 'input-token-calibration:same-model',
    });
    return prepared;
  } };
  const requests = [];
  let pending;
  const provider = { async *stream(request, signal) {
    requests.push(request);
    if (request.purpose === 'contextCompaction') {
      yield answer(request, 'Summary of the prior work.');
      yield done(request);
      return;
    }
    const input = request.messages.at(-1).content;
    if (input === 'Pause here.') {
      pending = request.runId;
      await waitForAbort(signal);
      throw signal.reason;
    }
    if (input === 'Fail here.') {
      yield providerEvent(request.requestId, 'failed', { code: 'provider_http_failed', message: 'Fixture failure.' });
      return;
    }
    yield answer(request, 'Original answer.');
    const inputTokens = requests.length === 1 ? 386_976 : input === 'Cross the threshold.' ? 499_924 : undefined;
    yield providerEvent(request.requestId, 'completed', inputTokens ? { usage: {
      inputTokens, outputTokens: 76, contextWindowTokens, cacheReadInputTokens: 380_000, cacheMissInputTokens: inputTokens - 380_000,
    } } : {});
  } };
  const open = prefix => actorWith(journal, sessionId, provider, emptyKernel(), port, prefix);
  let actor = open('first');
  t.after(() => actor.dispose());
  const send = (id, text) => actor.submit(messageCommand(sessionId, 'command:' + id, text));
  await send('start', oldText.repeat(18));
  const first = await completed(actor);
  const shape = first.contextCompositions[0].partitions.reduce((sum, p) => sum + p.requestShapeUnits, 0);
  assert.ok(Math.ceil(shape / 3) > 500_000);
  await send('pause', 'Pause here.');
  await waitUntil(() => pending, 'agent waiting for cancellation');
  await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'run.cancel', sessionId,
    commandId: 'command:cancel', runId: pending });
  const cancelled = await waitForProjection(actor, p => p.run?.status === 'cancelled');
  assert.equal(cancelled.contextUsage, null);
  assert.equal(cancelled.totalTokenUsage.inputTokens, 386_976);
  await actor.dispose();
  actor = open('restored');
  await send('fail', 'Fail here.');
  const failed = await waitForProjection(actor, p => p.run?.status === 'failed');
  assert.equal(failed.terminalError.code, 'provider_http_failed');
  assert.deepEqual(requests.map(r => r.purpose), ['agent', 'agent', 'agent']);
  await send('unreported', 'Continue without usage.');
  const unreported = await completed(actor);
  assert.equal(unreported.contextUsage, null);
  assert.equal(unreported.totalTokenUsage.inputTokens, 386_976);
  assert.equal(unreported.totalTokenUsage.reportedCallCount, 1);
  await send('cross', 'Cross the threshold.');
  const crossed = await completed(actor);
  assert.equal(crossed.contextUsage.inputTokens + crossed.contextUsage.outputTokens, 500_000);
  assert.deepEqual(requests.map(r => r.purpose), Array(5).fill('agent'));
  assert.ok(requests.at(-1).messages.some(m => m.content === 'Original answer.'));
  await send('resume', 'Use the summary.');
  await completed(actor);
  await send('after', 'Keep going.');
  await completed(actor);
  assert.deepEqual(requests.slice(5).map(r => r.purpose), ['contextCompaction', 'agent', 'agent']);
  assert.ok(requests[6].messages.some(m => m.content.includes('Summary of the prior work.')));
  assert.ok(requests[6].messages.some(m => m.content === 'Use the summary.'));
  assert.ok(requests.every(r => r.maxOutputTokens === 128_000));
  const events = await readEvents(journal, sessionId);
  assert.deepEqual(events.filter(e => e.type === 'context.compacted').map(e => e.payload.trigger), ['pressure']);
  assert.equal(events.filter(e => e.type === 'context.updated').length, 2);
  assert.equal(events.filter(e => e.type === 'run.started' && e.payload.contextStart).length, 0);
  assert.equal(events.filter(e => e.type === 'run.runtime.released').length, 7);
});

test('a tool burst can narrow one request without rewriting the model ceiling or discarding the prefix', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:output-headroom', requests = [];
  await createSession(journal, sessionId, [workspaceBinding]);
  const preparation = fakeRunPreparation({ contextWindowTokens: 512_000, maxOutputTokens: 384_000,
    contextManagement: { enabled: true, thresholdTokens: 500_000 }, tools: [readTool] });
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    requests.push(request);
    if (requests.length === 1) {
      for (let i = 0; i < 4; i++) yield providerEvent(request.requestId, 'tool.call', {
        callId: 'native:read-' + i, name: 'fs_read', input: { workspace: 'primary', path: 'part-' + i + '.ts' },
      });
      yield providerEvent(request.requestId, 'completed', { usage: {
        inputTokens: 109_031, outputTokens: 801, contextWindowTokens: 512_000,
        cacheReadInputTokens: 108_800, cacheMissInputTokens: 231,
      } });
      return;
    }
    yield answer(request, request.purpose === 'contextCompaction' ? 'Summary.' : 'Finished.');
    yield done(request);
  } }, emptyKernel({ async execute(request) {
    return completedExecutionReply(request, { content: 'evidence '.repeat(2_400) });
  } }), preparation.port, 'output-headroom');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:tool-burst', oldText.repeat(4)));
  await completed(actor);
  const events = await readEvents(journal, sessionId);
  assert.equal(events.filter(event => event.type === 'tool.completed').length, 4);
  assert.deepEqual(requests.map(r => r.purpose), ['agent', 'agent']);
  assert.equal(events.some(event => event.type === 'context.compaction.requested'), false);
  const shape = r => events.find(e => e.type === 'context.composed' && e.payload.providerRequestId === r.requestId).payload
    .partitions.reduce((sum, item) => sum + item.requestShapeUnits, 0);
  const estimated = Math.ceil(109_031 * shape(requests[1]) / shape(requests[0]));
  assert.ok(estimated > 128_000 && estimated < 160_000, 'fixture crosses the former pressure boundary');
  assert.ok(requests[1].maxOutputTokens > 0 && estimated + requests[1].maxOutputTokens < 512_000);
  assert.equal(events.find(e => e.type === 'run.started').payload.runtimeSnapshot.provider.maxOutputTokens, 384_000);
  assert.equal(requests[1].messages.filter(m => m.role === 'tool').length, 4);
  const original = events.find(e => e.type === 'message.committed' && e.payload.role === 'user').payload.content;
  assert.equal(original.trim(), oldText.repeat(4).trim());
  assert.ok(requests[1].messages.some(m => m.role === 'user' && m.content === original));
});

for (const [measuredInput, compact] of [[383_471, false], [489_000, true]]) {
  test(`Codex keeps the full output reserve and checks pressure after tools at ${measuredInput}`, async t => {
    const journal = new InMemoryCommandJournal(), sessionId = 'session:codex-window', requests = [];
    await createSession(journal, sessionId, [workspaceBinding]);
    const preparation = fakeRunPreparation({ apiSurface: 'responses', tools: [readTool],
      contextWindowTokens: 872_000, maxOutputTokens: 128_000,
      contextManagement: { enabled: true, thresholdTokens: 500_000 } });
    const port = { ...preparation.port, async prepare(input) {
      const prepared = await preparation.port.prepare(input);
      Object.assign(prepared.runtimeSnapshot.provider, { contextTargetTokens: 512_000, minimumOutputTokens: 128_000 });
      return prepared;
    } };
    const actor = actorWith(journal, sessionId, { async *stream(request) {
      requests.push(request);
      if (requests.length === 1) {
        yield providerEvent(request.requestId, 'tool.call', {
          callId: 'native:read', name: 'fs_read', input: { workspace: 'primary', path: 'notes.txt' },
        });
        yield providerEvent(request.requestId, 'completed', { usage: {
          inputTokens: measuredInput, outputTokens: 229, contextWindowTokens: 872_000,
        } });
        return;
      }
      yield answer(request, request.purpose === 'contextCompaction' ? 'Saved the tool result.' : 'Finished.');
      yield done(request);
    } }, emptyKernel({ async execute(request) {
      return completedExecutionReply(request, { content: 'evidence '.repeat(2_400) });
    } }), port, 'codex-window');
    t.after(() => actor.dispose());
    await actor.submit(messageCommand(sessionId, 'command:tool', oldText.repeat(3)));
    await completed(actor);
    assert.deepEqual(requests.map(r => r.purpose), compact ? ['agent', 'contextCompaction', 'agent'] : ['agent', 'agent']);
    assert.ok(requests.every(r => r.maxOutputTokens === 128_000));
    if (compact) assert.ok(requests[2].messages.some(m => m.content.includes('Saved the tool result.')));
    const events = await readEvents(journal, sessionId);
    assert.deepEqual(events.filter(e => e.type === 'context.compacted').map(e => e.payload.trigger), compact ? ['pressure'] : []);
    assert.equal(events.filter(e => e.type === 'tool.completed').length, 1);
  });
}

test('crossing a soft target finishes the answer, then compacts history before the next request', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:soft-window', requests = [];
  await createSession(journal, sessionId);
  const preparation = fakeRunPreparation({ contextWindowTokens: 1_000_000, maxOutputTokens: 384_000,
    contextManagement: { enabled: false, thresholdTokens: 500_000 } });
  const port = { ...preparation.port, async prepare(input) {
    const prepared = await preparation.port.prepare(input);
    prepared.runtimeSnapshot.provider.contextTargetTokens = 512_000;
    return prepared;
  } };
  const provider = { async *stream(request) {
    requests.push(request);
    if (requests.length === 1) {
      yield answer(request, 'Complete across the target.');
      yield providerEvent(request.requestId, 'completed', { usage: {
        inputTokens: 510_000, outputTokens: 2_001, contextWindowTokens: 1_000_000,
      } });
    } else {
      yield answer(request, request.purpose === 'contextCompaction' ? 'Saved handoff.' : 'All done.');
      yield done(request);
    }
  } };
  let actor = actorWith(journal, sessionId, provider, emptyKernel(), port, 'soft-window');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:over-target', oldText.repeat(18)));
  const first = await completed(actor);
  assert.equal(first.contextUsage.inputTokens + first.contextUsage.outputTokens, 512_001);
  assert.equal(first.contextUsage.contextWindowTokens, 1_000_000);
  assert.equal(first.contextUsage.contextTargetTokens, 512_000);
  const overview = await ownOverview(journal, sessionId, true);
  assert.deepEqual(overview.measurement.usage, first.contextUsage);
  const history = await readConversation(journal, { sessionId, view: 'context', limit: 10 });
  assert.equal(JSON.parse(history.items.at(-1).usage.content).contextTargetTokens, 512_000);
  assert.equal(requests.length, 1);
  const estimated = Math.ceil(first.contextCompositions[0].partitions.reduce((sum, p) => sum + p.requestShapeUnits, 0) / 3);
  assert.ok(estimated > 512_000);
  assert.equal(requests[0].maxOutputTokens, Math.min(384_000, 1_000_000 - estimated));
  assert.ok(requests[0].maxOutputTokens >= 2_001 && estimated + requests[0].maxOutputTokens <= 1_000_000);
  await actor.dispose();
  actor = actorWith(journal, sessionId, provider, emptyKernel(), port, 'soft-resume');
  await actor.submit(messageCommand(sessionId, 'command:after-target', 'Continue after the target.'));
  await completed(actor);
  assert.deepEqual(requests.map(r => r.purpose), ['agent', 'contextCompaction', 'agent']);
  assert.ok(requests[1].maxOutputTokens > 0 && requests[1].maxOutputTokens <= 51_200);
  assert.equal(requests[2].maxOutputTokens, 384_000);
  assert.ok(requests[2].messages.some(m => m.content.includes('Saved handoff.')));
  assert.ok(requests[2].messages.some(m => m.content === 'Continue after the target.'));
  const events = await readEvents(journal, sessionId);
  assert.deepEqual(events.filter(e => e.type === 'context.compacted').map(e => e.payload.trigger), ['pressure']);
  assert.ok(events.some(e => e.type === 'message.committed' && e.payload.content === 'Complete across the target.'));
});

test('a 1M Responses run retains the model input limit and resumes at 600K without compaction', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:large-window', requests = [];
  await createSession(journal, sessionId);
  const preparation = fakeRunPreparation({ apiSurface: 'responses', contextWindowTokens: 1_050_000,
    maxOutputTokens: 128_000, contextManagement: { enabled: false, thresholdTokens: 500_000 } });
  const port = { ...preparation.port, async prepare(input) {
    const prepared = await preparation.port.prepare(input);
    Object.assign(prepared.runtimeSnapshot.provider, { contextTargetTokens: 1_000_000, maxInputTokens: 922_000 });
    return prepared;
  } };
  const provider = { async *stream(request) {
    requests.push(request);
    yield answer(request, 'Saved response.');
    yield providerEvent(request.requestId, 'completed', { usage: {
      inputTokens: 500_000, outputTokens: 100_000, contextWindowTokens: 1_050_000,
    } });
  } };
  let actor = actorWith(journal, sessionId, provider, emptyKernel(), port, 'large-window');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:large', oldText));
  const first = await completed(actor);
  assert.equal(first.contextUsage.contextTargetTokens, 1_000_000);
  assert.equal(first.contextUsage.inputTokens + first.contextUsage.outputTokens, 600_000);
  await actor.dispose();
  actor = actorWith(journal, sessionId, provider, emptyKernel(), port, 'large-resume');
  await actor.submit(messageCommand(sessionId, 'command:resume', 'Continue.'));
  await completed(actor);
  assert.deepEqual(requests.map(r => r.purpose), ['agent', 'agent']);
  assert.ok(requests.every(r => r.maxOutputTokens === 128_000));
  assert.ok(requests[1].messages.some(m => m.content === 'Saved response.'));
  const events = await readEvents(journal, sessionId);
  assert.equal(events.find(e => e.type === 'run.started').payload.runtimeSnapshot.provider.maxInputTokens, 922_000);
});

test('a Full Responses handoff retains only an eligible, completed conversation prefix', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:handoff-prefix', requests = [];
  await createSession(journal, sessionId, [workspaceBinding]);
  const preparation = fakeRunPreparation({ apiSurface: 'responses', tools: [readTool], contextWindowTokens: 200_000,
    contextManagement: { enabled: true, thresholdTokens: 10_000 } });
  const port = { ...preparation.port, async prepare(input) {
    const prepared = await preparation.port.prepare(input);
    const runtime = prepared.runtimeSnapshot;
    runtime.provider.model = 'deepseek-flash';
    runtime.mode = 'full';
    runtime.coreToolInterface = 'shared';
    runtime.instructions.push({ id: conversationFormat.id, text: conversationFormat.text });
    return prepared;
  } };
  const provider = { async *stream(request) {
    requests.push(request);
    yield answer(request, request.purpose === 'agent' ? 'Task complete.' : 'Saved checkpoint.');
    yield done(request);
  } };
  const actor = actorWith(journal, sessionId, provider, emptyKernel(), port, 'handoff-prefix');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:first', 'First evidence. '.repeat(2500)));
  await completed(actor);
  assert.deepEqual(requests.map(r => r.purpose), ['agent', 'contextCompaction']);
  const [agent, summary] = requests;
  assert.equal(agent.messages.filter(m => m.content === conversationFormat.text).length, 1);
  assert.equal(summary.responseConstraint, 'answerOnly');
  assert.deepEqual(summary.tools, agent.tools);
  assert.equal(summary.messages.findIndex(m => m.content === conversationFormat.text),
    agent.messages.findIndex(m => m.content === conversationFormat.text));
  assert.deepEqual(summary.messages.slice(0, agent.messages.length), agent.messages);
  assert.match(summary.messages.at(-1).content, /Return only the handoff/);
  assert.match(summary.messages.at(-1).content, /do not call tools/);

  const events = await readEvents(journal, sessionId);
  const { runId, payload: { runtimeSnapshot: runtime } } = events.find(e => e.type === 'run.started');
  const requestEvent = events.find(e => e.type === 'context.compaction.requested');
  const compose = overrides => prepareContextCompaction({
    sessionId, runId, events, runtime, requestEvent, workspaceBindings: [workspaceBinding], ...overrides,
  }).request;
  assert.deepEqual(compose({}).messages, summary.messages);
  for (const overrides of [
    { canReplayPrefix: () => false },
    { runtime: { ...runtime, provider: { ...runtime.provider, continuationKey: 'different-model' } } },
    { runtime: { ...runtime, instructions: runtime.instructions.filter(i => i.id !== conversationFormat.id) } },
    { events: events.filter(e => e.type !== 'provider.turn.settled') },
    { toolStage: { tools: runtime.tools, webSearch: runtime.webSearch, intermediate: true } },
    { toolStage: { tools: runtime.tools, webSearch: { owner: 'providerHosted', providerToolType: 'web_search' } } },
  ]) {
    const concise = compose(overrides);
    assert.equal(concise.responseConstraint, 'answerOnly');
    assert.ok(!concise.messages.some(m => m.content === conversationFormat.text));
    assert.ok(concise.messages.some(m => m.content.startsWith('First evidence.')));
  }
});

test('successive Responses handoffs reuse visible checkpoints as background while preserving disjoint evidence', () => {
  const sessionId = 'session:handoff-background', events = [], requests = [];
  const workspaceBindings = [workspaceBinding];
  const background = request => request.messages.filter(m => m.content.includes('Earlier conversation summary:'));
  for (let i = 1; i <= 3; i++) {
    const runId = 'run:' + i, inputMessageId = 'input:' + i, providerRequestId = 'agent:' + i;
    const runtime = runtimeSnapshot(runId, { apiSurface: 'responses', contextWindowTokens: 200_000 });
    const record = (type, payload) => {
      const event = { type, payload, sessionId, runId, sequence: events.length + 1 };
      events.push(event);
      return event;
    };
    record('message.committed', { role: 'user', messageId: inputMessageId, content: 'New evidence ' + i + '.' });
    record('run.started', { inputMessageId, runtimeSnapshot: runtime, workspaceBindings });
    const input = { sessionId, runId, runtime, events, workspaceBindings };
    const { request: agent, receipt } = buildConversationProviderRequest({
      ...input, purpose: 'agent', responseConstraint: 'normal', providerRequestId,
    });
    record('context.composed', receipt);
    record('provider.turn.settled', { providerRequestId, purpose: 'agent', outcome: 'completed', orderedCallIds: [] });
    record('message.committed', { role: 'assistant', messageId: 'answer:' + i, providerRequestId, content: 'Done.' });
    const payload = { compactionId: 'compact:' + i, providerRequestId: 'summary:' + i,
      trigger: 'automatic', coveredThroughSequence: events.length };
    const requestEvent = record('context.compaction.requested', payload);
    const prepared = prepareContextCompaction({ ...input, requestEvent });
    const summary = prepared.request;
    requests.push(summary);
    record('context.composed', prepared.receipt);
    record('context.compacted', { ...payload, contextFormat: 'referencesThenSummary',
      segment: prepared.segment, summary: 'Delta ' + i });
    assert.equal(agent.purpose, 'agent');
    assert.equal(summary.responseConstraint, 'answerOnly');
    assert.equal(background(agent).length, i - 1);
    assert.deepEqual(background(summary), background(agent));
    assert.deepEqual(summary.messages.slice(0, agent.messages.length), agent.messages);
    assert.equal(summary.messages.filter(m => m.content.startsWith('New evidence ')).length, 1);
    assert.match(summary.messages.at(-1).content, /after the closing delimiter/);
    if (i > 1) {
      assert.match(summary.messages.at(-1).content, /background only/);
      assert.match(summary.messages.at(-1).content, /only new work/);
      assert.doesNotMatch(summary.messages.at(-1).content, /Preserve the goal, confirmed decisions/);
      assert.match(summary.messages.at(-1).content, /new value only/);
    }
  }
  const saved = events.filter(e => e.type === 'context.compacted').map(e => e.payload);
  assert.deepEqual(saved.map(p => p.summary), ['Delta 1', 'Delta 2', 'Delta 3']);
  for (const [i, checkpoint] of saved.entries()) {
    const from = checkpoint.segment.fromSequence;
    if (i) assert.equal(from, saved[i - 1].coveredThroughSequence + 1);
    const originals = events.filter(e => e.type === 'message.committed' && e.payload.role === 'user'
      && e.sequence >= from && e.sequence <= checkpoint.coveredThroughSequence);
    assert.deepEqual(originals.map(e => e.payload.messageId), [checkpoint.segment.firstMessageId]);
    assert.ok(originals[0].payload.content.startsWith('New evidence ' + (i + 1)));
  }
  const { runId, payload: { runtimeSnapshot: runtime } } = events.findLast(e => e.type === 'run.started');
  const requestEvent = events.findLast(e => e.type === 'context.compaction.requested');
  const compose = overrides => prepareContextCompaction({
    sessionId, runId, events, runtime, requestEvent, workspaceBindings: [workspaceBinding], ...overrides,
  });
  const replay = compose({});
  assert.deepEqual(replay.request.messages, requests.at(-1).messages);
  assert.ok(!replay.receipt.modelView.additions.some(c => c.contributionId.startsWith('context-checkpoint:')));
  const visible = ids => events.map(e => e.type === 'context.composed' && e.payload.purpose === 'agent' && e.runId === runId
    ? { ...e, payload: { ...e.payload, messages: e.payload.messages.filter(m =>
      !m.contributionId.startsWith('context-checkpoint:') || ids.includes(m.contributionId)) } } : e);
  const partial = compose({ events: visible(['context-checkpoint:compact:2']) });
  assert.deepEqual(background(partial.request), background(replay.request).slice(-1));
  const missingView = events.map(e => e.type === 'context.composed' && e.payload.purpose === 'agent' && e.runId === runId
    ? { ...e, payload: { ...e.payload, modelView: { ...e.payload.modelView,
      additions: e.payload.modelView.additions.filter(c => c.contributionId !== 'context-checkpoint:compact:2') } } } : e);
  for (const overrides of [
    { events: visible([]) },
    { events: visible(['context-checkpoint:compact:1']) },
    { events: missingView },
    { events: events.map(e => e.type === 'context.compacted' && e.payload.compactionId === 'compact:2'
      ? { ...e, payload: { ...e.payload, segment: undefined, contextFormat: undefined } } : e) },
    { canReplayPrefix: () => false },
    { runtime: { ...runtime, provider: { ...runtime.provider, continuationKey: 'new-model' } } },
    { toolStage: { tools: [], webSearch: runtime.webSearch, intermediate: true } },
    { requestEvent: { ...requestEvent, payload: { ...requestEvent.payload, trigger: 'userFocus',
      coveredThroughSequence: events.at(-1).sequence, focus: 'last task' } } },
  ]) {
    const fallback = compose(overrides);
    assert.equal(background(fallback.request).length, 0);
    assert.doesNotMatch(fallback.request.messages.at(-1).content, /background only/);
    if (overrides.canReplayPrefix) assert.doesNotMatch(fallback.request.messages.at(-1).content, /after the closing delimiter/);
    assert.equal(fallback.segment.fromSequence, saved[2].segment.fromSequence);
    assert.ok(fallback.request.messages.some(m => m.content.startsWith('New evidence 3.')));
    assert.ok(!fallback.request.messages.some(m => /New evidence [12]\./.test(m.content)));
  }
});

test('soft threshold never interrupts a tool trajectory; task-end compaction preserves journal and later cacheable history', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:auto-tail', requests = [];
  await createSession(journal, sessionId, [workspaceBinding]);
  let mainTurns = 0;
  const preparation = fakeRunPreparation({ contextWindowTokens: 200_000, tools: [readTool],
    contextManagement: { enabled: true, thresholdTokens: 10_000 } });
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    requests.push(request);
    if (request.purpose === 'contextCompaction') {
      assert.equal(mainTurns, 2, 'the task finishes before soft-threshold compaction');
      yield answer(request, 'Handoff: inspection completed; retain record references.');
    } else if (++mainTurns === 1) {
      yield providerEvent(request.requestId, 'tool.call', { callId: 'native:read', name: 'fs_read', input: { workspace: 'primary', path: 'module.ts' } });
    } else yield answer(request, mainTurns === 2 ? 'Inspection finished.' : 'Next task finished.');
    yield done(request);
  } }, emptyKernel({ async execute(request) { return completedExecutionReply(request, { content: 'Observed file.' }); } }), preparation.port, 'auto-tail');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:auto-tail', oldText));
  await completed(actor);
  assert.deepEqual(requests.map(item => item.purpose), ['agent', 'agent', 'contextCompaction']);
  const events = await readEvents(journal, sessionId);
  const checkpoint = events.find(event => event.type === 'context.compacted');
  assert.equal(checkpoint.payload.trigger, 'automatic');
  assert.ok(events.find(event => event.type === 'tool.completed').sequence < checkpoint.payload.coveredThroughSequence);
  assert.ok(events.find(event => event.type === 'message.committed' && event.payload.content === 'Inspection finished.').sequence <= checkpoint.payload.coveredThroughSequence);
  const history = await readConversation(journal, { sessionId, view: 'messages', limit: 50 });
  assert.ok(history.items.some(item => String(item.content).startsWith('Historical inspection details.')));
  await actor.submit(messageCommand(sessionId, 'command:auto-next', 'Inspect the next module.'));
  await completed(actor);
  assert.match(JSON.stringify(requests.at(-1).messages), /Handoff: inspection completed/);
  assert.doesNotMatch(JSON.stringify(requests.at(-1).messages), /Historical inspection details/);
  assert.equal(requests.filter(item => item.purpose === 'contextCompaction').length, 1);
});

test('disabled automatic management preserves history; enabling applies before a new run and keeps its user input intact', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:auto-entry', requests = [];
  await createSession(journal, sessionId);
  const options = { contextWindowTokens: 200_000, contextManagement: { enabled: false, thresholdTokens: 10_000 } };
  const preparation = fakeRunPreparation(options);
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    requests.push(request);
    yield answer(request, request.purpose === 'contextCompaction' ? 'Prior work summarized.' : 'Task complete.');
    yield done(request);
  } }, emptyKernel(), preparation.port, 'auto-entry');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:old', oldText));
  await completed(actor);
  assert.deepEqual(requests.map(item => item.purpose), ['agent']);
  options.contextManagement = { enabled: true, thresholdTokens: 10_000 };
  const nextText = 'New task with an exact constraint.';
  await actor.submit(messageCommand(sessionId, 'command:new', nextText));
  await completed(actor);
  assert.deepEqual(requests.map(item => item.purpose), ['agent', 'contextCompaction', 'agent']);
  assert.ok(requests[1].messages.at(-1).content.includes(nextText), 'new input is available as summary focus');
  assert.ok(requests[2].messages.some(message => message.role === 'user' && message.content === nextText));
  const events = await readEvents(journal, sessionId);
  const newInput = events.find(event => event.type === 'message.committed' && event.payload.content === nextText);
  assert.ok(events.find(event => event.type === 'context.compacted').payload.coveredThroughSequence < newInput.sequence);
});

test('explicit compaction waits until in-flight tools complete and does not need automatic management enabled', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:manual-boundary', requests = [];
  await createSession(journal, sessionId, [workspaceBinding]);
  let actor, mainTurns = 0;
  actor = actorWith(journal, sessionId, { async *stream(request) {
    requests.push(request);
    if (request.purpose === 'contextCompaction') yield answer(request, 'Tool evidence retained.');
    else if (++mainTurns === 1) yield providerEvent(request.requestId, 'tool.call', {
      callId: 'native:manual-read', name: 'fs_read', input: { workspace: 'primary', path: 'module.ts' },
    });
    else yield answer(request, 'Done.');
    yield done(request);
  } }, emptyKernel({ async execute(request) {
    const receipt = await actor.requestContextCompaction('session:parent', 'Keep file evidence.');
    assert.equal(receipt.status, 'scheduled');
    assert.equal(receipt.boundary, 'nextModelBoundary');
    assert.equal(requests.length, 1, 'scheduling never interrupts the active tool or starts another Provider');
    return completedExecutionReply(request, { content: 'File evidence.' });
  } }), fakeRunPreparation({ contextWindowTokens: 100_000, tools: [readTool] }).port, 'manual-boundary');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:manual', 'Inspect the file.'));
  await completed(actor);
  assert.deepEqual(requests.map(item => item.purpose), ['agent', 'contextCompaction', 'agent']);
  const events = await readEvents(journal, sessionId);
  assert.ok(events.find(event => event.type === 'tool.completed').sequence < events.find(event => event.type === 'context.compaction.requested').sequence);
  assert.equal(events.find(event => event.type === 'context.compacted').payload.trigger, 'agent');
});

test('child context budget is enforced independently of the larger model window and automatic soft threshold', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:small-budget';
  await createSession(journal, sessionId);
  const registry = new SessionConfigurationRegistry();
  const capabilities = await registry.create(registry.resolve(undefined, { context: { id: 'journal', parameters: { maxTokens: 8000 } } }, true));
  let calls = 0;
  const actor = new SessionActor(sessionId, journal, { capabilities, kernel: emptyKernel(),
    runPreparation: fakeRunPreparation({ contextWindowTokens: 200_000 }).port,
    provider: { async *stream() { calls++; throw new Error('over_budget_input_reached_provider'); } }, async dispose() {} });
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:budget', oldText));
  const projection = await waitForProjection(actor, terminal);
  assert.equal(projection.run.status, 'failed');
  assert.equal(projection.terminalError.code, 'context_input_budget_exceeded');
  assert.equal(calls, 0);
  assert.ok((await readEvents(journal, sessionId)).some(event => event.type === 'message.committed' && event.payload.content === oldText));
});

test('one tool loop works bare, with controls, and with controls plus summary', async t => {
  for (const mode of ['bare', 'controls', 'summary']) {
    const journal = new InMemoryCommandJournal(), sessionId = `session:assembly-${mode}`;
    await createSession(journal, sessionId, [workspaceBinding]);
    const registry = new SessionConfigurationRegistry();
    const capabilities = await registry.create(registry.resolve(undefined, {
      context: { id: 'coding' },
      controls: mode === 'bare' ? { id: 'none' } : { id: 'standard', parameters: { optionalTools: ['todo.update'] } },
      compaction: mode === 'summary' ? { id: 'summary', parameters: { enabled: true, thresholdTokens: 1 } } : { id: 'none' },
    }, true));
    const preparation = fakeRunPreparation({ contextWindowTokens: 100_000, tools: [readTool] });
    let turns = 0, executions = 0;
    const purposes = [];
    const actor = new SessionActor(sessionId, journal, { capabilities, async dispose() {},
      runPreparation: { ...preparation.port, async prepare(input) {
        const prepared = await preparation.port.prepare(input);
        prepared.runtimeSnapshot.toolSelection = { kernel: ['fs.read'], controls: mode === 'bare' ? [] : ['todo.update'], plugins: false };
        prepared.runtimeSnapshot.providerToolAliases.find(alias => alias.canonicalName === 'fs.read').wireName = 'read';
        return prepared;
      } },
      kernel: emptyKernel({ async execute(request) {
        executions++;
        assert.equal(request.toolName, 'fs.read');
        return completedExecutionReply(request, { content: 'Observed file evidence.' });
      } }),
      provider: { async *stream(request) {
        purposes.push(request.purpose);
        if (request.purpose === 'contextCompaction') yield answer(request, 'File read completed; evidence retained.');
        else {
          assert.deepEqual(request.tools.map(tool => tool.name), mode === 'bare' ? ['read'] : ['read', 'todo_update']);
          if (++turns === 1) {
            if (mode !== 'bare') yield providerEvent(request.requestId, 'tool.call', { callId: 'native:progress', name: 'todo_update',
              input: { items: [{ text: 'Read evidence', status: 'inProgress' }] } });
            yield providerEvent(request.requestId, 'tool.call', { callId: 'native:read', name: 'read', input: { path: 'module.ts' } });
          } else {
            assert.ok(request.messages.some(message => message.role === 'tool' && message.content.includes('Observed file evidence.')));
            yield answer(request, 'Read complete.');
          }
        }
        yield done(request);
      } },
    });
    t.after(() => actor.dispose());
    await actor.submit(messageCommand(sessionId, `command:assembly-${mode}`, 'Read the file and report.'));
    const projection = await completed(actor);
    assert.equal(executions, 1);
    assert.equal(turns, 2);
    assert.equal(Boolean(projection.todoList), mode !== 'bare');
    assert.deepEqual(purposes, mode === 'summary' ? ['agent', 'agent', 'contextCompaction'] : ['agent', 'agent']);
  }
});

test('minimal loop without compaction still enforces input and output budgets before contacting the provider', async t => {
  for (const [budget, text, code] of [[8000, oldText, 'context_input_budget_exceeded'], [1, 'Small input', 'context_budget_invalid']]) {
    const journal = new InMemoryCommandJournal(), sessionId = `session:no-compaction-${budget}`;
    await createSession(journal, sessionId);
    const registry = new SessionConfigurationRegistry();
    const capabilities = await registry.create(registry.resolve(undefined, {
      context: { id: 'journal', parameters: { maxTokens: budget } }, compaction: { id: 'none' }, controls: { id: 'none' },
    }, true));
    let calls = 0;
    const actor = new SessionActor(sessionId, journal, { capabilities, kernel: emptyKernel(),
      runPreparation: fakeRunPreparation({ contextWindowTokens: 200_000 }).port,
      provider: { async *stream() { calls++; throw new Error('invalid_budget_reached_provider'); } }, async dispose() {} });
    t.after(() => actor.dispose());
    await actor.submit(messageCommand(sessionId, `command:no-compaction-${budget}`, text));
    const projection = await waitForProjection(actor, terminal);
    assert.equal(projection.run.status, 'failed');
    assert.equal(projection.terminalError.code, code);
    assert.equal(calls, 0);
    const events = await readEvents(journal, sessionId);
    assert.ok(events.some(event => event.type === 'message.committed' && event.payload.content === text));
    assert.ok(!events.some(event => ['context.compaction.requested', 'context.composed'].includes(event.type)));
  }
});

test('a failed automatic summary retains the final answer, original history and failure without committing a checkpoint', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:auto-failure';
  await createSession(journal, sessionId);
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    if (request.purpose === 'contextCompaction') yield providerEvent(request.requestId, 'failed', { code: 'summary_service_failed', message: 'Summary failed.' });
    else { yield answer(request, 'Work result retained.'); yield done(request); }
  } }, emptyKernel(), fakeRunPreparation({ contextWindowTokens: 200_000, contextManagement: { enabled: true, thresholdTokens: 10_000 } }).port, 'auto-failure');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:failure', oldText));
  const projection = await waitForProjection(actor, terminal);
  assert.equal(projection.run.status, 'failed');
  assert.equal(projection.terminalError.code, 'summary_service_failed');
  const events = await readEvents(journal, sessionId);
  assert.equal(events.some(event => event.type === 'context.compacted'), false);
  assert.ok(events.some(event => event.type === 'message.committed' && event.payload.content === 'Work result retained.'));
  assert.ok(events.some(event => event.type === 'message.committed' && event.payload.content === oldText));
});

test('waiting for a user answer is not an idle automatic-compaction boundary', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:context-question', purposes = [];
  await createSession(journal, sessionId);
  let turns = 0;
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    purposes.push(request.purpose);
    if (++turns === 1) yield providerEvent(request.requestId, 'tool.call', { callId: 'native:question', name: 'interaction_request',
      input: { kind: 'question', mode: 'continue', prompt: 'Which module?', allowFreeform: true } });
    else yield answer(request, 'Independent work is complete; awaiting your answer.');
    yield done(request);
  } }, emptyKernel(), fakeRunPreparation({ contextWindowTokens: 200_000,
    contextManagement: { enabled: true, thresholdTokens: 10_000 } }).port, 'context-question');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:question', oldText));
  const projection = await waitForProjection(actor, item => item.run?.status === 'waiting' || terminal(item));
  assert.equal(projection.run.status, 'waiting', JSON.stringify(projection.terminalError));
  assert.deepEqual(purposes, ['agent', 'agent']);
});

test('new input arriving during task-end compaction remains outside its prefix and continues the same run', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:context-new-input';
  await createSession(journal, sessionId);
  let actor, summaries = 0, turns = 0;
  const nextText = 'Additional user constraint received during compaction.';
  actor = actorWith(journal, sessionId, { async *stream(request) {
    if (request.purpose === 'contextCompaction') {
      if (++summaries === 1) {
        const result = await actor.submit(messageCommand(sessionId, 'command:during-summary', nextText));
        assert.notEqual(result.status, 'rejected');
        assert.ok(!request.messages.some(message => message.content === nextText));
      }
      yield answer(request, 'Task history summarized.');
    } else {
      if (++turns === 2) assert.ok(request.messages.some(message => message.role === 'user' && message.content === nextText));
      yield answer(request, turns === 1 ? 'Initial result.' : 'Additional constraint handled.');
    }
    yield done(request);
  } }, emptyKernel(), fakeRunPreparation({ contextWindowTokens: 200_000,
    contextManagement: { enabled: true, thresholdTokens: 10_000 } }).port, 'context-new-input');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:initial', oldText));
  await completed(actor);
  assert.equal(turns, 2);
  const events = await readEvents(journal, sessionId);
  assert.equal(events.filter(event => event.type === 'run.started').length, 1);
  const firstCheckpoint = events.find(event => event.type === 'context.compacted');
  const input = events.find(event => event.type === 'message.committed' && event.payload.content === nextText);
  assert.ok(input.sequence > firstCheckpoint.payload.coveredThroughSequence);
});

async function agentService(t, ownerId, stream) {
  const journal = new InMemoryCommandJournal();
  let service;
  service = new SessionService(journal, { async create({ sessionId }) {
    const preparation = fakeRunPreparation({ contextWindowTokens: 100_000,
      contextManagement: { enabled: sessionId === ownerId, thresholdTokens: sessionId === ownerId ? 500_000 : 750_000 } });
    return { composition: { kernel: emptyKernel(), runPreparation: { ...preparation.port, async prepare(input) {
      const prepared = await preparation.port.prepare(input);
      prepared.runtimeSnapshot.agentToolsEnabled = true;
      prepared.runtimeSnapshot.subagentSettings.allowFullConfiguration = true;
      const child = (await readEvents(journal, sessionId))[0].payload.agentContext;
      if (child) prepared.runtimeSnapshot.agentCapabilities = child.capabilities;
      return prepared;
    } }, provider: { async *stream(request) { yield* stream({ sessionId, request, service, journal }); } }, async dispose() {} } };
  } }, {
    async settings() { return { ...runtimeSnapshot('run:fixture').subagentSettings, allowFullConfiguration: true }; },
    async models() { return [{ profileId: 'profile:default', name: 'Default', model: 'fixture', reasoningEfforts: ['low'],
      parameters: { adapterId: 'openai', kind: 'responses', providerFlavor: null, contextWindowTokens: 100_000,
        maxOutputTokens: 512, imageInput: false, temperature: null, hostedWebSearch: null } }]; },
    async createSession(input) { return service.createSession(input); },
  });
  t.after(() => service.dispose());
  await service.createSession({ sessionId: ownerId, displayTitle: 'Context owner', workspaceBindings: [] });
  return { service, journal };
}

test('real child creation inherits actual parent rules; optional overrides merge without mandatory context arguments', async t => {
  const ownerId = 'session:context-owner';
  let turn = 0;
  const { service, journal } = await agentService(t, ownerId, async function* ({ sessionId, request }) {
    if (sessionId !== ownerId) yield answer(request, 'Child result.');
    else if (++turn === 1) yield call(request, { action: 'spawn', name: 'Inherited', task: 'Inspect.', delivery: 'wait' });
    else if (turn === 2) yield call(request, { action: 'spawn', name: 'Override', task: 'Inspect separately.', delivery: 'wait',
      context: { id: 'journal', parameters: { maxTokens: 40_000 } },
      loop: { compaction: { id: 'summary', parameters: { thresholdTokens: 30_000 } } } });
    else yield answer(request, 'Parent result.');
    yield done(request);
  });
  await service.submit(messageCommand(ownerId, 'command:inherit', 'Delegate two inspections.'));
  await waitUntil(async () => terminal(await service.snapshot(ownerId)), 'parent completion');
  const parent = await service.snapshot(ownerId);
  assert.equal(parent.run.status, 'completed', JSON.stringify(parent.terminalError));
  assert.equal(parent.agentChildren.length, 2);
  const configurations = [];
  for (const child of parent.agentChildren) configurations.push((await readEvents(journal, child.agentSessionId))[0].payload.recipe.configuration);
  assert.deepEqual(configurations[0].context.parameters, { maxTokens: 100_000 });
  assert.deepEqual(configurations[0].compaction.parameters, { enabled: true, thresholdTokens: 500_000 });
  assert.deepEqual(configurations[1].context.parameters, { maxTokens: 40_000 });
  assert.deepEqual(configurations[1].compaction.parameters, { enabled: true, thresholdTokens: 30_000 });
});

test('parent compact queues an idle retained child without starting work; assignment consumes it once', async t => {
  const ownerId = 'session:compact-owner';
  let turn = 0, childId, childCalls = 0;
  const { service, journal } = await agentService(t, ownerId, async function* ({ sessionId, request, service }) {
    if (sessionId !== ownerId) {
      childCalls++;
      yield answer(request, request.purpose === 'contextCompaction' ? 'Retained evidence summary.' : 'Child result.');
    } else if (++turn === 1) yield call(request, { action: 'spawn', name: 'Retained', task: 'Inspect.', delivery: 'wait' });
    else if (turn === 2) {
      childId = (await service.snapshot(ownerId)).agentChildren[0].agentSessionId;
      yield call(request, { action: 'compact', agentId: childId });
    } else if (turn === 3) {
      assert.equal(childCalls, 1, 'idle compaction must not start a child task');
      assert.ok(request.messages.some(message => message.role === 'tool' && message.content.includes('"boundary":"nextRun"')));
      yield call(request, { action: 'assign', agentId: childId, task: 'Continue the inspection.' });
    } else if (turn === 4) yield call(request, { action: 'wait' });
    else yield answer(request, 'Parent done.');
    yield done(request);
  });
  await service.submit(messageCommand(ownerId, 'command:compact-owner', 'Inspect and continue.'));
  await waitUntil(async () => terminal(await service.snapshot(ownerId)), 'parent completion');
  const parent = await service.snapshot(ownerId);
  assert.equal(parent.run.status, 'completed', JSON.stringify(parent.terminalError));
  assert.equal(parent.agentTasks.length, 2);
  assert.equal(childCalls, 3, 'two work requests and one summary');
  const events = await readEvents(journal, childId);
  assert.equal(events.filter(event => event.type === 'run.started').length, 2);
  assert.equal(events.filter(event => event.type === 'context.compacted' && event.payload.trigger === 'agent').length, 1);
});
