import test from 'node:test';
import assert from 'node:assert/strict';
import {createElement} from 'react';
import {renderToStaticMarkup} from 'react-dom/server';
import {loadGuiModule, loadGuiModules} from './gui-projection-contract.mjs';

const path = component => `/src/components/collaboration/${component}.tsx`;
const render = (component, props) => renderToStaticMarkup(createElement(component, {language:'zh-CN', ...props}));
const members = [{id:'qa', name:'QA'}];
const task = (attempt) => ({id:'export', title:'CSV Export', memberId:'qa', dependsOn:[], status:attempt.status, attempts:[attempt]});

test('team decisions group actionable writes with reviews and omit automatic handling and old findings', async t => {
  const {HumanBlockers} = await loadGuiModule(t, path('HumanBlockers'));
  const managed = task({id:'managed', status:'failed', supervision:{status:'assigned', reason:'failure_notified'}});
  const history = {...task({id:'finished', status:'succeeded', outcomePreview:'Earlier findings'}), id:'past', supervises:{taskId:'export'}};
  const row = {taskId:'export', attemptId:'managed', memberId:'qa', approvalId:'one', state:'model'};
  const snapshot = {members, tasks:[managed, history], pendingFileApprovals:[row]};
  assert.equal(render(HumanBlockers, {snapshot}), '');
  snapshot.tasks.push({...task({id:'review', status:'succeeded', review:{status:'pending'}}), id:'review-task'});
  snapshot.pendingFileApprovals.push({...row,state:'human',approvalId:'two'}, {...row,state:'human',approvalId:'three'});
  const html = render(HumanBlockers,{snapshot});
  assert.match(html, /需要你决定/);
  assert.match(html, /交付待人工复核/);
  assert.match(html, /待确认文件写入 · 2/);
  assert.equal((html.match(/<button /g) ?? []).length, 2);
  assert.doesNotMatch(html, /<details|团队处理中|过往故障|Earlier findings|failure_notified/);
});

test('write and network approvals show the target and scope without internal review fields', async t => {
  const [{MemberFileApproval},{EvidenceRequests}] = await loadGuiModules(t, [path('MemberFileApproval'),path('ProjectGovernance')]);
  const record = {memberId:'qa', approvalId:'one', requestId:'internal-request', state:'human', target:'/ws/check.md',
    reason:'Check export', preview:'Optional text', bytes:512, sha256:'private-hash', originalSha256:'private-original'};
  const html = render(MemberFileApproval, {record, memberName:'QA', language:'en-US'});
  assert.match(html, /Allow writing check\.md\?/);
  assert.match(html, /<details(?![^>]* open)[^>]*><summary[^>]*>[\s\S]*\/ws\/check\.md[\s\S]*<\/summary><pre>Optional text<\/pre>/);
  assert.match(html, /Deny this write[\s\S]*Allow this write/);
  assert.doesNotMatch(html, /internal-request|private-hash|private-original|SHA-256|512 bytes/);
  for (const method of ['GET','HEAD']) {
    const read = {id:'internal-read', memberId:'qa', status:'human', method, url:'https://example.org/spec', reason:'Check export'};
    const view = () => render(EvidenceRequests, {snapshot:{members, evidenceRequests:[read]}});
    assert.ok(view().includes(method+' '+read.url));
    assert.match(view(), /QA[\s\S]*Check export[\s\S]*拒绝本次读取[\s\S]*允许本次读取/);
    assert.doesNotMatch(view(), /internal-read|<details/);
    read.status='executing';
    assert.doesNotMatch(view(), /拒绝本次读取|允许本次读取/);
  }
});

test('failed handoff keeps revision available and retry targets only the latest attempt', async t => {
  const {AttemptControls} = await loadGuiModule(t, path('AttemptControls'));
  const attempt = {id:'first', status:'succeeded', registration:{kind:'native'},
    review:{decisionId:'d1', status:'pending', classicHandoffFailed:true, opinionReason:'internal trace'}};
  const work = task(attempt);
  const view = () => render(AttemptControls, {task:work, attempt, snapshot:{members,tasks:[work]}}).split('<details')[0];
  assert.match(view(), /交接失败/);
  assert.match(view(), /<textarea[^>]*rows="1"/);
  assert.match(view(), /<button(?![^>]*disabled)[^>]*>要求修订<\/button>/);
  assert.match(view(), /<button[^>]*disabled[^>]*>审查通过<\/button>/);
  assert.doesNotMatch(view(), /internal trace/);
  delete attempt.review;
  attempt.status=work.status='failed';
  attempt.result='HTTP 429 request_id: private-receipt';
  assert.match(view(), /data-attempt-anchor="failure"[\s\S]*重新派单/);
  assert.doesNotMatch(view(), /private-receipt/);
  work.attempts.push({...attempt,id:'second'});
  assert.doesNotMatch(view(), /重新派单/);
});

test('human decisions retain the review concern and respect the independent review gate', async t => {
  const [{MemberFileApproval},{AttemptControls}] = await loadGuiModules(t, [path('MemberFileApproval'),path('AttemptControls')]);
  const record = {memberId:'qa', approvalId:'one', state:'human', target:'/ws/check.md', authority:'model',
    reason:'Check export', note:'The file already contains manual edits'};
  assert.match(render(MemberFileApproval,{record}), /Check export[\s\S]*already contains manual edits/);
  const failed = render(MemberFileApproval,{record:{...record,note:'review_unavailable: internal_error'}});
  assert.match(failed,/自动审查暂不可用/);
  assert.doesNotMatch(failed,/internal_error/);
  const attempt = {id:'one',status:'succeeded',registration:{kind:'native'},
    review:{decisionId:'d1',status:'pending',ownerId:'qa',opinionStatus:'waiting'}};
  const work = task(attempt);
  const view = () => render(AttemptControls,{task:work,attempt,snapshot:{members,tasks:[work]}}).split('<details')[0];
  assert.match(view(),/主审负责人 · QA/);
  assert.match(view(),/等待指定成员复核/);
  assert.equal((view().match(/<button[^>]*disabled[^>]*>(要求修订|审查通过)<\/button>/g) ?? []).length,2);
  attempt.review.opinionStatus='ready';
  assert.equal((view().match(/<button(?![^>]*disabled)[^>]*>(要求修订|审查通过)<\/button>/g) ?? []).length,2);
});
