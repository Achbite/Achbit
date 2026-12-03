import test from 'node:test';
import assert from 'node:assert/strict';
import Ajv2020 from 'ajv/dist/2020.js';
import { agentOperationDefinitions, decodeAgentOperation } from '../dist/local-agent/sessionControls.js';
import { projectOperation } from '../dist/local-agent/projectMailbox.js';

test('project tools accept member names without choosing queue or request identities and validate the reviewed delivery', async () => {
  const definitions = agentOperationDefinitions({ messaging:true, delegation:true, continuation:false }, { project:true });
  assert.deepEqual(definitions.find(op => op.action === 'projectAssign').inputSchema.required, ['action','member','task']);
  const send = decodeAgentOperation({ action:'projectSend', to:['开发 / 审查'], text:'已生成数据', type:'evidence', tags:['csv'] });
  const assign = decodeAgentOperation({ action:'projectAssign', member:'开发 / 审查', task:'验证数据' });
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
  await run(send,async (action,args) => {
    assert.equal(action,'message.send'); assert.deepEqual(args.to,['开发 / 审查']);
    assert.equal(args.type,'evidence'); assert.deepEqual(args.tags,['csv']); assert.equal(args.requestId,'tool-call');
    return {messageId:'m'};
  });
  const decision = {decisionId:'d',status:'revisionRequested',decidedBy:'lead'};
  assert.deepEqual(await run(review,async (action,args) => {
    assert.equal(action,'task.review'); assert.equal(args.note,'需要原始 CSV'); assert.equal(args.requestId,'tool-call');
    return {id:'t',attempts:[{id:'a',review:decision}]};
  }),{taskId:'t',attemptId:'a',review:decision});
  await assert.rejects(run(review,async () => ({id:'other',attempts:[{id:'a',review:decision}]})),/receipt_invalid/);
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
