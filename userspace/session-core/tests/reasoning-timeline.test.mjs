import test from 'node:test';
import assert from 'node:assert/strict';
import { LiveReasoning, reasoningReadItem } from '../dist/local-agent/reasoningRead.js';

test('the history index gives ordered ranges around real outputs without including reasoning text', () => {
  const thought = text => ({kind:'reasoning',item:{content:[{type:'reasoning_text',text}]}});
  const event = {sequence:20,runId:'run:a',payload:{providerRequestId:'req:a',purpose:'agent',outcome:'completed',orderedOutputBlocks:[
    thought('AB'),thought('🙂'),{kind:'toolCall',callId:'check'},thought('after tool'),
    {kind:'narrative',narrativeId:'progress'},thought('after progress'),
    {kind:'finalMessage',messageId:'answer'},
  ]}};
  const index = reasoningReadItem(event,null);
  assert.deepEqual(index.spans,[{start:0,end:4},{start:4,end:14,after:'call:check'},{start:14,end:28,after:'narrative:progress'}]);
  assert.equal(index.parts,undefined); assert.ok(!JSON.stringify(index).includes('after tool'));
  assert.equal(reasoningReadItem(event,index.spans[1].start).parts[0].content,'after tool');
  const aggregate = {...event,payload:{...event.payload,orderedOutputBlocks:[],reasoningContent:'aggregate'}};
  assert.deepEqual(reasoningReadItem(aggregate,null).spans,[{start:0,end:9}]);
});

test('streamed chunks merge only while adjacent and respect each kind’s bounded window', () => {
  const live=new LiveReasoning();
  for (const [kind,text] of [['summary','one'],['summary',' two'],['text','three'],['summary','four']]) live.append('q','r',text,kind);
  assert.deepEqual(live.read('q').parts,[{kind:'summary',content:'one two'},{kind:'text',content:'three'},{kind:'summary',content:'four'}]);
  live.append('q','r','x'.repeat(5000),'summary');
  assert.deepEqual(live.read('q').parts.map(p=>[p.kind,p.content.length]),[['text',5],['summary',4096]]);
  assert.equal(live.read('q').truncated,true);
  live.append('q','other-run','new','text');
  assert.deepEqual(live.read('q').parts,[{kind:'text',content:'new'}]);
});
