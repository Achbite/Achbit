import assert from 'node:assert/strict';
import test from 'node:test';
import { deliveredByRequest, deliveryKey } from '../dist/local-agent/processDelivery.js';
import { emptySessionState, reduceSession } from '../dist/local-agent/reducer.js';
import { buildAgentProviderRequest } from '../dist/local-agent/contextComposer.js';
import { runtimeSnapshot } from './local-agent-fixtures.mjs';

const sessionId='session:ordering', runId='run:owned', callId='call:worker';
const ref={sessionId,runId,callId,attemptId:'attempt:original',jobId:'job:owned',revision:2};
const job={...ref,toolName:'powershell',targets:['.'],command:'fixture',status:'completed',startedAt:'1',completedAt:'2',
  result:{exitCode:0,durationMs:1,timedOut:false},output:{stdout:'done',stderr:'',stdoutBytes:4,stderrBytes:0,truncated:false}};
const source={sessionId,runId,callId};
const terminal={...source,type:'process.updated',eventId:'event:terminal',sequence:7,payload:{job}};
const query={...source,callId:'call:query',type:'tool.completed',sequence:8,payload:{record:{toolName:'process',outcome:'completed',output:{job}}}};
const selected=['tool-result:call:query','process-update:event:terminal'].map(contributionId=>({contributionId}));
const ack={...source,type:'provider.turn.settled',payload:{purpose:'agent',outcome:'completed',processResults:[ref]}};

test('a selected explicit query and a feed notification share one delivery identity, never an earlier composition or failed response',()=>{
  assert.deepEqual(deliveredByRequest([terminal,query],runId,selected),[ref]);
  assert.deepEqual(deliveredByRequest([terminal,query],runId,[]),[]);
  for (const payload of [{purpose:'agent',outcome:'failed'}, {purpose:'contextCompaction',outcome:'completed'},
    {purpose:'approvalReview',outcome:'completed'}]) {
    assert.deepEqual(deliveredByRequest([terminal, query,{...ack,payload:{...payload,processResults:[ref]}}],runId,selected),[ref]);
  }
  assert.deepEqual(deliveredByRequest([terminal,query,ack],runId,selected),[]);
  for (const key of Object.keys(ref)) assert.notEqual(deliveryKey(ref),deliveryKey({...ref,[key]:key==='revision'?3:'other'}));
});

test('legacy delivery pairs the exact job carrier with its successful main request', () => {
  const composition = { ...source, sequence: 9, type: 'context.composed',
    payload: { purpose: 'agent', providerRequestId: 'main', messages: selected } };
  const settled = { ...ack, sequence: 10, payload: { purpose: 'agent', outcome: 'completed', providerRequestId: 'main' } };
  const delivered = (request, response) => deliveredByRequest([terminal, query, request, response], runId, selected);
  assert.deepEqual(delivered(composition, settled), []);
  for (const change of [{ purpose: 'contextCompaction' }, { outcome: 'failed' }, { providerRequestId: 'other' }]) {
    assert.deepEqual(delivered(composition, { ...settled, payload: { ...settled.payload, ...change } }), [ref]);
  }
  assert.deepEqual(delivered({ ...composition, payload: { ...composition.payload, messages: [] } }, settled), [ref]);
});

for (const late of [false,true]) test(`an acknowledged query revision projects sent regardless of terminal feed order (late=${late})`,async()=>{
  let state=emptySessionState(sessionId); const events=[];
  const add=(type,payload,cid)=>{
    const sequence=events.length+1,event={type,payload,sessionId,runId,...(cid?{callId:cid}:{}),occurredAt:String(sequence),sequence,eventId:`e:${sequence}`};
    state=reduceSession(state,event); events.push(event);
  };
  const runtime=runtimeSnapshot(runId); const providerRequestId='request:observed';
  add('message.committed',{messageId:'m:user',role:'user',content:'Start the owned worker.'});
  add('run.started',{inputMessageId:'m:user',workspaceBindings:[],runtimeSnapshot:runtime});
  // Use real composition partitions. This test checks projection of an already
  // admitted receipt; the paired carrier and exact-once selection are tested above.
  const {receipt}=await buildAgentProviderRequest({sessionId,runId,runtime,events,workspaceBindings:[],providerRequestId,responseConstraint:'normal'});
  add('tool.requested',{providerCallId:'p:worker',attemptId:ref.attemptId,toolName:'process',input:{action:'start'}},callId);
  const {completedAt:_,result:__,...withoutResult}=job;
  add('process.updated',{job:{...withoutResult,status:'active',revision:1}},callId);
  const delivery=()=>state.activities[`tool:${callId}`].tool.process.delivery;
  if(!late){add('process.updated',{job},callId);assert.equal(delivery(),'pending');}
  add('context.composed',receipt);
  add('provider.turn.settled',{providerRequestId,purpose:'agent',providerRuntimeRef:runtime.provider.providerRuntimeRef,outcome:'completed',orderedCallIds:[],processResults:[ref]});
  if(late){assert.equal(delivery(),'running');add('process.updated',{job},callId);}
  assert.equal(delivery(),'sent');
});
