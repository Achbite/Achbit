import test from 'node:test';
import assert from 'node:assert/strict';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { loadGuiModules } from './gui-projection-contract.mjs';

const presentation='/src/components/collaboration/attemptPresentation.ts';
const failure=(id,changes={})=>({id,status:'failed',supervision:{status:'human',reason:'no_authorized_supervisor'},...changes});
const task=(id,attempt,fields={})=>({id,memberId:'center',title:'Investigate failed project task technical-identifier',status:attempt.status,attempts:[attempt],...fields});
const snapshot=tasks=>({scopeSessionId:'root',members:[{id:'center',sessionId:'root',name:'中心'}],tasks});
const address=r=>[r.target.taskId,r.target.attemptId,r.target.anchor];

test('a blocked investigation links its own failure, while recovery and resolved duties leave the human queue',async t=>{
  const [{attentionRows,presentAssignment}]=await loadGuiModules(t,[presentation]);
  const info='Provider 返回 HTTP 400：No tool output found for tool call call_s. (request_id: req-unique)';
  const source=task('original',failure('first',{supervision:{status:'assigned',ownerId:'center',triageTaskId:'triage',reason:'triage_queued'}}));
  const triage=task('triage',failure('inspection',{outcomePreview:info}),{supervises:{memberId:'W',taskId:'original',attemptId:'first'}});
  const review=task('submitted',{id:'right',status:'succeeded',review:{status:'pending',ownerId:'center',wakeTaskId:'new-wake',recovery:{failedWakeTaskId:'old-wake',failedWakeAttemptId:'previous',reason:info}}});
  const older=task('old-wake',failure('previous'),{reviewWake:true});
  const newer=task('new-wake',{id:'current',status:'running'},{reviewWake:true});
  const humanReview=task('needs-review',{id:'delivered',status:'succeeded',review:{status:'pending',ownerId:null}});
  const records=[source,triage,review,older,newer,humanReview];
  let rows=attentionRows(snapshot(records),'zh-CN');
  assert.deepEqual(rows.human.map(address),[['triage','inspection','failure'],['needs-review','delivered','review']]);
  assert.deepEqual(rows.managed.map(address),[['submitted','right','review']]);
  assert.deepEqual(rows.history.map(address),[['old-wake','previous','failure']]);
  assert.equal(rows.human[0].headline,'故障排查失败');
  assert.match(rows.human[0].reason,/未收到对应的工具结果/);
  assert.doesNotMatch(rows.human[0].reason,/req-unique|call_s/);
  assert.equal(presentAssignment(source,'zh-CN').generated,false);
  source.attempts.push({id:'second',status:'succeeded'});
  rows=attentionRows(snapshot(records),'zh-CN');
  assert.deepEqual(rows.human.map(address),[['needs-review','delivered','review']]);
  assert.deepEqual(rows.history.map(address),[['triage','inspection','failure'],['old-wake','previous','failure']]);
  newer.status='failed';
  newer.attempts[0]=failure('current');
  rows=attentionRows(snapshot(records),'zh-CN');
  assert.ok(rows.human.some(r=>r.target.attemptId==='current'));
  assert.ok(!rows.managed.some(r=>r.target.taskId==='submitted'));
});

test('assigned supervision and public findings are distinct from an actionable decision',async t=>{
  const [{attentionRows}]=await loadGuiModules(t,[presentation]);
  const source=task('S',failure('A',{supervision:{ownerId:'center',ownerRole:'coordinator',status:'assigned',triageTaskId:'T',reason:'triage_queued'}}));
  const work=task('T',{id:'C',status:'running'},{supervises:{taskId:'S',attemptId:'A',memberId:'W'}});
  let rows=attentionRows(snapshot([source,work]),'zh-CN');
  assert.equal(rows.human.length,0);
  assert.equal(rows.managed[0].headline,'中心正在排查');
  assert.deepEqual(address(rows.managed[0]),['T','C',undefined]);
  work.status='succeeded';work.attempts[0]={id:'C',status:'succeeded',outcomePreview:'The one public finding.'};
  rows=attentionRows(snapshot([source,work]),'en-US');
  assert.equal(rows.human.length,0);
  assert.deepEqual(address(rows.history[0]),['T','C','delivery']);
  assert.equal(rows.history[0].reason,'The one public finding.');
});

test('failure detail keeps the exact recorded provider diagnostic under a disclosure and localizes its cause',async t=>{
  const [{AttemptFailure},{failureSummary}]=await loadGuiModules(t,['/src/components/collaboration/AttemptFailure.tsx',presentation]);
  const source='Provider 返回 HTTP 400：No tool output found for tool call call_a. (request_id: req-first)';
  const html=renderToStaticMarkup(createElement(AttemptFailure,{attempt:{id:'here',result:source},language:'zh-CN'}));
  assert.match(html,/data-attempt-anchor="failure"/);
  const [summary,technical]=html.split('<details>');
  assert.match(summary,/模型服务未收到对应的工具结果/);
  assert.doesNotMatch(summary,/req-first|call_a/);
  assert.ok(technical.includes(source));assert.match(technical,/技术详情/);
  assert.match(failureSummary('External history binding is inactive or belongs to another session','zh-CN'),/原会话记录/);
  assert.match(failureSummary('unexpected status 401 Unauthorized','zh-CN'),/登录身份/);
  assert.match(failureSummary('HTTP 504','en-US'),/timed out/);
  assert.equal(failureSummary('error number 401','en-US'),'This attempt could not finish.');
});
