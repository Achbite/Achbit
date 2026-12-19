import test from 'node:test';
import assert from 'node:assert/strict';
import { loadGuiModule, loadGuiModules } from './gui-projection-contract.mjs';

test('direct component action uses mounted owner, awaits it, and records its actual result', async t => {
  const { createDebugUiRegistry } = await loadGuiModule(t, '/src/debug/registry.ts');
  const registry = createDebugUiRegistry();
  let release;
  const owner = new Promise(resolve => { release = resolve; });
  let submitted = 0;
  const remove = registry.register('composer', { slot: 'composer.actions', pluginId: 'builtin:regions', read: () => ({ draft: 'hello' }), actions: () => ({ submitDraft: async () => { submitted++; return await owner; } }) });
  let finished = false;
  const result = registry.call('composer', 'submitDraft', []).then(value => { finished = true; return value; });
  await Promise.resolve();
  assert.equal(finished, false);
  assert.equal(submitted, 1);
  release({ accepted: true });
  assert.deepEqual(await result, { result: { accepted: true }, completion: 'handler-resolved', businessCompletion: 'not-asserted' });
  const rows = registry.measurements();
  assert.equal(rows.records[0].event, 'submitDraft');
  assert.ok(rows.records[0].durationMs >= 0);
  assert.equal(registry.measurements().records.length, 0);
  remove();
  await assert.rejects(registry.call('composer', 'submitDraft', []), /not_mounted/);
});

test('semantic inputs keep their originating IDs, drop undeclared content and share the bounded drain', async t => {
  const { createDebugUiRegistry } = await loadGuiModule(t, '/src/debug/registry.ts');
  const registry = createDebugUiRegistry();
  const fields = { submissionId: 'submit:A', sessionId: 'A', commandId: 'cmd:A', source: 'keydown',
    text: 'private draft', payload: { authorization: 'secret' }, revision: Infinity };
  for (let i = 0; i < 4097; i++) registry.observe('conversation.composer', 'send.command', fields);
  const { records, coverage, dropped } = registry.measurements();
  assert.equal(coverage, 'incomplete');
  assert.equal(dropped, 1);
  assert.equal(records.length, 4096);
  assert.equal(records[0].outcome, 'observed');
  assert.deepEqual(records[0].observation, { submissionId: 'submit:A', sessionId: 'A', commandId: 'cmd:A', source: 'keydown' });
  assert.equal(records[0].durationMs, undefined, 'an observed boundary has no measured duration');
  assert.deepEqual(registry.measurements(), { records: [], coverage: 'complete-since-last-read', dropped: 0 });
});

test('component schema rejects arbitrary methods and bad inputs; original owner failures remain failures', async t => {
  const { createDebugUiRegistry } = await loadGuiModule(t, '/src/debug/registry.ts');
  const registry = createDebugUiRegistry();
  let calls = 0;
  registry.register('editor', { slot: 'composer.layout', pluginId: null, read: () => null, actions: () => ({
    updateDraft: value => { calls++; if (value === 'invalid') throw new Error('owner refused input'); },
    exec: () => { calls++; },
  }) });
  await assert.rejects(registry.call('editor', 'exec', []), /invalid_arguments/);
  await assert.rejects(registry.call('editor', 'updateDraft', [123]), /invalid_arguments/);
  assert.equal(calls, 0);
  await assert.rejects(registry.call('editor', 'updateDraft', ['invalid']), /owner refused input/);
  assert.equal(registry.measurements().records[0].outcome, 'failed');
  const result = await registry.call('editor', 'updateDraft', ['text']);
  assert.equal(result.completion, 'handler-returned');
  assert.equal(result.businessCompletion, 'not-asserted');
});

test('usage visibility accepts only a string before calling the widget', async t => {
  const { createDebugUiRegistry } = await loadGuiModule(t, '/src/debug/registry.ts');
  const registry = createDebugUiRegistry();
  const values = [];
  registry.register('usage', { slot: 'usage.widget', pluginId: null, read: () => null,
    actions: () => ({ setUsageVisibility: value => values.push(value) }) });
  const setVisibility = value => registry.call('usage', 'setUsageVisibility', [value]);
  await assert.rejects(setVisibility(['hidden']), /debug_component_invalid_arguments/);
  await assert.rejects(setVisibility('invisible'), /debug_component_invalid_arguments/);
  assert.deepEqual(values, []);
  for (const value of ['summary', 'collapsed', 'hidden']) await setVisibility(value);
  assert.deepEqual(values, ['summary', 'collapsed', 'hidden']);
});

test('component owner publishes availability and verifies its own completion', async t => {
  const { createDebugUiRegistry } = await loadGuiModule(t, '/src/debug/registry.ts');
  const registry = createDebugUiRegistry();
  let busy = true, loaded = null;
  registry.register('navigation', { slot: 'navigation', pluginId: null,
    read: () => ({ loaded }),
    actionStates: () => ({ activateSession: { unavailableReason: busy ? 'navigation_busy' : null, completion: 'session-loaded' } }),
    actions: () => ({ activateSession: async id => {
      if (id === 'missing') throw new Error('session_not_found');
      loaded = id;
    } }),
  });
  assert.equal(registry.list()[0].actions[0].availability, 'unavailable');
  await assert.rejects(registry.call('navigation', 'activateSession', ['one']), /navigation_busy/);
  assert.equal(loaded, null);
  busy = false;
  assert.equal(registry.list()[0].actions[0].availability, 'available');
  const result = await registry.call('navigation', 'activateSession', ['one']);
  assert.equal(result.businessCompletion, 'session-loaded');
  assert.equal(loaded, 'one');
  await assert.rejects(registry.call('navigation', 'activateSession', ['missing']), /session_not_found/);
  busy = true;
  await assert.rejects(registry.call('navigation', 'activateSession', ['two']), /navigation_busy/);
  assert.equal(loaded, 'one');
});

test('ordinary run timing displays recorded response duration and omits unrecorded duration', async t => {
  const { RunTiming } = await loadGuiModule(t, '/src/components/local-agent/RunTiming.tsx');
  const text = value => Array.isArray(value) ? value.map(text).join(' ') : value && typeof value === 'object' ? text(value.props?.children) : String(value ?? '');
  assert.equal(RunTiming({ timing: undefined, language: 'en-US' }), null);
  assert.equal(RunTiming({ timing: { firstResponseAt: '2' }, language: 'en-US' }), null);
  const timing = { runId: 'run', clockDomain: 'session', acceptedAt: '1', startedAt: '1', firstResponseAt: '2', firstResponseKind: 'tool', firstResponseMs: 125, settledAt: '3', totalMs: 2500, responseElapsedMs: 2375, coverage: 'complete' };
  const rendered = text(RunTiming({ timing, language: 'en-US' }));
  assert.match(rendered, /Time 2.4s/);
  assert.doesNotMatch(rendered, /2500|Total time|First text/);
});

test('run duration accompanies the existing process toggle without adding a footer or changing message anchors', async t => {
  const previousSelf = globalThis.self;
  globalThis.self = {};
  t.after(() => { if (previousSelf === undefined) delete globalThis.self; else globalThis.self = previousSelf; });
  const [{ ConversationTranscript }, { ConversationLayoutCache }] = await loadGuiModules(t, [
    '/src/components/local-agent/ConversationTranscript.tsx', '/src/components/local-agent/conversationVirtualizer.ts',
  ]);
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const messages = ['user', 'assistant', 'assistant'].map((role, index) => ({ type: 'message', sequence: index === 0 ? 0 : index + 2, streamId: `stream:${index}`,
    value: { messageId: `message:${index}`, runId: 'run:timing', role, content: `Content ${index}`, filesystemReferences: [] } }));
  const narrative = { type: 'narrative', sequence: 2, streamId: 'stream:process', value: { narrativeId: 'narrative:process', runId: 'run:timing', content: 'Working', filesystemReferences: [] } };
  const activity = { activityId: 'activity:timing', runId: 'run:timing', sequence: 1, kind: 'tool',
    status: 'completed', label: 'fs.read', callId: 'call:timing', tool: { operation: 'fs.read', resources: [] } };
  const tools = { type: 'toolGroup', sequence: 1, groupId: 'group:timing', values: [activity] };
  const items = [messages[0], tools, narrative, ...messages.slice(1)];
  const html = renderToStaticMarkup(createElement(ConversationTranscript, {
    layoutCache: new ConversationLayoutCache(), language: 'zh-CN', loading: false, displaySettledRunIds: new Set(['run:timing']), onDisplayed() {},
    projection: { sessionId: 'session:timing', run: null, plans: [], activities: [], fileChangeRounds: [], artifacts: [], queuedInputs: [],
      runTimings: [{ runId: 'run:timing', clockDomain: 'session', acceptedAt: '1', firstResponseAt: '2', firstResponseKind: 'text', responseElapsedMs: 689000, coverage: 'complete' }] },
    hasConversationContent: true, draftItems: [], conversationItems: items,
    presentation: { content: id => id },
    viewport: { bodyRef: { current: null }, transcriptRef: { current: null }, messageEndRef: { current: null }, followingLatest: true, setLatestFollowMode() {}, preserveReadingPosition() {}, scrollToAnchor() {} },
    openWorkspaceResource() {}, setUiActionError() {},
  }));
  assert.equal((html.match(/用时 11m 29s/g) ?? []).length, 1, 'recorded run duration appears once');
  const disclosure = html.match(/<button\b[^>]*data-conversation-anchor="run:timing:disclosure"[^>]*>/)?.[0];
  assert.ok(disclosure, 'the existing process action remains available');
  assert.match(disclosure, /aria-expanded="false"/);
  const timingPosition = html.indexOf('用时 11m 29s');
  assert.ok(timingPosition > html.indexOf('data-conversation-anchor="run:timing:disclosure"')
    && timingPosition < html.indexOf('data-conversation-anchor="stream:1"'), 'duration stays with the process disclosure before the answer');
  assert.deepEqual([...html.matchAll(/data-conversation-anchor="([^"]+)"/g)].map(match => match[1]), ['stream:0', 'run:timing:disclosure', 'group:timing', 'stream:process', 'stream:1', 'stream:2']);
  assert.doesNotMatch(html, /:file-changes/);
});
