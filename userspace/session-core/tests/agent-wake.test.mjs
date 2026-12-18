import test from 'node:test';
import assert from 'node:assert/strict';
import { serviceFixture, textOf, call, answer, done, occurrences, completed } from './support/agentWakeFixture.mjs';
import { messageCommand, waitUntil, readEvents, emptyKernel, completedExecutionReply } from './local-agent-fixtures.mjs';
import { projectSessionHistory } from '../dist/local-agent/reducer.js';
import { sessionReadScope } from '../dist/local-agent/sessionReading.js';
import { journalModelViews } from '../dist/local-agent/modelView.js';


test('a parked coordinator receives fresh questions and peer results independently of its awaited task', async t => {
  const sessionId = 'session:parked-coordinator-question';
  const returnedInput = {interactionId:'card', requestSequence:7, vendorSessionId:'vendor', vendorTurnId:'turn', vendorRequestId:12};
  const pending = [], acknowledged = new Set();
  let wake, waits = 0;
  const rpc = async (action, input, signal) => {
    if (action === 'project.context') return {projectId:'exhibit',memberId:'planner'};
    if (action === 'attempt.read') {
      assert.equal(input.sessionId, sessionId);
      assert.equal(input.projectId, 'exhibit');
      assert.equal(input.taskId, 'editor-task');
      assert.equal(input.attemptId, 'editor-attempt');
      return { task: {id: input.taskId, attempts: [{id:'older',status:'completed',result:'Superseded draft body'},
        {id:input.attemptId,status:'completed',result:'Selected signed body'}]}, attempt: {id: input.attemptId, result:'Selected signed body'},
        vendorInputStatus: {pending: 0, answered: 0, returned: 1, closed: 0}, recentReturnedVendorInputs:[returnedInput] };
    }
    if (action === 'message.await') {
      assert.equal(input.replyTo,'task-1');
      waits++;
      return {replyTo:'task-1',ready:false};
    }
    if (action === 'message.ack') { acknowledged.add(input.deliveryId); return {acknowledged:true}; }
    const deliveries = () => pending.filter(m => !acknowledged.has(m.deliveryId));
    if (action === 'message.wait' && !deliveries().length)
      await new Promise(resolve => { wake=resolve; if (signal.aborted) resolve(); else signal.addEventListener('abort',resolve,{once:true}); });
    return {throughSequence:pending.length,deliveries:deliveries()};
  };
  const live = await serviceFixture(t,sessionId,async function*({request,turn}) {
    if (turn <= 3) {
      if (turn === 1) {
        const mandate = request.messages.find(m => m.role === 'system' && m.content?.includes('projectPublish'));
        assert.match(mandate.content, /perform authorized team and mailbox operations directly/i);
        assert.match(mandate.content, /start with projectMembers/i);
        assert.match(mandate.content, /carry the same text-only scope into member assignments/i);
        assert.match(mandate.content, /use files or shell only when the requested work needs them/i);
      }
      if (turn === 3) {
        const entry = request.messages.find(m => m.role === 'user' && m.content?.includes('Editor-reviewed exhibit copy'));
        const delivery = JSON.parse(entry.content);
        assert.equal(delivery.messageType, '终稿交付');
        assert.deepEqual(delivery.replyWith, {replyTo:'editor-copy'});
        assert.equal('sourceMemberId' in delivery, false);
      }
      if (turn === 2) {
        assert.match(textOf(request),/Need the editor contact/);
        assert.doesNotMatch(textOf(request),/Final delivery/);
      }
      yield call(request,'wait-'+turn,'agent',{action:'projectWait',replyTo:'task-1'});
    } else if (turn === 4) {
      assert.match(textOf(request),/Final delivery/);
      const result = JSON.parse(request.messages.find(m => m.providerCallId === 'wait-3' && m.role === 'tool').content);
      assert.equal(result.ready, true, 'a task result that woke the wait is visible as delivered');
      yield call(request, 'editor-receipt', 'agent', {
        action: 'projectInspect', taskId: 'editor-task', attemptId: 'editor-attempt',
      });
    } else {
      if (turn === 6) {
        assert.match(textOf(request), /Signed exhibit handoff/);
        yield answer(request, 'Accepted the signed exhibit handoff.');
        yield done(request);
        return;
      }
      assert.equal(turn, 5);
      const output = request.messages.find(m => m.role === 'tool' && m.providerCallId === 'editor-receipt');
      assert.equal(occurrences(output.content, 'Selected signed body'), 1, 'only the selected attempt supplies the full delivery');
      assert.doesNotMatch(output.content, /Superseded draft body/);
      assert.deepEqual(JSON.parse(output.content).task.attempts.map(a => [a.id,a.status]), [['older','completed'],['editor-attempt','completed']]);
      const receipt = JSON.parse(output.content);
      assert.equal(receipt.attempt.id, 'editor-attempt');
      assert.deepEqual(receipt.recentReturnedVendorInputs, [returnedInput]);
      assert.deepEqual(receipt.vendorInputStatus, {pending: 0, answered: 0, returned: 1, closed: 0});
      yield call(request, 'await-handoff', 'session', {action:'wait'});
    }
    yield done(request);
  },{collaboration:rpc});
  await live.service.submit({schemaVersion:'achbit.command.v3',type:'session.collaboration.set',sessionId,commandId:'role',role:'planner'});
  await live.service.submit(messageCommand(sessionId,'user','Coordinate the exhibit.'));
  await waitUntil(()=>waits===1,'coordinator waiting for the task result');
  pending.push({sequence:1,deliveryId:'d1',messageId:'q',from:'writer',type:'question',text:'Need the editor contact'});
  wake?.();
  await waitUntil(()=>waits===2,'member question admitted at the wait boundary');
  assert.equal(live.requests.get(sessionId).length,2);
  pending.push({sequence:2,deliveryId:'d2',messageId:'editor-copy',from:'editor',type:'终稿交付',text:'Editor-reviewed exhibit copy',replyWith:{replyTo:'editor-copy'}});
  wake?.();
  await waitUntil(()=>waits===3,'direct business result admitted while original task remains pending');
  pending.push({sequence:3,deliveryId:'d3',messageId:'result',from:'writer',type:'task.result',replyTo:'task-1',text:'Final delivery'});
  wake?.();
  await waitUntil(async () => (await readEvents(live.journal,sessionId)).some(e =>
    e.type === 'session.control.completed' && e.payload.providerCallId === 'await-handoff'), 'waiting for an independent handoff after the assignment returned');
  assert.equal(live.requests.get(sessionId).length,5);
  pending.push({sequence:4,deliveryId:'d4',messageId:'handoff',from:'editor',type:'handoff',text:'Signed exhibit handoff'});
  wake?.();
  await completed(live.service,sessionId);
  assert.deepEqual([...acknowledged],['d1','d2','d3','d4']);
  assert.equal(waits,3);
});

for (const timing of ['before', 'after', 'with-read']) test(`project reply arriving ${timing} the dependency wait is delivered once without another model poll`, async t => {
  const sessionId = 'session:project-'+timing;
  let readCount = 0, registrations = 0;
  let wake, held, allowReply, unrelatedSent = false, replySent = false;
  const independentWork = new Promise(resolve => { held = resolve; });
  const barrier = new Promise(resolve => { allowReply = resolve; });
  const acked = new Set();
  const rpc = async (action, input, signal) => {
    if (action === 'project.context') return { projectId:'atlas', memberId:'a', members:[], tasks:[] };
    if (action === 'message.await') { registrations++; return { replyTo: input.replyTo, ready: replySent }; }
    if (action === 'message.send') {
      assert.deepEqual(input.tags, ['pagination']);
      assert.equal(input.type, 'question');
      return { messageId:'question', deliveries:[{ status:'received', to:'b' }] };
    }
    if (action === 'message.ack') { acked.add(input.deliveryId); return { acknowledged:true }; }
    assert.ok(action === 'message.recv' || action === 'message.wait');
    if ((unrelatedSent && !acked.has('notice')) || (replySent && !acked.has('answer'))) {
      const id = unrelatedSent && !acked.has('notice') ? 'notice' : 'answer';
      return { throughSequence: 2, deliveries:[{ sequence: id === 'notice' ? 1 : 2, deliveryId:id, messageId:'m-'+id, from:'b', text:id === 'notice' ? 'Unrelated update.' : 'orders/v1/nextCursor:null',
        replyTo:id === 'notice' ? 'other-question' : 'question' }] };
    }
    if (action === 'message.recv') return { throughSequence: 2, deliveries: [] };
    await new Promise(resolve => {
      const done = () => { signal.removeEventListener('abort', done); resolve(); };
      wake = done; signal.addEventListener('abort',done,{ once:true }); if (signal.aborted) done();
    });
    return { throughSequence: 2, deliveries:[] };
  };
  const live = await serviceFixture(t,sessionId,async function* ({request,turn}) {
    if (turn === 1) yield call(request,'ask','agent',{ action:'projectSend', to:['b'], type:'question', tags:['pagination'], text:'What is the last page cursor?' });
    else if (turn === 2) {
      assert.ok(textOf(request).includes('received'));
      held(); await barrier;
      yield call(request,'wait','agent',{ action:'projectWait', replyTo:'question' });
      if (timing === 'with-read') yield call(request,'read-evidence','fs_read',{path:'evidence.txt'});
    } else {
      assert.ok(textOf(request).includes('orders/v1/nextCursor:null'));
      yield answer(request,'The final page has a null cursor.');
    }
    yield done(request);
  }, {collaboration:rpc, ...(timing === 'with-read' ? {
    preparation:{tools:[{name:'fs.read',toolBindingRef:'binding:read',description:'Read a file.',origin:'coreBuiltin',availability:'callable',possibleEffects:['workspaceRead'],
      inputSchema:{type:'object',properties:{path:{type:'string'}},required:['path']}}]},
    kernel:()=>emptyKernel({async execute(req) { readCount++; return completedExecutionReply(req,{content:'Evidence read.'}); }}),
  } : {})});
  await live.service.submit({ schemaVersion: 'achbit.command.v3', type: 'session.collaboration.set', sessionId, commandId: 'role', role: 'planner' });
  await live.service.submit(messageCommand(sessionId,'input:start','Coordinate the pagination check.'));
  await independentWork;
  unrelatedSent = true; wake?.();
  await waitUntil(async () => acked.has('notice'),'receipt for unrelated mail');
  if (timing === 'before') {
    replySent = true; wake?.(); await waitUntil(async () => acked.has('answer'),'early reply persisted');
  }
  allowReply();
  await waitUntil(async () => (await readEvents(live.journal,sessionId)).some(e =>
    e.type === 'agent.control.completed' && e.payload.operation.action === 'projectWait'), 'dependency registered');
  if (timing !== 'before') {
    if (timing === 'with-read') await waitUntil(()=>readCount===1,'sibling file read executes before the agent reply');
    assert.equal(live.requests.get(sessionId).length,2);
    replySent = true; wake?.();
  }
  await completed(live.service,sessionId);
  const facts = await readEvents(live.journal,sessionId);
  assert.equal(live.requests.get(sessionId).length,3);
  assert.equal(registrations,1);
  if (timing === 'with-read') assert.equal(readCount,1);
  assert.equal(facts.filter(e => e.type === 'agent.message.received' && e.payload.deliveryId === 'answer').length,1);
});

test('the first project turn includes every addressed message already in the inbox in bus order', async t => {
  const sessionId = 'session:project-confirm-first-batch';
  const input = ['first instruction', 'second instruction', 'third instruction'];
  const acked = new Set();
  const rpc = async (action, address, signal) => {
    if (action === 'project.context') return { projectId: 'atlas', memberId: 'worker' };
    if (action === 'message.wait') {
      // Hold the notification channel so only the normal turn-start read can see these messages.
      await new Promise(resolve => signal.aborted ? resolve() : signal.addEventListener('abort', resolve, { once: true }));
      return { throughSequence: 3, deliveries: [] };
    }
    if (action === 'message.ack') {
      acked.add(address.deliveryId);
      return { acknowledged: true };
    }
    assert.equal(action, 'message.recv');
    return { throughSequence: 3, deliveries: input.flatMap((text, n) => acked.has('d'+n) ? [] : [{
      sequence: n+1, deliveryId: 'd'+n, messageId: 'm'+n, from: 'lead', fromName: '项目统筹', text, type: 'instruction',
    }]) };
  };
  const live = await serviceFixture(t, sessionId, async function* ({ request }) {
    const text = textOf(request);
    assert.deepEqual([...acked], ['d0','d1','d2']);
    assert.ok(!text.includes('项目统筹') && !text.includes('sourceMemberId'));
    const offsets = input.map(body => text.indexOf(body));
    assert.ok(offsets[0] >= 0 && offsets[0] < offsets[1] && offsets[1] < offsets[2], text);
    yield answer(request, 'Received the batch in order.');
    yield done(request);
  }, { collaboration: rpc });
  await live.service.submitProject(messageCommand(sessionId, 'input:batch', 'Read your incoming project mail.'), 'run:batch', false);
  await completed(live.service, sessionId);
  assert.deepEqual((await readEvents(live.journal, sessionId)).filter(e =>
    e.type === 'agent.message.received').map(e => e.payload.deliveryId), ['d0','d1','d2']);
});

test('a project wake runs without creating an editable human turn, including replay of legacy journal roles', async t => {
  const sessionId = 'session:project-wake-origin';
  const text = 'Read your directed project messages.';
  const fixture = await serviceFixture(t, sessionId, async function* ({ request }) {
    yield answer(request, 'Processed.');
    yield done(request);
  });
  await fixture.service.submit(messageCommand(sessionId, 'typed', text));
  await completed(fixture.service, sessionId);
  await fixture.service.submitProject(messageCommand(sessionId, 'mail', text), 'run:wake', false);
  await completed(fixture.service, sessionId);
  const facts = await readEvents(fixture.journal, sessionId);
  const inputs = facts.filter(e => e.type === 'message.committed' && e.payload.content === text);
  assert.deepEqual(inputs.map(e => e.payload.role), ['user', 'system']);
  const [human, wake] = inputs.map(e => e.payload.messageId);
  const providerInputs = fixture.requests.get(sessionId).at(-1).messages;
  assert.ok(providerInputs.some(m => m.role === 'user' && m.content === text));
  assert.ok(providerInputs.some(m => m.role === 'user' && m.content === JSON.stringify({ source: 'projectMailbox', text })));
  const page = await fixture.journal.readTranscriptFacts(sessionId);
  assert.deepEqual(page.navigation.map(n => n.key), [human]);
  const legacy = structuredClone(facts);
  for (const event of legacy) {
    if (event.type === 'message.committed' && event.payload.messageId === wake) {
      event.payload.role = 'user';
      event.payload.content += ' session:other-project';
    }
    if (event.type === 'context.composed') {
      const previous = event.payload.modelView?.additions.find(c => c.contributionId === 'message:' + wake);
      if (previous) {
        previous.label = '用户消息';
        previous.message = { role: 'user', content: text };
      }
    }
  }
  for (const archive of [facts, legacy]) {
    const recovered = projectSessionHistory(sessionId, archive);
    assert.ok(recovered.timeline.some(row => row.kind === 'message' && row.messageId === human));
    assert.ok(!recovered.timeline.some(row => row.kind === 'message' && row.messageId === wake));
    assert.equal(recovered.run.status, 'completed');
    assert.deepEqual(sessionReadScope(sessionId, archive).history, []);
    const stored = journalModelViews(archive).contributions.get('message:' + wake);
    assert.deepEqual(JSON.parse(stored.message.content), { source: 'projectMailbox', text });
  }
  const rejected = await fixture.service.submit({ schemaVersion: 'achbit.command.v3', type: 'message.edit',
    sessionId, commandId: 'edit-wake', messageId: wake, expectedRevision: facts.at(-1).sequence, text: 'replacement' });
  assert.equal(rejected.error?.code, 'message_edit_target_invalid');
});

test('an explicit text inbox narrows only the current receipt turn, including a mixed delivery batch', async () => {
  const { openProjectInbox } = await import('../dist/local-agent/projectMailbox.js');
  const { stageForRequest } = await import('../dist/local-agent/sessionCapabilities.js');
  const runtime = { projectAssignment:true, tools:[{name:'fs.read'}, {name:'bash'}], webSearch:{owner:'providerHosted'} };
  const runId = 'run:inbox';
  const state = {run:{runId}};
  const events = [{type:'run.started', runId}];
  const stage = () => stageForRequest({}, runtime, state, events);
  const deliver = async (inboxWake, deliveryMode) => {
    const id = String(events.length);
    const rpc = async action => {
      if (action === 'project.context') return {projectId:'p',memberId:'worker',inboxWake};
      if (action === 'message.ack') return {acknowledged:true};
      assert.equal(action, 'message.recv');
      return {throughSequence:1, deliveries:[{sequence:1, deliveryId:id, messageId:id, from:'peer', type:'message', text:'same body', deliveryMode, reviewStatus:'revisionRequested'}]};
    };
    const inbox = openProjectInbox(rpc, 's', runId, false, async payload => {
      events.push({type:'agent.message.received',runId,payload});
    }, new AbortController().signal);
    await inbox.drain();
    assert.equal(events.at(-1).payload.deliveryMode, deliveryMode);
    assert.equal(events.at(-1).payload.reviewStatus, 'revisionRequested');
  };
  assert.deepEqual(stage().tools, runtime.tools);
  await deliver(true, 'notify');
  await deliver(true, 'text');
  assert.deepEqual(stage().tools, []);
  assert.equal(stage().webSearch.owner, 'unavailable');
  events.push({type:'message.committed', runId, payload:{role:'user', content:'Read the file now.'}});
  assert.deepEqual(stage().tools, runtime.tools);
  events.pop();
  for (const [wake, mode] of [[true,'work'], [true,undefined], [false,'text']]) {
    await deliver(wake, mode);
    assert.deepEqual(stage().tools, runtime.tools);
    assert.equal(stage().webSearch.owner, 'providerHosted');
    events.pop();
  }
});
