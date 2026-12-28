import assert from 'node:assert/strict';
import test from 'node:test';
import { createProviderToolCodec } from '../dist/local-agent/providerToolCodec.js';
import { decodeProviderOutputBlock } from '../dist/local-agent/provider/output.js';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import { actorWith, completedExecutionReply, createSession, emptyKernel, fakeRunPreparation,
  messageCommand, providerEvent, readEvents, waitForProjection, workspaceBinding } from './local-agent-fixtures.mjs';

const pluginUri = 'plugin://ledger@local';
const ledger = { name: 'ledger.slice', description: 'Inspect a ledger.', pluginUri,
  origin: 'extension', availability: 'callable', possibleEffects: ['workspaceRead'], toolBindingRef: 'binding:ledger',
  inputSchema: { type: 'object', required: ['path'], additionalProperties: false,
    properties: { path: { type: 'string' }, firstRow: { type: 'integer', minimum: 1, maximum: 100 }, lastRow: { type: 'integer' } } } };

for (const apiSurface of ['chatCompletions', 'responses']) for (const [wrong, field, rule] of [
  ['{ "path": "data.csv", "row": 5 }', 'row', 'additionalProperties'],
  ['{ "path": "data.csv", "firstRow": 101 }', 'firstRow', 'maximum'],
]) {
  test(`${rule} is checked before dispatch and corrected on the next ${apiSurface} turn`, async t => {
    const journal = new InMemoryCommandJournal(), sessionId = 'session:ledger-' + apiSurface;
    await createSession(journal, sessionId, [workspaceBinding]);
    const preparation = fakeRunPreparation({ tools: [ledger], apiSurface, contextWindowTokens: 16384 });
    const wire = 'inspect_rows';
    const port = { ...preparation.port, async prepare(input) {
      const prepared = await preparation.port.prepare(input);
      prepared.runtimeSnapshot.providerToolAliases.find(alias => alias.canonicalName === ledger.name).wireName = wire;
      return prepared;
    } };
    const corrected = { path: 'data.csv', firstRow: 5, lastRow: 5, workspace: 'primary' };
    const requests = [], dispatched = [];
    const provider = { async *stream(request) {
      requests.push(request);
      if (requests.length <= 2) {
        const raw = requests.length === 1 ? wrong : JSON.stringify(corrected);
        const callId = requests.length === 1 ? 'native:wrong' : 'native:corrected';
        yield apiSurface === 'responses'
          ? providerEvent(request.requestId, 'output.item.completed', { outputIndex: 0,
            item: { type: 'function_call', name: wire, call_id: callId, arguments: raw, status: 'completed' } })
          : providerEvent(request.requestId, 'tool.call', { callId, name: wire, arguments: raw });
      } else yield providerEvent(request.requestId, 'text.delta', { text: 'Row inspected.' });
      yield providerEvent(request.requestId, 'completed', {});
    } };
    const kernel = emptyKernel({ async execute(input) {
      dispatched.push(input.input);
      const reply = completedExecutionReply(input, { rows: ['A'] });
      reply.record.preparedEffect.origin = 'extension';
      reply.record.preparedEffect.pluginInstanceRef = 'instance:' + pluginUri;
      return reply;
    } });
    const actor = actorWith(journal, sessionId, provider, kernel, port, 'ledger-' + apiSurface);
    t.after(() => actor.dispose());
    await actor.submit({ ...messageCommand(sessionId, 'command:inspect', 'Inspect row 5.'),
      pluginSelections: [{ uri: pluginUri, selectionId: 'selection:ledger', label: 'Ledger' }] });
    await waitForProjection(actor, state => state.run?.status === 'completed');
    assert.deepEqual(dispatched, [{ path: 'data.csv', firstRow: 5, lastRow: 5, workspaceId: workspaceBinding.workspaceId }]);
    assert.equal(requests.length, 3);
    const replay = requests.slice(1).map(request => request.messages.find(message =>
      message.role === 'tool' && message.providerCallId === 'native:wrong'));
    assert.deepEqual(replay[0], replay[1]);
    const { executed, error } = JSON.parse(replay[0].content);
    assert.equal(executed, false);
    assert.equal(error.code, 'tool_input_invalid');
    assert.equal(error.issues[0].path, '$.' + field);
    assert.equal(error.issues[0].rule, rule);
    if (rule === 'additionalProperties') {
      assert.match(error.message, /required.*path/i);
      for (const name of [wire, 'firstRow', 'lastRow', 'workspace']) assert.ok(error.message.includes(name));
    } else {
      assert.match(error.message, /inspect_rows.*firstRow.*minimum.*1.*maximum.*100/);
    }
    assert.doesNotMatch(error.message, /workspaceId|ledger\.slice/);
    const events = await readEvents(journal, sessionId);
    assert.equal(events.some(e => e.type === 'approval.requested'), false);
    assert.equal(events.filter(e => e.type === 'tool.requested').length, 1);
    const turn = events.find(e => e.type === 'provider.turn.settled').payload;
    const rejected = turn.toolCallInputs?.[0] ?? turn.orderedOutputBlocks[0];
    assert.equal(rejected.arguments ?? rejected.item.arguments, wrong);
    assert.equal(rejected.providerCallId, 'native:wrong');
    assert.equal(rejected.callId, replay[0].toolCallId);
  });
}

function decode(input, tool = ledger, shared = false) {
  const codec = createProviderToolCodec([tool], [], [{ canonicalName: tool.name, wireName: 'inspect_rows' }],
    [workspaceBinding], undefined, false, shared);
  return decodeProviderOutputBlock({ outputIndex: 0, item: { type: 'function_call',
    call_id: 'native:one', name: 'inspect_rows', arguments: JSON.stringify(input) } }, codec);
}

test('extension guidance respects dynamic keys, unrelated tools and workspace boundaries', () => {
  const local = { ...ledger, possibleEffects: ['localRead'] };
  const schema = local.inputSchema;
  const unknown = { path: 'data.csv', row: 5 };
  for (const inputSchema of [{ type: 'object' }, { ...schema, additionalProperties: true },
    { ...schema, patternProperties: { '^row': { type: 'integer' } } },
    { ...schema, $ref: '#/definitions/dynamic', definitions: { dynamic: { type: 'object' } } }]) {
    assert.deepEqual(decode(unknown, { ...local, inputSchema }).input, unknown);
  }
  const explicit = { path: 'data.csv', workspaceId: 'domain-value' };
  assert.deepEqual(decode(explicit, { ...local, inputSchema: { ...schema,
    properties: { ...schema.properties, workspaceId: { type: 'string' } } } }).input, explicit);
  assert.equal(decode(explicit).error.code, 'provider_workspace_identity_forbidden');
  assert.equal(decode({ path: 'data.csv', workspace: 'other' }).error.code, 'provider_workspace_handle_not_bound');
  assert.equal(decode({ path: 'data.csv', toString: 1 }, local).error.issues[0].path, '$.toString');
  const core = { ...local, origin: 'coreBuiltin', pluginUri: undefined, name: 'sample.core' };
  assert.deepEqual(decode(unknown, core).input, unknown);
  const read = decode(unknown, { ...core, name: 'fs.read' }, true);
  assert.equal(read.error.message, 'Undeclared read field: row.');
  assert.equal(read.error.issues[0].rule, 'additionalProperties');
});

test('very long unknown names stay in the original call without filling the error or duplicating the key', () => {
  const name = 'x'.repeat(4096);
  const result = decode({ path: 'data.csv', [name]: true });
  assert.equal(result.kind, 'toolCallRejected');
  assert.ok(result.item.arguments.includes(name));
  assert.equal(result.error.issues[0].path, '$');
  assert.ok(JSON.stringify(result.error).length < 1024);
  assert.match(result.error.message, /firstRow/);
  assert.equal(decode({ path: 'file', 'x.y': 1 }).error.issues[0].path, '$["x.y"]');
});

test('declared intervals reject only out-of-range arguments and preserve provider inputs', () => {
  for (const [firstRow, rule] of [[0, 'minimum'], [101, 'maximum']]) {
    const args = { path: 'data.csv', firstRow };
    const result = decode(args);
    assert.equal(result.kind, 'toolCallRejected');
    assert.equal(result.providerCallId, 'native:one');
    assert.equal(result.item.arguments, JSON.stringify(args));
    assert.equal(result.error.issues[0].rule, rule);
    assert.equal(result.error.issues[0].path, '$.firstRow');
    assert.match(result.error.message, /inspect_rows.*firstRow.*1.*100/);
  }
  for (const input of [{ path: 'x' }, { path: 'x', firstRow: 1 }, { path: 'x', firstRow: 100 }]) {
    assert.equal(decode(input).kind, 'toolCall');
  }
  const local = { ...ledger, possibleEffects: ['localRead'] };
  const check = (rule, schema = {}) => decode({ path: 'file', ratio: 0.25 }, { ...local,
    inputSchema: { ...ledger.inputSchema, properties: { path: { type: 'string' }, ratio: rule }, ...schema } });
  assert.equal(check({ type: 'number', minimum: 0.5 }).error.issues[0].rule, 'minimum');
  assert.equal(check({ type: 'number', maximum: 0 }).error.issues[0].rule, 'maximum');
  for (const rule of [{ type: 'number', minimum: 0 }, { type: 'number', maximum: 1 },
    { type: 'number', minimum: 1, $ref: '#/definitions/free' }, { type: 'string', minimum: 1 }]) {
    assert.equal(check(rule).kind, 'toolCall');
  }
  for (const schema of [{ additionalProperties: true }, { oneOf: [{ type: 'object' }] }]) {
    assert.equal(check({ type: 'number', minimum: 1 }, schema).kind, 'toolCall');
  }
});

test('a malformed sibling bound is not copied into the correction', () => {
  const noise = 'invalid'.repeat(1024);
  const properties = { ...ledger.inputSchema.properties, firstRow: { type: 'integer', minimum: 1, maximum: noise } };
  const result = decode({ path: 'data.csv', firstRow: 0 }, { ...ledger, inputSchema: { ...ledger.inputSchema, properties } });
  assert.equal(result.error.issues[0].rule, 'minimum');
  assert.ok(result.error.message.length < 256);
  assert.doesNotMatch(result.error.message, /invalid/);
});
