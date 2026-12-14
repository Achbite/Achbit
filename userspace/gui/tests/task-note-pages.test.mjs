import assert from 'node:assert/strict';
import test from 'node:test';
import { installGuiFetch, loadGuiModules, okFixture } from './gui-projection-contract.mjs';

function note(id) {
  return { sessionId: 'session:' + id, runId: 'same', messageId: 'm', model: 'offline', createdAt: 100, body: String(id) };
}
function page(notes, more, epoch = 1) {
  const { sessionId, runId, createdAt } = notes.at(-1) ?? {};
  return { epoch, notes, nextCursor: more ? { epoch, sessionId, runId, createdAt } : null };
}
const status = page => ({ enabled: false, selection: null, paused: null, choices: [], ...page });

async function setup(t, handler) {
  const [actions, api] = await loadGuiModules(t, [
    '/src/components/settings-center/sections/storage/taskNotePages.ts', '/src/services/conversationHistory.ts',
  ]);
  installGuiFetch(t, (url, init) => {
    assert.equal(url.pathname, '/api/conversation/task-notes');
    return handler(JSON.parse(init.body));
  });
  return { ...actions, refresh: () => api.taskNotes({ action: 'status' }) };
}

test('reading earlier summaries can retry, forget a page boundary, continue and refresh', async t => {
  const all = Array.from({ length: 201 }, (_, i) => note(201 - i));
  const first = status(page(all.slice(0, 100), true));
  const second = page(all.slice(100, 200), true);
  let retry = true, removed = false;
  const actions = await setup(t, body => {
    if (body.action === 'forget') {
      assert.deepEqual(body, { action: 'forget', sessionId: 'session:2', runId: 'same' });
      removed = true;
      return okFixture(first);
    }
    if (!body.before) return okFixture(removed ? status(page([note(202), ...all.slice(0, 99)], true)) : first);
    if (body.before.sessionId === 'session:102') {
      assert.deepEqual(body, { action: 'status', before: first.nextCursor });
      if (retry) { retry = false; throw new Error('offline'); }
      return okFixture(second);
    }
    assert.deepEqual(body, { action: 'status', before: second.nextCursor });
    return okFixture(page([note(1)], false));
  });
  const initial = await actions.refresh();
  await assert.rejects(actions.loadEarlierNotes(initial), /offline/);
  const loaded = await actions.loadEarlierNotes(initial);
  const retained = await actions.forgetTaskNote(loaded, 'session:2', 'same');
  const end = await actions.loadEarlierNotes(retained);
  assert.deepEqual(end.notes, all.filter(n => n.sessionId !== 'session:2'));
  assert.equal(end.nextCursor, null);
  assert.deepEqual((await actions.refresh()).notes, [note(202), ...all.slice(0, 99)]);
});

test('a permission change elsewhere replaces every previously visible page', async t => {
  const current = status(page([note(3), note(2)], true));
  const revised = status(page([note(1)], false, 2));
  const disabled = status(page([], false, 3));
  const actions = await setup(t, body => okFixture(body.action === 'forget' ? disabled : revised));
  assert.deepEqual(await actions.loadEarlierNotes(current), revised);
  assert.deepEqual(await actions.forgetTaskNote(current, 'session:2', 'same'), disabled);
});
