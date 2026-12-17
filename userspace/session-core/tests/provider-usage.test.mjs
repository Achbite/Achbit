import test from 'node:test';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import {
  createSession, fakeRunPreparation, providerEvent, actorWith, emptyKernel, messageCommand,
  waitForProjection, waitUntil, readEvents, singleEvent, assertEventOrder, completedExecutionReply,
} from './local-agent-fixtures.mjs';
import assert from 'node:assert/strict';
import { loopSnapshot, SessionService, projectSession } from '../dist/index.js';
import { estimateContextInput } from '../dist/local-agent/contextBudget.js';


test('an explicit Provider failure remains failed with its original error', async () => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:provider-failure';
  await createSession(journal, sessionId);
  const preparation = fakeRunPreparation();
  const provider = {
    async *stream(request) {
      yield providerEvent(request.requestId, 'failed', {
        code: 'provider_http_failed',
        message: 'Provider returned HTTP 400: tool_choice is not supported in thinking mode.',
      });
    },
  };
  const actor = actorWith(
    journal,
    sessionId,
    provider,
    emptyKernel(),
    preparation.port,
    'provider-failure',
  );

  await actor.submit(messageCommand(sessionId, 'command:provider-failure', 'Run the fixture.'));
  const failed = await waitForProjection(actor, (value) => value.run?.status === 'failed');
  await waitUntil(() => preparation.released.length === 1, 'failed Provider runtime release');
  assert.deepEqual(failed.terminalError, {
    code: 'provider_http_failed',
    message: 'Provider returned HTTP 400: tool_choice is not supported in thinking mode.',
  });

  const events = await readEvents(journal, sessionId);
  const composition = singleEvent(events, 'context.composed');
  const settlement = singleEvent(events, 'run.settled');
  assert.equal(settlement.payload.outcome, 'failed');
  assert.deepEqual(settlement.payload.error, failed.terminalError);
  const providerSettlement = singleEvent(events, 'provider.turn.settled');
  assert.equal(providerSettlement.payload.outcome, 'failed');
  assert.deepEqual(providerSettlement.payload.error, failed.terminalError);
  assertEventOrder(composition, providerSettlement, settlement);

  await actor.dispose();
});

for (const wire of ['ordered', 'aggregate']) test(`hosted search response usage stays billable and dispatches skill.read once (${wire})`, async t => {
  const journal = new InMemoryCommandJournal(), sessionId = `session:hosted-usage-${wire}`;
  await createSession(journal, sessionId);
  const usage = wire === 'ordered'
    ? { inputTokens: 1144538, outputTokens: 2415, contextWindowTokens: 1024000, cacheReadInputTokens: 883712, cacheMissInputTokens: 260826, reasoningOutputTokens: 1266 }
    : { inputTokens: 480, outputTokens: 25, contextWindowTokens: 1024000, cacheReadInputTokens: 400, cacheMissInputTokens: 80, reasoningOutputTokens: 5 };
  const preparation = fakeRunPreparation({ apiSurface: 'responses', contextWindowTokens: usage.contextWindowTokens,
    webSearch: { owner: 'providerHosted', providerToolType: 'web_search' }, hostedWebSearch: 'web_search',
    tools: [{ name: 'skill.read', toolBindingRef: 'binding:skill', origin: 'coreBuiltin', availability: 'callable',
      description: 'Read a bundled skill.', possibleEffects: [],
      inputSchema: { type: 'object', required: ['name'], properties: { name: { type: 'string' } } } }] });
  const requests = [], executions = [], input = { name: 'achbit-documents' };
  const provider = { async *stream(request) {
    requests.push(request);
    if (requests.length === 1) {
      for (let i = 0; i < 4; i++) {
        const item = { type: 'web_search_call', id: `ws_${i}`, status: 'completed', action: { type: 'search', query: `q${i}` } };
        yield wire === 'ordered' ? providerEvent(request.requestId, 'output.item.completed', { outputIndex: i, item })
          : providerEvent(request.requestId, 'hosted.web-search.completed', { item });
      }
      if (wire === 'ordered') yield providerEvent(request.requestId, 'output.item.completed', { outputIndex: 4,
        item: { type: 'function_call', id: 'fc_skill', call_id: 'call_skill', name: 'skill_read', arguments: JSON.stringify(input), status: 'completed' } });
      else yield providerEvent(request.requestId, 'tool.call', { callId: 'call_skill', name: 'skill_read', input });
      yield providerEvent(request.requestId, 'completed', { usage });
    } else {
      yield providerEvent(request.requestId, 'assistant.message', { messageId: 'answer:skill', content: 'Skill read.' });
      yield providerEvent(request.requestId, 'completed', {});
    }
  } };
  const actor = actorWith(journal, sessionId, provider, emptyKernel({ async execute(request) {
    executions.push({ name: request.toolName, input: request.input });
    return completedExecutionReply(request, { content: 'skill-content-marker' });
  } }), preparation.port, `hosted-${wire}`);
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:hosted', 'Search and read the skill.'));
  const projection = await waitForProjection(actor, value => ['completed', 'failed'].includes(value.run?.status));
  assert.equal(projection.run.status, 'completed', JSON.stringify(projection.terminalError));
  assert.deepEqual(executions, [{ name: 'skill.read', input }]);
  assert.equal(requests.length, 2);
  const toolMessages = requests[1].messages.filter(message => message.role === 'tool');
  assert.deepEqual(toolMessages.map(message => message.providerCallId), ['call_skill']);
  assert.match(toolMessages[0].content, /skill-content-marker/u);
  const events = await readEvents(journal, sessionId);
  for (const type of ['tool.requested', 'tool.completed', 'context.updated']) assert.equal(events.filter(event => event.type === type).length, 1, type);
  const updated = events.findIndex(event => event.type === 'context.updated');
  const state = loopSnapshot(sessionId, events.slice(0, updated + 1)).state;
  assert.equal(state.contextUsage, null, 'hosted response totals do not measure any one context window');
  const archived = new SessionService(journal, { async create() { assert.fail('desktop reading started an actor'); } });
  t.after(() => archived.dispose());
  assert.equal((await archived.desktopSnapshot(sessionId)).measurement, null, 'archived desktop excludes hosted aggregate usage');
  const partitions = state.contextCompositions.find(receipt => receipt.providerRequestId === requests[0].requestId).partitions;
  assert.ok(partitions.length > 0 && partitions.every(part => part.estimatedInputTokens === undefined));
  for (const aggregate of [projection.tokenUsage, ...projection.tokenUsageHistory]) {
    for (const key of ['inputTokens', 'outputTokens', 'cacheReadInputTokens', 'cacheMissInputTokens']) assert.equal(aggregate[key], usage[key], key);
    assert.equal(aggregate.reasoningUsage.outputTokens, usage.reasoningOutputTokens);
    assert.equal(aggregate.reportedCallCount, 1);
  }
});

test('hosted searches retain the last single-request calibration without reporting it as current usage', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:search-calibration';
  await createSession(journal, sessionId);
  const contextWindowTokens = 512_000;
  const preparation = fakeRunPreparation({ apiSurface: 'responses', contextWindowTokens,
    webSearch: { owner: 'providerHosted', providerToolType: 'web_search' }, hostedWebSearch: 'web_search' });
  let turn = 0;
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    turn++;
    if (turn > 1) yield providerEvent(request.requestId, 'hosted.web-search.completed', {
      item: { type: 'web_search_call', id: 'ws_' + turn, status: 'completed' },
    });
    yield providerEvent(request.requestId, 'text.delta', { text: 'Answer ' + turn });
    yield providerEvent(request.requestId, 'completed', {
      usage: { inputTokens: turn === 1 ? 1800 : 600_000, outputTokens: 20, contextWindowTokens },
    });
  } }, emptyKernel(), preparation.port, 'search-calibration');
  t.after(() => actor.dispose());
  for (let i = 1; i <= 3; i++) {
    await actor.submit(messageCommand(sessionId, 'command:' + i, 'Question ' + i));
    const result = await waitForProjection(actor, p => p.run?.status === 'failed'
      || p.run?.status === 'completed' && p.messages.at(-1)?.content === 'Answer ' + i);
    assert.equal(result.run.status, 'completed', JSON.stringify(result.terminalError));
  }
  const snapshot = loopSnapshot(sessionId, await readEvents(journal, sessionId));
  const projection = projectSession(snapshot.state);
  assert.equal(projection.contextUsage, null);
  assert.equal(projection.totalTokenUsage.inputTokens, 1_201_800);
  const [first] = snapshot.state.contextCompositions;
  const runtime = preparation.snapshots.at(-1);
  // A request of the original size should still cost one measured input.
  assert.equal(estimateContextInput(snapshot, first, runtime), 1800);
  const units = first.partitions.reduce((sum, part) => sum + part.requestShapeUnits, 0);
  const summary = { ...first, purpose: 'contextCompaction', partitions: [
    { kind: 'journalMessages', requestShapeUnits: units }, { kind: 'instructions', requestShapeUnits: 90 },
  ] };
  assert.equal(estimateContextInput(snapshot, summary, runtime), 1830);
  const changed = { ...runtime, provider: { ...runtime.provider, contextWindowTokens: 64_000 } };
  assert.equal(estimateContextInput(snapshot, first, changed), Math.ceil(units / 3));
});

test('Provider usage validation reports conflicting counts and distinguishes observed hosted steps', async t => {
  for (const { label, hosted, usage, fields } of [
    { label: 'single', hosted: false, usage: { inputTokens: 4100, outputTokens: 2, cacheReadInputTokens:4000, cacheMissInputTokens:100, reasoningOutputTokens:1 }, fields: ['inputTokens=4100', 'outputTokens=2', 'contextWindowTokens=4096'] },
    { label: 'invalid-window-cache', hosted: false, usage: {inputTokens:4100, outputTokens:2, cacheReadInputTokens:4000, cacheMissInputTokens:80}, fields: ['cacheReadInputTokens=4000','cacheMissInputTokens=80'] },
    { label: 'reasoning', hosted: true, usage: { inputTokens: 4100, outputTokens: 2, reasoningOutputTokens: 3 }, fields: ['reasoningOutputTokens=3', 'outputTokens=2'] },
    { label: 'cache', hosted: true, usage: { inputTokens: 4100, outputTokens: 2, cacheReadInputTokens: 4000, cacheMissInputTokens: 80 }, fields: ['cacheReadInputTokens=4000', 'cacheMissInputTokens=80', 'inputTokens=4100'] },
  ]) {
    const journal = new InMemoryCommandJournal(), sessionId = `session:usage-boundary-${label}`;
    await createSession(journal, sessionId);
    const preparation = fakeRunPreparation({ apiSurface: 'responses', contextWindowTokens: 4096,
      webSearch: { owner: 'providerHosted', providerToolType: 'web_search' }, hostedWebSearch: 'web_search' });
    const actor = actorWith(journal, sessionId, { async *stream(request) {
      if (hosted) yield providerEvent(request.requestId, 'output.item.completed', { outputIndex: 0,
        item: { type: 'web_search_call', id: 'ws_bound', status: 'completed' } });
      else yield providerEvent(request.requestId, 'text.delta', {text:'This over-window body must not be committed.'});
      yield providerEvent(request.requestId, 'completed', { usage: { ...usage, contextWindowTokens: 4096 } });
    } }, emptyKernel(), preparation.port, label);
    t.after(() => actor.dispose());
    await actor.submit(messageCommand(sessionId, 'command:invalid', 'Check the usage boundary.'));
    const failed = await waitForProjection(actor, value => value.run?.status === 'failed');
    assert.equal(failed.terminalError.code, 'provider_usage_invalid');
    for (const field of fields) assert.ok(failed.terminalError.message.includes(field), failed.terminalError.message);
    const events = await readEvents(journal, sessionId);
    const charges = events.filter(event => event.type === 'context.updated');
    if (label === 'single') {
      assert.equal(charges.length, 1, 'the completed Provider request reported a charge before this local rejection');
      assert.equal(charges[0].payload.inputTokens, usage.inputTokens);
      assert.equal(failed.tokenUsage.inputTokens, usage.inputTokens);
      assert.equal(failed.tokenUsage.outputTokens, usage.outputTokens);
      assert.equal(failed.tokenUsage.providerCallCount,1);
      assert.equal(failed.tokenUsage.reportedCallCount, 1);
      assert.equal(failed.tokenUsage.cacheReadInputTokens,4000);
      assert.equal(failed.tokenUsage.cacheMissInputTokens,100);
      assert.equal(failed.tokenUsage.reasoningUsage.outputTokens,1);
      assert.equal(failed.contextUsage, null, 'out-of-window charges do not measure accepted context');
      assert.equal(events.find(e => e.type === 'provider.turn.settled').payload.outcome, 'failed');
      assert.equal(events.some(e => e.type === 'message.committed' && e.payload.role === 'assistant'), false);
      assert.deepEqual(projectSession(loopSnapshot(sessionId,events).state).tokenUsage,failed.tokenUsage);
      const archive = new SessionService(journal, {async create() { assert.fail('reading usage re-opened the actor'); }});
      t.after(() => archive.dispose());
      const overview = await archive.read({sessionId,view:'overview'});
      assert.equal(overview.overview.measurement,null);
      assert.deepEqual(overview.overview.totalTokenUsage,failed.tokenUsage);
    } else {
      assert.deepEqual(charges, [], 'inconsistent counters are never published as charges');
    }
  }
});

test('Provider cache fields are absent together or exactly partition one call input', async () => {
  const invalidCases = [
    { label: 'missing-miss', cacheReadInputTokens: 40 },
    { label: 'undercount', cacheReadInputTokens: 40, cacheMissInputTokens: 50 },
    { label: 'overcount', cacheReadInputTokens: 60, cacheMissInputTokens: 50 },
  ];
  for (const { label, ...cacheFields } of invalidCases) {
    const journal = new InMemoryCommandJournal();
    const sessionId = `session:invalid-cache-${label}`;
    await createSession(journal, sessionId);
    const preparation = fakeRunPreparation({ contextWindowTokens: 4_096 });
    const provider = {
      async *stream(request) {
        yield providerEvent(request.requestId, 'completed', {
          usage: {
            inputTokens: 100,
            outputTokens: 0,
            contextWindowTokens: 4_096,
            ...cacheFields,
          },
        });
      },
    };
    const actor = actorWith(
      journal,
      sessionId,
      provider,
      emptyKernel(),
      preparation.port,
      `invalid-cache-${label}`,
    );

    await actor.submit(messageCommand(
      sessionId,
      `command:invalid-cache-${label}`,
      'Validate the cache usage contract.',
    ));
    const failed = await waitForProjection(actor, (value) => value.run?.status === 'failed');
    await waitUntil(() => preparation.released.length === 1, 'invalid cache runtime release');
    assert.equal(failed.terminalError?.code, 'provider_usage_invalid');
    const events = await readEvents(journal, sessionId);
    assert.equal(singleEvent(events, 'provider.turn.settled').payload.outcome, 'failed');
    assert.equal(events.some((event) => event.type === 'context.updated'), false);
    await actor.dispose();
  }
});
