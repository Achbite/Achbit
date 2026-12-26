import assert from 'node:assert/strict';
import test from 'node:test';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { loadGuiModule } from './gui-projection-contract.mjs';

const session = { sessionId: 'direct-a', projectId: 'project-a', title: 'Review', name: 'Echo',
  registrationId: 'echo', registrationRevision: 1, memberId: 'member-a', detached: false };
const turn = n => ({ turnId: 'turn-' + n, requestId: 'request-' + n, text: 'Question ' + n,
  answer: '**Answer ' + n + '**', status: 'completed', error: null, released: true });
const page = { ...session, hasEarlier: true, turns: [turn(3), turn(4)] };

test('deletion during paging is permanent for this conversation across stale pages and refreshes', async t => {
  const { mergeDirectHistory } = await loadGuiModule(t, '/src/components/collaboration/directHistory.ts');
  const earlier = { ...session, detached: true, hasEarlier: false, turns: [turn(2)] };
  const merged = mergeDirectHistory(session, page, earlier, 'turn-3');
  assert.equal(merged.detached, true);
  assert.deepEqual(merged.turns, [turn(2), ...page.turns]);
  assert.throws(() => mergeDirectHistory(session, merged, page), /direct_chat_target_changed/);
  assert.throws(() => mergeDirectHistory({ ...session, detached: true }, null, page), /direct_chat_target_changed/);
});

test('read-only chats never invite sending or retrying and the entry works with no current project', async t => {
  const { DirectChatTranscript } = await loadGuiModule(t, '/src/components/collaboration/DirectChatPanel.tsx');
  const { default: Sidebar } = await loadGuiModule(t, '/src/achbit-gui/layout/AchbitSidebar.tsx');
  for (const [language, entry, empty] of [['zh-CN', /已删除项目的外部直聊/, /暂无消息/],
    ['en-US', /External chats from deleted projects/, /No messages/]]) {
    const menu = renderToStaticMarkup(createElement(Sidebar, { language, catalogStatus: 'ready', projects: [], sessions: [],
      sessionStatuses: {}, readRunMarkers: {}, collapsedProjectIds: new Set(), activeSessionId: null,
      onOpenDetachedChats() {}, busy: false, activationBusy: false, reorderDisabled: false }));
    assert.match(menu, /data-ui-action="navigation.sidebar.open-detached-chats"/);
    assert.match(menu, entry);
    const transcript = turns => renderToStaticMarkup(createElement(DirectChatTranscript, {
      history: { ...session, detached: true, hasEarlier: false, turns }, language, earlier() {}, busy: false,
    }));
    assert.match(transcript([]), empty);
    assert.doesNotMatch(transcript([{ ...turn(1), status: 'unknown' }]), /重发|sending again/i);
  }
});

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
