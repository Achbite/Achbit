import test from 'node:test';
import assert from 'node:assert/strict';
import Ajv2020 from 'ajv/dist/2020.js';
import { agentOperationDefinitions, decodeAgentOperation } from '../dist/local-agent/sessionControls.js';
import { openProjectInbox, projectOperation, runProjectOperation } from '../dist/local-agent/projectMailbox.js';
import { projectTicket } from '../dist/local-agent/sessionWake.js';
import { assertRuntimeContract } from './support/runtimeContract.mjs';

for (const timing of ['concurrent', 'delayed']) test(`a ${timing} project notification shares receipts with the turn-start read`, async () => {
  const stopped = new AbortController();
  const notification = Promise.withResolvers();
  const page = { throughSequence: 2, deliveries: [1, 2].map(sequence => ({
    sequence, deliveryId: 'd' + sequence, messageId: 'm' + sequence, from: 'peer', text: 'Same body',
  })) };
  const received = [], acknowledgements = [];
  let waits = 0;
  const rpc = async (action, input) => {
    if (action === 'project.context') return { projectId: 'p', memberId: 'worker' };
    if (action === 'message.wait') {
      if (++waits === 1) return notification.promise;
      stopped.abort();
      return { throughSequence: 2, deliveries: [] };
    }
    if (action === 'message.recv') {
      if (timing === 'concurrent') notification.resolve(page);
      return page;
    }
    assert.equal(action, 'message.ack');
    acknowledgements.push(input.deliveryId);
    return { acknowledged: true };
  };
  const inbox = openProjectInbox(rpc, 'session', 'run', false, async mail => {
    received.push(mail.deliveryId);
  }, stopped.signal);
  const listening = inbox.listen();
  await inbox.drain();
  notification.resolve(page);
  await listening;
  assert.deepEqual(received, ['d1', 'd2']);
  assert.deepEqual(acknowledgements, ['d1', 'd2']);
});

test('the journal contract accepts direct connections and requires both member identities', () => {
  const connect = decodeAgentOperation({ action: 'projectConnectMembers', member: 'Editor', peer: 'Writer' });
  assertRuntimeContract('AgentOperation', connect);
  assert.throws(() => assertRuntimeContract('AgentOperation', { ...connect, peer: undefined }));
  assert.throws(() => assertRuntimeContract('AgentOperation', { ...connect, extra: true }));
});

test('the journal contract accepts installed native executors only under their matching names', () => {
  for (const kind of ['pi', 'codex', 'dsh']) {
    const executor = { kind, name: kind, executable: kind, transport: 'native-protocol', model: 'chosen', effort: 'high' };
    const create = decodeAgentOperation({ action: 'projectCreateMember', name: 'Worker', executor });
    assertRuntimeContract('AgentOperation', create);
    assert.throws(() => assertRuntimeContract('AgentOperation', { ...create, registrationId: 'also' }));
    for (const patch of [{ executable: '/other' }, { executable: kind === 'pi' ? 'dsh' : 'pi' }, { args: [] }]) {
      assert.throws(() => assertRuntimeContract('AgentOperation', { ...create, executor: { ...executor, ...patch } }));
    }
  }
});

test('an overlapping project read retries a failed receipt without acknowledging an unjournaled message', async () => {
  const attempts = [];
  let acknowledgements = 0;
  const rpc = async action => {
    if (action === 'project.context') return { projectId: 'p', memberId: 'worker' };
    if (action === 'message.recv') return { throughSequence: 1, deliveries: [
      { sequence: 1, deliveryId: 'd', messageId: 'm', from: 'peer', text: 'Review' },
    ] };
    assert.equal(action, 'message.ack');
    attempts.push('ack');
    if (++acknowledgements === 1) throw new Error('receipt unavailable');
    return { acknowledged: true };
  };
  const inbox = openProjectInbox(rpc, 'session', 'run', false, async () => {
    attempts.push('journal');
    if (attempts.length === 1) throw new Error('journal unavailable');
  }, new AbortController().signal);
  await assert.rejects(inbox.drain(), /journal unavailable/);
  await Promise.all([assert.rejects(inbox.drain(), /receipt unavailable/), inbox.drain()]);
  assert.deepEqual(attempts, ['journal', 'journal', 'ack', 'journal', 'ack']);
});

test('a host-addressed answer needs its original question id in the journal and decoder',()=>{
  const answer={action:'projectSend',type:'answer',to:[],replyTo:'q',text:'Informal'};
  assertRuntimeContract('AgentOperation',decodeAgentOperation(answer));
  const {replyTo,...withoutReply}=answer;
  for(const invalid of [withoutReply,{...answer,replyTo:''},{...answer,type:'question'}]){
    assert.throws(()=>assertRuntimeContract('AgentOperation',invalid));
    assert.throws(()=>decodeAgentOperation(invalid));
  }
});

test('a classic handoff parks on its own committed receipt, never on an unrelated message or ready answer', async () => {
  const calls=[];
  const ask={action:'projectSend',type:'question',text:'Which style?',to:['coordinator']};
  const delivered={status:'received',messageId:'q1',deliveries:[{id:'one'}]};
  const ctx={projectId:'p',memberId:'writer',activeClassicStage:'execute'};
  async function run(context,op,receipt,wait) {
    calls.length=0;
    return runProjectOperation(async (method,input)=>{
      calls.push([method,input.requestId,input.replyTo]);
      return method==='message.await' ? wait(input.replyTo) : receipt;
    },context,'s','r','call',op,new AbortController().signal);
  }
  const pending=replyTo=>({replyTo,ready:false});
  const result=await run(ctx,ask,delivered,pending);
  assert.equal(projectTicket(ask,result),'q1');
  assert.deepEqual(calls,[['message.send','call',undefined],['message.await','call:dependency','q1']]);
  assert.equal(projectTicket(ask,{...result,messageId:'other'}),undefined);
  const answered=await run(ctx,ask,delivered,replyTo=>({replyTo,ready:true}));
  assert.equal(projectTicket(ask,answered),undefined);
  for(const [context,op,receipt] of [[{...ctx,activeClassicStage:undefined},ask,delivered],[ctx,{...ask,type:'progress'},delivered],
    [ctx,ask,{...delivered,deliveries:[{},{}]}],[ctx,ask,{...delivered,status:'blocked'}]]) {
    assert.deepEqual(await run(context,op,receipt,pending),receipt);
    assert.equal(calls.length,1);
  }
  const answer={...ask,type:'answer',replyTo:'q1'};
  const restored=await run({...ctx,waitingClassicOrder:'plan'},answer,{...delivered,messageId:'a1'},pending);
  assert.equal(projectTicket(answer,restored),'plan');
  const op={action:'projectAssign',member:'planner',task:'plan'};
  const receipt={id:'t',attempts:[{id:'attempt'}],status:'queued',classic:{orderId:'t',stage:'plan',workerIds:['a','b']}};
  assert.equal(projectTicket(op,await run(ctx,op,receipt,pending)),'t');
  const lost=await run(ctx,op,receipt,()=>{throw new Error('mailbox unavailable')});
  assert.equal(lost.taskId,'t');
  assert.equal(lost.dependencyError,'mailbox unavailable');
  assert.equal(projectTicket(op,lost),undefined);
  assert.deepEqual(calls.map(c=>c[0]),['task.create','message.await']);
});

test('project tools accept member names without choosing queue or request identities and validate the reviewed delivery', async () => {
  const definitions = agentOperationDefinitions({ messaging:true, delegation:true, continuation:false }, { project:true });
  assert.deepEqual(definitions.find(op => op.action === 'projectAssign').inputSchema.required, ['action','member','task']);
  const send = decodeAgentOperation({ action:'projectSend', to:['开发 / 审查'], text:'已生成数据', type:'evidence', tags:['csv'] });
  const assign = decodeAgentOperation({ action:'projectAssign', member:'开发 / 审查', task:'验证数据' });
  const selection = {action:'projectAssign',member:'planner',task:'Plan',classicWorkerIds:['left','right']};
  assert.deepEqual(decodeAgentOperation(selection),selection);
  for (const ids of [[],['left','left'],'worker',[null]]) {
    assert.throws(()=>decodeAgentOperation({...selection,classicWorkerIds:ids}));
  }
  const legacy = decodeAgentOperation({ action:'projectAssign', memberId:'member-7', task:'验证数据' });
  const review = decodeAgentOperation({ action:'projectReview', taskId:'t', attemptId:'a', decisionId:'d', decision:'revise', note:'需要原始 CSV' });
  assert.throws(() => decodeAgentOperation({...review,decision:'maybe'}));
  const run = (operation, rpc) => projectOperation(rpc,{projectId:'p',memberId:'lead'},'session','run','tool-call',operation,new AbortController().signal);
  for (const [operation, expected] of [[assign,{member:'开发 / 审查'}],[legacy,{memberId:'member-7'}]]) {
    await run(operation, async (action,args) => {
      assert.equal(action,'task.create');
      assert.deepEqual(args,{sessionId:'session',runId:'run',projectId:'p',requestId:'tool-call',title:'验证数据',...expected});
      return {id:'t',attempts:[{id:'a'}],status:'queued'};
    });
  }
  const direct=decodeAgentOperation({...assign,deliverTo:'开发 B'});
  assert.throws(()=>decodeAgentOperation({...direct,reviewerId:'critic'}));
  assert.throws(()=>decodeAgentOperation({...direct,classicWorkerIds:['worker']}));
  for (const deliveryMode of ['notify', 'text', 'work']) {
    const forward = decodeAgentOperation({ ...direct, deliveryMode });
    assertRuntimeContract('AgentOperation', forward);
    await run(forward, async (action, args) => {
      assert.equal(action, 'task.create');
      assert.equal(args.deliveryMode, deliveryMode);
      return {id:'routed', attempts:[{id:'a1'}], status:'queued', deliverTo:'worker-id'};
    });
    const message = decodeAgentOperation({ action:'projectSend', to:['writer'], text:'Draft', deliveryMode });
    assertRuntimeContract('AgentOperation', message);
    await run(message, async (action, args) => {
      assert.equal(action, 'message.send');
      assert.equal(args.deliveryMode, deliveryMode);
      return {messageId:'m'};
    });
  }
  assert.throws(() => decodeAgentOperation({...direct, deliveryMode:'unknown'}));
  assert.throws(() => decodeAgentOperation({...assign, deliveryMode:'text'}));
  assert.throws(() => decodeAgentOperation({...send, type:'question', deliveryMode:'notify'}));
  const routed=await run(direct,async(action,args)=>{
    assert.equal(action,'task.create');
    assert.equal(args.deliverTo,'开发 B');
    return {id:'routed',attempts:[{id:'a1'}],status:'queued',deliverTo:'worker-id'};
  });
  assert.deepEqual(routed,{taskId:'routed',attemptId:'a1',status:'queued',replyTo:'routed',deliverTo:'worker-id'});
  const order = {id:'t',attempts:[{id:'a'}],status:'queued'};
  assert.deepEqual(await run(assign, async () => order), {taskId:'t',attemptId:'a',status:'queued',replyTo:'t'});
  const classic = {stage:'plan',orderId:'t',workerIds:['left','right'],reviewerId:'reviewer'};
  const ticket = await run(selection, async () => ({...order,classic}));
  assert.equal(ticket.replyTo,'t');
  assert.deepEqual(ticket.classic,classic);
  assert.match(ticket.automaticHandoff,/projectWait.*do not assign/i);
  for (const invalid of [null, {}, {...classic,stage:'review'}, {...classic,orderId:'other'}]) {
    await assert.rejects(run(selection, async () => ({...order,classic:invalid})), /project_dispatch_receipt_invalid/);
  }
  await run(send,async (action,args) => {
    assert.equal(action,'message.send'); assert.deepEqual(args.to,['开发 / 审查']);
    assert.equal(args.type,'evidence'); assert.deepEqual(args.tags,['csv']); assert.equal(args.requestId,'tool-call');
    return {messageId:'m'};
  });
  const reply = decodeAgentOperation({action:'projectSend',to:['specialist'],text:'Use the approved scope',type:'answer',replyTo:'escalation-1'});
  await run(reply,async(action,args)=>{
    assert.equal(action,'message.send');
    assert.equal(args.type,'answer');assert.equal(args.replyTo,'escalation-1');assert.deepEqual(args.to,['specialist']);
    return {messageId:'answer-1'};
  });
  const decision = {decisionId:'d',status:'revisionRequested',decidedBy:'lead'};
  assert.deepEqual(await run(review,async (action,args) => {
    assert.equal(action,'task.review'); assert.equal(args.note,'需要原始 CSV'); assert.equal(args.requestId,'tool-call');
    return {id:'t',attempts:[{id:'a',review:decision}]};
  }),{taskId:'t',attemptId:'a',review:decision});
  assert.deepEqual(await run(review,async()=>({id:'t',attempts:[{id:'a',review:decision},{id:'a2',revisionOf:'a'}]})),
    {taskId:'t',attemptId:'a',review:decision,nextAttemptId:'a2',replyTo:'a2'});
  const revision={id:'t',status:'queued',classic:{stage:'execute',orderId:'plan'},attempts:[{id:'a',review:decision},{id:'a2',revisionOf:'a'}]};
  assert.deepEqual(await run(review,async()=>revision),
    {taskId:'t',attemptId:'a',review:decision,nextAttemptId:'a2',replyTo:'t'});
  const retry = {action:'projectRetry',taskId:'t',attemptId:'a'};
  assert.equal((await run(retry,async()=>revision)).replyTo,'t');
  assert.equal((await run(retry,async()=>({...revision,classic:undefined}))).replyTo,'a2');
  await assert.rejects(run(review,async () => ({id:'other',attempts:[{id:'a',review:decision}]})),/receipt_invalid/);
});

test('review and inspection surface the current order separately from signing a delivery', async () => {
  const calls = [];
  const review = { decisionId:'d', status:'accepted' };
  const task = { id:'t', attempts:[{ id:'a', review }] };
  const orderAcceptance = { status:'ready', requiredCount:1, pendingCount:0 };
  const inspect = { action:'projectInspect', taskId:'t', attemptId:'a' };
  const sign = { ...inspect, action:'projectReview', decision:'accept', decisionId:'d', note:'Verified' };
  const run = (operation, state) => runProjectOperation(async action => {
    calls.push(action);
    return { ...(action === 'task.review' ? task : {task}), orderAcceptance:state };
  }, {projectId:'p',memberId:'lead'}, 'session','run','call',operation,new AbortController().signal);
  const waiting = { status:'pending', requiredCount:2, pendingCount:1 };
  assert.deepEqual((await run(sign, waiting)).orderAcceptance, waiting);
  const result = await run(sign, orderAcceptance);
  assert.equal(result.review.status, 'accepted');
  assert.deepEqual(result.orderAcceptance, { ...orderAcceptance, availableAction:{action:'projectPublish',kind:'acceptance'} });
  assert.deepEqual((await run(inspect, orderAcceptance)).orderAcceptance, result.orderAcceptance);
  const published = {status:'accepted', requiredCount:1, acceptanceSequence:12};
  assert.deepEqual((await run(inspect, published)).orderAcceptance, published);
  assert.deepEqual(calls, ['task.review','task.review','attempt.read','attempt.read']);
});

test('isolated reviewer is scoped to read-only evidence and returns a correlated plan or delivery receipt', async () => {
  const { stageForRequest } = await import('../dist/local-agent/sessionCapabilities.js');
  const writable = ['fs.read','session.read','shell.exec','fs.patch'].map(name=>({name}));
  const stage = stageForRequest({}, {projectOpinion:true,dutyReadOnly:true,tools:writable,webSearch:{owner:'local'}}, {});
  assert.deepEqual(stage.tools.map(t=>t.name),['fs.read']);
  assert.deepEqual(stage.controls,[]);
  assert.equal(stage.webSearch.owner,'unavailable');
  const request = { action:'projectRequestOpinion',reviewerId:'independent' };
  const discover = ids => agentOperationDefinitions({messaging:true, delegation:true, continuation:false},
    {project:true, opinionReviewerIds:ids}).find(item=>item.action==='projectRequestOpinion');
  assert.equal(discover([]),undefined);
  const validate = new Ajv2020({strict:false}).compile(discover(['independent']).inputSchema);
  assert.equal(validate(request),false);
  assert.equal(validate({...request,taskId:'partial',proposal:'scope'}),false);
  assert.equal(validate({...request,reviewerId:'external',proposal:'scope'}),false);
  assert.throws(()=>decodeAgentOperation(request));
  assert.throws(()=>decodeAgentOperation({...request,taskId:'no-attempt',proposal:'scope'}));
  for (const [subject, source] of [[{proposal:'Preserve old clients'},{sessionId:'s',runId:'r'}],[{taskId:'t',attemptId:'a'},{taskId:'t',attemptId:'a'}]]) {
    const op=decodeAgentOperation({...request,...subject});
    assert.equal(validate({...request,...subject}),true);
    const reply=await projectOperation(async (action,args)=>{
      assert.equal(action,'task.opinion'); assert.equal(args.reviewerId,'independent');
      return {id:'opinion',attempts:[{id:'opinion-run'}],status:'queued',memberId:'independent',opinionFor:source};
    },{projectId:'p',memberId:'lead'},'s','r','call',op,new AbortController().signal);
    assert.equal(reply.replyTo,'opinion');
  }
});

test('planner model defaults accept only member overrides and verify the Host receipt', async () => {
  const capabilities={messaging:true,delegation:true,continuation:false};
  const discover=projectPlanner=>agentOperationDefinitions(capabilities,{project:true,projectPlanner}).some(op=>op.action==='projectConfigureModel');
  assert.equal(discover(true),true); assert.equal(discover(false),false);
  const input={action:'projectConfigureModel',member:'Pi 复核员'};
  for (const extra of [{},{effort:'extreme'},{model:'x',executable:'/bin/tool'}])
    assert.throws(()=>decodeAgentOperation({...input,...extra}));
  const op=decodeAgentOperation({...input,model:'inherit',effort:'high'});
  const source={sessionId:'s',runId:'r',messageId:'user'};
  const before={revision:3,model:'previous',effort:null}, after={revision:4,model:null,effort:'high'};
  const receipt={memberId:'pi',name:input.member,actorId:'lead',source,before,after};
  const run=(answer)=>projectOperation(async (action,args)=>{
    assert.equal(action,'member.configureModel');
    assert.deepEqual(args,{sessionId:'s',runId:'r',requestId:'call',projectId:'p',member:input.member,model:'inherit',effort:'high'});
    return answer;
  },{projectId:'p',memberId:'lead'},'s','r','call',op,new AbortController().signal);
  assert.deepEqual(await run(receipt),{memberId:'pi',name:input.member,source,before,after});
  for (const override of [{source:{...source,runId:'old'}},{name:'Different'},{after:{...after,revision:3}}])
    await assert.rejects(run({...receipt,...override}),/receipt_invalid/);
});


test('discovery scopes custom members to the authorized coordinator while per-assignment options remain independent',async()=>{
  const cap={messaging:true,delegation:true,continuation:false};
  const names=opts=>agentOperationDefinitions(cap,opts).map(op=>op.action);
  assert.ok(!names({project:false,projectCoordinator:true,allowCustomMembers:true}).includes('projectPublish'));
  assert.ok(!names({project:true,projectCoordinator:false,allowCustomMembers:true}).includes('projectCreateMember'));
  assert.ok(!names({project:true,projectCoordinator:true,allowCustomMembers:false}).includes('projectCreateMember'));
  assert.ok(names({project:true,projectCoordinator:true,allowCustomMembers:true}).includes('projectCreateMember'));
  const raw={action:'projectAssign',member:'A',task:'verify',model:'m',effort:'vendor-mode',referenceIds:['attachment-x'],reviewerId:'B',consult:[{member:'X',topic:'data shape'}]};
  const actual=decodeAgentOperation(raw);
  let address;
  await projectOperation(async(method,p)=>{address=p;assert.equal(method,'task.create');return {id:'T',status:'queued',attempts:[{id:'A1'}]};},
    {projectId:'P',memberId:'C'},'S','R','M',actual,new AbortController().signal);
  for(const key of ['model','effort','reviewerId','consult','referenceIds']) assert.deepEqual(address[key],raw[key]);
  assert.throws(()=>decodeAgentOperation({...raw,consult:[{member:'A'}]}));
  assert.throws(()=>decodeAgentOperation({...raw,consult:Array(9).fill(raw.consult[0])}));
  const options={name:'Lab',registrationId:'cli',model:'choice',effort:'vendor-high',roleDescription:'Review evidence',canDelegate:false,canBroadcast:false,
    contacts:['B'],subscriptions:['review'],sendTypes:['question'],receiveTypes:['answer']};
  const create=decodeAgentOperation({action:'projectCreateMember',...options});
  assertRuntimeContract('AgentOperation', create);
  const context={projectId:'P',memberId:'C',allowCustomMembers:true};
  const created=await projectOperation(async(method,p)=>{
    assert.equal(method,'member.createForSession');
    assert.deepEqual(p,{sessionId:'S',runId:'R',projectId:'P',requestId:'M',...options});
    return {id:'A',...options};
  }, context,'S','R','M',create,new AbortController().signal);
  assert.equal(created.id,'A');
  assert.ok(names({project:true,projectCoordinator:true,allowCustomMembers:true}).includes('projectConnectMembers'));
  assert.ok(!names({project:true,projectCoordinator:true,allowCustomMembers:false}).includes('projectConnectMembers'));
  assert.ok(!names({project:true,projectCoordinator:false,allowCustomMembers:true}).includes('projectConnectMembers'));
  const connect = decodeAgentOperation({action:'projectConnectMembers',member:'编辑',peer:'文案'});
  await projectOperation(async (method,params) => {
    assert.equal(method,'member.connectForSession');
    assert.deepEqual(params,{sessionId:'S',runId:'R',projectId:'P',requestId:'L',member:'编辑',peer:'文案'});
    return {memberId:'A',peerId:'B'};
  },context,'S','R','L',connect,new AbortController().signal);
  await assert.rejects(projectOperation(async()=>({memberId:'A',peerId:'A'}),context,'S','R','L',connect,new AbortController().signal),/receipt_invalid/);
  assert.throws(()=>decodeAgentOperation({action:'projectConnectMembers',member:'编辑'}));
  const executor={kind:'custom',name:'Private CLI',executable:'my-agent',transport:'oneshot-stdio',args:['--model','{model}'],timeoutMs:45000};
  const alternative=decodeAgentOperation({action:'projectCreateMember',name:'A',executor});
  assertRuntimeContract('AgentOperation', alternative);
  assert.deepEqual(alternative.executor,executor);
  for (const kind of ['pi','codex','dsh']) {
    const native={kind,name:kind,executable:kind,transport:'native-protocol'};
    assert.deepEqual(decodeAgentOperation({action:'projectCreateMember',name:'worker',executor:native}).executor,native);
    assert.throws(()=>decodeAgentOperation({action:'projectCreateMember',name:'worker',executor:{...native,executable:'/tmp/other'}}));
  }
  assert.throws(()=>decodeAgentOperation({...alternative,registrationId:'also'}));
  assert.throws(()=>decodeAgentOperation({...alternative,executor:{...executor,transport:'other'}}));
  assert.equal((await projectOperation(async(method,p)=>{assert.deepEqual(p.executor,executor);return {id:'A',name:'A',registrationId:'private-ref'};},
    context,'S','R','M2',alternative,new AbortController().signal)).registrationId,'private-ref');
  assert.throws(()=>decodeAgentOperation({...create,canDelegate:'yes'}));
  assert.throws(()=>decodeAgentOperation({...create,subscriptions:[1]}));
  await assert.rejects(projectOperation(async()=>({id:'wrong',name:'someone else'}),context,'S','R','M',create,new AbortController().signal),/receipt_invalid/);
  await assert.rejects(projectOperation(()=>{throw Error('unexpected transport');},{projectId:'P',memberId:'C'},'S','R','M',create,new AbortController().signal),/not_allowed/);
});

test('failure reviewer configuration belongs to the coordinator and returns the applicable assignment',async()=>{
  const caps={messaging:true,delegation:true,continuation:false};
  const tool=options=>agentOperationDefinitions(caps,options).find(op=>op.action==='projectSetFailureReviewer');
  assert.equal(tool({project:false}),undefined);
  assert.equal(tool({project:true,projectCoordinator:false}),undefined);
  const validate=new Ajv2020({strict:false}).compile(tool({project:true,projectCoordinator:true}).inputSchema);
  const name={action:'projectSetFailureReviewer'}, template={...name,templateId:'my-team',roleId:'review'};
  for(const candidate of [{...name,reviewerId:'R'},template]){
    assert.equal(validate(candidate),true);
    assert.deepEqual(decodeAgentOperation(candidate),candidate);
  }
  for(const candidate of [name,{...template,reviewerId:'R'},{...name,reviewerId:'R',roleId:'review'}]){
    assert.equal(validate(candidate),false);
    assert.throws(()=>decodeAgentOperation(candidate));
  }
  const select=receipt=>projectOperation(async (op,data)=>{
    assert.equal(op,'team.setFailureReviewer');
    assert.deepEqual(data,{sessionId:'S',runId:'R',projectId:'P',requestId:'M',templateId:'my-team',roleId:'review'});
    return receipt;
  },{projectId:'P',memberId:'center'},'S','R','M',template,new AbortController().signal);
  const chosen={scopeSessionId:'S',source:'user',reviewerId:'pinned'};
  assert.deepEqual(await select(chosen),chosen);
  await assert.rejects(select({...chosen,scopeSessionId:'other'}),/receipt_invalid/);
});

test('cluster progress stays available and only a successful Host acceptance permits final publication', async () => {
  const progress=decodeAgentOperation({action:'projectPublish',kind:'progress'});
  const acceptance=decodeAgentOperation({action:'projectPublish',kind:'acceptance'});
  const rpc=async action=>{assert.equal(action,'project.accept');return {accepted:false,pending:[{taskId:'slow',status:'running'}],requiredCount:1};};
  const run=(op,port)=>projectOperation(port,{projectId:'p',memberId:'C'},'s','r','request',op,new AbortController().signal);
  assert.deepEqual(await run(progress,()=>assert.fail('progress queried the acceptance barrier')),{audience:'user',kind:'progress'});
  const blocked=await run(acceptance,rpc);
  assert.equal(blocked.accepted,false);
  assert.equal(blocked.audience,undefined);
  const done=await run(acceptance,async()=>({accepted:true,requiredCount:1,acceptanceSequence:17}));
  assert.equal(done.kind,'acceptance');
  assert.equal(done.audience,'user');
  await assert.rejects(run(acceptance,async()=>({accepted:true})),/receipt_invalid/);
  assert.throws(()=>decodeAgentOperation({action:'projectPublish',kind:'pretend'}));
});

test('planner discovery and execution agree on required member override fields', () => {
  const definitions = agentOperationDefinitions({ messaging: true, delegation: true, continuation: false },
    { project: true, projectPlanner: true });
  const definition = definitions.find(item => item.action === 'projectConfigureModel');
  const validate = new Ajv2020({ strict: false }).compile(definition.inputSchema);
  const input = { action: 'projectConfigureModel', member: 'Reviewer' };
  for (const fields of [{}, { effort: 'extreme' }, { model: '' }, { model: 'm', executable: 'other' }]) {
    const operation = { ...input, ...fields };
    assert.equal(validate(operation), false, JSON.stringify(fields));
    assert.throws(() => decodeAgentOperation(operation));
  }
  for (const fields of [{ model: 'inherit' }, { effort: 'inherit' }, { effort: 'high' }, { model: 'm', effort: 'low' }]) {
    const operation = { ...input, ...fields };
    assert.equal(validate(operation), true, JSON.stringify(fields));
    assert.deepEqual(decodeAgentOperation(operation), operation);
  }
});

test('direct inspection retains the original and delegated scope without replaying earlier attempts', async () => {
  const userRequest = { source: { sessionId: 's', runId: 'r', messageId: 'm' }, text: '只分析，不改代码' };
  const rpc = async (action, query) => {
    assert.equal(action, 'attempt.read');
    assert.equal(query.attemptId, 'current');
    return {
      userRequest,
      directDelivery: {status: 'delivered'},
      task: { id: 't', title: '检查并修复', attempts: [{id: 'old', result: 'previous result'}] },
      attempt: { id: 'current', result: 'patch applied' },
    };
  };
  const result = await projectOperation(rpc, {projectId: 'p', memberId: 'lead'}, 's', 'r', 'inspect',
    {action: 'projectInspect', taskId: 't', attemptId: 'current'}, new AbortController().signal);
  assert.deepEqual(result.userRequest, userRequest);
  assert.equal(result.task.title, '检查并修复');
  assert.equal(result.attempt.result, 'patch applied');
  assert.equal(result.task.attempts, undefined);
});
