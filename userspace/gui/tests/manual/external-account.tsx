import React from 'react';
import { flushSync } from 'react-dom';
import { createRoot } from 'react-dom/client';
import type { CollaborationRegistration, CollaborationSnapshot, ExternalAccountReceipt } from '@achbit/protocol';
import { AgentRegistry } from '../../src/components/collaboration/AgentRegistry';
import { MemberModelControl } from '../../src/components/collaboration/MemberModelControl';

const root = createRoot(document.getElementById('root')!);
const registration: CollaborationRegistration = {id:'executor',kind:'dsh',name:'DSH',executable:'dsh',accountProfile:'official',
  instanceId:'executor-1',enabled:true,networkAccess:true,model:'',effort:'',revision:1};
const snapshot: CollaborationSnapshot = {projectId:'P',scopeSessionId:'S',throughSequence:0,members:[],tasks:[],waiting:[],events:[],rules:[]};
const requests: {action:string; memberId?:string; reply:(state:Partial<ExternalAccountReceipt>|'error')=>void}[] = [];
window.fetch = async (_url, init) => {
  const query = JSON.parse(String(init?.body));
  const ok = (data:unknown) => Response.json({ok:true,data});
  if (query.action === 'registry.list') return ok({registrations:[registration]});
  if (!query.action.startsWith('registry.account.')) throw Error('Unexpected action ' + query.action);
  return new Promise<Response>(resolve => requests.push({action:query.action, memberId:query.memberId, reply:result => {
    if (result === 'error') return resolve(Response.json({ok:false,error:'fixture_error'}, {status:503}));
    resolve(ok({provider:'dsh',registrationId:registration.id, ...query.accountTarget && {
      accountScope:'member',memberId:query.memberId,scopeSessionId:query.scopeSessionId,executionBinding:'member'
    },...result}));
  }}));
};
function show(memberId:string, revision:number) {
  const member = {id:memberId,name:memberId,registrationId:registration.id,registrationDefaults:{...registration,revision},
    enabled:true,canDelegate:false,canBroadcast:false,contacts:[],subscriptions:[],revision};
  flushSync(() => root.render(<><div id="registry"><AgentRegistry language="en-US" active/></div>
    <div id="member"><MemberModelControl language="en-US" member={member} snapshot={snapshot} onSave={()=>{}}/></div></>));
}
const tick = () => new Promise<void>(resolve=>setTimeout(resolve,10));
async function until(test:()=>boolean, message:string) {
  for (let i=0;i<250;i++) { if(test()) return; await tick(); }
  throw Error(message);
}
function check(ok:boolean, message:string) { if(!ok) throw Error(message); }
function buttons(area:string) { return [...document.querySelectorAll<HTMLButtonElement>('#'+area+' .project-account button')]; }
function has(area:string, label:string) { return buttons(area).some(b=>b.textContent===label); }
function click(area:string,label:string) {
  const button=buttons(area).find(b=>b.textContent===label);
  if(!button || button.disabled) throw Error('Unavailable control: '+label);
  button.click();
}
function expand(area:string) { document.querySelector<HTMLElement>('#'+area+' .project-account > summary')!.click(); }
async function request(index:number, action:string, memberId?:string) {
  await until(()=>!!requests[index], 'Expected '+action);
  const seen=requests[index];
  check(seen.action==='registry.account.'+action && seen.memberId===memberId,'Request target or action changed');
  return seen;
}
async function run() {
  show('A',1);
  await until(()=>document.querySelectorAll('.project-account > summary').length===2,'Missing account entry');
  check(requests.length===0 && !has('member','Sign in') && !has('registry','Sign in'),'Opening a list requested an account or offered login');
  expand('registry');
  (await request(0,'status')).reply({state:'signedIn'});
  await until(()=>has('registry','Check balance'),'Signed-in registration cannot read usage');
  click('registry','Check balance');
  (await request(1,'usage')).reply({state:'signedIn',usage:{kind:'balance',balances:[{wallet:'bonus',currency:'CNY',total:'3.14'}]}});
  await until(()=>!!document.querySelector('#registry .project-account-usage')?.textContent?.includes('3.14 CNY'),'Official amount missing');
  expand('member');
  (await request(2,'status','A')).reply({state:'unknown',canSignOut:true});
  await until(()=>!!document.querySelector('#member [role="status"]')?.textContent?.includes('Status unknown'),'Missing unknown state');
  check(!has('member','Sign in') && !has('member','Sign out'),'Unknown state offered account mutation');
  show('A',2); await tick();
  check(requests.length===3 && !!document.querySelector('#member .project-account[open]'),'Same account refresh remounted or read again');
  click('member','Check sign-in');
  (await request(3,'status','A')).reply('error');
  await until(()=>has('member','Retry'),'Failed status has no retry');
  check(!has('member','Sign in'),'Read failure offered login');
  click('member','Retry');
  (await request(4,'status','A')).reply({state:'signedOut'});
  await until(()=>has('member','Sign in'),'Confirmed signed-out account cannot sign in');
  click('member','Sign in');
  (await request(5,'login','A')).reply({state:'pending',login:{attemptId:'official-A',url:'https://platform.deepseek.com/dsh/authorize'}});
  await until(()=>has('member','Cancel sign-in'),'Pending attempt lost its continuation controls');
  click('member','Check sign-in');
  const previous=await request(6,'status','A');
  show('B',2);
  check(!document.querySelector('#member .project-account[open]') && !has('member','Cancel sign-in'),'New target inherited pending approval');
  expand('member');
  (await request(7,'status','B')).reply({state:'signedIn',account:{label:'Member B'}});
  await until(()=>has('member','Check balance'),'Signed-in member cannot read wallet');
  previous.reply({state:'signedOut'}); await tick();
  check(!has('member','Sign in') && has('member','Check balance') && requests.length===8,'Late A receipt replaced B or triggered another request');
}
run().then(()=>{document.getElementById('outcome')!.textContent='passed';}, error=>{
  document.getElementById('outcome')!.textContent=String(error);
});
