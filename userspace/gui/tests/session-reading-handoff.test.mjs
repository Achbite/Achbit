import { reader, history } from './complete-reading-fixture.mjs';
import { waitUntil } from '../../session-core/tests/local-agent-fixtures.mjs';
import assert from 'node:assert/strict';
import test from 'node:test';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { emptySessionState, projectSession } from '../../session-core/dist/index.js';
import { findReactElement, installGuiFetch, loadGuiModelStore, loadGuiModules } from './gui-projection-contract.mjs';

// The real Panel, Transcript and store. Rendering is not a WebView timing measurement.
async function screen(t) {
  const previous = [globalThis.self, globalThis.sessionStorage];
  globalThis.self = {}; globalThis.sessionStorage = { getItem: () => null, removeItem() {} };
  t.after(() => { for (const [i, key] of ['self', 'sessionStorage'].entries()) {
    if (previous[i] === undefined) delete globalThis[key]; else globalThis[key] = previous[i];
  } });
  const [{ default: Panel }, { ConversationBodies }, { ConversationDisplayProvider }, { useLocalAgentStore: store }] = await loadGuiModules(t, [
    '/src/components/local-agent/LocalAgentPanel.tsx', '/src/components/local-agent/ConversationBodies.tsx',
    '/src/components/local-agent/ConversationDisplayProvider.tsx', '/src/state/localAgentStore.ts']);
  return { store, render() {
    Object.assign(store.getInitialState(), store.getState());
    function Probe() {
      return findReactElement(Panel({}), n => n.type === ConversationBodies);
    }
    const html = renderToStaticMarkup(createElement(ConversationDisplayProvider, null, createElement(Probe)));
    assert.match(html, /class="local-agent__body"/);
    return { html };
  } };
}

const ok = data => Response.json({ ok: true, data });
const snapshot = (id, revision = 7) => ({ ...projectSession(emptySessionState(id)), revision });
function held() { let release; const promise = new Promise(done => { release = done; }); return { promise, release }; }

test('one complete read renders committed formatted text and supplies its controls',async t=>{
  const {store,render}=await screen(t),p=history('session:formal',1);
  p.messages[1].content='**Folder A**';const requests=[]; installGuiFetch(t,async url=>{ requests.push(url.pathname.split('/').at(-1)); return ok(p); });
  store.setState({catalog:{projects:[],sessions:[{id:p.sessionId,createdAt:'date',title:'History'}]}});
  await store.getState().activateSession(p.sessionId);const {html}=render();assert.match(html,/<strong>Folder A<\/strong>/);assert.deepEqual(store.getState().projection.messages,p.messages);
  assert.deepEqual(requests,['projection']);
});
test('a known conversation leaves the reading surface interactive during independent layout preparation',async t=>{
  const {store,render}=await screen(t),p=history('session:target');
  store.setState({sessionId:p.sessionId,projection:p,loading:false});
  const {html}=render();assert.match(html,/assistant 5/);assert.doesNotMatch(html,/inert=""|opening-preview/);
});
test('two concurrent opens of the same identity share one complete read',async t=>{
  const p=history('a'),held=Promise.withResolvers(),f=await reader(t,[p],()=>held.promise);
  const a=f.open('a'),b=f.open('a');assert.equal(f.reads().length,1);held.resolve(p);await Promise.all([a,b]);assert.equal(f.store.getState().projection.sessionId,'a');
});
test('continuous observation reuses a settled snapshot and disconnection invalidates it',async t=>{
  const p=history('a'),q=history('b'),f=await reader(t,[p,q]);await f.open('a');await f.open('b');await f.open('a');
  assert.equal(f.reads().length,2);await f.open('b');f.store.getState().observeHistory('closed');await f.open('a');assert.equal(f.reads().length,3);
});
test('visited reading surfaces share the snapshot LRU and drop invalidated histories', async t => {
  const histories = Array.from({ length: 7 }, (_, index) => history(`session:recent-${index}`, 1));
  const fixture = await reader(t, histories);
  const ids = () => fixture.store.getState().retainedProjections().map(view => view.sessionId);
  const [first, second] = histories;
  for (const item of histories.slice(0, 6)) await fixture.open(item.sessionId);
  await fixture.open(first.sessionId);
  await fixture.open(histories[6].sessionId);
  assert.equal(ids().length, 6);
  assert.ok(ids().includes(first.sessionId));
  assert.ok(!ids().includes(second.sessionId));
  fixture.store.getState().observeHistory('change', first.sessionId);
  assert.ok(!ids().includes(first.sessionId));
  fixture.store.getState().observeHistory('closed');
  assert.deepEqual(ids(), []);
});
for (const changed of [false, true]) test(`return to a live body displays A before revalidation and shares its read (changed=${changed})`, async t => {
  const a = history('a', 1), b = history('b', 1);
  a.run.status = 'running';
  a.assistantDraft = { runId: a.run.runId, turnId: 'turn:live', blocks: [{ kind: 'message', streamId: 'stream:live', content: 'before' }] };
  const later = structuredClone(a); later.assistantDraft.blocks[0].content = 'same revision, new delta';
  const held = Promise.withResolvers(); let reads = 0;
  const f = await reader(t, [a, b], id => id === 'b' ? b : ++reads === 1 ? a : held.promise);
  const last = (await f.open('a')).projection;
  await f.open('b');
  if (changed) {
    f.store.getState().observeHistory('change', 'a');
    await waitUntil(() => reads === 2, 'A to start reading while B is selected');
    assert.equal(f.store.getState().projection.sessionId, 'b');
  } else assert.equal(reads, 1, 'navigation alone does not read a hidden Session');
  assert.ok(f.store.getState().retainedProjections().includes(last));
  const opening = f.open('a'), polling = f.store.getState().refresh();
  assert.equal(f.store.getState().projection, last);
  assert.equal(f.store.getState().loading, false);
  held.resolve(later); await Promise.all([opening, polling]);
  assert.equal(reads, 2);
  assert.equal(f.store.getState().projection.assistantDraft.blocks[0].content, 'same revision, new delta');
});

test('a change during the return read requires a new sample even at the same revision', async t => {
  const a = history('a', 1), b = history('b', 1); a.run.status = 'waiting';
  const held = Promise.withResolvers(); let reads = 0;
  const later = structuredClone(a); later.messages[1].content = 'after change';
  const f = await reader(t, [a, b], id => id === 'b' ? b : [a, held.promise, later][reads++]);
  await f.open('a'); await f.open('b'); const opening = f.open('a');
  f.store.getState().observeHistory('change', 'a'); held.resolve(a); await opening;
  assert.equal(reads, 3); assert.equal(f.store.getState().projection.messages[1].content, 'after change');
});

test('unfinished cleanup can be retried from the workbench for the same run', async t => {
  const [{ RunFailureDetails }, { useLocalAgentStore: store }] = await loadGuiModules(t, [
    '/src/components/local-agent/RunFailureDetails.tsx', '/src/state/localAgentStore.ts',
  ]);
  const settled = history('session:cleanup', 1);
  const commands = [];
  installGuiFetch(t, (url, init) => {
    if (url.pathname.endsWith('/projection')) return ok(settled);
    assert.ok(url.pathname.endsWith('/commands'));
    const command = JSON.parse(init.body);
    commands.push([command.type, command.sessionId, command.runId]);
    return ok({ schemaVersion: 'achbit.command-reply.v3', commandId: command.commandId,
      sessionId: settled.sessionId, status: 'accepted', revision: settled.revision });
  });
  for (const status of ['releasing', 'releaseFailed']) {
    const view = { ...settled, run: { ...settled.run, status } };
    store.setState({ sessionId: view.sessionId, projection: view, runtimeReady: true });
    let button;
    const errors = [];
    function Panel() {
      const tree = RunFailureDetails({ projection: view, language: 'zh-CN', onError: error => errors.push(error) });
      button = findReactElement(tree, node => node.props.children === '重试释放');
      assert.ok(button, 'the release action is available when cleanup fails');
      return tree;
    }
    renderToStaticMarkup(createElement(Panel));
    await button.props.onClick();
    assert.deepEqual(errors, [null]);
    assert.equal(store.getState().projection.run.status, 'completed');
  }
  assert.deepEqual(commands, Array(2).fill(['run.cancel', settled.sessionId, settled.run.runId]));
  await assert.rejects(store.getState().cancelRun(settled.sessionId, settled.run.runId), /run_not_current/);
  assert.equal(commands.length, 2);
});

test('cached controls cannot stop, continue or approve a successor while the return read is outstanding', async t => {
  const a = history('a'), b = history('b'); a.run.status = 'waiting';
  const later = structuredClone(a); later.run = { ...a.run, runId: 'successor', status: 'running' };
  const held = Promise.withResolvers(); let reads = 0, commands = 0;
  const f = await reader(t, [a, b], id => id === 'b' ? b : ++reads === 1 ? a : held.promise,
    () => { commands++; throw Error('unexpected command'); });
  await f.open('a'); await f.open('b'); const opening = f.open('a');
  const s = f.store.getState(), id = a.run.runId;
  const pending = Promise.allSettled([s.cancelRun('a', id), s.cancelTool('a', id, 'old-call'), s.continueProvider('a', id),
    s.respondApproval('allow', undefined, { sessionId: 'a', runId: id, callId: 'old-call', approvalId: 'old-approval' }),
    s.continueRun('a', id, 'Continue'), s.rebindHost({ hostInstanceId: 'other', windowLabel: 'new' },
      { sessionId: 'a', runId: id, binding: { hostInstanceId: 'old', windowLabel: 'main' } })]);
  assert.equal(commands, 0); held.resolve(later); await opening;
  assert.ok((await pending).every(item => item.status === 'rejected')); assert.equal(commands, 0);
});

test('a temporary error keeps the live body; dismissing it never verifies a stale control', async t => {
  const a = history('a', 1), b = history('b', 1); a.run.status = 'running';
  let reads = 0, commands = 0, restored = false;
  const f = await reader(t, [a, b], id => {
    if (id === 'b') return b;
    if (++reads > 1 && !restored) return new Response('temporary error', { status: 503 });
    return a;
  }, () => { commands++; throw Error('unexpected command'); });
  const last = (await f.open('a')).projection; await f.open('b'); await f.open('a');
  assert.equal(f.store.getState().projection, last);
  assert.equal(f.store.getState().errorSource, 'projection');
  f.store.getState().clearError();
  await assert.rejects(f.store.getState().cancelRun('a', a.run.runId), /503/);
  assert.equal(commands, 0); assert.equal(reads, 3);
  restored = true; await f.open('a'); assert.equal(reads, 4); assert.equal(f.store.getState().error, null);
});

for (const code of [403, 404]) test(`a ${code} withdraws the cached body rather than offering stale controls`, async t => {
  const a = history('a', 1), b = history('b', 1); a.run.status = 'running'; let reads = 0;
  const f = await reader(t, [a, b], id => id === 'b' ? b : ++reads === 1 ? a : new Response(null, { status: code }));
  await f.open('a'); await f.open('b'); await f.open('a');
  assert.equal(f.store.getState().projection, null);
  assert.ok(!f.store.getState().retainedProjections().some(p => p.sessionId === 'a'));
  assert.equal(f.store.getState().errorSource, 'projection');
});

test('the catalog selection can read before an independent statuses request settles',async t=>{
  const p=history('a'),hold=Promise.withResolvers(),f=await reader(t,[p],undefined,async url=>{assert.ok(url.pathname.endsWith('/statuses'));await hold.promise;return ok([])});
  const refreshing=f.store.getState().refresh();await f.open('a');assert.deepEqual(f.store.getState().projection.messages,p.messages);
  hold.resolve();await refreshing;
});
test('child output rail reuses only completed results under the identical retained parent and uninterrupted observation', async t => {
  const [{ childDeliveries }, { useLocalAgentStore: store }] = await loadGuiModules(t, [
    '/src/components/local-agent/useAgentDeliveries.ts', '/src/state/localAgentStore.ts',
  ]);
  store.getState().observeHistory('ready');
  const root = snapshot('session:root'), siblings = ['session:c','session:d'];
  let fail = false; const reads = [];
  const read = async id => { reads.push(id); if (fail) throw Error('child_read_failed');
    return { memberIds: [root.sessionId, ...siblings], childDeliverables: siblings.map(child => ({ artifactId: child, presentationRunId: 'r' })) }; };
  const members = new Set();
  const open = () => childDeliveries(root, siblings, new AbortController().signal, read, members);
  const first = await open(); assert.deepEqual(first.map(x => x.artifactId), siblings);
  assert.deepEqual([...members], siblings, 'only changes from descendants refresh their outputs');
  assert.equal(await open(), first); assert.deepEqual(reads, [root.sessionId]);
  store.getState().observeHistory('change', siblings[0]); fail = true; await assert.rejects(open, /child_read_failed/);
  fail = false; assert.notEqual(await open(), first); assert.deepEqual(reads, [root.sessionId, root.sessionId, root.sessionId]);
});


test('unrelated session updates keep real child outputs warm while parent, descendants and Host gaps invalidate them', async t => {
  const [{ childDeliveries }, { useLocalAgentStore: store }] = await loadGuiModules(t, [
    '/src/components/local-agent/useAgentDeliveries.ts', '/src/state/localAgentStore.ts',
  ]);
  const root = snapshot('session:parent');
  const child = 'session:child', grandchild = 'session:grandchild';
  let reads = 0;
  const read = async () => ({ memberIds: [child, grandchild], childDeliverables: [{ artifactId: 'output-' + ++reads }] });
  const open = (reader = read) => childDeliveries(root, [child], new AbortController().signal, reader);
  const observe = store.getState().observeHistory;
  observe('ready');
  const first = await open();
  observe('change', 'session:unrelated');
  assert.equal(await open(), first, 'unrelated work must not discard completed outputs');
  observe('change', grandchild);
  const second = await open();
  assert.notEqual(second, first);
  observe('change', root.sessionId);
  const third = await open();
  assert.notEqual(third, second);
  observe('closed');
  await open();
  observe('ready');
  const held = Promise.withResolvers();
  const inFlight = open(() => held.promise);
  observe('change', grandchild);
  held.resolve({ memberIds: [child, grandchild], childDeliverables: [{ artifactId: 'old' }] });
  await inFlight;
  assert.notEqual((await open())[0].artifactId, 'old', 'a change to a newly discovered descendant invalidates the pending result');
  assert.equal(reads, 5);

  observe('change', child);
  const pending = Promise.withResolvers();
  const pendingRead = open(() => pending.promise);
  observe('change', 'session:unrelated');
  const current = [{ artifactId: 'current' }];
  pending.resolve({ memberIds: [child, grandchild], childDeliverables: current });
  assert.equal(await pendingRead, current);
  assert.equal(await open(), current, 'unrelated work during the initial read does not force another read');

  observe('change', child);
  const disconnected = Promise.withResolvers();
  const beforeGap = open(() => disconnected.promise);
  observe('closed');
  observe('ready');
  disconnected.resolve({ memberIds: [child, grandchild], childDeliverables: current });
  await beforeGap;
  assert.notEqual(await open(), current, 'a snapshot spanning an event-stream gap cannot be reused');
});

test('returning to a parent keeps its output in the six most recently used conversation results', async t => {
  const [{ childDeliveries }, { useLocalAgentStore: store }] = await loadGuiModules(t, [
    '/src/components/local-agent/useAgentDeliveries.ts', '/src/state/localAgentStore.ts',
  ]);
  store.getState().observeHistory('ready');
  const parents = Array.from({ length: 7 }, (_, i) => snapshot('session:parent-' + i));
  const reads = [];
  const open = parent => childDeliveries(parent, ['session:child'], new AbortController().signal, async id => {
    reads.push(id);
    return { memberIds: ['session:child'], childDeliverables: [{ artifactId: id }] };
  });
  const first = await open(parents[0]);
  const second = await open(parents[1]);
  for (const parent of parents.slice(2, 6)) await open(parent);
  assert.equal(await open(parents[0]), first);
  await open(parents[6]);
  assert.equal(await open(parents[0]), first);
  assert.notEqual(await open(parents[1]), second);
  assert.deepEqual(reads, [...parents.map(parent => parent.sessionId), parents[1].sessionId]);
});

for (const reconnectBeforeReply of [false, true]) {
  test('a late complete read across an observation gap is revalidated on return (reconnected=' + reconnectBeforeReply + ')', async t => {
    const a = history('a', 1), current = history('a', 2), b = history('b', 1);
    const first = Promise.withResolvers(), fresh = Promise.withResolvers();
    let count = 0;
    const f = await reader(t, [current, b], id => id === 'b' ? b : ++count === 1 ? first.promise : fresh.promise);
    const pending = f.open('a');
    f.store.getState().observeHistory('closed');
    if (reconnectBeforeReply) f.store.getState().observeHistory('ready');
    first.resolve(a);
    await pending;
    await f.open('b');
    const returning = f.open('a');
    assert.equal(f.store.getState().projection?.revision, a.revision, 'the last visible document can be shown while reading');
    fresh.resolve(current);
    await returning;
    assert.equal(f.store.getState().projection.revision, current.revision);
    assert.equal(count, 2);
    if (!reconnectBeforeReply) f.store.getState().observeHistory('ready');
    await f.open('b');
    await f.open('a');
    const verifiedAt = count;
    await f.open('b');
    await f.open('a');
    assert.equal(count, verifiedAt, 'the verified result stays warm under continuous observation');
  });
}
