import assert from 'node:assert/strict';
import test from 'node:test';
import { buildConversationProviderRequest } from '../dist/local-agent/contextComposer.js';
import { completedExecutionReply, runtimeSnapshot, workspaceBinding } from './local-agent-fixtures.mjs';

const sessionId = 'session:discover', runId = 'run:discover', workspaceBindings = [workspaceBinding];
const search = { name: 'plugin.search', description: 'Discover plugins.', toolBindingRef: 'binding:search',
  availability: 'callable', origin: 'coreBuiltin', possibleEffects: ['localRead'],
  inputSchema: { type: 'object', properties: { query: { type: 'string' }, offset: { type: 'integer' } } } };
const plugin = { uri: 'plugin://ledger@local', displayName: 'Ledger', shortDescription: 'Inspect records by date.' };
const page = { plugins: [plugin], total: 1, nextOffset: null, revision: 'catalog:first' };
const results = view => view.request.messages.filter(m => m.role === 'tool');

function history(apiSurface = 'chatCompletions') {
  const events = [], runtime = runtimeSnapshot(runId, { apiSurface, tools: [search] });
  const add = (type, payload, callId) => {
    const sequence = events.length + 1;
    events.push({ type, payload, sessionId, runId, sequence, eventId: `event:${sequence}`, ...(callId && { callId }) });
  };
  const compose = () => buildConversationProviderRequest({ purpose: 'agent', responseConstraint: 'normal',
    sessionId, runId, runtime, workspaceBindings, events, providerRequestId: `request:${events.length}` });
  add('message.committed', { role: 'user', messageId: 'message:one', content: 'Inspect the ledger.' });
  add('run.started', { inputMessageId: 'message:one', runtimeSnapshot: runtime, workspaceBindings });
  function batch(entries, issued = compose()) {
    const { providerRequestId } = issued.receipt;
    add('context.composed', issued.receipt);
    const calls = entries.map(({ input }, i) => {
      const callId = `call:${providerRequestId}:${i}`, providerCallId = `native:${callId}`, toolName = search.name;
      input ??= { query: i ? 'record' : 'ledger' };
      add('tool.requested', { providerCallId, toolName, input, attemptId: `attempt:${callId}` }, callId);
      return { callId, providerCallId, toolName, arguments: JSON.stringify(input) };
    });
    add('provider.turn.settled', { purpose: 'agent', providerRequestId, outcome: 'completed',
      providerRuntimeRef: runtime.provider.providerRuntimeRef, orderedCallIds: calls.map(c => c.callId),
      ...(apiSurface === 'responses' ? { orderedOutputBlocks: calls.map((call, outputIndex) => ({
        outputIndex, kind: 'toolCall', callId: call.callId, providerCallId: call.providerCallId, toolName: call.toolName,
        item: { type: 'function_call', call_id: call.providerCallId, name: 'plugin_search', arguments: call.arguments },
      })) } : { toolCallInputs: calls.map(call => ({ ...call, thoughtSignature: `signature:${call.callId}` })) }) });
    calls.forEach(({ callId, toolName, arguments: raw }, i) => {
      const { output = page, origin, error } = entries[i];
      const { record } = completedExecutionReply({ ...runtime, runId, sessionId, callId, toolName, input: JSON.parse(raw),
        attemptId: `attempt:${callId}`, toolBindingRef: search.toolBindingRef }, output);
      if (origin) record.preparedEffect.origin = origin;
      if (entries[i].snapshot) record.kernelCatalogSnapshotRef = record.preparedEffect.kernelCatalogSnapshotRef = entries[i].snapshot;
      if (entries[i].provider) record.preparedEffect.providerRef = entries[i].provider;
      if (entries[i].authority) record.authority = entries[i].authority;
      if (error) Object.assign(record, { outcome: 'failed', error });
      add('tool.completed', { record }, callId);
    });
    return calls;
  }
  return { batch, compose, events };
}

for (const surface of ['chatCompletions', 'responses']) {
  test(`${surface} retains both search receipts and presents identical matches in full once per turn`, () => {
    const h = history(surface), calls = h.batch([{}, {}]), original = structuredClone(h.events);
    const view = h.compose(), messages = results(view);
    assert.deepEqual(h.events, original);
    assert.deepEqual(messages.map(m => [m.toolCallId, m.providerCallId, m.toolOutcome]),
      calls.map(c => [c.callId, c.providerCallId, 'completed']));
    const carrier = view.request.messages.find(m => m.toolCalls || m.providerOutputBlocks);
    if (surface === 'responses') assert.deepEqual(carrier.providerOutputBlocks.map(b => [b.item.call_id, b.item.arguments]),
      calls.map(c => [c.providerCallId, c.arguments]));
    else assert.deepEqual(carrier.toolCalls.map(c => [c.providerCallId, c.input, c.thoughtSignature]),
      calls.map(c => [c.providerCallId, c.arguments, `signature:${c.callId}`]));
    const [full, compact] = messages.map(m => JSON.parse(m.content));
    assert.deepEqual(full.plugins, [plugin]);
    assert.deepEqual(compact.plugins, [{ uri: plugin.uri }]);
    assert.match(compact.nextStep, /plugin_activate.*pluginUris/);
    assert.ok(messages[1].content.length < messages[0].content.length);
    assert.deepEqual(view.receipt.modelView.additions.filter(c => c.message.role === 'tool').map(c => c.message), messages);
    h.batch([{}], view);
    const replay = results(h.compose());
    assert.deepEqual(replay.slice(0, 2), messages);
    assert.deepEqual(JSON.parse(replay[2].content), full, 'a new turn is independent');
  });
}

test('paging, setup, recovery, empty results and same-name extensions stay independent', () => {
  for (const options of [
    { input: { query: 'ledger', offset: 1 } }, { output: { ...page, total: 2, nextOffset: 1 } },
    { output: { ...page, details: { setup: { registrationId: 'native:fixture', tool: 'plugin.install' } } } },
    { output: { ...page, details: { recovery: 'Unavailable.' } } },
    { output: { plugins: [], total: 0 } }, { origin: 'extension' },
  ]) {
    const h = history();
    h.batch([options, options]);
    const [a, b] = results(h.compose());
    assert.equal(a.content, b.content, JSON.stringify(options));
    assert.deepEqual(JSON.parse(b.content).plugins, (options.output ?? page).plugins);
  }
});

test('failed searches and different descriptions never suppress a match', () => {
  const h = history(), other = { ...plugin, shortDescription: 'Inspect balances.' };
  h.batch([{ error: { code: 'lookup_failed', message: 'Unavailable.' } }, {}, { output: { plugins: [other], total: 1 } }]);
  const [failure, first, second] = results(h.compose());
  assert.equal(failure.toolOutcome, 'failed');
  assert.equal(JSON.parse(failure.content).error.code, 'lookup_failed');
  assert.deepEqual(JSON.parse(first.content).plugins, [plugin]);
  assert.deepEqual(JSON.parse(second.content).plugins, [other]);
});

test('matching visible results from different catalog revisions are still independent', () => {
  const h = history();
  h.batch([{}, { snapshot: 'kernel-catalog:second', output: { ...page, revision: 'catalog:second' } }]);
  const [first, second] = results(h.compose());
  assert.deepEqual(JSON.parse(first.content).plugins, [plugin]);
  assert.equal(second.content, first.content);
});

test('an older frozen view retains both full search descriptions', () => {
  const h = history();
  h.batch([{}, {}]);
  const earlier = h.compose();
  const [first, second] = earlier.receipt.modelView.additions.filter(c => c.message.role === 'tool');
  second.message.content = first.message.content;
  h.batch([{}], earlier);
  const replay = results(h.compose());
  assert.deepEqual(replay.slice(0, 2), [first.message, second.message]);
});

test('fresh per-query references do not obscure equivalent results under one binding', () => {
  const h = history();
  h.batch([{ output: { ...page, revision: 'plugin-catalog:a' } }, { output: { ...page, revision: 'plugin-catalog:b' } }]);
  const [first, second] = results(h.compose());
  assert.deepEqual(JSON.parse(first.content).plugins, [plugin]);
  assert.deepEqual(JSON.parse(second.content).plugins, [{ uri: plugin.uri }]);
});

test('a different catalog, provider or authority keeps the full description even with matching data', () => {
  for (const entry of [{ snapshot: 'kernel-catalog:other' }, { provider: 'provider:other' },
    { authority: { decision: 'allow', source: 'agent', authorityId: 'authority:other' } }]) {
    const h = history();
    h.batch([{}, entry]);
    const [first, second] = results(h.compose());
    assert.deepEqual(JSON.parse(first.content).plugins, [plugin]);
    assert.equal(second.content, first.content);
  }
});
