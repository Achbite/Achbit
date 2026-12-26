import assert from 'node:assert/strict';
import test from 'node:test';
import { runProjectWorker } from '../dist/local-agent/projectWorker.js';
import { RemoteRejection } from '../dist/local-agent/ports/transport.js';
import { messagesFromJournal } from '../dist/local-agent/contextComposer.js';

const job = { projectId: 'p', memberId: 'b', taskId: 't', attemptId: 'a', title: 'Plan', runId: 'r' };

async function dispatch(error) {
  const controller = new AbortController();
  const failures = [];
  let claimed = false;
  const host = {
    async collaboration(action, input) {
      if (action === 'native.recover') return { runs: [] };
      if (action === 'native.next' && !claimed) { claimed = true; return { job }; }
      if (action === 'native.fail') failures.push(input);
      controller.abort();
      return {};
    },
    async json() { throw error; },
  };
  await runProjectWorker(host, assert.fail, assert.fail, assert.fail, controller.signal);
  return failures;
}

test('empty polls around a read-only duty never submit or wake an extra run', async () => {
  const controller = new AbortController();
  const polls = [null, null, { ...job, dutyReadOnly: true }, null, null];
  const calls = [];
  const host = {
    async collaboration(action) {
      calls.push(action);
      if (action === 'native.recover') return { runs: [] };
      if (action === 'native.next') {
        const claim = polls.shift();
        if (!polls.length) controller.abort();
        return { job: claim };
      }
      return {};
    },
    async json() {
      calls.push('session');
      return { sessionId: 'b' };
    },
  };
  await runProjectWorker(host, async (command, runId, readOnly) => {
    calls.push([command.type, command.commandId, command.sessionId, runId, readOnly]);
    return { status: 'accepted' };
  }, async () => calls.push('cancel'), async () => calls.push('wake'), controller.signal);
  assert.deepEqual(calls, [
    'native.recover', 'native.next', 'native.next', 'native.next', 'session', 'native.bind',
    ['message.submit', job.attemptId, 'b', job.runId, true], 'native.next', 'native.next',
  ]);
});

test('rejected member profile settles only the claimed attempt, transport loss stays recoverable', async () => {
  const failure = new RemoteRejection('llm_profile_unavailable', 'Profile is disabled: p1');
  const [receipt] = await dispatch(failure);
  assert.deepEqual(receipt, {projectId:'p',memberId:'b',taskId:'t',attemptId:'a',result:'llm_profile_unavailable: Profile is disabled: p1'});
  assert.deepEqual(await dispatch(new Error('lost response')), []);
});

test('an immediate projectWait receipt and its mailbox event contribute one body in either order', () => {
  const delivery = {deliveryId:'d',messageId:'m',type:'task.result',text:'unique-plan',replyTo:'t'};
  const runId='r', callId='wait';
  const mail = {runId, type:'agent.message.received',eventId:'mail',
    payload:{...delivery, sourceMemberId:'plan',messageType:'task.result'}};
  const wait = {runId, callId, type:'agent.control.completed',payload:{providerCallId:'vendor',
    operation:{action:'projectWait',replyTo:'t'},result:{ready:true,delivery,replyTo:'t'}}};
  const turn = {runId,type:'provider.turn.settled',payload:{providerRequestId:'request',purpose:'agent',outcome:'completed',
    orderedCallIds:[callId],orderedOutputBlocks:[{kind:'toolCall',callId,providerCallId:'vendor',toolName:'agent',
      item:{type:'function_call',call_id:'vendor',name:'agent',arguments:JSON.stringify(wait.payload.operation)}}]}};
  const compose = (events,action=wait) => {
    const block = turn.payload.orderedOutputBlocks[0];
    const output = {...block,callId:action.callId,item:{...block.item,arguments:JSON.stringify(action.payload.operation)}};
    const completed = {...turn,payload:{...turn.payload,orderedCallIds:[action.callId],orderedOutputBlocks:[output]}};
    return messagesFromJournal([...events,completed].map((e,i)=>({...e,sequence:i+1})),runId,[])
      .map(x=>x.message);
  };
  for (const order of [[wait,mail],[mail,wait]]) {
    const visible=compose(order);
    assert.equal(visible.filter(m=>m.content.includes('unique-plan')).length,1);
    assert.equal(visible.filter(m=>m.role==='tool' && m.toolCallId===callId).length,1);
  }
  assert.equal(JSON.parse(compose([wait]).find(m=>m.role==='tool').content).delivery.text,'unique-plan');
  assert.equal(compose([wait,{...mail,payload:{...mail.payload,deliveryId:'other'}}])
    .filter(m=>m.content.includes('unique-plan')).length,2);
  const first = messagesFromJournal([{...wait,sequence:1},{...turn,sequence:2}],runId,[]);
  const frozen = {type:'context.composed',runId,payload:{modelView:{throughSequence:2,additions:first}}};
  const subsequent = compose([wait,frozen,mail]);
  assert.equal(subsequent.filter(m=>m.content.includes('unique-plan')).length,1);
  assert.equal(JSON.parse(subsequent.find(m=>m.role==='tool').content).delivery.text,'unique-plan');
  const otherRun = compose([wait,{...mail,runId:'different'}]);
  assert.equal(otherRun.filter(m=>m.content.includes('unique-plan')).length,2);
  const inspect={...wait,callId:'inspect',payload:{operation:{action:'projectInspect',taskId:'t',attemptId:'a'},
    result:{attempt:{id:'a',result:'unique-plan'},directDelivery:{status:'delivered'}}}};
  const taskMail={...mail,payload:{...mail.payload,resultRef:{taskId:'t',attemptId:'a'}}};
  const read = list => JSON.parse(compose(list,inspect).find(m=>m.toolCallId==='inspect').content);
  assert.deepEqual(read([taskMail,inspect]).attempt,{id:'a',resultMessageId:'m'});
  assert.equal(read([mail,inspect]).attempt.result,'unique-plan');
  assert.equal(delivery.text,'unique-plan');
});

test('restarted worker passes on the mode and review seen when each letter arrived', async () => {
  const controller = new AbortController();
  const delivery = {deliveryId:'d', messageId:'m', text:'Original', type:'message', deliveryMode:'work', reviewStatus:'pending'};
  const recovery = {delivery, pendingInputs:[delivery], replyTo:'other', previousRunId:'old', checkpoint:'Waiting'};
  const host = {
    async collaboration(action) {
      if (action === 'native.recover') return {runs:[]};
      if (action === 'native.next') return {job:{...job, recovery}};
      if (action !== 'native.bind') controller.abort();
      return {};
    },
    async json() { return {sessionId:'b'}; },
  };
  let submitted;
  await runProjectWorker(host, async command => {
    submitted = command;
    controller.abort();
    return {status:'accepted'};
  }, assert.fail, assert.fail, controller.signal);
  const {messages} = JSON.parse(submitted.text.split('\n').at(-1));
  assert.deepEqual(messages, [{messageId:'m', text:'Original', type:'message', deliveryMode:'work', reviewStatus:'pending'}]);
});
