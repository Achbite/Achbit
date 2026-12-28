import assert from 'node:assert/strict';
import test from 'node:test';
import { buildAgentProviderRequest } from '../dist/local-agent/contextComposer.js';
import { sessionReadScope, sessionReadAllowed, sessionReadTool } from '../dist/local-agent/sessionReading.js';
import { runtimeSnapshot } from './local-agent-fixtures.mjs';

test('a bound reader offers optional search without adding history or model grants to the provider input', async () => {
  const runtime = runtimeSnapshot('run:discovery',{tools:[{
    name:'session.read',description:'Scoped history',origin:'coreBuiltin',toolBindingRef:'binding:history',
    availability:'callable',possibleEffects:['localRead'],inputSchema:{type:'object',properties:{
      view:{type:'string'},sessionId:{type:'string'},query:{type:'string'},throughSequence:{type:'integer'}
    }}
  }]});
  const input={sessionId:'session:current',runId:'run:discovery',runtime,workspaceBindings:[],
    providerRequestId:'request:discovery',responseConstraint:'normal',events:[{
      type:'message.committed',eventId:'event:1',sequence:1,sessionId:'session:current',
      payload:{role:'user',messageId:'message:1',content:'What is an enum?'}
    }]};
  const {request,toolCodec}=await buildAgentProviderRequest(input);
  const descriptor=request.tools.find(tool=>tool.name==='session_read');
  assert.ok(descriptor.inputSchema.properties.query);
  assert.deepEqual(descriptor.inputSchema.properties.view, { type: 'string' });
  assert.match(descriptor.description, /sessionId="session:current"/);
  assert.equal(descriptor.inputSchema.properties.throughSequence,undefined);
  assert.deepEqual(toolCodec.sessionReadScope.history,[]);
  assert.ok(!JSON.stringify(request.messages).includes('session:other'));
  assert.ok(!JSON.stringify(request.messages).includes('Scoped history'));
  const scope=toolCodec.sessionReadScope;
  assert.ok(sessionReadAllowed(scope, {sessionId: input.sessionId}));
  for (const view of [['around'], ['tools'], null]) {
    assert.equal(sessionReadAllowed(scope, {sessionId: input.sessionId, view}), false);
  }
  assert.ok(sessionReadAllowed(scope,{view:'tools',sessionId:input.sessionId}));
  assert.ok(!sessionReadAllowed(scope,{view:'tools'}));
  assert.ok(sessionReadAllowed(scope,{view:'search',query:'缓存'}));
  assert.ok(!sessionReadAllowed(scope,{view:'search',query:'缓存',sessionId:'session:forced'}));
  assert.ok(!sessionReadAllowed(scope,{view:'search',query:'   '}));
  assert.ok(sessionReadAllowed(scope,{view:'around',messageId:'message:1',sessionId:'session:other'}));
  assert.ok(!sessionReadAllowed(scope,{view:'around',sessionId:'session:other'}));
  assert.ok(!sessionReadAllowed(scope,{view:'readingWindow',sessionId:'session:current'}));
  assert.ok(!sessionReadAllowed(scope,{view:'resources',sessionId:'session:other'}));
  assert.ok(!sessionReadAllowed(scope,{view:'context',sessionId:'session:other'}));
  assert.ok(!sessionReadAllowed(scope,{view:'reasoning',sessionId:'session:other'}));
});

test('indexed history advertises scoped views and their parameters only when reachable', () => {
  const discovery = ['summary', 'messages', 'tools', 'plans', 'search', 'around', 'run', 'failures'];
  const fields = ['sessionId', 'query', 'recordId', 'messageId', 'runId', 'before', 'limit', 'offset'];
  const resources = ['resource', 'startLine', 'startByte'];
  const scoped = ['context', 'reasoning', 'images', 'resources'];
  const tool = { description: 'History', inputSchema: { type: 'object', properties: {
    view: { type: 'string', enum: [...discovery, ...scoped] },
    ...Object.fromEntries([...fields, ...resources, 'imageIds', 'providerRequestId', 'throughSequence'].map(key => [key, {}])),
  } } };
  const original = structuredClone(tool);
  const project = events => sessionReadTool(tool, sessionReadScope('session:here', events, true))[0].inputSchema.properties;
  const check = (events, views, extra) => {
    const props = project(events);
    assert.deepEqual(props.view.enum, [...discovery, ...views]);
    assert.deepEqual(Object.keys(props).sort(), ['view', ...fields, ...extra].sort());
  };
  check([], [], []);
  check([{ type: 'context.compacted' }], ['context', 'reasoning'], ['providerRequestId']);
  check([{ type: 'agent.task.created', payload: { createsAgent: true, agentSessionId: 'session:child' } }],
    ['resources'], resources);
  const message = (content, filesystemReferences = []) => ({ type: 'message.committed',
    payload: { role: 'user', content, filesystemReferences } });
  check([message('Read session:here')], ['resources'], resources);
  check([message('Compare', [{ kind: 'file', mediaType: 'image/png' }])], ['images'], ['imageIds']);
  check([message('Read session:other')], scoped, [...resources, 'imageIds', 'providerRequestId']);
  const handoff = project([{ type: 'run.started', payload: {
    contextStart: { historyThroughSequence: 3 }, runtimeSnapshot: {},
  } }]);
  assert.deepEqual(handoff, { sessionId: { type: 'string', const: 'session:here' }, view: { type: 'string', const: 'summary' } });
  assert.deepEqual(tool, original);
  const sparse = { type: 'object', properties: { view: { type: 'string', enum: ['search', 'images'] }, query: {} } };
  const [limited] = sessionReadTool({ ...tool, inputSchema: sparse }, sessionReadScope('session:here', [], true));
  assert.deepEqual(limited.inputSchema.properties, { view: { type: 'string', enum: ['search'] }, query: {} });
});

test('managed readers and inherited messages cannot create cross-session grants', () => {
  const events=[{type:'session.created',payload:{agentContext:{parentSessionId:'session:parent'}}}];
  assert.ok(!sessionReadAllowed(sessionReadScope('session:child',events,true),{view:'search',query:'test'}));
  const inherited={type:'message.committed',payload:{role:'user',messageId:'message:1',content:'Read session:parent',
    branchOrigin:{sessionId:'session:parent',messageId:'message:old',sequence:3}}};
  const branch=sessionReadScope('session:branch',[inherited],true);
  assert.deepEqual(branch.history,[]);
  assert.ok(!sessionReadAllowed(branch,{view:'context',sessionId:'session:parent'}));
  assert.ok(!sessionReadAllowed({...branch,handoffPending:true},{view:'search',query:'test'}));
});

test('tool result replay keeps exact source anchors and hypothetical failed work without leaking the private revision', async () => {
  const { messagesFromJournal } = await import('../dist/local-agent/contextComposer.js');
  const { historyReference } = await import('../dist/local-agent/historyReference.js');
  const base = { sessionId:'session:reader',runId:'run:reader',callId:'call:reader' };
  const source = { sessionId:'session:source',messageId:'message:first' };
  const read = (input,output) => {
    const record = { ...base,recordId:'record:reader',toolName:'session.read',input,output,
      outcome:'completed',preparedEffect:{operation:'session.read',origin:'coreBuiltin'} };
    const events = [
      { ...base,sequence:1,type:'tool.requested',payload:{toolName:'session.read',providerCallId:'call:1',input} },
      { ...base,sequence:2,type:'tool.completed',payload:{record} }
    ];
    const message = messagesFromJournal(events,base.runId,[]).find(item => item.message.role==='tool').message;
    return [JSON.parse(message.content),historyReference(record)];
  };
  const search={hits:[{...source,snippet:'缓存',failed:true,outcome:'completed'}],indexing:false};
  assert.deepEqual(read({view:'search',query:'缓存'},{...search,revision:42}),[search,undefined]);
  const page={...source,view:'around',messages:[{role:'user',content:'缓存'}]};
  assert.deepEqual(read({view:'around',...source},page),[page,source]);
  const result={sessionId:source.sessionId,view:'run',runId:'run:source',inputMessageId:source.messageId,
     events:[{type:'tool.completed',recordId:'record:fail',errorCode:'missing'}]};
  assert.deepEqual(read({view:'run',sessionId:source.sessionId,runId:'run:source'},result),[result,source]);
  assert.ok(!historyReference({toolName:'session.read',outcome:'failed'}));
  assert.ok(!historyReference({toolName:'session.read',input:{view:'around',sessionId:'session:other'},
    preparedEffect:{origin:'coreBuiltin'},output:page,outcome:'completed'}));
});

test('current chat can recover earlier messages after compaction with the legacy non-discovery reader',()=>{
  const scope=sessionReadScope('session:current',[{type:'context.compacted',payload:{}}]);
  assert.ok(sessionReadAllowed(scope,{view:'messages',sessionId:'session:current'}));
  assert.ok(!sessionReadAllowed(scope,{view:'messages',sessionId:'session:other'}));
});
