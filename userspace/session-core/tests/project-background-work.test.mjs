import test from 'node:test';
import { serviceFixture, answer, call, done, completed, textOf } from './support/agentWakeFixture.mjs';
import { messageCommand, readEvents, waitUntil, providerEvent } from './local-agent-fixtures.mjs';
import assert from 'node:assert/strict';
import { projectTranscriptFacts, projectSessionHistory } from '../dist/local-agent/reducer.js';
import { journalModelViews } from '../dist/local-agent/modelView.js';
import { SessionConfigurationRegistry } from '../dist/local-agent/sessionConfiguration.js';
import { achbitProductComponents } from '../dist/local-agent/productInstructions.js';
import { responseStyleInstruction } from '../dist/local-agent/responseStyle.js';



test('coordinator background text stays private live and after replay, then an explicit public report survives', {timeout:10000}, async t=>{
  const sessionId='session:coordinator-audience';
  const privateDelta=Promise.withResolvers(), release=Promise.withResolvers();
  t.after(()=>release.resolve());
  const rpc=async(action,_address,signal)=>{
    if(action==='project.context')return {projectId:'p',memberId:'C'};
    if(action==='message.wait')await new Promise(resolve=>signal.aborted?resolve():signal.addEventListener('abort', resolve,{once:true}));
    return {throughSequence:0,deliveries:[]};
  };
  let publish=false, requestedPublication=false;
  const fixture=await serviceFixture(t,sessionId,async function*({request}){
    if(!publish){
      yield answer(request,'internal-review');
      privateDelta.resolve();
      await release.promise;
    } else if (!requestedPublication) {
      requestedPublication=true;
      yield call(request,'publish-one','agent',{action:'projectPublish'});
    } else yield answer(request,'public-report');
    yield done(request);
  },{collaboration:rpc});
  await fixture.service.submit({schemaVersion:'achbit.command.v3',type:'session.collaboration.set',sessionId,commandId:'role:p',role:'planner'});
  await fixture.service.submitProject(messageCommand(sessionId,'m1','Review A1'),'r1',false,true);
  await privateDelta.promise;
  const running=await fixture.service.snapshot(sessionId);
  assert.ok(!JSON.stringify(running.assistantDraft).includes('internal-review'));
  release.resolve();
  const first=await completed(fixture.service,sessionId);
  assert.ok(!first.messages.some(m=>m.content==='internal-review'));
  const saved=await readEvents(fixture.journal,sessionId);
  assert.ok(saved.some(e=>e.type==='message.committed' && e.payload.content==='internal-review'));
  assert.ok(saved.some(e=>e.type==='provider.turn.settled' && e.payload.outputAudience==='internal'));
  assert.ok(saved.some(e=>e.type==='context.composed' && e.payload.outputAudience==='internal'));
  const privateRead=projectTranscriptFacts(sessionId,await fixture.journal.readTranscriptFacts(sessionId));
  assert.ok(!JSON.stringify(privateRead).includes('internal-review'));
  assert.ok(!projectSessionHistory(sessionId,saved).messages.some(m=>m.content==='internal-review'));
  publish=true;
  await fixture.service.submitProject(messageCommand(sessionId,'m2','A2 is ready'),'r2',false,true);
  const second=await completed(fixture.service,sessionId);
  const replay=projectSessionHistory(sessionId,await readEvents(fixture.journal,sessionId));
  for(const snapshot of [second,replay]) assert.deepEqual(snapshot.messages.filter(m=>m.role==='assistant').map(m=>m.content),['public-report']);
  assert.ok(JSON.stringify(projectTranscriptFacts(sessionId,await fixture.journal.readTranscriptFacts(sessionId))).includes('public-report'));
  for (const view of [second,replay]) assert.equal(view.messages.find(m=>m.content==='public-report').publicationKind,'progress');

  const messages = await fixture.service.read({ sessionId, view: 'messages' });
  assert.deepEqual(messages.items.filter(item => item.role === 'assistant').map(item => item.content), ['public-report']);
  const hidden = saved.find(event => event.type === 'message.committed' && event.payload.content === 'internal-review');
  await assert.rejects(fixture.service.read({
    sessionId, view: 'messages', messageId: hidden.payload.messageId,
  }), /message_not_found/);
});

test('a human progress question wakes a parked background coordinator and receives its public answer', { timeout:10000 }, async t=>{
  const sessionId='session:human-project-wait';
  let awaitCount=0;
  const rpc=async(action,params,signal)=>{
    if(action==='project.context') return {projectId:'p',memberId:'C'};
    if(action==='message.await') {
      awaitCount++;
      return {replyTo:params.replyTo,ready:false};
    }
    if(action==='message.wait') await new Promise(resolve=>signal.aborted?resolve():signal.addEventListener('abort',resolve,{once:true}));
    return {throughSequence:0,deliveries:[]};
  };
  const fixture=await serviceFixture(t,sessionId,async function*({request,turn}){
    if(turn===1) yield call(request,'await-a','agent',{action:'projectWait',replyTo:'A1'});
    else {
      assert.equal(turn,2);
      assert.equal(request.messages.filter(m=>m.role==='user' && m.content==='How far along is A?').length,1);
      yield answer(request,'A is working on the first attempt.');
    }
    yield done(request);
  },{collaboration:rpc});
  await fixture.service.submit({schemaVersion:'achbit.command.v3',type:'session.collaboration.set',sessionId,commandId:'role',role:'planner'});
  await fixture.service.submitProject(messageCommand(sessionId,'bg','Coordinate A'),'R',false,true);
  await waitUntil(async()=>(await readEvents(fixture.journal,sessionId)).some(e=>e.type==='agent.control.completed' && e.payload.operation.action==='projectWait'),'park on the task attempt');
  const runId=(await fixture.service.snapshot(sessionId)).run.runId;
  assert.equal(fixture.requests.get(sessionId).length,1);
  await fixture.service.submit({...messageCommand(sessionId,'user-progress','How far along is A?'),runId});
  const finished=await completed(fixture.service,sessionId);
  assert.deepEqual(finished.messages.filter(m=>m.role==='assistant').map(m=>m.content),['A is working on the first attempt.']);
  assert.equal(awaitCount,1);
});

test('an acceptance refusal stays private and a signed acceptance is visible in the transcript and replay', {timeout:10000}, async t=>{
  const sessionId='session:cluster-acceptance';
  let signed=false, publish=true;
  const rpc=async(action,_params,signal)=>{
    if (action==='project.context') return {projectId:'p',memberId:'C'};
    if (action==='project.accept') return signed ? {accepted:true,requiredCount:2,acceptanceSequence:27}
      : {accepted:false,requiredCount:2,pending:[{taskId:'slow',status:'running'}]};
    if (action==='message.wait') await new Promise(resolve=>signal.aborted ? resolve() : signal.addEventListener('abort',resolve,{once:true}));
    return {throughSequence:0,deliveries:[]};
  };
  const fixture=await serviceFixture(t,sessionId,async function*({request}){
    if (publish) {
      publish=false;
      yield call(request,signed?'signed':'pending','agent',{action:'projectPublish',kind:'acceptance'});
    } else yield answer(request,signed?'All signed':'Premature approval');
    yield done(request);
  }, { collaboration: rpc, configurations: new SessionConfigurationRegistry(undefined, achbitProductComponents),
    extraInstructions: responseStyleInstruction({ emoji: 'off' }) });
  await fixture.service.submit({schemaVersion:'achbit.command.v3',type:'session.collaboration.set',sessionId,commandId:'planner',role:'planner'});
  await fixture.service.submitProject(messageCommand(sessionId,'partial','First return'),'r1',false,true);
  const interim=await completed(fixture.service,sessionId);
  assert.ok(!interim.messages.some(m=>m.content==='Premature approval'));
  signed=true; publish=true;
  await fixture.service.submitProject(messageCommand(sessionId,'signed','Last signed return'),'r2',false,true);
  const final=await completed(fixture.service,sessionId);
  const saved=await readEvents(fixture.journal,sessionId);
  const replay=projectSessionHistory(sessionId,saved);
  for (const view of [final,replay]) {
    assert.deepEqual(view.messages.filter(m=>m.role==='assistant').map(m=>[m.content,m.publicationKind]),[['All signed','acceptance']]);
  }
  const receipts = saved.filter(event => event.type === 'context.composed').map(event => event.payload);
  assert.deepEqual(receipts.map(r => r.outputAudience), ['internal', 'internal', 'internal', 'acceptance']);
  assert.deepEqual(receipts.map(r => r.messages.some(m => m.contributionId === 'instruction:achbit.response-style')),
    [false, false, false, true]);
  assert.deepEqual(fixture.requests.get(sessionId).map(r => r.messages.some(m => m.content.includes('<response_style>'))),
    [false, false, false, true]);
});

test('an assignment-needed bus notification wakes the planner while the sending task is still parked', async t=>{
  const sessionId='session:assignment-gate-wake';
  const notice={deliveryId:'notice',messageId:'host-letter',sequence:1,from:'@host',type:'assignment.required',text:'The editor has a queued handoff and needs its formal assignment.'};
  let visible=false,acked=false,wake,waits=0,assignments=0;
  const rpc=async(action,args,signal)=>{
    if (action==='project.context') return {projectId:'exhibit',memberId:'center'};
    if (action==='message.await') {waits++;return {ready:false,replyTo:args.replyTo};}
    if (action==='task.create') {assignments++;assert.equal(args.member,'Editor');return {id:'edit',attempts:[{id:'edit-1'}],status:'queued'};}
    if (action==='message.ack') {acked=true;return {acknowledged:true};}
    if (action==='message.wait' && (!visible || acked))
      await new Promise(resolve=>{wake=resolve;if (signal.aborted) resolve();else signal.addEventListener('abort',resolve,{once:true});});
    return {throughSequence:visible ? 1 : 0,deliveries:visible && !acked ? [notice] : []};
  };
  const live=await serviceFixture(t,sessionId,async function*({request,turn}){
    if(turn===1) yield call(request,'await-writer','agent',{action:'projectWait',replyTo:'writer'});
    else if(turn===2) {
      assert.match(textOf(request),/queued handoff/);
      yield call(request,'dispatch','agent',{action:'projectAssign',member:'Editor',task:'Edit the exhibit'});
    } else {assert.equal(turn,3);yield answer(request,'Editing started');}
    yield done(request);
  },{collaboration:rpc});
  await live.service.submit({schemaVersion:'achbit.command.v3',type:'session.collaboration.set',sessionId,commandId:'role',role:'planner'});
  await live.service.submit(messageCommand(sessionId,'human','Prepare the exhibit.'));
  await waitUntil(()=>waits===1,'planner parked on the unfinished writer');
  visible=true;wake?.();
  const finished=await completed(live.service,sessionId);
  assert.equal(assignments,1);assert.equal(waits,1);assert.equal(acked,true);
  assert.equal(finished.messages.find(m=>m.content==='Editing started').publicationKind,'progress');
});

test('a logical project wait accepts only the current attempt confirmed by its original Host request', async t => {
  const sessionId = 'session:logical-project-wait';
  const letters = [], acknowledged = new Set(), checked = [];
  let wake;
  const rpc = async (action, address, signal) => {
    if (action === 'project.context') return { projectId:'p', memberId:'coordinator' };
    if (action === 'message.await') {
      checked.push(address.requestId);
      const current = letters.find(m => m.resultRef.attemptId === 'A2');
      return {replyTo:'task', ready:!!current, ...(current ? {delivery:{messageId:current.messageId}} : {})};
    }
    if (action === 'message.ack') { acknowledged.add(address.deliveryId); return {}; }
    const unread = () => letters.filter(m => !acknowledged.has(m.deliveryId));
    if (action === 'message.wait' && !unread().length) await new Promise(resolve => {
      wake = resolve;
      if (signal.aborted) resolve(); else signal.addEventListener('abort',resolve,{once:true});
    });
    return {throughSequence:letters.length,deliveries:unread()};
  };
  const f = await serviceFixture(t, sessionId, async function*({request, turn}) {
    if (turn === 1) yield call(request,'pending-result','agent',{action:'projectWait',replyTo:'task'});
    else yield answer(request,'Reviewed the current result.');
    yield done(request);
  }, {collaboration:rpc});
  await f.service.submit({schemaVersion:'achbit.command.v3',type:'session.collaboration.set',sessionId,commandId:'planner',role:'planner'});
  await f.service.submit(messageCommand(sessionId,'begin','Wait for the retry.'));
  await waitUntil(async () => (await readEvents(f.journal,sessionId)).some(e => e.type === 'agent.control.completed'), 'wait registered');
  const add = attemptId => {
    letters.push({sequence:letters.length+1, deliveryId:'letter-'+attemptId, messageId:'result-'+attemptId,
      from:'worker', type:'task.result', replyTo:'task', resultRef:{taskId:'task',attemptId}, text:'Result '+attemptId});
    wake?.();
  };
  add('A1');
  await waitUntil(() => acknowledged.has('letter-A1') && (checked.length >= 2 || f.requests.get(sessionId).length > 1), 'stale task result evaluated');
  assert.equal(f.requests.get(sessionId).length, 1, 'a late A1 cannot resume the coordinator waiting for A2');
  add('A2');
  await completed(f.service,sessionId);
  assert.equal(f.requests.get(sessionId).length,2);
  const result = f.requests.get(sessionId)[1].messages.find(m => m.role === 'tool' && m.providerCallId === 'pending-result');
  assert.deepEqual(JSON.parse(result.content),{replyTo:'task',ready:true,messageId:'result-A2'});
  assert.deepEqual([...new Set(checked)], [checked[0]]);
  const facts = await readEvents(f.journal,sessionId);
  assert.deepEqual(facts.filter(e => e.type === 'agent.message.received').map(e => e.payload.messageId), ['result-A1','result-A2']);
  const frozen = journalModelViews(facts).contributions.get('agent-control:'+checked[0]);
  assert.deepEqual(JSON.parse(frozen.message.content),JSON.parse(result.content));
  const {prepareContextCompaction} = await import('../dist/local-agent/compaction.js');
  const start = facts.find(e => e.type === 'run.started');
  const source = facts.find(e => e.type === 'agent.message.received' && e.payload.messageId === 'result-A2');
  const prefix = facts.filter(e => e.sequence <= source.sequence);
  const summary = prepareContextCompaction({
    sessionId, runId:start.runId, runtime:start.payload.runtimeSnapshot, workspaceBindings:start.payload.workspaceBindings,
    events:prefix, historyEvents:prefix, projectReply:{callId:checked[0],messageId:'result-A2',sourceSequence:source.sequence},
    requestEvent:{type:'context.compaction.requested',payload:{providerRequestId:'summary',coveredThroughSequence:source.sequence,trigger:'pressure'}},
  });
  const summarized = summary.request.messages.find(m => m.role === 'tool' && m.providerCallId === 'pending-result');
  assert.deepEqual(JSON.parse(summarized.content),JSON.parse(result.content), 'pressure compaction can be the first view that receives the confirmed result');
});

test('only coordinator wake-ups retain personal style for a possible public answer', async t => {
  const id = 'session:assignment-style';
  const f = await serviceFixture(t, id, async function*({ request }) {
    yield answer(request, 'Acknowledged.');
    yield done(request);
  }, {
    configurations: new SessionConfigurationRegistry(undefined, achbitProductComponents),
    extraInstructions: responseStyleInstruction({ emoji: 'off' }),
    collaboration: async (action, address, signal) => {
      if (action === 'project.context') return { projectId: 'p', memberId: 'M' };
      if (action === 'message.wait') await new Promise(resolve => signal.aborted ? resolve() : signal.addEventListener('abort', resolve, { once: true }));
      return { throughSequence: 0, deliveries: [] };
    },
  });
  async function assign(runId, duty, requiresPlanner) {
    const reply = await f.service.submitProject(messageCommand(id, 'cmd:' + runId, 'Review assignment.'), runId, duty, requiresPlanner);
    assert.equal(reply.status, 'accepted');
    await completed(f.service, id);
  }
  await assign('member', false, false);
  await f.service.submit({ schemaVersion: 'achbit.command.v3', type: 'session.collaboration.set', sessionId: id, commandId: 'role', role: 'planner' });
  await assign('ordinary-assignment', false, false);
  await assign('duty', true, true);
  await assign('coordinator-wake', false, true);
  const runs = (await readEvents(f.journal, id)).filter(e => e.type === 'run.started');
  assert.deepEqual(runs.map(e => [e.runId, e.payload.runtimeSnapshot.instructions.some(item => item.id === 'achbit.response-style')]),
    [['member', false], ['ordinary-assignment', false], ['duty', false], ['coordinator-wake', true]]);
  assert.ok(f.requests.get(id).every(request => !textOf(request).includes('<response_style>')));
});

test('read-only project duty leaves an addressed question for the next member allowed to answer', async t => {
  const id = 'session:readonly-duty-mail', calls = [], answers = [];
  let acked = false;
  const letter = {sequence:3,deliveryId:'d',messageId:'q',from:'peer',type:'question',text:'Which variant?'};
  const rpc = async (action,address,signal) => {
    calls.push([address.runId,action]);
    if (action === 'project.context') return {projectId:'p',memberId:'worker'};
    if (action === 'message.ack') { acked = true; return {}; }
    if (action === 'message.send') { answers.push(address.replyTo); return {messageId:'a'}; }
    if (action === 'message.wait') await new Promise(resolve => signal.aborted ? resolve() : signal.addEventListener('abort',resolve,{once:true}));
    return {throughSequence:3,deliveries:acked ? [] : [letter]};
  };
  const f = await serviceFixture(t,id,async function*({request,turn}) {
    if (turn === 2) yield call(request,'reply','agent',{action:'projectSend',to:['peer'],type:'answer',replyTo:'q',text:'Use B.'});
    else yield answer(request,'Complete.');
    yield done(request);
  },{collaboration:rpc});
  await f.service.submitProject(messageCommand(id,'duty','Review progress.'),'readonly',true);
  await completed(f.service,id);
  const first = f.requests.get(id)[0];
  assert.equal(first.tools.some(tool => tool.name === 'agent'),false);
  assert.ok(first.tools.some(tool => tool.name === 'interaction_request'), 'the duty may ask the human directly');
  assert.deepEqual(calls,[], 'the duty cannot reserve or acknowledge peer questions');
  await f.service.submitProject(messageCommand(id,'member','Handle your mailbox.'),'member',false);
  await completed(f.service,id);
  assert.ok(f.requests.get(id)[1].messages.some(m => m.role === 'user' && m.content.includes('Which variant?')));
  assert.deepEqual(answers,['q']);
  const deliveries = (await readEvents(f.journal,id)).filter(e => e.type === 'agent.message.received');
  assert.deepEqual(deliveries.map(e => [e.runId,e.payload.deliveryId]),[['member','d']]);
});

for (const assigned of [[], [{workspaceId:'workspace:assigned',displayName:'Assigned workspace'}]]) {
  test('provider continuation keeps frozen assignment bindings for '+(assigned.length ? 'one assigned directory' : 'an empty assignment'), async t => {
    const id = 'session:assignment-continuation-'+assigned.length;
    const f = await serviceFixture(t,id,async function*({request,turn}) {
      if (turn <= 2) {
        yield providerEvent(request.requestId,'failed',{code:'provider_error',message:'Busy',diagnostics:{
          source:'providerTransport',phase:'response',category:'provider',retryable:false,causes:[],providerError:{retryDirective:'NO_MORE_RETRY'}}});
      } else { yield answer(request,'Completed the assigned review.'); yield done(request); }
    });
    await f.service.submitProject(messageCommand(id,'assigned','Review the assigned evidence.'),'original',true,false,false,assigned);
    for (let n=0; n<2; n++) {
      await waitUntil(async () => (await f.service.snapshot(id)).run?.status === 'failed','provider refusal');
      const {run} = await f.service.snapshot(id);
      const reply = await f.service.submit({schemaVersion:'achbit.command.v3',type:'provider.continue',sessionId:id,runId:run.runId,commandId:'resume-'+n});
      assert.equal(reply.status,'accepted');
    }
    await completed(f.service,id);
    const ids = assigned.map(b => b.workspaceId);
    assert.deepEqual(f.preparations.get(id).map(v => [v.workspaceBindingIds,v.projectInstructionBindingIds]), Array.from({length:3},()=>[ids,ids]));
    const starts = (await readEvents(f.journal,id)).filter(e => e.type === 'run.started');
    assert.deepEqual(starts.map(e => e.payload.workspaceBindings),[assigned,assigned,assigned]);
    assert.ok(starts.every(e => e.payload.runtimeSnapshot.projectAssignment && e.payload.runtimeSnapshot.dutyReadOnly));
  });
}

test('a coordinator cannot sleep indefinitely on the order whose worker is awaiting its answer', {timeout:10000}, async t=>{
  const sessionId='session:classic-question-cycle';
  let answered=false;
  const rpc=async(action,params,signal)=>{
    if(action==='project.context') return {projectId:'p',memberId:'A',waitingClassicOrder:'order',
      ...(!answered?{blockingClassicQuestion:'second-question'}:{})};
    if(action==='message.send') {
      assert.equal(params.replyTo,'second-question');
      answered=true;
      return {status:'received',messageId:'a2'};
    }
    if(action==='message.await') return {replyTo:'order',ready:true,delivery:{messageId:'done'}};
    if(action==='message.wait')await new Promise(resolve=>signal.aborted?resolve():signal.addEventListener('abort',resolve,{once:true}));
    return {throughSequence:0,deliveries:[]};
  };
  const f=await serviceFixture(t,sessionId,async function*({turn,request}) {
    if(turn===1)yield call(request,'bounded','session',{action:'wait',timeoutSeconds:.01});
    if(turn===2)yield call(request,'cycle','session',{action:'wait'});
    if(turn===3) {
      assert.match(textOf(request),/second-question/);
      yield call(request,'reply','agent',{action:'projectSend',type:'answer',to:[],text:'Use the agreed style.',replyTo:'second-question'});
    }
    if(turn===4)yield answer(request,'Done.');
    yield done(request);
  },{collaboration:rpc});
  await f.service.submit({schemaVersion:'achbit.command.v3',type:'session.collaboration.set',sessionId,commandId:'planner',role:'planner'});
  await f.service.submit(messageCommand(sessionId,'begin','Continue the classic order.'));
  const controls=async()=>(await readEvents(f.journal,sessionId)).filter(e=>e.type.startsWith('session.control.'));
  await waitUntil(async()=>(await controls()).length>=2,'both wait decisions');
  assert.deepEqual((await controls()).map(e=>e.type),['session.control.completed','session.control.rejected']);
  await completed(f.service,sessionId);
  assert.equal(answered,true);
  assert.equal(f.requests.get(sessionId).length,4);
});

test('a background build finishes during a managed classic order without resolving it or polling the model', {timeout:12000}, async t=>{
  const {emptyKernel,completedExecutionReply}=await import('./local-agent-fixtures.mjs');
  const sessionId='session:classic-with-managed-build';
  const processTool={name:'process',toolBindingRef:'binding:process',origin:'coreBuiltin',description:'Managed process',
    availability:'callable',possibleEffects:[],inputSchema:{type:'object',additionalProperties:true,properties:{}}};
  let job,letter,acked=false,dispatches=0;
  const signalProcess=Promise.withResolvers(), signalLetter=Promise.withResolvers();
  const block=(promise,signal)=>signal.aborted ? undefined : Promise.race([promise,new Promise(resolve=>signal.addEventListener('abort',resolve,{once:true}))]);
  const kernel=emptyKernel({
    async execute(req) {
      assert.equal(req.toolName,'process');
      job={jobId:'job:build',sessionId,runId:req.runId,callId:req.callId,revision:1,toolName:'bash',command:'compile',
        targets:['.'],status:'active',startedAt:String(Date.now()),output:{stdout:'',stderr:'',stdoutBytes:0,stderrBytes:0,truncated:false}};
      return completedExecutionReply(req,{job});
    },
    async readProcesses(req,signal) {
      const pending=()=>job && job.runId===req.runId && req.revisions?.[job.jobId]!==job.revision;
      if(req.waitMs && !pending())await block(job?.status==='completed'?new Promise(()=>{}):signalProcess.promise,signal);
      return pending()?[structuredClone(job)]:[];
    }
  });
  const rpc=async(action,args,signal)=>{
    if(action==='project.context') return {projectId:'p',memberId:'coordinator'};
    if(action==='task.create') {
      dispatches++;
      return {id:'order',attempts:[{id:'attempt'}],status:'queued',classic:{stage:'plan',orderId:'order',workerIds:['worker']}};
    }
    if(action==='message.await')return {replyTo:'order',ready:!!letter,...(letter?{delivery:{messageId:letter.messageId}}:{})};
    if(action==='message.ack') {acked=true;return {};}
    if(action==='message.wait' && (!letter || acked))await block(acked?new Promise(()=>{}):signalLetter.promise,signal);
    return {throughSequence:letter?1:0,deliveries:letter&&!acked?[letter]:[]};
  };
  const f=await serviceFixture(t,sessionId,async function*({turn,request}){
    if(turn===1)yield call(request,'build','process',{action:'start',tool:'bash',input:{command:'compile'}});
    if(turn===2)yield call(request,'plan','agent',{action:'projectAssign',member:'planner',task:'Check build plan'});
    if(turn===3) {
      assert.match(textOf(request),/job:build/);
      const receipt=request.messages.find(m=>m.providerCallId==='plan'&&m.role==='tool');
      assert.equal(JSON.parse(receipt.content).ready,false);
      yield call(request,'pending-order','agent',{action:'projectWait',replyTo:'order'});
    }
    if(turn===4)yield answer(request,'Received both results.');
    yield done(request);
  },{collaboration:rpc,preparation:{tools:[processTool]},kernel:()=>kernel});
  await f.service.submit({schemaVersion:'achbit.command.v3',type:'session.collaboration.set',sessionId,commandId:'planner',role:'planner'});
  await f.service.submit(messageCommand(sessionId,'begin','Start the build and a classic assignment.'));
  const registered=action=>waitUntil(async ()=>(await readEvents(f.journal,sessionId)).some(e=>e.type==='agent.control.completed'
    && e.payload.operation.action===action && e.payload.result.wait),action+' was parked');
  await registered('projectAssign');
  assert.equal(f.requests.get(sessionId).length,2);
  job={...job,revision:2,status:'completed',completedAt:String(Date.now()),result:{exitCode:0,durationMs:100,timedOut:false}};
  signalProcess.resolve();
  await registered('projectWait');
  assert.equal(f.requests.get(sessionId).length,3);
  letter={sequence:1,deliveryId:'d',messageId:'m',from:'worker',type:'task.result',replyTo:'order',resultRef:{taskId:'order',attemptId:'attempt'},text:'Reviewed'};
  signalLetter.resolve();
  await completed(f.service,sessionId);
  assert.equal(dispatches,1);
  assert.equal(f.requests.get(sessionId).length,4);
  assert.equal(acked,true);
});
