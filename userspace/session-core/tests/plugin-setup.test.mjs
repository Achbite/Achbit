import assert from 'node:assert/strict';
import test from 'node:test';
import { buildAgentProviderRequest } from '../dist/local-agent/contextComposer.js';
import { LoopFailure } from '../dist/local-agent/loopFailure.js';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import { actorWith, completedExecutionReply, createSession, emptyKernel, fakeRunPreparation,
  messageCommand, providerEvent, readEvents, waitForProjection, workspaceBinding } from './local-agent-fixtures.mjs';

const registrationId = 'native:fixture', uri = 'plugin://fixture@first-party';
const tool = name => ({ name, toolBindingRef: 'binding:' + name, description: name, origin: 'coreBuiltin',
  availability: 'callable', possibleEffects: ['localRead'], inputSchema: { type: 'object',
    properties: { registrationId: { type: 'string', enum: [registrationId, 'native:second'] } } } });

async function setup(t, { action = 'install', decision = 'allow', receipt = {}, duplicate = false, retry = false,
  changeAuthority = false, failActivation = false, explicit, unsuccessful, sibling, rediscover = false } = {}) {
  const sessionId = 'session:setup', journal = new InMemoryCommandJournal(), requests = [], preparations = [], calls = [];
  await createSession(journal, sessionId, [workspaceBinding]);
  const name = 'plugin.' + action, wire = 'plugin_' + action;
  const search = { ...tool('plugin.search'), inputSchema: { type: 'object', properties: { query: { type: 'string' } } } };
  const base = fakeRunPreparation({ tools: [search, tool(name)], contextWindowTokens: 32000 });
  const port = { ...base.port, async prepare(input) {
    if (input.modelActivation) {
      preparations.push(input);
      if (explicit && explicit !== 'success' && input.pluginSelections.length > 1) {
        throw new LoopFailure(explicit, 'Could not prepare the explicit set');
      }
      if (failActivation) throw new Error('Fixture reader failed to load');
    }
    const prepared = await base.port.prepare(input);
    if (input.pluginSelections?.some(s => s.uri === uri)) {
      const runtime = prepared.runtimeSnapshot;
      runtime.kernelCatalogSnapshotRef = 'catalog:after';
      runtime.tools.push({ ...tool('fixture.read'), origin: 'extension', pluginUri: uri,
        inputSchema: { type: 'object', required: ['source'], additionalProperties: false,
          properties: { source: { type: 'string' }, slice: { type: 'integer' } } } });
      runtime.providerToolAliases.push({ canonicalName: 'fixture.read', wireName: 'fixture_read' });
    }
    return prepared;
  } };
  const kernel = emptyKernel({ async execute(request) {
    if (rediscover && request.toolName === search.name) {
      const id = request.input.query === 'fixture' ? registrationId : 'native:second';
      return completedExecutionReply(request, { plugins: [], total: 0,
        details: { setup: { tool: name, registrationId: id, action }, recovery: 'Request approval now.' } });
    }
    calls.push(request);
    assert.equal(request.toolName, name);
    const authority = request.nonWorkspaceAuthority;
    if (!authority) return { schemaVersion: 'achbit.kernel-reply', type: 'tool.execution',
      requestId: request.requestId, callId: request.callId, status: 'approvalRequired',
      preview: { summary: name, logicalTargets: [registrationId], effects: ['external'] } };
    const reply = completedExecutionReply(request, { action, registrationId, uri, operationId: 'op:fixture', status: 'succeeded', ...receipt });
    reply.record.preparedEffect.providerRef = 'achbit:product';
    reply.record.authority = { ...authority, source: 'user', ...(changeAuthority ? { authorityId: 'other' } : {}) };
    if (unsuccessful) {
      reply.status = reply.record.outcome = unsuccessful;
      if (unsuccessful !== 'cancelled') reply.record.error = { code: 'plugin_setup_failed', message: 'Plugin marketplace HTTP 503' };
      delete reply.record.output;
    }
    if (authority.decision === 'deny') {
      reply.status = reply.record.outcome = 'denied';
      delete reply.record.output;
    }
    return reply;
  } });
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    requests.push(request);
    const send = callId => providerEvent(request.requestId, 'tool.call', { callId, name: wire, input: { registrationId } });
    const lookup = (callId, query) => providerEvent(request.requestId, 'tool.call', { callId, name: 'plugin_search', input: { query } });
    if (rediscover && requests.length === 1) yield lookup('native:first', 'fixture');
    else if (requests.length === (rediscover ? 2 : 1)) {
      yield send('native:setup');
      if (duplicate) yield send('native:duplicate');
      if (sibling) yield providerEvent(request.requestId, 'tool.call', {
        callId: 'native:other', name: wire, input: { registrationId: 'native:second' } });
      if (explicit) yield providerEvent(request.requestId, 'tool.call', {
        callId: 'native:activate', name: 'plugin_activate', input: { pluginUris: [uri, 'plugin://other@local'] } });
    } else if (rediscover && requests.length === 3) {
      yield lookup('native:again', 'fixture');
      yield lookup('native:independent', 'second');
    } else if (retry && requests.length === 2) yield send('native:retry');
    else yield providerEvent(request.requestId, 'text.delta', { text: 'Done' });
    yield providerEvent(request.requestId, 'completed', {});
  } }, kernel, port, 'setup');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:start', 'Read the source.'));
  const before = await waitForProjection(actor, s => s.pendingApproval || s.run?.status === 'failed');
  assert.ok(before.pendingApproval, JSON.stringify(before.terminalError));
  assert.equal(preparations.length, 0);
  const { runId, callId, approvalId } = before.pendingApproval;
  await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'approval.respond', sessionId, commandId: 'command:decision',
    runId, callId, approvalId, decision });
  const after = await waitForProjection(actor, s => ['completed', 'failed'].includes(s.run?.status)
    || s.pendingApproval && s.pendingApproval.approvalId !== approvalId);
  const events = await readEvents(journal, sessionId);
  assert.equal(events.filter(e => e.type === 'approval.requested').length, 1);
  assert.equal(after.run.status, failActivation ? 'failed' : 'completed', JSON.stringify(after.terminalError));
  assert.equal(calls.length, 2);
  return { requests, preparations, events, after };
}

for (const action of ['install', 'enable']) test(action + ' refreshes bindings before the next model request without a synthetic provider tool call', async t => {
  const { requests, preparations, events } = await setup(t, { action });
  assert.equal(preparations.length, 1);
  assert.deepEqual(preparations[0].pluginSelections.map(p => p.uri), [uri]);
  assert.equal(requests.length, 2);
  assert.ok(requests[1].tools.some(tool => tool.name === 'fixture_read'));
  assert.match(requests[1].tools.find(tool => tool.name === 'plugin_activate').description, /already callable.*without activating/i);
  assert.deepEqual(requests[1].messages.filter(m => m.role === 'tool').map(m => m.providerCallId), ['native:setup']);
  const result = JSON.parse(requests[1].messages.find(m => m.providerCallId === 'native:setup').content);
  assert.match(result.nextStep, /fixture_read/);
  assert.deepEqual(result.inputFields, { allowed: ['slice', 'source'], required: ['source'] });
  assert.equal(events.find(e => e.type === 'tool.completed').payload.record.output.nextStep, undefined);
  assert.equal(events.filter(e => e.type === 'run.tools.prepared').length, 1);
  assert.equal(events.some(e => e.type === 'session.plugins.requested'), false);
});

for (const [options, reason] of [[{ decision: 'deny' }, /user declined/i], [{ unsuccessful: 'failed' }, /did not return a success receipt/i]]) {
  test('repeat discovery preserves history and offers only independent targets after ' + (options.decision ?? options.unsuccessful), async t => {
    const { requests, events } = await setup(t, { ...options, rediscover: true });
    const result = (request, id) => JSON.parse(request.messages.find(m => m.role === 'tool' && m.providerCallId === id).content);
    const last = requests.at(-1);
    const first = result(requests[1], 'native:first');
    assert.equal(first.details.setup.registrationId, registrationId);
    assert.equal(first.details.setup.tool, 'plugin_install');
    assert.deepEqual(result(last, 'native:first'), first);
    const repeated = result(last, 'native:again');
    assert.equal(repeated.details.setup, undefined);
    assert.match(repeated.details.recovery, reason);
    if (options.decision === 'deny') {
      const denied = result(last, 'native:setup');
      assert.match(denied.recovery, /declined.*installation/i);
      assert.match(denied.recovery, /unverified.*untried/i);
      assert.match(denied.recovery, /user-supplied.*location/i);
      assert.match(denied.recovery, /already.*available.*authorized/i);
      assert.match(denied.recovery, /no shell probes/i);
      assert.match(denied.recovery, /permission was not granted.*your decision/i);
      assert.match(denied.recovery, /do not.*paste.*upload/i);
      assert.equal(repeated.details.recovery, denied.recovery);
    }
    assert.equal(result(last, 'native:independent').details.setup.registrationId, 'native:second');
    const searches = events.filter(e => e.type === 'tool.completed' && e.payload.record.toolName === 'plugin.search');
    assert.equal(searches.filter(e => e.payload.record.output.details.setup.registrationId === registrationId).length, 2);
  });
}

test('task guidance distinguishes each declined registration from approved failures across continuations', async t => {
  const { events } = await setup(t, { decision: 'deny' });
  const denied = events.find(e => e.type === 'tool.completed');
  const runtime = events.find(e => e.type === 'run.started').payload.runtimeSnapshot;
  const failed = structuredClone(denied);
  failed.payload.record.input.registrationId = 'native:second';
  failed.payload.record.authority.decision = 'allow';
  failed.payload.record.outcome = 'failed';
  const runId = 'run:continued';
  const historyEvents = [...events, failed, { type: 'run.started', runId, payload: { continuation: { runId: denied.runId } } }];
  const { request } = await buildAgentProviderRequest({ sessionId: denied.sessionId, runId, runtime, events: [], historyEvents,
    workspaceBindings: [workspaceBinding], providerRequestId: 'request:next', responseConstraint: 'normal' });
  const guidance = request.messages.find(m => m.role === 'system' && /plugin decision is final/i.test(m.content));
  assert.match(guidance.content, /native:fixture.*declined/i);
  assert.match(guidance.content, /native:second.*approved.*no success receipt/i);
  assert.match(guidance.content, /other plugins.*permissions/i);
  assert.match(guidance.content, /user-supplied.*location/i);
  assert.match(guidance.content, /display name.*registration IDs.*paths/i);
  assert.match(guidance.content, /do not probe.*shell/i);
});

test('a rejected setup is final for this target in the same run, including repeated and sibling calls', async t => {
  const { requests, preparations } = await setup(t, { decision: 'deny', duplicate: true, retry: true });
  assert.equal(preparations.length, 0);
  const replies = requests.at(-1).messages.filter(m => m.role === 'tool');
  // Input validation settles before the independent, approved Kernel call.
  assert.deepEqual(replies.map(r => [r.providerCallId, r.toolOutcome]), [
    ['native:duplicate', 'inputRejected'], ['native:setup', 'denied'], ['native:retry', 'inputRejected'],
  ]);
  assert.match(replies[1].content, /do not ask/i);
  assert.match(replies[2].content, /do not ask/i);
  const hasDenial = request => request.messages.some(m => m.role === 'system' && /plugin decision is final/i.test(m.content));
  assert.deepEqual(requests.map(hasDenial), [false, true, true]);
});

test('plugin denials are scoped to the user decision, run and registration', async t => {
  const { setupBarrier, setupRequestError } = await import('../dist/local-agent/pluginSetup.js');
  const { events } = await setup(t, { decision: 'deny' });
  const denied = events.find(e => e.type === 'tool.completed');
  const { runId } = denied;
  assert.equal(setupBarrier(events, runId)?.code, 'plugin_setup_declined');
  assert.equal(setupBarrier(events, 'other'), undefined);
  assert.equal(setupRequestError(events, runId, [], 'plugin.enable', 'native:second'), undefined);
  assert.equal(setupRequestError(events, runId, [], 'plugin.enable', registrationId)?.code, 'plugin_setup_declined');
  const start = (id, prior) => ({ type: 'run.started', runId: id, payload: { continuation: prior && { runId: prior } } });
  const continued = [...events, start('retry1', runId), start('retry2', 'retry1')];
  assert.equal(setupRequestError(continued, 'retry2', [], 'plugin.install', registrationId)?.code, 'plugin_setup_declined');
  assert.equal(setupBarrier([...continued, start('fresh')], 'fresh'), undefined);
  const policy = structuredClone(denied);
  policy.payload.record.authority.source = 'kernel';
  assert.equal(setupBarrier([policy], runId), undefined);
  assert.equal(setupRequestError([policy], runId, [], 'plugin.install', registrationId), undefined);
});

for (const [label, options] of [['cancelled', { receipt: { status: 'cancelled' } }],
  ['mismatched registration', { receipt: { registrationId: 'native:other' } }], ['wrong authority', { changeAuthority: true }]]) {
  test('no automatic activation for ' + label, async t => {
    const { requests, preparations } = await setup(t, options);
    assert.equal(preparations.length, 0);
    assert.ok(!requests[1].tools.some(tool => tool.name === 'fixture_read'));
  });
}

test('a failed automatic preparation preserves the successful install and original error', async t => {
  const { events, after, requests } = await setup(t, { failActivation: true });
  assert.match(after.terminalError.message, /Fixture reader failed to load/);
  assert.equal(requests.length, 1);
  assert.equal(events.find(e => e.type === 'tool.completed').payload.record.output.status, 'succeeded');
  assert.equal(events.some(e => e.type === 'run.tools.prepared'), false);
});

for (const [explicit, status, count] of [['success', 'activated', 1], ['plugin_selection_unavailable', 'failed', 2],
  ['plugin_activation_outcome_unknown', 'indeterminate', 1]]) {
  test('mixed setup and explicit activation with ' + explicit, async t => {
    const { requests, preparations, events } = await setup(t, { explicit });
    assert.equal(preparations.length, count);
    const activated = status !== 'indeterminate';
    assert.equal(requests[1].tools.some(tool => tool.name === 'fixture_read'), activated);
    assert.equal(events.filter(e => e.type === 'run.tools.prepared').length, Number(activated));
    if (count === 2) assert.deepEqual(preparations[1].pluginSelections.map(p => p.uri), [uri]);
    const result = events.find(e => ['session.plugins.activated', 'session.plugins.failed'].includes(e.type));
    assert.equal(result.payload.outcome ?? 'activated', status);
    assert.deepEqual(requests[1].messages.filter(m => m.role === 'tool').map(m => m.providerCallId).sort(),
      ['native:activate', 'native:setup']);
  });
}

test('a setup receipt must belong to the current provider batch after recovery', async t => {
  const { approvedSetup } = await import('../dist/local-agent/pluginSetup.js');
  const { events } = await setup(t);
  const done = events.find(e => e.type === 'tool.completed');
  const { runId, callId, sequence } = done;
  const request = events.find(e => e.type === 'context.composed' && e.payload.purpose === 'agent');
  const runtime = events.find(e => e.type === 'run.started').payload.runtimeSnapshot;
  const turn = { orderedCallIds: [callId] };
  const snapshot = { events: events.filter(e => e.sequence <= sequence), state: {
    runRuntimeSnapshots: { [runId]: runtime }, runToolViews: {}, providerTurns: { [request.payload.providerRequestId]: turn },
  } };
  assert.deepEqual(approvedSetup(snapshot, runId, sequence - 1).pluginUris, [uri]);
  assert.equal(approvedSetup(snapshot, runId, sequence), undefined);
  turn.orderedCallIds = ['other'];
  assert.equal(approvedSetup(snapshot, runId, 0), undefined);
  turn.orderedCallIds = [callId];
  snapshot.events.push({ type: 'run.host.rebound', runId });
  assert.equal(approvedSetup(snapshot, runId, 0), undefined);
});

for (const unsuccessful of ['failed', 'cancelled', 'indeterminate']) {
  test('an approved but ' + unsuccessful + ' operation does not prompt again or mask its outcome', async t => {
    const { preparations, events, requests } = await setup(t, { unsuccessful, retry: true });
    assert.equal(preparations.length, 0);
    const result = events.find(e => e.type === 'tool.completed').payload.record;
    assert.equal(result.outcome, unsuccessful);
    if (unsuccessful === 'cancelled') assert.equal('error' in result, false);
    else assert.equal(result.error.message, 'Plugin marketplace HTTP 503');
    const replies = requests.at(-1).messages.filter(m => m.role === 'tool');
    assert.deepEqual(replies.map(m => m.toolOutcome), [unsuccessful, 'inputRejected']);
    const outcome = JSON.parse(replies[0].content);
    assert.match(outcome.recovery, /do not.*retry.*report.*original/i);
    if (unsuccessful !== 'cancelled') assert.equal(outcome.error.message, 'Plugin marketplace HTTP 503');
    assert.match(replies[1].content, /plugin_setup_already_attempted/);
    assert.doesNotMatch(replies[1].content, /user declined/i);
  });
}

test('a second enable requires fresh discovery after the first change without a wasted approval', async t => {
  const { requests, preparations, events } = await setup(t, { action: 'enable', sibling: true });
  assert.equal(preparations.length, 1);
  assert.ok(requests[1].tools.some(tool => tool.name === 'fixture_read'));
  const other = requests[1].messages.find(m => m.providerCallId === 'native:other' && m.role === 'tool');
  assert.equal(other.toolOutcome, 'inputRejected');
  assert.match(other.content, /plugin_setup_refresh_required/);
  assert.match(other.content, /plugin.search/);
  assert.equal(events.filter(e => e.type === 'approval.requested').length, 1);
});

test('denial of enable uses the actual action in both result and retry barrier', async t => {
  const { setupBarrier } = await import('../dist/local-agent/pluginSetup.js');
  const { requests, events } = await setup(t, { action: 'enable', decision: 'deny' });
  const denied = JSON.parse(requests.at(-1).messages.find(m => m.role === 'tool' && m.providerCallId === 'native:setup').content);
  assert.match(denied.recovery, /declined.*enabling/i);
  assert.match(denied.recovery, /unverified.*untried/i);
  assert.equal(setupBarrier(events, events.find(e => e.type === 'tool.completed').runId, registrationId).message, denied.recovery);
});

for (const action of ['install', 'enable']) test('reassessment refreshes cancelled ' + action + ' offers only', async t => {
  const { runtimeSnapshot } = await import('./local-agent-fixtures.mjs');
  const { shell } = await import('./support/reviewerFixture.mjs');
  const { events } = await setup(t, { action, decision: 'deny' });
  const old = events.find(e => e.type === 'tool.requested');
  const gate = events.find(e => e.type === 'approval.requested');
  const denied = events.find(e => e.type === 'tool.completed');
  const cancelled = { type: 'tool.not-executed', runId: old.runId, callId: old.callId,
    payload: { attemptId: old.payload.attemptId, reason: 'cancelled' } };
  const runId = 'run:reassess';
  const start = { type: 'run.started', runId, payload: { reassessedRunId: old.runId } };
  const compose = async (before, after = [], current = runId) => {
    const runtime = runtimeSnapshot(current, { tools: [tool('plugin.search'), tool('plugin.' + action), shell] });
    const { request } = await buildAgentProviderRequest({ sessionId: old.sessionId, runId: current, runtime, events: [],
      historyEvents: [...before, start, ...after], workspaceBindings: [workspaceBinding],
      providerRequestId: 'request:recheck', responseConstraint: 'normal' });
    assert.ok(request.tools.some(tool => tool.name === 'bash'));
    return request.messages;
  };
  const request = async (...args) => (await compose(...args)).filter(m => m.role === 'system').map(m => m.content).join(' ');
  const pending = [old, gate, cancelled];
  const latest = (await compose(pending)).at(-1);
  assert.equal(latest.role, 'user');
  assert.match(latest.content, /reassess.*plugin_search/i);
  assert.doesNotMatch((await compose(events)).at(-1).content, /\/reassess/);
  const { events: lookups } = await setup(t, { action, rediscover: true });
  const fresh = lookups.find(e => e.type === 'tool.completed' && e.payload.record.toolName === 'plugin.search');
  assert.ok(fresh);
  const discovered = structuredClone(fresh);
  discovered.runId = runId;
  const record = discovered.payload.record;
  record.kernelCatalogSnapshotRef = runtimeSnapshot(runId).kernelCatalogSnapshotRef;
  assert.doesNotMatch((await compose(pending, [discovered])).at(-1).content, /\/reassess/);
  const offer = (await compose(pending, [discovered])).at(-1);
  assert.match(offer.content, /unanswered.*setup.tool.*approval card/i);
  assert.match(offer.content, /do not.*search.*shell/i);
  assert.doesNotMatch(offer.content, /plugin_search/);
  const empty = structuredClone(discovered);
  empty.payload.record.output = { plugins: [], total: 0 };
  assert.doesNotMatch((await compose(pending, [empty])).at(-1).content, /unanswered.*setup.tool/i);
  assert.doesNotMatch((await compose(pending, [discovered, { ...denied, runId }])).at(-1).content, /unanswered.*setup.tool/i);
  const unavailable = structuredClone(discovered);
  unavailable.payload.record.output.details.setup = { action: 'check', registrationId };
  assert.doesNotMatch((await compose(pending, [unavailable])).at(-1).content, /unanswered.*setup.tool/i);
  assert.match((await compose(pending, [empty, discovered])).at(-1).content, /unanswered.*setup.tool/i);
  const sibling = structuredClone(discovered);
  sibling.payload.record.output.details.setup.registrationId = 'native:second';
  assert.match((await compose(pending, [sibling])).at(-1).content, /\/reassess/);
  const expired = structuredClone(discovered);
  expired.payload.record.kernelCatalogSnapshotRef = 'kernel-catalog:expired';
  assert.match((await compose(pending, [expired])).at(-1).content, /\/reassess/);
  const guidance = await request(pending);
  assert.match(guidance, /old plugin offer.*not.*refus/i);
  assert.match(guidance, /plugin_search.*once.*fresh/i);
  assert.match(guidance, /setup.tool.*approval card/i);
  assert.match(guidance, /shell/i);
  assert.doesNotMatch(await request([old, gate]), /old plugin offer/i);
  assert.doesNotMatch(await request([old, { ...gate, callId: 'other' }, cancelled]), /old plugin offer/i);
  assert.doesNotMatch(await request([old, gate, { ...cancelled, payload: { ...cancelled.payload, reason: 'dependencyFailed' } }]), /old plugin offer/i);
  const resolved = events.find(e => e.type === 'approval.resolved');
  assert.doesNotMatch(await request([old, gate, resolved, cancelled]), /old plugin offer/i);
  assert.doesNotMatch(await request([{ ...old, payload: { ...old.payload, toolName: 'bash' } }, gate, cancelled]), /old plugin offer/i);
  const priorDecision = await request(events);
  assert.match(priorDecision, /declined by the user/);
  assert.doesNotMatch(priorDecision, /old plugin offer/i);
  const freshDecision = await request(pending, [{ ...denied, runId }]);
  assert.match(freshDecision, /declined by the user/);
  assert.doesNotMatch(freshDecision, /old plugin offer/i);
  const resume = { type: 'run.started', runId: 'resume', payload: { continuation: { runId } } };
  assert.match((await compose(pending, [discovered, resume], resume.runId)).at(-1).content, /\/reassess/);
  const again = { type: 'run.started', runId: 'again', payload: { continuation: { runId: resume.runId } } };
  assert.match(await request(pending, [resume, again], again.runId), /old plugin offer.*plugin_search/i);
  const { events: approved } = await setup(t, { action });
  const success = approved.find(e => e.type === 'tool.completed');
  assert.doesNotMatch(await request(pending, [resume, { ...success, runId: resume.runId }, again], again.runId), /old plugin offer/i);
  const stopped = await request(pending, [{ ...denied, runId }, resume], resume.runId);
  assert.match(stopped, /declined by the user/);
  assert.doesNotMatch(stopped, /old plugin offer/i);
  assert.doesNotMatch(await request(pending, [{ type: 'run.started', runId: 'next', payload: {} }], 'next'), /old plugin offer/i);
});
