import assert from 'node:assert/strict';
import test from 'node:test';
import { history, reader } from './complete-reading-fixture.mjs';

function live() {
  const p = history('session:input', 1);
  p.run.status = 'running';
  p.interactions = ['one', 'two'].map((id, i) => ({ interactionId: `question:${id}`, callId: `call:${id}`,
    runId: p.run.runId, kind: 'question', mode: 'continue', status: 'pending', prompt: `问题 ${i + 1}`,
    allowFreeform: true, options: [{ id: 'keep', label: '保留当前设置' }], sequence: i + 1, createdAt: 'now' }));
  p.pendingInteraction = p.interactions[0];
  return p;
}
async function setup(t, onRead) {
  const p = live(), commands = []; let dirty = false;
  const f = await reader(t, [p], () => dirty ? onRead?.(p, f) ?? p : p, (url, init) => {
    assert.ok(url.pathname.endsWith('/commands'));
    const cmd = JSON.parse(init.body); commands.push(cmd);
    return Response.json({ ok: true, data: { schemaVersion: 'achbit.command-reply.v3', commandId: cmd.commandId,
      sessionId: p.sessionId, revision: p.revision, status: 'accepted' } });
  });
  await f.open(p.sessionId);
  f.store.setState({ selectedProfileId: p.run.profileId, profiles: [{ id: p.run.profileId, enabled: true }] });
  dirty = true;
  return { p, f, commands, state: () => f.store.getState() };
}
for (const event of ['change', 'closed']) test(`addressed follow-up survives ${event} without a quiet event stream`, async t => {
  const { p, state, commands } = await setup(t, (p, f) => {
    if (event === 'change') f.store.getState().observeHistory('change', p.sessionId);
    return p;
  });
  state().observeHistory(event, p.sessionId);
  const reply = await state().sendMessage('补充：只调整调试包');
  assert.equal(reply.status, 'accepted');
  assert.deepEqual(commands.map(c => [c.type, c.runId, c.text]), [['message.submit', p.run.runId, '补充：只调整调试包']]);
});
for (const [status, runId] of [['completed', 'run:0'], ['running', 'run:successor']]) {
  test(`a follow-up cannot become a new task or enter a successor (${status})`, async t => {
    const { p, state, commands } = await setup(t, p => ({ ...p, revision: p.revision + 1, run: { ...p.run, status, runId } }));
    state().observeHistory('change', p.sessionId);
    await assert.rejects(state().sendMessage('只属于原任务'), /queued_input_run_unavailable/);
    assert.deepEqual(commands, []);
  });
}
test('a status arriving during a read does not starve a pinned insert; later actions must still refresh', async t => {
  let samples = 0;
  const { p, f, state, commands } = await setup(t, (p, f) => {
    const atStart = p.revision + samples++;
    f.store.setState({ sessionStatuses: { [p.sessionId]: { sessionId: p.sessionId, revision: atStart + 1, run: p.run } } });
    f.store.getState().observeHistory('change', p.sessionId);
    return { ...p, revision: atStart };
  });
  state().observeHistory('change', p.sessionId);
  await state().sendMessage('第一条'); await state().sendMessage('第二条');
  assert.deepEqual(commands.map(c => [c.runId, c.text]), [[p.run.runId, '第一条'], [p.run.runId, '第二条']]);
  assert.ok(f.reads().length >= 3, 'a dirty sample is not reusable proof');
});

test('a click can answer the second pending question while the first and other work remain active', async t => {
  const { p, state, commands } = await setup(t, (p, f) => {
    f.store.getState().observeHistory('change', p.sessionId); return p;
  });
  state().observeHistory('change', p.sessionId);
  await state().respondInteraction('keep', 'question:two');
  assert.deepEqual(commands.map(c => [c.type, c.runId, c.interactionId, c.response]),
    [['interaction.respond', p.run.runId, 'question:two', 'keep']]);
});
test('navigation while verifying a card aborts without publishing into the new view', async t => {
  const started = Promise.withResolvers(), read = Promise.withResolvers();
  const { p, state, commands } = await setup(t, () => { started.resolve(); return read.promise; });
  state().observeHistory('change', p.sessionId);
  const sending = state().respondInteraction('keep', 'question:two');
  await started.promise; state().startNewSession(); read.resolve(p);
  await assert.rejects(sending); assert.deepEqual(commands, []);
  assert.equal(state().sessionId, null); assert.equal(state().projection, null);
});

for (const reason of ['answered', 'closed', 'replaced-call', 'unauthorized', 'forbidden', 'behind']) test(`stale question click fails closed: ${reason}`, async t => {
  const { p, state, commands } = await setup(t, p => {
    if (reason === 'unauthorized' || reason === 'forbidden') return new Response(null, { status: reason === 'unauthorized' ? 401 : 403 });
    const changed = structuredClone(p);
    if (reason === 'answered') Object.assign(changed.interactions[1], { status: 'answered', response: 'keep' });
    if (reason === 'closed') changed.interactions[1].status = 'closed';
    if (reason === 'replaced-call') changed.interactions[1].callId = 'call:replacement';
    if (reason === 'behind') changed.revision--;
    return changed;
  });
  state().observeHistory('change', p.sessionId);
  await assert.rejects(state().respondInteraction('keep', 'question:two'));
  assert.equal(commands.length, 0);
});
