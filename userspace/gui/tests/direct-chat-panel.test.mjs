import assert from 'node:assert/strict';
import test from 'node:test';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { loadGuiModule } from './gui-projection-contract.mjs';

const session = { sessionId: 'direct-a', projectId: 'project-a', title: 'Review', name: 'Echo',
  registrationId: 'echo', registrationRevision: 1, memberId: 'member-a' };
const turn = n => ({ turnId: 'turn-' + n, requestId: 'request-' + n, text: 'Question ' + n,
  answer: '**Answer ' + n + '**', status: 'completed', error: null, released: true });
const page = { ...session, hasEarlier: true, turns: [turn(3), turn(4)] };

test('direct chat keeps earlier turns across refresh, rejects other targets and never conceals a page gap', async t => {
  const { mergeDirectHistory } = await loadGuiModule(t, '/src/components/collaboration/directHistory.ts');
  const initial = mergeDirectHistory(session, null, page);
  for (const mismatch of [{ projectId: 'project-b' }, { sessionId: 'other' }, { memberId: 'other' },
    { registrationId: 'other' }, { registrationRevision: 2 }]) {
    assert.throws(() => mergeDirectHistory(session, initial, { ...page, ...mismatch }));
  }
  const older = { ...session, hasEarlier: false, turns: [turn(1), turn(2)] };
  assert.throws(() => mergeDirectHistory(session, initial, older, 'turn-2'));
  const all = mergeDirectHistory(session, initial, older, 'turn-3');
  const latest = { ...page, turns: [{ ...turn(4), answer: 'Updated' }, turn(5)] };
  const refreshed = mergeDirectHistory(session, all, latest);
  assert.deepEqual(refreshed.turns, [turn(1), turn(2), turn(3), ...latest.turns]);
  assert.equal(refreshed.hasEarlier, false);
  const separated = { ...page, turns: [turn(30), turn(31)] };
  assert.deepEqual(mergeDirectHistory(session, all, separated), separated);
});

test('direct chat renders attributed Markdown, earlier history, interruption and unconfirmed release in both languages', async t => {
  const { DirectChatTranscript } = await loadGuiModule(t, '/src/components/collaboration/DirectChatPanel.tsx');
  const answer = turn(1).answer + ' ![diagram](https://example.invalid/img) [file](workspace://private/a) [result](artifact://key)';
  const history = { ...page, turns: [{ ...turn(1), answer }, { ...turn(2), answer: null, status: 'unknown', released: null },
    { ...turn(3), status: 'failed', error: 'failure-code', released: false, answer: null },
    { ...turn(4), status: 'cancelled', error: 'external_agent_cancelled', answer: null }] };
  for (const [language, expected] of [['zh-CN', /更早.*结果未知.*未确认.*释放/s], ['en-US', /earlier.*unknown.*release.*unconfirmed/is]]) {
    const html = renderToStaticMarkup(createElement(DirectChatTranscript, { history, language, earlier() {}, busy: false }));
    assert.match(html, /data-member-message="human".*Question 1.*data-member-message="assistant".*Echo.*<strong>Answer 1<\/strong>/s);
    assert.match(html, expected);
    assert.match(html, /failure-code/);
    assert.match(html, /data-turn-status="cancelled"/);
    assert.doesNotMatch(html, /external_agent_cancelled/);
    assert.match(html, /diagram.*file.*result/s);
    assert.doesNotMatch(html, /<img|<a\s|example\.invalid|workspace:\/\/|artifact:\/\//);
    assert.doesNotMatch(html, /collaboration\.directChat\./);
  }
});
