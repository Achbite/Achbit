import assert from 'node:assert/strict';
import test from 'node:test';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { installGuiFetch, loadGuiModules } from './gui-projection-contract.mjs';

test('only an external registration exposes removal and confirmation binds to the previewed instance', async t => {
  const [{RegistrationRemoval}, {collaboration}] = await loadGuiModules(t, [
    '/src/components/collaboration/RegistrationRemoval.tsx', '/src/services/collaboration.ts',
  ]);
  const entry = { id:'registered', kind:'pi', name:'Pi CLI', revision:3, instanceId:'incarnation' };
  const control = row => renderToStaticMarkup(createElement(RegistrationRemoval, {
    entry:row, language:'en-US', onRemoved() {},
  }));
  assert.equal(control({...entry,id:'native',kind:'native'}), '');
  assert.match(control(entry), /aria-label="Actions for Pi CLI"/);
  assert.doesNotMatch(control(entry), /role="dialog"/);
  const calls = [];
  installGuiFetch(t, (url, init) => {
    assert.equal(url.pathname, '/api/conversation/collaboration');
    calls.push(JSON.parse(init.body));
    return Response.json({ok:true, data: {status:calls.length===1?'ready':'removed', instanceId:'incarnation', references:[]}});
  });
  const preview = await collaboration.previewRemoval(entry, new AbortController().signal);
  assert.equal(preview.status,'ready');
  assert.equal((await collaboration.removeRegistration(entry,preview.instanceId)).status,'removed');
  assert.deepEqual(calls, [
    {action:'registry.remove.preview',id:'registered',expectedRevision:3,instanceId:'incarnation'},
    {action:'registry.remove',id:'registered',expectedRevision:3,instanceId:'incarnation'},
  ]);
});

test('blocked references show their actual location and expose available readers', async t => {
  const [{RemovalReference}] = await loadGuiModules(t, ['/src/components/collaboration/RegistrationRemoval.tsx']);
  const reference = item => renderToStaticMarkup(createElement(RemovalReference, {
    item, language:'en-US', onOpenTemplate() {},
  }));
  const base = {projectId:'p',projectName:'Release',sessionId:'s1',sessionName:'Rollout',id:'i',name:'Review'};
  const member = reference({...base,kind:'member'});
  assert.match(member, /<details>/);
  assert.match(member, /Release › Rollout › Review/);
  assert.match(member, />Member history</);
  assert.doesNotMatch(reference({...base,kind:'member',sessionId:null}), />Member history</);
  assert.match(reference({...base,kind:'attempt',taskId:'t'}), />View execution</);
  assert.match(reference({kind:'template',templateId:'template-1',id:'role',name:'Reviewer'}), />Open member template</);
  assert.match(reference({...base,kind:'team',sessionId:null}), /saved team applies to new conversations/);
});
