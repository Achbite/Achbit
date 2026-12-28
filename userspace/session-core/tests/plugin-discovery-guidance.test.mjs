import assert from 'node:assert/strict';
import test from 'node:test';
import { activatedToolHint, toolResultContent } from '../dist/local-agent/modelToolResult.js';

const uri = 'plugin://ledger@local', registrationId = 'native:ledger';
const search = { origin: 'coreBuiltin', availability: 'callable', canonicalName: 'plugin.search', wireName: 'find_plugins' };
const activate = { ...search, origin: 'sessionControl', canonicalName: 'plugin.activate', wireName: 'select_plugins' };
const enable = { ...search, canonicalName: 'plugin.enable', wireName: 'request_enable_23' };
const read = { ...search, origin: 'extension', canonicalName: 'ledger.slice', pluginUri: uri, wireName: 'inspect_rows' };
const hit = { plugins: [{ uri, displayName: 'Ledger', shortDescription: 'Inspect records.', internal: true }], total: 1 };
const empty = { plugins: [], total: 0 };
const setup = { registrationId, uri, tool: 'plugin.enable', action: 'enable', requiresUserConfirmation: true };

function project(output, tools, input = { query: 'ledger row' }, barriers, definitions) {
  const handles = new Map();
  return JSON.parse(toolResultContent({ toolName: 'plugin.search', input, outcome: 'completed',
    preparedEffect: { origin: 'coreBuiltin', operation: 'plugin.search' }, output },
  undefined, handles, false, undefined, { handles, tools, setupBarriers: barriers, definitions }));
}

test('search points to the actual activation alias only when the result needs activation', () => {
  const page = project({ ...hit, total: 3, nextOffset: 1 }, [search, activate]);
  assert.match(page.nextStep, /select_plugins.*pluginUris/);
  assert.equal(page.nextOffset, 1);
  assert.deepEqual(page.plugins, [{ uri, displayName: 'Ledger', shortDescription: 'Inspect records.' }]);
  const active = project(hit, [search, activate, read]);
  assert.match(active.nextStep, /directly/i);
  assert.doesNotMatch(active.nextStep, /select_plugins/);
  assert.match(project(hit, [search, activate, { ...read, pluginUri: uri + '2' }]).nextStep, /select_plugins/);
  assert.match(project(hit, [search, activate, { ...read, availability: 'blocked' }]).nextStep, /select_plugins/);
  for (const unavailable of [[], [search], [{ ...activate, availability: 'blocked' }], [{ ...activate, origin: 'extension' }]]) {
    assert.equal(project(hit, unavailable).nextStep, undefined);
  }
});

test('an empty multi-term search permits a simpler query without prompting a loop on offers, refusals or pagination', () => {
  const tools = [search, activate];
  assert.match(project(empty, tools).nextStep, /one.*keyword/i);
  assert.match(project(empty, tools).nextStep, /only if.*match/i);
  assert.match(project(empty, tools, { query: uri }).nextStep, /find_plugins/);
  for (const input of [{}, { query: 'ledger' }, { query: 'ledger row', offset: 2 }]) {
    assert.equal(project(empty, tools, input).nextStep, undefined);
  }
  assert.equal(project(empty, [activate]).nextStep, undefined);
  assert.equal(project({ ...empty, details: { recovery: 'Unavailable' } }, tools).nextStep, undefined);
  const barriers = new Map([[registrationId, { error: { message: 'Declined' } }]]);
  assert.equal(project(empty, tools, undefined, barriers).nextStep, undefined);
});

test('an official offer wins over incidental matches and retains its original receipt and permission boundary', () => {
  const result = { ...hit, details: { setup, recovery: 'Use its approval card.' } };
  const tools = [search, activate, enable];
  const offered = project(result, tools);
  assert.deepEqual(offered.details.setup, { ...setup, tool: enable.wireName });
  assert.equal(offered.nextStep, undefined);
  assert.equal(result.details.setup.tool, 'plugin.enable');
  assert.equal(project(result, [search, activate, { ...enable, origin: 'extension' }]).details, undefined);
  const declined = project(result, tools, undefined, new Map([[registrationId, { error: { message: 'Declined' } }]]));
  assert.equal(declined.details.setup, undefined);
  assert.equal(declined.details.recovery, 'Declined');
  assert.equal(declined.nextStep, undefined);
});

test('a setup tool still present for another target cannot act on an old offer', () => {
  const result = { ...empty, details: { setup } };
  const current = ids => project(result, [search, activate, enable], undefined, undefined,
    [{ name: enable.wireName, inputSchema: { properties: { registrationId: { enum: ids } } } }]);
  assert.deepEqual(current(['native:other']), { ...empty, unavailablePlugin: { uri } });
  assert.equal(current([registrationId, 'native:other']).details.setup.tool, enable.wireName);
});

test('a check-only response stops retries and shell workarounds without exposing management instructions', () => {
  const details = { setup: { name: 'Ledger', registrationId, uri, action: 'check', requiresUserConfirmation: true },
    recovery: 'Run achbit-cli plugins status.' };
  for (const page of [empty, hit]) for (const tools of [[search], [search, activate, enable]]) {
    const result = project({ ...page, details }, tools);
    assert.equal(result.total, page.total);
    assert.equal(result.details.name, 'Ledger');
    assert.match(result.details.recovery, /unavailable/i);
    assert.match(result.details.recovery, /do not.*search.*shell/i);
    assert.match(result.details.recovery, /report.*verif/i);
    assert.match(result.details.recovery, /report only.*unavailable.*verif.*internal/i);
    assert.doesNotMatch(JSON.stringify(result), /achbit-cli|registrationId|request_enable|select_plugins/);
    assert.equal(result.details.setup, undefined);
    assert.equal(result.nextStep, undefined);
  }
  assert.equal(details.recovery, 'Run achbit-cli plugins status.');
  const barriers = new Map([[registrationId, { error: { message: 'Declined' } }]]);
  assert.equal(project({ ...empty, details }, [search, activate], undefined, barriers).details.recovery, 'Declined');
});

test('several new actions expose only aliases callable for this plugin and no shared input list', () => {
  const other = { ...read, canonicalName: 'ledger.export', wireName: 'export_rows' };
  const hint = activatedToolHint([uri], { tools: [read, other, { ...read, wireName: 'other_tool', pluginUri: uri + '2' },
    { ...read, availability: 'blocked', wireName: 'hidden_action' }] });
  assert.match(hint.nextStep, /inspect_rows.*export_rows/);
  assert.doesNotMatch(hint.nextStep, /hidden_action|other_tool/);
  assert.equal(hint.inputFields, undefined);
});

test('a single related local result is only a hint, never a full hit or setup permission', () => {
  const near = { ...empty, related: hit.plugins[0] };
  const input = { query: 'ledger inspect chart' };
  const page = project(near, [search, activate], input);
  assert.equal(page.total, 0);
  assert.deepEqual(page.plugins, []);
  assert.deepEqual(page.related, { uri, displayName: 'Ledger', shortDescription: 'Inspect records.' });
  assert.match(page.nextStep, /partial.*select_plugins.*pluginUris/i);
  assert.doesNotMatch(page.nextStep, /retry/i);
  assert.doesNotMatch(project(near, [search, activate, read], input).nextStep, /select_plugins/);
  assert.deepEqual(project(near, [search], input), empty);
  const barriers = new Map([[registrationId, { error: { message: 'Declined' } }]]);
  assert.deepEqual(project(near, [search, activate], input, barriers), empty);
  assert.equal(project({ ...near, details: { setup } }, [search, activate, enable], input).related, undefined);
});
