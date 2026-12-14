import test from 'node:test';
import assert from 'node:assert/strict';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { findReactElement, loadGuiModules } from './gui-projection-contract.mjs';

const path = '/src/components/collaboration/';
const target = { projectId: 'p', scopeSessionId: 's', memberId: 'm' };
const task = id => ({ id, title: id, memberId: target.memberId, status: 'succeeded', attempts: [] });
const cursor = (createdSequence, taskId) => ({ createdSequence, taskId });
const history = (ids, nextBefore, rest = {}) => ({
  projectId: target.projectId, sessionId: target.scopeSessionId, member: { id: target.memberId, name: 'Fixture' },
  tasks: ids.map(task), nextBefore, throughSequence: 40, revision: 'r1', ...rest,
});

test('member history keeps its focused older task and exact cursor during a head refresh', async t => {
  const [{ initialMemberHistory, appendMemberHistoryPage, memberHistoryTasks, updateMemberHistory }] =
    await loadGuiModules(t, [path + 'memberHistoryView.ts']);
  const first = initialMemberHistory(history(['a', 'b'], cursor(5, 'a'), { focusedTask: task('older-focus') }));
  assert.deepEqual(memberHistoryTasks(first).map(row => row.id), ['older-focus', 'a', 'b']);
  const older = appendMemberHistoryPage(first, history(['y', 'z'], cursor(3, 'y')), cursor(5, 'a'));
  const refreshed = updateMemberHistory(older, history(['b', 'c'], cursor(5, 'b'), { revision: 'r2', focusedTask: task('older-focus') }));
  assert.deepEqual(memberHistoryTasks(refreshed).map(row => row.id), ['older-focus', 'y', 'z', 'a', 'b', 'c']);
  assert.deepEqual(refreshed.nextBefore, cursor(3, 'y'));
  const unchanged = history([], null, { unchanged: true, revision: 'r2', throughSequence: 55 });
  assert.equal(updateMemberHistory(refreshed, unchanged), refreshed);
  // An old response cannot be applied against another task ID even when the ordering sequence ties.
  assert.equal(appendMemberHistoryPage(refreshed, history(['unexpected'], null), cursor(3, 'other')), refreshed);
  const disjoint = updateMemberHistory(refreshed, history(['q', 'r'], cursor(9, 'q'), { revision: 'r3' }));
  assert.deepEqual(disjoint.nextBefore, cursor(9, 'q'));
  assert.ok(memberHistoryTasks(disjoint).some(row => row.id === 'y'));
  const backfill = appendMemberHistoryPage(disjoint, history(['b', 'c', 'gap'], cursor(7, 'b')), cursor(9, 'q'));
  assert.deepEqual(memberHistoryTasks(backfill).map(row => row.id), ['y', 'z', 'a', 'b', 'c', 'gap', 'q', 'r']);
});

test('only bounded validated candidates are retained for their window, conversation and member', async t => {
  const [{ createMemberHistoryCache, memberHistoryKey }] = await loadGuiModules(t, [path + 'memberHistoryView.ts']);
  let now = 100;
  const cache = createMemberHistoryCache(() => now);
  const key = memberHistoryKey(target, 'created-at', 3);
  cache.set(key, history(['first'], null, { focusedTask: task('do-not-retain-detached-focus') }));
  assert.equal(cache.get(key).tasks[0].id, 'first');
  assert.equal(cache.get(key).focusedTask, undefined);
  for (const alternative of [
    memberHistoryKey({ ...target, memberId: 'other' }, 'created-at', 3),
    memberHistoryKey({ ...target, scopeSessionId: 'other' }, 'created-at', 3),
    memberHistoryKey({ ...target, projectId: 'other' }, 'created-at', 3),
    memberHistoryKey(target, 'recreated', 3), memberHistoryKey(target, 'created-at', 4),
  ]) assert.equal(cache.get(alternative), undefined);
  assert.equal(cache.get(key).revision, 'r1');
  now = 25_100;
  cache.confirm(key, 'foreign-revision');
  cache.confirm(key, 'r1');
  now = 30_100;
  assert.ok(cache.get(key), 'a successful conditional check extends the same page only');
  now = 55_100;
  assert.equal(cache.get(key), undefined);
  cache.set(key, history(['legacy-without-revision'], null, { revision: undefined }));
  assert.equal(cache.get(key), undefined);
  cache.set(key, history([], null, { tasks: [{ ...task('large'), title: '汉'.repeat(100_000) }] }));
  assert.equal(cache.get(key), undefined);
  for (let i = 0; i < 7; i++) cache.set(String(i), history(['task:' + i], null));
  assert.equal(cache.get('0'), undefined);
  assert.equal(cache.get('6').tasks[0].id, 'task:6');
  cache.clear();
  assert.equal(cache.get('6'), undefined);
});

test('loading, legitimate final-only history and failed vendor history are distinguishable', async t => {
  const [{ MemberAttemptHistoryNotice }] = await loadGuiModules(t, [path + 'MemberHistoryPage.tsx']);
  const state = { attempt: { status: 'succeeded', registration: { kind: 'dsh' }, historySource: { kind: 'official', driver: 'dsh' } },
    retrying: false, follow: false, language: 'zh-CN' };
  let readRetries = 0;
  const onRetry = () => readRetries++;
  const view = (changes = {}) => renderToStaticMarkup(createElement(MemberAttemptHistoryNotice, { ...state, onRetry, ...changes }));
  assert.match(view(), /data-member-history-read="loading"[^>]*aria-busy="true"[^>]*>正在读取执行过程/);
  assert.equal(view({ detail: { attempt: state.attempt, activity: [] } }), '');
  const failed = { ...state.attempt, historySource: { kind: 'unavailable', driver: 'dsh', reason: 'sourceError' } };
  const unavailable = { attempt: failed, detail: { attempt: failed, activity: [] } };
  assert.match(view(unavailable), /data-member-history-read="unavailable".*暂时无法读取原始执行过程.*重新读取/);
  const button = findReactElement(MemberAttemptHistoryNotice({ ...state, ...unavailable, onRetry }), el => el.props.onClick === onRetry);
  button.props.onClick();
  assert.equal(readRetries, 1);
  assert.match(view({ ...unavailable, retrying: true }), /data-member-history-read="loading"/);
  assert.doesNotMatch(view({ ...unavailable, detail: { attempt: { ...failed, historySource: { ...failed.historySource, reason: 'unsupported' } } } }), /重新读取/);
});

// TCR: .task-artifacts/T-069-GUI_Design_Audit-20261210/plugin-architecture/三层复审-20261211/release-stabilization/GUI-TCR.md
test('attempt paging retains a requested stream across overlapping and disjoint live windows', async t => {
  const [{ updateAttemptReading, retainAttemptPage, appendAttemptPage }] = await loadGuiModules(t, [path + 'memberAttemptHistory.ts']);
  const receipt = (first, last, before, driver = 'codex') => {
    const values = Array.from({length:last-first+1}, (_,i) => first+i);
    return {attempt:{id:'A',historySource:{kind:'official',driver,sessionId:'vendor-A'}},
      activity:values.map(sequence=>({sequence,itemId:'event-'+sequence,text:'initial'})),
      communications:values.map(sequence=>({sequence,direction:'received',messageId:'letter-'+sequence})),
      nextBeforeActivitySequence:before, nextBeforeCommunicationSequence:before};
  };
  const numbers = rows => rows.map(row => row.sequence);
  const first = receipt(101,105,101), next = receipt(103,107,103);
  assert.equal(updateAttemptReading(first,next),next, 'a reader that never paged keeps only the Host window');
  let view=retainAttemptPage(first,'activity',101);
  view=updateAttemptReading(view,next);
  assert.deepEqual(numbers(view.activity),[101,102,103,104,105,106,107]);
  assert.deepEqual(numbers(view.communications),[103,104,105,106,107], 'paging activity does not retain unrequested mail');
  view=updateAttemptReading(view,receipt(114,117,114));
  assert.equal(view.activityPage.before,114,'a disjoint refresh leaves an explicit route to the unseen middle');
  view=appendAttemptPage(view,'activity',101,receipt(98,100,98));
  assert.equal(view.activityPage.before,114,'a request still in flight cannot replace the newer gap cursor');
  view=appendAttemptPage(view,'activity',114,receipt(105,113,105));
  assert.deepEqual(numbers(view.activity),Array.from({length:20},(_,i)=>98+i));
  const duplicate=appendAttemptPage(view,'activity',114,receipt(105,113,105));
  assert.equal(duplicate.activityPage.added,view.activityPage.added, 'overlap does not enlarge the display budget');
  const corrected=receipt(114,118,114);corrected.activity[1].text='corrected';
  view=updateAttemptReading(duplicate,corrected);
  assert.equal(view.activity.find(row=>row.sequence===115).text,'corrected');
  const changed=updateAttemptReading(view,receipt(1,2,null,'dsh'));
  assert.deepEqual(numbers(changed.activity),[1,2]);assert.equal(changed.activityPage,undefined);
  assert.equal(appendAttemptPage(changed,'activity',105,receipt(95,104,95)),changed,'a page from the old source cannot reenter');
  assert.deepEqual(numbers(updateAttemptReading(view,receipt(116,117,null)).activity),[116,117],'a complete authoritative window can withdraw old rows');
});

test('an older retried assignment is refreshed from its scoped history without replacing the selected page', async t => {
  const [{ initialMemberHistory, appendMemberHistoryPage, memberHistoryTasks, changedEarlierTask, replaceEarlierTask }] =
    await loadGuiModules(t, [path + 'memberHistoryView.ts']);
  const failed = { ...task('old'), status: 'failed', attempts: [{ id: 'first', status: 'failed' }] };
  const first = initialMemberHistory(history(['recent'], cursor(5, 'recent'), { focusedTask: task('focused') }));
  const view = appendMemberHistoryPage(first, history([], cursor(3, 'old'), { tasks: [failed] }), first.nextBefore);
  const running = { ...failed, status: 'running', attempts: [...failed.attempts, { id: 'retry', status: 'running' }] };
  const summary = { ...running, title: 'redacted' };
  assert.equal(changedEarlierTask(view, [failed]), undefined);
  assert.equal(changedEarlierTask(view, [{ ...summary, memberId: 'other' }]), undefined);
  const change = changedEarlierTask(view, [summary]);
  assert.equal(change.task.id, 'old');
  const full = { ...running, title: 'full history', attempts: [failed.attempts[0], { ...running.attempts[1], readerDispatch: 'retry' }] };
  const next = replaceEarlierTask(view, change.task, history(['recent'], null, { focusedTask: full }));
  assert.deepEqual(memberHistoryTasks(next), [first.latest.focusedTask, full, ...first.latest.tasks]);
  assert.equal(next.nextBefore, view.nextBefore);
  assert.equal(changedEarlierTask(next, [summary]), undefined);
  const done = { ...running, status: 'succeeded', attempts: [failed.attempts[0], { id: 'retry', status: 'succeeded' }] };
  const update = changedEarlierTask(next, [done]);
  const settled = replaceEarlierTask(next, update.task, history([], null, { tasks: [done] }));
  assert.equal(settled.earlier[0].status, 'succeeded');
  assert.equal(replaceEarlierTask(settled, change.task, history([], null, { focusedTask: full })), settled);
});

test('review and supervision updates on the same sealed attempt refresh its unredacted history', async t => {
  const [{ initialMemberHistory, appendMemberHistoryPage, changedEarlierTask }] =
    await loadGuiModules(t, [path + 'memberHistoryView.ts']);
  const head = initialMemberHistory(history(['recent'], cursor(3, 'recent')));
  const review = { decisionId: 'review', status: 'pending' };
  const attempt = { id: 'attempt', status: 'succeeded', review: { ...review, note: 'private' } };
  const old = { ...task('old'), attempts: [attempt] };
  const view = appendMemberHistoryPage(head, history([], null, { tasks: [old] }), head.nextBefore);
  const summary = update => [{ ...old, attempts: [{ ...attempt, review, ...update }] }];
  assert.equal(changedEarlierTask(view, summary({})), undefined);
  const accepted = summary({ review: { ...review, status: 'accepted' } });
  const change = changedEarlierTask(view, accepted);
  assert.equal(change.task, old);
  const confirmed = new WeakMap([[old, change.revision]]);
  assert.equal(changedEarlierTask(view, accepted, confirmed), undefined);
  assert.equal(changedEarlierTask(view, summary({ supervision: { status: 'human' } }), confirmed).task, old);
});
