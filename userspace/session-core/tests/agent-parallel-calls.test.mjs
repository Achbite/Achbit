import test from 'node:test';
import { serviceFixture, call, answer, done, completed } from './support/agentWakeFixture.mjs';
import assert from 'node:assert/strict';
import {
  providerEvent, emptyKernel, completedExecutionReply, messageCommand, readEvents, waitUntil,
  failedExecutionReply,
} from './local-agent-fixtures.mjs';


for (const scenario of [
  { surface: 'aggregate', catalogFailure: false },
  { surface: 'responses', catalogFailure: false },
  { surface: 'aggregate', catalogFailure: true },
]) test(`discovery shares a turn with independent reads and Todo (${scenario.surface}, failure=${scenario.catalogFailure})`, async t => {
  const ownerId = `session:discovery-batch:${scenario.surface}:${scenario.catalogFailure}`;
  const tools = ['session.read', 'skill.read'].map(name => ({ toolBindingRef: `binding:${name}`, name,
    description: `Read ${name} evidence.`, origin: 'coreBuiltin', availability: 'callable', possibleEffects: [],
    inputSchema: { type: 'object', additionalProperties: false, properties: name === 'session.read'
      ? { sessionId: { type: 'string' }, view: { type: 'string' } } : { name: { type: 'string' } } } }));
  const executions = [];
  const calls = [
    ['discovery:session', 'session_read', { sessionId: 'session:evidence', view: 'summary' }],
    ['discovery:skill-a', 'skill_read', { name: 'first-skill' }],
    ['discovery:skill-b', 'skill_read', { name: 'second-skill' }],
    ['discovery:models', 'agent', { action: 'models' }],
    ['discovery:todo', 'todo_update', { items: [{ text: 'Read the independent evidence.', status: 'inProgress' }] }],
  ];
  const fixture = await serviceFixture(t, ownerId, async function* ({ request, turn }) {
    assert.ok(turn <= 2, 'one mixed batch must close before the final answer');
    if (turn === 1) {
      for (const [outputIndex, [id, name, input]] of calls.entries()) yield scenario.surface === 'aggregate'
        ? call(request, id, name, input)
        : providerEvent(request.requestId, 'output.item.completed', { outputIndex, item: {
          type: 'function_call', call_id: id, name, arguments: JSON.stringify(input), status: 'completed' } });
    } else {
      const results = request.messages.filter(message => message.role === 'tool');
      // Results arrive as their owners finish; identity, call order and exact-once closure are distinct contracts.
      assert.deepEqual(results.map(message => message.providerCallId).sort(), calls.map(([id]) => id).sort());
      const replayedCalls = request.messages.flatMap(message => [...(message.toolCalls ?? []),
        ...(message.providerOutputBlocks ?? []).filter(block => block.kind === 'toolCall')]);
      assert.deepEqual(replayedCalls.map(call => call.providerCallId), calls.map(([id]) => id));
      for (const [id] of calls.slice(0, 3)) assert.match(results.find(message => message.providerCallId === id).content, /read evidence:/u);
      const discovery = results.find(message => message.providerCallId === 'discovery:models');
      if (scenario.catalogFailure) assert.match(discovery.content, /model_catalog_unavailable/u);
      else {
        const policies = Object.fromEntries(JSON.parse(discovery.content).operations.map(op => [op.action,op.turn]));
        assert.equal(policies.models,'independentTools'); assert.equal(policies.send,'independentTools');
        assert.deepEqual(policies.spawn,{async:'agentCalls',wait:'singleCall'}); assert.equal(policies.assign,'agentCalls');
        for (const exclusive of ['wait','cancel','compact','close']) assert.equal(policies[exclusive],'singleCall');
      }
      assert.equal(results.some(message => message.content.includes('session_control_turn_conflict')), false);
      yield answer(request, 'All independent results were received.');
    }
    yield done(request);
  }, { preparation: { tools },
    ...(scenario.catalogFailure ? { models: async () => { throw new Error('model_catalog_unavailable'); } } : {}),
    kernel: () => emptyKernel({ async execute(request) {
      executions.push(request);
      return completedExecutionReply(request, { content: `read evidence:${request.providerCallId ?? request.callId}` });
    } }),
  });
  await fixture.service.submit(messageCommand(ownerId, 'command:discovery-batch', 'Discover models and read the independent evidence in session:evidence.'));
  const state = await completed(fixture.service, ownerId);
  assert.deepEqual(state.agentTasks ?? [], []);
  assert.equal(state.todoList.items[0].status, 'inProgress');
  assert.deepEqual(executions.map(request => request.toolName), ['session.read', 'skill.read', 'skill.read']);
  const events = await readEvents(fixture.journal, ownerId);
  const facts = events.filter(event => ['tool.requested', 'agent.control.completed', 'session.control.rejected', 'todo.updated'].includes(event.type));
  assert.deepEqual(facts.map(event => event.payload.providerCallId), calls.map(([id]) => id));
  assert.equal(events.filter(event => event.type === 'tool.completed').length, 3);
  assert.equal(events.some(event => event.type === 'agent.task.created'), false);
  if (scenario.catalogFailure) {
    assert.equal(facts[3].type, 'session.control.rejected');
    assert.equal(facts[3].payload.error.message, 'model_catalog_unavailable');
  }
});

// TCR: T-020/locality-fix/revision-window/self-measure-01/TCR-session-send.md.
// These are running Session actors, not a mocked message port. Hold the recipients through
// the mixed turn so neither an idle-member rejection nor a second assignment can fake delivery.
for (const kind of ['mixed','mixed-todo','receipt-lost','individual-failures','two-todos','exclusive','agent-only','agent-only-with-read']) test(`send batch: ${kind}`, async t => {
  const ownerId = `session:send-batch:${kind}`, unrelated = 'session:unrelated', release = Promise.withResolvers();
  const denied = ['two-todos','exclusive','agent-only-with-read'].includes(kind), failing = kind === 'individual-failures';
  const tool = {name:'fs.read',toolBindingRef:'binding:send-read',description:'Read a file.',origin:'coreBuiltin',availability:'callable',possibleEffects:['workspaceRead'],
    inputSchema:{type:'object',additionalProperties:false,required:['path'],properties:{path:{type:'string'}}}};
  const executions=[], entered=new Set(), targetIds=[], asked=[];
  const fixture = await serviceFixture(t,ownerId,async function* ({sessionId,request,turn,service,signal}) {
    if (sessionId !== ownerId) {
      entered.add(sessionId);
      await Promise.race([release.promise, new Promise(resolve=>signal.addEventListener('abort',resolve,{once:true}))]);
      signal.throwIfAborted(); yield answer(request,'Done.');
    } else if (turn === 1) {
      for (const name of ['north','south']) yield call(request,`setup:${name}`,'agent',{action:'spawn',name,task:'Receive the note.',delivery:'async'});
    } else if (turn === 2) {
      await waitUntil(()=>entered.size===2,'both message recipients are running');
      targetIds.push(...(await service.snapshot(ownerId)).agentTasks.map(task=>task.agentSessionId));
      asked.push(['letter:north','agent',{action:'send',agentId:targetIds[0],text:'North note'}]);
      if (kind !== 'agent-only') asked.push(['read:ok','fs_read',{path:'ok'}]);
      asked.push(['letter:south','agent',{action:'send',agentId:failing?unrelated:targetIds[1],text:'South note'}]);
      if (failing) asked.push(['read:fail','fs_read',{path:'fail'}],['letter:invalid','agent',{action:'send',text:'Missing destination'}]);
      if (['mixed-todo','two-todos','agent-only-with-read'].includes(kind)) asked.push(['progress:a','todo_update',{items:[{status:'inProgress',text:'Inspect both notes.'}]}]);
      if (kind === 'two-todos') asked.push(['progress:b','todo_update',{items:[]}]);
      if (kind === 'exclusive') asked.push(['blocked:wait','agent',{action:'wait'}]);
      if (kind.startsWith('agent-only')) asked.push(['spawn:one','agent',{action:'spawn',delivery:'async',name:'extra',task:'Report separately.'}]);
      for (const [i,[id,name,input]] of asked.entries()) yield kind === 'mixed-todo' || failing
        ? providerEvent(request.requestId,'output.item.completed',{outputIndex:i,item:{type:'function_call',call_id:id,name,arguments:JSON.stringify(input),status:'completed'}})
        : call(request,id,name,input);
    } else { release.resolve(); yield answer(request,'Finish without reissuing calls.'); }
    yield done(request);
  },{preparation:{tools:[tool]},kernel:()=>emptyKernel({async execute(request){
    executions.push(request); return request.input.path==='fail'
      ? failedExecutionReply(request,{}, {code:'file_read_failed',message:'Original file error'}) : completedExecutionReply(request,{content:'Read once.'});
  }})});
  try {
    if (kind === 'receipt-lost') {
      const append = fixture.journal.append.bind(fixture.journal);
      fixture.journal.append = async event => {
        const committed = await append(event);
        if (event.type === 'agent.message.received' && event.payload.text === 'North note') throw new Error('delivery_receipt_lost');
        return committed;
      };
    }
    await fixture.service.createSession({sessionId:unrelated,displayTitle:'Unrelated',workspaceBindings:[]});
    await fixture.service.submit(messageCommand(ownerId,'command:send-batch','Send two notes and inspect the file.'));
    const state=await completed(fixture.service,ownerId), events=await readEvents(fixture.journal,ownerId);
    const results=fixture.requests.get(ownerId)[2].messages.filter(m=>m.role==='tool' && asked.some(([id])=>id===m.providerCallId));
    assert.deepEqual(results.map(m=>m.providerCallId).sort(),asked.map(([id])=>id).sort(),'one result per original call, with the original identity');
    const result=id=>JSON.parse(results.find(m=>m.providerCallId===id).content);
    if (denied) {
      const sources=kind==='two-todos'?['progress:a','progress:b']:kind==='exclusive'?['blocked:wait']:['spawn:one'];
      for (const [id] of asked) {
        const e=result(id); assert.equal(e.executed,false); assert.equal(e.error.code,'session_control_turn_conflict');
        assert.deepEqual(e.error.issues.map(i=>i.rule),[sources.includes(id)?'control_turn_source':'control_turn_peer']);
        if (kind!=='two-todos') assert.doesNotMatch(e.error.message,/todo\.update/iu,'one or no Todo is not the incompatibility');
      }
    } else {
      if (kind === 'receipt-lost') {
        const uncertain = result('letter:north');
        assert.equal(uncertain.status, 'indeterminate');
        assert.equal(uncertain.error.message, 'delivery_receipt_lost');
        assert.equal('executed' in uncertain || 'delivered' in uncertain, false);
        assert.equal(results.find(m => m.providerCallId === 'letter:north').toolOutcome, 'indeterminate');
      } else assert.deepEqual(result('letter:north'),{agentId:targetIds[0],delivered:true});
      if (!failing) assert.deepEqual(result('letter:south'),{agentId:targetIds[1],delivered:true});
      else { assert.match(results.find(m=>m.providerCallId==='letter:south').content,/agent_message_target_not_related/u);
        assert.match(results.find(m=>m.providerCallId==='letter:invalid').content,/agentId/u);
        assert.match(results.find(m=>m.providerCallId==='read:fail').content,/Original file error/u); }
      if (kind!=='agent-only') assert.match(results.find(m=>m.providerCallId==='read:ok').content,/Read once/u);
    }
    assert.deepEqual(executions.map(r=>r.input.path),denied||kind==='agent-only'?[]:failing?['ok','fail']:['ok']);
    assert.ok(executions.every(r=>r.sessionId===ownerId && r.runId===state.run.runId && r.toolBindingRef===tool.toolBindingRef));
    assert.equal(events.filter(e=>e.type==='tool.completed').length,executions.length);
    assert.equal(events.filter(e=>e.type==='todo.updated').length,+(kind==='mixed-todo'));
    assert.equal(state.agentTasks.length,kind==='agent-only'?3:2,'only explicitly admitted spawns create tasks');
    for(const [i,id] of targetIds.entries()) {
      const received=(await readEvents(fixture.journal,id)).filter(e=>e.type==='agent.message.received');
      assert.deepEqual(received.map(e=>[e.sessionId,e.runId,e.payload.sourceSessionId,e.payload.text]),denied||failing&&i===1?[]:
        [[id,state.agentTasks.find(t=>t.agentSessionId===id).childRunId,ownerId,i?'South note':'North note']]);
    }
    assert.equal((await readEvents(fixture.journal,unrelated)).some(e=>e.type==='agent.message.received'||e.type==='run.started'),false);
    const effects=events.filter(e=>['agent.control.completed','session.control.rejected','tool.requested','todo.updated'].includes(e.type)
      && asked.some(([id])=>id===e.payload.providerCallId));
    assert.deepEqual(effects.map(e=>e.payload.providerCallId),denied?[]:asked.map(([id])=>id),'settled facts preserve call order; incompatible batches did not dispatch');
    assert.equal(new Set(effects.map(e=>e.callId)).size,effects.length);
  } finally { release.resolve(); }
});

test('plugin activation mixed with agent.models and a read rejects the entire batch with its conflict source', async t => {
  const ownerId = 'session:plugin-discovery-conflict';
  const tool = { toolBindingRef: 'binding:read-conflict', name: 'fs.read', description: 'Read evidence.',
    origin: 'coreBuiltin', availability: 'callable', possibleEffects: [],
    inputSchema: { type: 'object', properties: { path: { type: 'string' } }, required: ['path'] } };
  const discoveryTool = { toolBindingRef: 'binding:plugin-search-conflict', name: 'plugin.search', description: 'Discover plugins.',
    origin: 'coreBuiltin', availability: 'callable', possibleEffects: ['localRead'], inputSchema: { type: 'object', properties: {} } };
  let modelReads = 0, executions = 0;
  const fixture = await serviceFixture(t, ownerId, async function* ({ request, turn }) {
    if (turn === 1) {
      yield call(request, 'exclusive:plugin', 'plugin_activate', { pluginUris: ['plugin://sample@builtin'] });
      yield call(request, 'exclusive:models', 'agent', { action: 'models' });
      yield call(request, 'exclusive:read', 'fs_read', { path: 'evidence.txt' });
    } else {
      assert.equal(turn, 2);
      const errors = request.messages.filter(message => message.role === 'tool').map(message => JSON.parse(message.content));
      assert.equal(errors.length, 3);
      assert.ok(errors.every(error => error.executed === false && error.error.code === 'session_control_turn_conflict'));
      assert.match(errors[0].error.message, /plugin\.activate \[exclusive:plugin\].*This call caused the conflict/u);
      assert.match(errors[1].error.message, /plugin\.activate \[exclusive:plugin\].*This call was rejected with the batch/u);
      assert.match(errors[2].error.message, /plugin\.activate \[exclusive:plugin\].*This call was rejected with the batch/u);
      yield answer(request, 'The conflicting batch had no effects.');
    }
    yield done(request);
  }, { preparation: { tools: [tool, discoveryTool] }, models: async () => { modelReads++; return []; },
    kernel: () => emptyKernel({ async execute(request) { executions++; return completedExecutionReply(request, {}); } }),
  });
  await fixture.service.submit(messageCommand(ownerId, 'command:plugin-conflict', 'Inspect the conflicting batch.'));
  await completed(fixture.service, ownerId);
  assert.equal(modelReads, 0);
  assert.equal(executions, 0);
  const events = await readEvents(fixture.journal, ownerId);
  assert.equal(events.some(event => ['tool.requested', 'agent.control.completed', 'session.plugins.activated'].includes(event.type)), false);
  const [sent, feedback] = fixture.requests.get(ownerId);
  const alias = sent.tools.find(tool => tool.name === 'plugin_activate').name;
  const source = feedback.messages.find(message => message.role === 'tool' && message.providerCallId === 'exclusive:plugin');
  assert.ok(JSON.parse(source.content).error.message.includes(`Send ${alias} once with all needed URIs, separate from other Session controls`),
    'the correction uses the callable alias from the rejected request, not an internal control ID');
});

test('a session control mixed with child creation is rejected before either operation starts', async t => {
  const ownerId = 'session:exclusive-wake';
  const fixture = await serviceFixture(t, ownerId, async function* ({ sessionId, request, turn }) {
    assert.equal(sessionId, ownerId, 'a conflicting response must not start a child');
    if (turn === 1) {
      yield call(request, 'mixed:agent', 'agent', { action: 'spawn', name: 'Unexpected', task: 'No work should start.', delivery: 'async' });
      yield call(request, 'mixed:session', 'session', { action: 'schedule', afterSeconds: 1, text: 'No reminder should start.' });
    } else yield answer(request, 'The rejected response had no effects.');
    yield done(request);
  });
  await fixture.service.submit(messageCommand(ownerId, 'command:exclusive', 'Inspect the call conflict.'));
  const state = await completed(fixture.service, ownerId);
  assert.deepEqual(state.agentTasks ?? [], []);
  const events = await readEvents(fixture.journal, ownerId);
  assert.equal(events.some(event => event.type === 'wake.scheduled' || event.type === 'agent.task.created'), false);
  const errors = fixture.requests.get(ownerId).at(-1).messages.flatMap(message => {
    if (message.role !== 'tool') return [];
    const payload = JSON.parse(message.content);
    return payload.status === 'inputRejected' ? [payload] : [];
  });
  assert.equal(errors.length, 2);
  assert.ok(errors.every(error => error.executed === false && error.error.code === 'session_control_turn_conflict'));
  assert.match(errors[0].error.message, /session\(action=schedule\) \[mixed:session\].*This call was rejected with the batch/u);
  assert.match(errors[1].error.message, /session\(action=schedule\) \[mixed:session\].*This call caused the conflict/u);
  const alias = fixture.requests.get(ownerId)[0].tools.find(tool => tool.name === 'session').name;
  assert.ok(errors[1].error.message.includes(`Send ${alias} as the only tool call`));
});

test('control conflicts preserve each input, identify the source and only hold back otherwise admissible siblings', async t => {
  const ownerId = 'session:control-correction';
  const read = (id, path = 'evidence.txt') => [id, 'fs_read', JSON.stringify({ path })];
  // A valid exclusive call, a valid agent-only action, then an invalid action which
  // must not mask an independent malformed sibling or make its fields an execution.
  const batches = [
    [['describe', 'session', '{"action":"describe"}'], ...[0, 1, 2, 3].map(i => read(`held:${i}`))],
    [['assign', 'agent', '{"action":"assign","agentId":"session:member","task":"Review evidence"}'], read('held:assign')],
    [['typo', 'agent', '{"action":"statuz"}'], read('held:typo'), ['bad:json', 'fs_read', '{"path":']],
    [['fields', 'session', '{"action":"describe","timeoutSeconds":5}'], read('held:fields')],
  ];
  const executions = [];
  const tool = { name: 'fs.read', toolBindingRef: 'binding:batch-read', origin: 'coreBuiltin', availability: 'callable',
    description: 'Read a file', possibleEffects: ['workspaceRead'], inputSchema: { type: 'object', required: ['path'], properties: { path: { type: 'string' } } } };
  const fixture = await serviceFixture(t, ownerId, async function* ({ request, turn }) {
    if (turn > 1 && turn <= batches.length + 1) {
      const last = batches[turn - 2];
      const results = last.map(([id]) => JSON.parse(request.messages.find(message => message.role === 'tool' && message.providerCallId === id).content));
      assert.ok(results.every(result => result.executed === false));
      const errors = results.map(result => result.error);
      assert.ok(errors[0].issues.some(issue => issue.rule === 'control_turn_source' && issue.message.includes(last[0][0])));
      for (const [index, [id]] of last.entries()) if (id.startsWith('held:')) {
        assert.equal(errors[index].code, 'session_control_turn_conflict');
        assert.deepEqual(errors[index].issues.map(issue => issue.rule), ['control_turn_peer']);
      }
      if (turn === 4) {
        assert.equal(errors[0].code, 'agent_action_invalid');
        assert.ok(errors[0].issues.some(issue => issue.path === '$.action'));
        assert.equal(errors[2].code, 'provider_tool_call_arguments_invalid');
        assert.deepEqual(errors[2].issues.map(issue => issue.rule), ['json_object']);
      }
      if (turn === 5) {
        assert.equal(errors[0].code, 'session_control_shape_invalid');
        assert.ok(errors[0].issues.some(issue => issue.path === '$.timeoutSeconds' && issue.rule === 'additionalProperties'));
      }
    }
    if (turn <= batches.length) {
      for (const [index, [id, name, raw]] of batches[turn - 1].entries()) yield turn % 2 === 1
        ? providerEvent(request.requestId, 'tool.call', { callId: id, name, arguments: raw })
        : providerEvent(request.requestId, 'output.item.completed', { outputIndex: index, item: { type: 'function_call', call_id: id, name, arguments: raw } });
    } else if (turn === batches.length + 1) {
      assert.deepEqual(executions, [], 'no rejected batch was split or executed');
      yield call(request, 'corrected:read', 'fs_read', { path: 'corrected.txt' });
    } else { assert.equal(turn, batches.length + 2); yield answer(request, 'Correction received.'); }
    yield done(request);
  }, { preparation: { tools: [tool] }, kernel: () => emptyKernel({ async execute(request) {
    executions.push(request.input.path); return completedExecutionReply(request, { content: 'corrected result' });
  } }) });
  await fixture.service.submit(messageCommand(ownerId, 'command:control-correction', 'Inspect the batch rules.'));
  await completed(fixture.service, ownerId);
  const events = await readEvents(fixture.journal, ownerId);
  const rejected = events.filter(e => e.type === 'provider.turn.settled').flatMap(e =>
    e.payload.toolCallInputs?.filter(call => call.error).map(c => [c.providerCallId, c.arguments])
    ?? e.payload.orderedOutputBlocks?.filter(c => c.kind === 'toolCallRejected').map(c => [c.providerCallId, c.item.arguments]) ?? []);
  assert.deepEqual(rejected, batches.flat().map(([id, , raw]) => [id, raw]));
  assert.deepEqual(executions, ['corrected.txt']);
  assert.equal(events.some(e => ['agent.control.completed', 'session.control.completed', 'agent.message.sent'].includes(e.type)), false);
});
