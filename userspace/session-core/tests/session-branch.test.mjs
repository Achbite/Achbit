import assert from 'node:assert/strict';
import test from 'node:test';
import { assertRuntimeContract } from './support/runtimeContract.mjs';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import { actorWith, createSession, emptyKernel, fakeRunPreparation, messageCommand, providerEvent, readEvents,
  waitForProjection } from './local-agent-fixtures.mjs';
import { projectSessionHistory, projectTranscriptFacts } from '../dist/local-agent/reducer.js';
import { sessionReadScope } from '../dist/local-agent/sessionReading.js';

const settled = async actor => {
  const view = await waitForProjection(actor, p => ['completed','failed'].includes(p.run?.status));
  assert.equal(view.run.status, 'completed', JSON.stringify(view.terminalError));
  return view;
};

test('copied messages render in an empty branch and continue without inheriting execution or grants', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:branch';
  await createSession(journal,sessionId);
  const imported = (role, content, sequence) => {
    const id = 'message:' + sequence;
    const key = 'branch-reply:' + sequence;
    return { type:'message.committed',sessionId,...(role==='assistant' ? {runId:key} : {}),
      payload:{ messageId:id, role, content, ...(role==='assistant' ? {providerRequestId:key} : {}),
        branchOrigin: {sessionId:'session:parent',messageId:id,sequence,tip:role==='assistant'} } };
  };
  await journal.appendBatch([imported('user','Check session:other-project',4), imported('assistant','First answer',9)]);
  const original = await readEvents(journal,sessionId);
  const projection = projectSessionHistory(sessionId, original);
  assertRuntimeContract('SessionProjection',projection);
  assert.equal(projection.run,null);
  assert.deepEqual(projection.timeline.map(item => item.messageId), ['message:4','message:9']);
  assert.match(projection.timeline[1].streamId,/session:branch/);
  assert.equal(projection.messages[1].branchOrigin.sessionId, 'session:parent');
  assert.deepEqual(sessionReadScope(sessionId,original).history, []);
  assert.deepEqual(projection.shellAuthorizations, []);
  const requests = [];
  const actor = actorWith(journal,sessionId,{async *stream(request) {
    requests.push(request);
    yield providerEvent(request.requestId,'text.delta',{text:'Branch answer'});
    yield providerEvent(request.requestId,'completed',{});
  }},emptyKernel(),fakeRunPreparation({contextWindowTokens:200_000}).port,'branch');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId,'command:branch','Continue here.'));
  const after = await settled(actor);
  assert.equal(requests.length,1);
  assert.deepEqual(requests[0].messages.filter(m => ['user','assistant'].includes(m.role)).map(m=>m.content),
    ['Check session:other-project','First answer','Continue here.']);
  assert.equal(after.messages.at(-1).content,'Branch answer');
  assert.equal((await readEvents(journal,sessionId)).filter(e=>e.type==='run.started').length,1);
});

test('each automatic handoff summarizes only new work and links a disjoint original evidence range', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:segments';
  await createSession(journal,sessionId);
  const requests = [], summaries = [];
  const actor = actorWith(journal,sessionId,{async *stream(request) {
    requests.push(request);
    const summarize = request.purpose === 'contextCompaction';
    if (summarize) summaries.push(request);
    yield providerEvent(request.requestId,'text.delta',{text:summarize ? 'Handoff ' + summaries.length : 'Task complete'});
    yield providerEvent(request.requestId,'completed',{});
  }},emptyKernel(),fakeRunPreparation({contextWindowTokens:200_000,
    contextManagement:{enabled:true,thresholdTokens:10_000}}).port,'segments');
  t.after(() => actor.dispose());
  for (const index of [1,2,3]) {
    const content = index === 3 ? 'Continue' : ('Original task ' + index + ' evidence. ').repeat(3000);
    await actor.submit(messageCommand(sessionId,'command:'+index,content));
    await settled(actor);
  }
  const events = await readEvents(journal,sessionId);
  const segments = events.filter(e=>e.type==='context.compacted');
  assert.equal(segments.length,2);
  assert.equal(summaries.length,2);
  assert.equal(segments[1].payload.segment.fromSequence,segments[0].payload.coveredThroughSequence + 1);
  const second = summaries[1].messages.map(m=>m.content).join('\n');
  assert.match(second,/Original task 2 evidence/);
  assert.doesNotMatch(second,/Original task 1 evidence|Handoff 1/);
  const resumed = requests.at(-1).messages.map(m=>m.content).join('\n');
  assert.match(resumed,/Handoff 1/);
  assert.match(resumed,/Handoff 2/);
  assert.doesNotMatch(resumed,/Original task [12] evidence/);
  for (const [index,{payload}] of segments.entries()) {
    const event = events.find(e=>e.type==='message.committed' && e.payload.messageId===payload.segment.firstMessageId);
    assert.ok(event.sequence >= payload.segment.fromSequence && event.sequence <= payload.coveredThroughSequence);
    assert.ok(event.payload.content.startsWith('Original task '+(index+1)));
  }
});

test('archived branch outputs are readable without uploading them as user inputs or granting delegation', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:outputs';
  await createSession(journal,sessionId);
  const ref = { referenceId:'ref:copy', workspaceId:'workspace:copy', logicalPath:'result.pdf', displayName:'First version',
    byteLength:30,mediaType:'application/pdf',kind:'file' };
  await journal.appendBatch([
    {type:'message.committed',sessionId,payload:{role:'user',messageId:'input',content:'id1',
      branchOrigin:{sessionId:'session:parent',sequence:3,messageId:'input',tip:false,question:'What next?',choice:'Create report'}}},
    {type:'message.committed',sessionId,runId:'branch-reply:8',payload:{role:'assistant',messageId:'answer',content:'Published',
      providerRequestId:'branch-reply:8',filesystemReferences:[ref],
      branchOrigin:{sessionId:'session:parent',sequence:8,messageId:'answer',tip:true}}},
  ]);
  const events = await readEvents(journal,sessionId);
  const page = projectTranscriptFacts(sessionId,{sessionId,events,compositions:[],tip:'3',revision:3,
    start:1,end:3,previous:null,next:null,navigation:[{key:'input',label:'Create report',sequence:2}]});
  assert.deepEqual(page.content.messages[1].filesystemReferences,[ref]);
  assert.equal(page.content.messages[0].content,'id1');
  assert.equal(page.content.messages[0].branchOrigin.choice,'Create report');
  assert.equal(page.current.run,null);
  const requests = [];
  const actor = actorWith(journal,sessionId,{async *stream(request) {
    requests.push(request);
    yield providerEvent(request.requestId,'text.delta',{text:'Continued'});
    yield providerEvent(request.requestId,'completed',{});
  }},emptyKernel(),fakeRunPreparation({contextWindowTokens:200_000,fileInputMediaTypes:['application/pdf']}).port,'branch-output');
  t.after(() => actor.dispose());
  await assert.rejects(actor.resolveAgentReferences([ref.referenceId]),/unavailable/);
  await actor.submit(messageCommand(sessionId,'command:branch','Review it.'));
  await settled(actor);
  const prior = requests[0].messages.find(m=>m.role==='assistant');
  assert.match(requests[0].messages.find(m=>m.role==='user').content,/What next\?\n\nCreate report/);
  assert.match(prior.content,/Archived outputs from this branch/);
  assert.match(prior.content,/result.pdf/);
  assert.equal(prior.files,undefined);
  const receipt = (await readEvents(journal,sessionId)).find(event=>event.type==='context.composed');
  assert.deepEqual(receipt.payload.messages.find(item=>item.role==='assistant').filesystemReferences,[]);
  assert.ok(requests[0].workspaceBindings.some(binding=>binding.workspaceId===ref.workspaceId));
});
