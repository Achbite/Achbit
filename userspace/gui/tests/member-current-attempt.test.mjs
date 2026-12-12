import test from 'node:test';
import assert from 'node:assert/strict';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { installGuiFetch, loadGuiModules, okFixture } from './gui-projection-contract.mjs';

const target = {projectId:'P', scopeSessionId:'S', memberId:'dsh', taskId:'T', attemptId:'A1'};
const binding = {id:'dsh-cli', kind:'dsh', model:'next-model'};
const member = {id:'dsh', name:'Member', enabled:true, registrationId:binding.id, registrationDefaults:binding};
const attempt = (id,status,model) => ({id,status,registration:{...binding,model}});
const checkpoint = attempt('A1','waiting','checkpoint-model');
const resumed = attempt('A2','succeeded','resumed-model');
const task = {id:'T',memberId:'dsh',status:'succeeded',attempts:[checkpoint,resumed]};

test('a resumed assignment keeps its historical wait and model out of current member status', async t => {
  const [{MemberHistoryHeading},{MemberModelControl}] = await loadGuiModules(t, [
    '/src/components/collaboration/MemberHistoryPage.tsx','/src/components/collaboration/MemberModelControl.tsx',
  ]);
  const header = tasks => renderToStaticMarkup(createElement(MemberHistoryHeading,{data:{member,tasks},language:'en-US'}));
  const management = tasks => renderToStaticMarkup(createElement(MemberModelControl,{
    snapshot:{projectId:'P',tasks}, member, language:'en-US',onSave() {},
  }));
  // The terminal status wins even if an old receipt includes only the parked attempt.
  for (const item of [task,{...task,status:undefined},{...task,attempts:[checkpoint]}]) {
    assert.match(header([item]), /data-status="idle"/);
    assert.doesNotMatch(header([item]), /checkpoint-model/);
    assert.doesNotMatch(management([item]), /Already assigned/);
  }
  assert.match(management([task]), /checkpoint-model/, 'a historical model remains available in the selector');
  const running = {...task,status:undefined,attempts:[checkpoint,{...resumed,status:'running'}]};
  assert.match(header([running]), /data-status="running"/);
  assert.match(management([running]), /Already assigned · resumed-model/);
  const another = {...task,id:'U',status:'waiting',attempts:[attempt('other','waiting','awaiting-model')]};
  assert.match(header([task,another]), /data-status="waiting"/);
  assert.match(management([task,another]), /Already assigned · awaiting-model/);
});

test('an opened A1 wakes once for its successor and older receipts remain readable without a renewed wait', async t => {
  const [{projectAttemptReader}] = await loadGuiModules(t, ['/src/services/collaboration.ts']);
  let count=0;
  const commands=[];
  installGuiFetch(t, (_,init) => {
    const command=JSON.parse(init.body);
    commands.push(command);
    assert.ok(commands.length<=3, 'historical waiting must not start a further cursor read');
    const current = ++count === 1 ? {...task,status:'waiting',attempts:[checkpoint]} :
      count === 2 ? {...task,status:'running',attempts:[checkpoint,{...resumed,status:'running'}]} :
        {...task,status:undefined,attempts:undefined};
    return okFixture({task:current,attempt:checkpoint,activityCursor:'at-' + count});
  });
  const seen=[];
  const record=r=>seen.push(r.attempt.id + ':' + r.attempt.status);
  await projectAttemptReader(target,new AbortController().signal, record,assert.fail)();
  assert.deepEqual(seen,['A1:waiting','A1:waiting']);
  assert.equal(commands[1].waitMs,25000);
  // A member.history update already established A2 even if the older attempt read omits task status/list.
  await projectAttemptReader(target,new AbortController().signal, record,assert.fail,false)();
  assert.equal(seen.length,3);
  assert.deepEqual(commands[2],{action:'attempt.read',...target});
});

test('member heading includes active older work outside page one and excludes other members', async t => {
  const [{MemberHistoryHeading}] = await loadGuiModules(t, ['/src/components/collaboration/MemberHistoryPage.tsx']);
  const current = { ...task, id:'retry', status:'running', attempts:[attempt('new', 'running', 'older-active')] };
  const other = { ...task, id:'unrelated', memberId:'other', status:'waiting', attempts:[checkpoint] };
  const first = Array.from({length:20}, (_, i) => ({...task,id:'done-'+i}));
  const heading = page => renderToStaticMarkup(createElement(MemberHistoryHeading,{
    data:{member,tasks:page}, language:'en-US', scopedTasks:[current,other,...first],
  }));
  const row = heading(first);
  assert.match(row,/data-status="running"/);
  assert.match(row,/older-active/);
  assert.doesNotMatch(row,/checkpoint-model/);
  assert.equal(heading([current,...first]),row);
});
