import test from 'node:test';
import assert from 'node:assert/strict';
import { loadGuiModules } from './gui-projection-contract.mjs';

const dir='/src/components/local-agent/';
const span=(requestId,sequence,start=0,end=1,after,runId='r')=>({runId,requestId,sequence,start,end,...(after?{after}:{})});
const describe = rows => rows.map(row => row.type==='reasoning' ? row.value.spans.map(s=>`${s.requestId}/${s.start}`).join('+')
  : row.type==='toolGroup' ? row.values.map(a=>a.activityId).join('+') : row.type);

test('interleave real output blocks before folding; do not sort or merge away tool/message boundaries', async t => {
  const [{projectionItems,conversationRounds}]=await loadGuiModules(t,[dir+'conversationItems.ts']);
  const p={messages:[{role:'user',messageId:'q',sequence:1,runId:'r'},{role:'assistant',messageId:'answer',providerRequestId:'finish',runId:'r'}],
    narratives:[{narrativeId:'n',content:'I will check',providerRequestId:'model',runId:'r'}],plans:[],interactions:[],
    activities:['a','b'].map((id,i)=>({kind:'tool',label:'read',activityId:id,callId:id,runId:'r',sequence:10+i,status:'completed'})),
    timeline:[{kind:'message',messageId:'q',sequence:1},{kind:'narrative',narrativeId:'n',providerRequestId:'model',streamId:'n',sequence:15},
      {kind:'toolGroup',timelineId:'tools',providerRequestId:'model',activityIds:['a','b'],sequence:18},
      {kind:'message',messageId:'answer',streamId:'end',sequence:30}]};
  const last=span('finish',32), first=span('first',3), between=span('model',20,7,11,'call:a'), native=span('model',20), next=span('model',20,1,7,'narrative:n');
  const rows=projectionItems(p,[last,between,first,next,native,first]);
  assert.deepEqual(describe(rows),['message','first/0+model/0','narrative','model/1','a','model/7','b','finish/0','message']);
  assert.deepEqual(describe(projectionItems(p)),['message','narrative','a+b','message'],'disabling the view preserves normal tool folding');
  const keys=conversationRounds(rows,[]).flatMap(r=>r.rows.map(x=>x.key));
  assert.equal(new Set(keys).size,keys.length);
});

test('overlapping/unsorted pages do not duplicate requests; runs and non-agent turns stay separate', async t=>{
  const [{reasoningSpans},{projectionItems}]=await loadGuiModules(t,[dir+'reasoningTimeline.ts',dir+'conversationItems.ts']);
  const index=(id,runId,sequence,purpose='agent')=>({providerRequestId:id,runId,sequence,purpose,kinds:['text']});
  const a=index('a','one',4), b=index('b','one',5), c=index('a','two',9);
  const refs=reasoningSpans([c,b,a,b,{...a,kinds:[]},index('review','one',6,'approvalReview')]);
  const p={messages:[],narratives:[],activities:[],plans:[],interactions:[],timeline:[]};
  const rows=projectionItems(p,refs);
  assert.deepEqual(rows.map(r=>[r.value.runId,r.value.spans.map(s=>s.requestId)]),[['one',['a','b']],['two',['a']]]);
});
