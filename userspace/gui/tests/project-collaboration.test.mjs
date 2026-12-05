import assert from 'node:assert/strict';
import test from 'node:test';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { findReactElement, installGuiFetch, loadGuiModules } from './gui-projection-contract.mjs';
import { SessionService } from '../../session-core/dist/index.js';
import { InMemoryCommandJournal } from '../../session-core/tests/support/memoryJournal.mjs';
import { emptyKernel, fakeRunPreparation } from '../../session-core/tests/local-agent-fixtures.mjs';

const api = '/src/services/collaboration.ts';
const views = '/src/components/collaboration/projectView.ts';
const ok = data => Response.json({ ok: true, data });

test('draft, legacy, running and next-run roles have separate visible selection and effect', async t => {
  const [{ roleView }] = await loadGuiModules(t, [views]);
  assert.equal(roleView(null, 'planner').current, 'planner');
  assert.equal(roleView({ run: null }, 'planner').current, 'standard');
  assert.deepEqual(roleView({ collaborationRole: 'planner', run: { status: 'running' } }, 'standard'),
    { current: 'standard', selected: 'planner', pending: true });
  assert.deepEqual(roleView({ collaborationRole: 'standard', run: { status: 'releasing', collaborationRole: 'planner' } }, 'standard'),
    { current: 'planner', selected: 'standard', pending: true });
  assert.equal(roleView({ collaborationRole: 'planner', run: { status: 'completed' } }, 'standard').current, 'planner');
  assert.deepEqual(roleView({ mode:'minimal', collaborationRole:'planner', run:{ status:'running', mode:'minimal', collaborationRole:'planner' } }, 'standard'),
    { selected:'standard', current:'standard', pending:false });
  assert.deepEqual(roleView({ mode:'minimal', collaborationRole:'planner', run:null }, 'standard'),
    { current:'standard', selected:'standard', pending:false });
  assert.deepEqual(roleView({ mode:'minimal', collaborationRole:'planner', run:{ status:'running', mode:'full', collaborationRole:'planner' } }, 'standard'),
    { current:'planner', selected:'standard', pending:true });
});

test('selecting the collaboration radio from minimal restores full through the Session command', { timeout: 10000 }, async t => {
  const [{ CollaborationControl }, { useLocalAgentStore:store }] = await loadGuiModules(t, [
    '/src/components/collaboration/CollaborationControl.tsx','/src/state/localAgentStore.ts',
  ]);
  const service = new SessionService(new InMemoryCommandJournal(), {async create() {
    return { composition:{kernel:emptyKernel(),runPreparation:fakeRunPreparation().port,
      provider:{async *stream() { assert.fail('changing mode cannot start model inference'); }},async dispose() {} } };
  }});
  t.after(()=>service.dispose(true));
  const sessionId = 'session:planner-radio';
  await service.createSession({sessionId,displayTitle:'Planner',workspaceBindings:[]});
  const command = {schemaVersion:'achbit.command.v3',sessionId};
  await service.submit({...command,type:'session.collaboration.set',commandId:'planner',role:'planner'});
  await service.submit({...command,type:'session.mode.set',commandId:'minimal',mode:'minimal'});
  const previous = {...store.getInitialState()};
  t.after(()=>Object.assign(store.getInitialState(),previous));
  store.setState({sessionId,projection:await service.snapshot(sessionId),catalog:{projects:[],sessions:[{id:sessionId,projectId:'project:p'}]}});
  const submitted = [];
  installGuiFetch(t,async (url,init) => {
    if (url.pathname.endsWith('/commands')) {
      const action = JSON.parse(init.body);
      submitted.push(action);
      return ok(await service.submit(action));
    }
    if (url.pathname.endsWith('/projection')) return ok(await service.snapshot(sessionId));
    if (url.pathname.endsWith('/read')) return ok(await service.read({...JSON.parse(init.body),sessionId}));
    throw new Error('unexpected GUI request '+url.pathname);
  });
  const radio = role => {
    Object.assign(store.getInitialState(),store.getState());
    let tree;
    function Probe() { tree = CollaborationControl({ language:'en-US',disabled:false }); return tree; }
    renderToStaticMarkup(createElement(Probe));
    const option = findReactElement(tree, node => node.props['data-ui-action'] === 'collaboration.mode.select' && node.props.value === role);
    assert.match(renderToStaticMarkup(option), /<input[^>]*type="radio"/);
    return option;
  };
  assert.equal(radio('standard').props.checked,true);
  const planner = radio('planner');
  assert.equal(planner.props.checked,false);
  assert.equal(planner.props.disabled,false);
  const changed = new Promise(resolve => {
    const unsubscribe = store.subscribe(state => {
      if (state.projection?.mode==='full') { unsubscribe(); resolve(); }
    });
    t.after(unsubscribe);
  });
  planner.props.onChange();
  await changed;
  assert.deepEqual(submitted.map(action=>[action.type,action.role]),[['session.collaboration.set','planner']]);
  assert.equal(radio('planner').props.checked,true);
});

test('project drafts reveal team setup before a message and resume a single scoped session after a lost receipt', async t => {
  const [{ useLocalAgentStore: store }, { useCollaborationMode }, { default: TaskPanel }, { ConversationDisplayProvider }] =
    await loadGuiModules(t, ['/src/state/localAgentStore.ts', views, '/src/achbit-gui/layout/AchbitTaskPanel.tsx',
      '/src/components/local-agent/ConversationDisplayProvider.tsx']);
  const service = new SessionService(new InMemoryCommandJournal(), { async create() {
    return { composition: { kernel: emptyKernel(), runPreparation: fakeRunPreparation().port,
      provider: { async *stream(request) { yield { type: 'completed', requestId: request.requestId }; } }, async dispose() {} } };
  } });
  t.after(() => service.dispose(true));
  const projectId = 'project:team-setup';
  const projects = [{ id: projectId, title: 'Atlas', workspaceBindings: [], createdAt: 'now', updatedAt: 'now' }];
  const initial = { ...store.getInitialState() };
  t.after(() => Object.assign(store.getInitialState(), initial));
  store.setState({ catalog: { projects, sessions: [] }, draftProjectId: projectId,
    selectedProfileId: 'profile:test', profiles: [{ id: 'profile:test', enabled: true }] });
  const creates = [], commands = [];
  let created;
  installGuiFetch(t, async (url, init) => {
    if (url.pathname.endsWith('/sessions')) {
      const body = JSON.parse(init.body);
      creates.push(body);
      if (created) return Response.json({ ok: false, error: 'conversation_session_exists' });
      created = await service.createSession({ sessionId: body.sessionId, displayTitle: 'New', workspaceBindings: [] });
      throw new Error('lost creation receipt');
    }
    if (url.pathname.endsWith('/catalog')) return ok({ projects, sessions: [] });
    assert.ok(url.pathname.includes(encodeURIComponent(created.sessionId)), url.pathname);
    if (url.pathname.endsWith('/commands')) {
      const cmd = JSON.parse(init.body);
      commands.push(cmd);
      return ok(await service.submit(cmd));
    }
    if (url.pathname.endsWith('/read')) return ok(await service.read({ ...JSON.parse(init.body), sessionId: created.sessionId }));
    if (url.pathname.endsWith('/projection')) return ok(await service.snapshot(created.sessionId));
    assert.fail(url.pathname);
  });
  function renderRail() {
    Object.assign(store.getInitialState(), store.getState());
    function Rail() {
      const { collaborationProjectId } = useCollaborationMode();
      return createElement(TaskPanel, { active: true, language: 'en-US', collaborationProjectId, projection: store.getState().projection });
    }
    return renderToStaticMarkup(createElement(ConversationDisplayProvider, null, createElement(Rail)));
  }
  await store.getState().setCollaborationRole('planner');
  assert.match(renderRail(), /data-project-manage/);
  assert.match(renderRail(), /Add member/i);
  assert.match(renderRail(), /Apply template/i);
  assert.doesNotMatch(renderRail(), /achbit-gui-task-list-card/);
  await store.getState().setCollaborationRole('standard');
  assert.match(renderRail(), /achbit-gui-task-list-card/);
  assert.deepEqual(creates, []);
  await store.getState().setCollaborationRole('planner');
  await assert.rejects(store.getState().prepareDraftCollaboration(), /lost creation receipt/);
  assert.equal(store.getState().sessionId, null);
  await Promise.all([store.getState().prepareDraftCollaboration(), store.getState().prepareDraftCollaboration()]);
  assert.equal(creates.length, 2);
  assert.deepEqual(creates[0], creates[1]);
  assert.equal(creates[0].projectId, projectId);
  assert.equal(creates[0].profileId, 'profile:test');
  assert.deepEqual(commands.map(cmd => cmd.type), ['session.collaboration.set']);
  assert.equal(store.getState().projection.collaborationRole, 'planner');
  assert.equal(store.getState().projection.run, null);
  assert.match(renderRail(), /project-rail-expanded/);
  await store.getState().sendMessage('First team message');
  assert.equal(creates.length, 2);
  assert.deepEqual(commands.map(cmd => [cmd.type, cmd.sessionId]),
    [['session.collaboration.set', created.sessionId], ['message.submit', created.sessionId]]);
});

test('leaving project team setup ignores a late creation receipt', async t => {
  const [{ useLocalAgentStore: store }] = await loadGuiModules(t, ['/src/state/localAgentStore.ts']);
  const service = new SessionService(new InMemoryCommandJournal(), { async create() {
    return { composition: { kernel: emptyKernel(), runPreparation: fakeRunPreparation().port,
      provider: { async *stream() { assert.fail('team setup cannot start inference'); } }, async dispose() {} } };
  } });
  t.after(() => service.dispose(true));
  let release;
  const delayed = new Promise(resolve => { release = resolve; });
  installGuiFetch(t, async (url, init) => {
    assert.ok(url.pathname.endsWith('/sessions'), url.pathname);
    await delayed;
    return ok(await service.createSession({ sessionId: JSON.parse(init.body).sessionId, displayTitle: 'New', workspaceBindings: [] }));
  });
  store.setState({ draftProjectId: 'project:first', draftCollaborationRole: 'planner', runtimeReady: false });
  const preparing = store.getState().prepareDraftCollaboration();
  store.getState().startNewSession('project:second');
  release();
  await assert.rejects(preparing, { name: 'AbortError' });
  assert.equal(store.getState().sessionId, null);
  assert.equal(store.getState().draftProjectId, 'project:second');
  assert.equal(store.getState().draftCollaborationRole, 'standard');
});

test('project subscriptions wait at the committed cursor, ignore duplicate delivery and stop on navigation', async t => {
  const [{ watchProject }] = await loadGuiModules(t, [api]);
  const control = new AbortController();
  const calls = [], published = [];
  const result = { members: [], tasks: [], rules: [], events: [], projectId: 'project:1' };
  installGuiFetch(t, (url, init) => {
    assert.equal(url.pathname, '/api/conversation/collaboration');
    assert.equal(init.signal, control.signal);
    const action = JSON.parse(init.body);
    calls.push(action);
    if (action.action === 'project.snapshot') return ok({ ...result, throughSequence: calls.length === 1 ? 7 : 9 });
    assert.equal(action.waitMs, 25000);
    if (calls.length === 2) return ok({ events: [{ sequence: 7 }], throughSequence: 7 });
    if (calls.length === 3) return ok({ events: [{ sequence: 8 }, { sequence: 9 }], throughSequence: 9 });
    assert.equal(action.afterSequence, 9); control.abort(); return ok({ events: [], throughSequence: 9 });
  });
  await watchProject(result.projectId, control.signal, view => published.push(view.throughSequence));
  assert.deepEqual(published, [7, 9]);
  assert.deepEqual(calls.map(c => c.afterSequence), [undefined, 7, 7, undefined, 9]);
});

test('a departed project cannot publish a delayed snapshot into a different project', async t => {
  const [{ watchProject }] = await loadGuiModules(t, [api]);
  const stale = new AbortController();
  let release;
  const pending = new Promise(resolve => { release = resolve; });
  const received = [];
  installGuiFetch(t, () => pending);
  const running = watchProject('old', stale.signal, value => received.push(value));
  stale.abort(); release(ok({ projectId: 'old', throughSequence: 50, events: [] }));
  await running;
  assert.deepEqual(received, []);
});

test('an open attempt catches up after a burst of events and ignores a late receipt after exit', async t => {
  const [{ projectAttemptReader }] = await loadGuiModules(t, [api]);
  const identity = {projectId:'atlas', taskId:'assignment', attemptId:'first'};
  const controller = new AbortController();
  const pending = [], shown = [];
  installGuiFetch(t, (_, init) => {
    assert.deepEqual(JSON.parse(init.body), { action:'attempt.read', ...identity });
    return new Promise(resolve => pending.push(sequence => resolve(ok({
      task:{id:identity.taskId}, attempt:{id:identity.attemptId}, activity:[{sequence}],
    }))));
  });
  const refresh = projectAttemptReader(identity, controller.signal, value => shown.push(value.activity[0].sequence), assert.fail);
  const flight = refresh();
  void refresh(); void refresh();
  assert.equal(pending.length, 1);
  pending[0](10);
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(shown, [10]);
  assert.equal(pending.length, 2);
  pending[1](12); await flight;
  assert.deepEqual(shown, [10,12]);
  const leaving = refresh();
  controller.abort(); pending[2](14); await leaving;
  assert.deepEqual(shown, [10,12]);
});

test('attempt activity shows independent tool calls and reported summaries without inventing missing progress', async t => {
  const [{ AttemptActivity }] = await loadGuiModules(t, ['/src/components/collaboration/AttemptActivity.tsx']);
  const view = (events, status) => renderToStaticMarkup(createElement(AttemptActivity, {events, status, language:'en-US'}));
  const fact = {kind:'tool',state:'running',createdAt:'2026-12-03T09:08:00Z'};
  const html = view([
    {...fact,sequence:1,itemId:'a',label:'lookup-a'},
    {...fact,sequence:2,itemId:'b',label:'lookup-b'},
    {...fact,sequence:3,itemId:'a',state:'denied'},
    {...fact,sequence:4,kind:'reasoning',text:'Compare release dates.'},
    {...fact,sequence:5,kind:'message',text:'Checked the index.'},
  ], 'running');
  assert.equal(html.match(/lookup-a/g)?.length, 1);
  for (const phrase of ['Denied','lookup-b','Started','Reasoning summary','Compare release dates.','Checked the index.']) assert.ok(html.includes(phrase), phrase);
  assert.ok(html.indexOf('Checked the index.') < html.indexOf('Compare release dates.'));
  const combined = renderToStaticMarkup(createElement(AttemptActivity, {language:'en-US', status:'succeeded',
    deliveredText:'Already shown as the delivery.', events:[
      {...fact,sequence:1,itemId:'read',label:'read_evidence',text:'Public request for one source.'},
      {...fact,sequence:2,itemId:'read',state:'completed',text:'Public result from the source.'},
      {...fact,sequence:3,kind:'message',text:'Already shown as the delivery.'},
    ]}));
  assert.match(combined,/Public request for one source/);
  assert.match(combined,/Public result from the source/);
  assert.doesNotMatch(combined,/Already shown as the delivery/);
  const phase = view([{...fact, sequence:6, kind:'reasoning', state:'completed'}], 'running');
  assert.match(phase, />Reasoning<\/strong>/);
  assert.match(phase, /Completed/);
  assert.doesNotMatch(phase, /Reasoning summary/);
  assert.match(view([], 'queued'), /Waiting for an executor/);
  assert.match(view([], 'running'), /No activity has been reported/);
  assert.equal(view([], 'succeeded'), '');
});

test('tool content reads its exact session, member, attempt, item and part with a forward unicode offset', async t => {
  const [{readAttemptTool}] = await loadGuiModules(t, [api]);
  const target = {projectId:'p',scopeSessionId:'s',memberId:'m',taskId:'t',attemptId:'a',itemId:'i'};
  const signal = new AbortController().signal;
  let reply = {...target,part:'output',available:true,text:'💬',nextOffset:8193};
  installGuiFetch(t, (_,init) => {
    assert.deepEqual(JSON.parse(init.body),{action:'attempt.tool.read',...target,part:'output',offset:8192});
    return ok(reply);
  });
  assert.equal((await readAttemptTool(target,'output',8192,signal)).text,'💬');
  for (const wrong of [{scopeSessionId:'other'}, {memberId:'other'}, {taskId:'other'}, {attemptId:'other'}, {itemId:'other'}, {part:'input'}, {nextOffset:8192}]) {
    const valid=reply;reply={...valid,...wrong};
    await assert.rejects(readAttemptTool(target,'output',8192,signal),/tool_content_mismatch/);
    reply=valid;
  }
});

test('attempt detail keeps one Reader tab, distinguishes history locations and verifies the requested attempt receipt', async t => {
  const [{ readProjectAttempt }, { readerTargetKey }, { locationKey }] = await loadGuiModules(t, [
    api, '/src/components/local-agent/readerState.ts', '/src/achbit-gui/layout/navigationHistory.ts',
  ]);
  const A1 = { projectId: 'atlas', taskId: 'triage', attemptId: 'a1' };
  const A2 = { ...A1, attemptId: 'a2' };
  const location = a => ({ sessionId: 'main', reader: { visible: true, expanded: false, target: { kind: 'agent', parentSessionId: 'main',
    project: { projectId: a.projectId, attempt: { taskId: a.taskId, attemptId: a.attemptId } } } } });
  assert.equal(readerTargetKey(location(A1).reader.target), readerTargetKey(location(A2).reader.target));
  assert.notEqual(locationKey(location(A1)), locationKey(location(A2)));
  let attempt = { id: 'a1', status: 'failed', result: 'attachment_unavailable' };
  installGuiFetch(t, (_, init) => {
    assert.deepEqual(JSON.parse(init.body), { action: 'attempt.read', ...A1 });
    return ok({ task: { id: 'triage', status: 'succeeded' }, attempt });
  });
  const signal = new AbortController().signal;
  assert.equal((await readProjectAttempt(A1, signal)).attempt.result, 'attachment_unavailable');
  attempt = { id: 'a2', status: 'succeeded' };
  await assert.rejects(readProjectAttempt(A1, signal), /attempt_mismatch/);
});

test('earlier journal page uses an immediate bounded read and keeps events before the selected boundary', async t => {
  const [{ readEarlierEvents }] = await loadGuiModules(t, [api]);
  installGuiFetch(t, (_, init) => {
    const request = JSON.parse(init.body);
    assert.equal(request.waitMs, 0); assert.equal(request.afterSequence, 43);
    return ok({ throughSequence: 299, events: Array.from({ length: 256 }, (_, index) => ({ sequence: 44 + index })) });
  });
  const rows = await readEarlierEvents('atlas', 300, new AbortController().signal);
  assert.equal(rows.length, 256); assert.equal(rows.at(0).sequence, 44); assert.equal(rows.at(-1).sequence, 299);
});

test('member history reads only its main session and member, checks receipts and scopes manual assignments', async t => {
  const [{ readMemberHistory, readProjectAttempt, collaboration }, { locationKey }] = await loadGuiModules(t, [
    api, '/src/achbit-gui/layout/navigationHistory.ts',
  ]);
  const target = {projectId:'atlas', scopeSessionId:'session:main', memberId:'reviewer'};
  const task = {id:'inspect', memberId:'reviewer', attempts:[]};
  const history = {projectId:'atlas', sessionId:'session:main', member:{id:'reviewer'}, tasks:[task], throughSequence:6};
  let response = history;
  const sent = [];
  installGuiFetch(t, (_, init) => { sent.push(JSON.parse(init.body)); return ok(response); });
  const signal = new AbortController().signal;
  assert.deepEqual(await readMemberHistory(target, signal), history);
  assert.deepEqual(sent.pop(), { action:'member.history', ...target });
  for (const mismatch of [{projectId:'other'}, {sessionId:'another'}, {member:{id:'other'}}, {tasks:[{...task,memberId:'other'}]}]) {
    response = {...history, ...mismatch};
    await assert.rejects(readMemberHistory(target,signal), /member_history_mismatch/);
  }
  response = {task,attempt:{id:'run-1'}};
  const identity = {...target,taskId:task.id,attemptId:'run-1'};
  await readProjectAttempt(identity,signal);
  assert.deepEqual(sent.pop(), {action:'attempt.read',...identity});
  response = {...response, task:{...task,memberId:'other'}};
  await assert.rejects(readProjectAttempt(identity,signal), /attempt_mismatch/);
  await collaboration.dispatch('atlas','reviewer','Inspect evidence',[],'command-1','session:main');
  assert.deepEqual(sent.pop(),{ action:'task.create',...target,title:'Inspect evidence',dependsOn:[],requestId:'command-1' });
  const place = memberId => ({sessionId:'session:main',reader:{visible:true,expanded:false,target:{kind:'agent',
    parentSessionId:'session:main',project:{projectId:'atlas',memberId}}}});
  assert.notEqual(locationKey(place('reviewer')),locationKey(place('tester')));
});

test('member header displays frozen active model and distinguishes archived membership from disabled', async t => {
  const [{MemberHistoryHeading}] = await loadGuiModules(t, ['/src/components/collaboration/MemberHistoryPage.tsx']);
  const view = (member,tasks) => renderToStaticMarkup(createElement(MemberHistoryHeading,{language:'en-US',data:{member,tasks}}));
  const member = {id:'analyst',name:'Analyst',enabled:true,model:'next-model'};
  assert.match(view(member,[]),/next-model/);
  const current = view(member,[{attempts:[{status:'running',registration:{model:'effective-model'}}]}]);
  assert.match(current,/effective-model/);
  assert.doesNotMatch(current,/next-model/);
  const archived = view({id:'analyst',name:'Analyst',historical:true,registrationDefaults:{model:'past-model'}},[]);
  assert.match(archived,/Historical member/);
  assert.match(archived,/past-model/);
  assert.doesNotMatch(archived,/Disabled/);
});

test('scoped attempt cursor waits for that attempt, ignores timeouts, and older pages retain request identity', async t => {
  const [{projectAttemptReader,readProjectAttempt}] = await loadGuiModules(t,[api]);
  const target={projectId:'atlas',scopeSessionId:'session:main',memberId:'pi',taskId:'task',attemptId:'a'};
  const task={id:'task',memberId:'pi'}, attempt={id:'a',status:'running'}, controller=new AbortController();
  const requests=[], seen=[];
  installGuiFetch(t,(_,init)=>{
    const command=JSON.parse(init.body); requests.push(command);
    if(command.beforeActivitySequence) return ok({task,attempt,activity:[{sequence:3}],nextBeforeActivitySequence:null});
    const cursor=requests.length<3 ? 'at-10' : 'at-11';
    return ok({task,attempt,activityCursor:cursor});
  });
  await projectAttemptReader(target,controller.signal,reply=>{
    seen.push(reply.activityCursor);
    if(reply.activityCursor==='at-11')controller.abort();
  },assert.fail)();
  assert.deepEqual(seen,['at-10','at-11']);
  assert.deepEqual(requests,[{action:'attempt.read',...target},...Array(2).fill({action:'attempt.read',...target,afterActivityCursor:'at-10',waitMs:25000})]);
  await readProjectAttempt(target,new AbortController().signal,undefined,9);
  assert.deepEqual(requests.at(-1),{action:'attempt.read',...target,beforeActivitySequence:9});
});

test('a settled attempt releases its wait and refreshes later review decisions with an immediate read', async t => {
  const [{projectAttemptReader}] = await loadGuiModules(t,[api]);
  const identity = {projectId:'atlas',scopeSessionId:'session:main',memberId:'pi',taskId:'task',attemptId:'a'};
  const task = {id:'task',memberId:'pi'};
  const requests = [], seen = [];
  let decision = 'pending';
  installGuiFetch(t,(_,init) => {
    const command = JSON.parse(init.body);
    requests.push(command);
    assert.ok(requests.length <= 3, 'a terminal receipt must release the wait');
    const status = requests.length === 1 ? 'running' : 'succeeded';
    return ok({task, attempt:{id:'a',status,review:{status:decision}}, activityCursor:status + decision});
  });
  const refresh = projectAttemptReader(identity,new AbortController().signal,
    reply => seen.push([reply.attempt.status,reply.attempt.review.status]),assert.fail);
  await refresh();
  assert.equal(requests.length, 2);
  assert.equal(requests[1].waitMs, 25000);
  decision = 'accepted';
  await refresh();
  assert.deepEqual(requests[2], {action:'attempt.read',...identity});
  assert.deepEqual(seen,[['running','pending'],['succeeded','pending'],['succeeded','accepted']]);
});

test('conversation bus summaries name the route and transition, without copying raw tool output into the log', async t => {
  const [{EventRow}, {projectText}]=await loadGuiModules(t,['/src/components/collaboration/ProjectBus.tsx',views]);
  const row = event => renderToStaticMarkup(createElement(EventRow,{event:{sequence:12,createdAt:'2026-12-03T10:00:00Z',
    payload:{stdout:'private output sentinel'},...event},members:[{id:'lead',name:'Lead'},{id:'pi',name:'Pi'}],inspect:()=>{},
    name:id=>({'lead':'Lead','pi':'Pi'}[id]??id),tr:projectText('en-US'),open:()=>{}}));
  const message=row({type:'message.sent',messageType:'evidence.request',senderId:'lead',recipientIds:['pi']});
  assert.match(message,/#12/);
  assert.match(message,/Lead → Pi/);
  assert.match(message,/evidence.request/);
  assert.match(message,/data-tone="question"/);
  const delivery=row({type:'message.sent',messageType:'task.result',payload:{replyTo:'task-1'},senderId:'pi',recipientIds:['lead']});
  assert.match(delivery,/data-tone="delivery"/);
  assert.match(delivery,/Result delivery/);
  assert.match(message,/View history for Lead/);
  assert.match(message,/View history for Pi/);
  const state=row({type:'attempt.running',memberId:'pi',fromStatus:'queued',toStatus:'running'});
  assert.match(state,/Pi · Queued → Running/);
  assert.doesNotMatch(message+state,/private output sentinel/);
});

test('bus execution links locate the recorded retry and resolve legacy dispatch to the first attempt',async t=>{
  const [{EventRow},{projectText}]=await loadGuiModules(t,['/src/components/collaboration/ProjectBus.tsx',views]);
  const task={id:'T',memberId:'pi',title:'Review',attempts:[{id:'first'},{id:'retry'}]};
  const read=event=>{
    let target;
    const node=EventRow({event:{sequence:1,taskId:'T',createdAt:'2026-12-03T10:00:00Z',payload:{},...event},
      members:[],task,inspect:id=>{target={memberId:id};},tr:projectText('en-US'),name:id=>id,open:value=>{target=value;}});
    const button=findReactElement(node,el=>typeof el.props.onClick==='function');
    assert.ok(button);
    button.props.onClick();
    return target;
  };
  assert.deepEqual(read({type:'attempt.running',attemptId:'retry'}),{taskId:'T',attemptId:'retry'});
  assert.deepEqual(read({type:'task.created'}),{taskId:'T',attemptId:'first'});
  assert.deepEqual(read({type:'message.sent'}),{memberId:'pi'});
});

test('bus filters intersect route participants or status subject with all words across title and text',async t=>{
  const [{filterProjectEvents}]=await loadGuiModules(t,['/src/components/collaboration/ProjectBus.tsx']);
  const base={type:'message.sent',senderId:'lead',recipientIds:['pi','harness'],taskId:'check',payload:{text:'Official License Document'}};
  const events=[{...base,sequence:1},{...base,sequence:2,recipientIds:['codex'],payload:{text:'another reply'}},
    {sequence:3,type:'attempt.running',memberId:'pi',toStatus:'running',taskId:'check',payload:{}}];
  const tasks=[{id:'check',title:'Kernel evidence'}];
  const query=(category,agents,words)=>filterProjectEvents(events,tasks,category,{agents,words}).map(e=>e.sequence);
  assert.deepEqual(query('all',[],''),[3,2,1]);
  assert.deepEqual(query('communication',['harness'],'KERnel LICENSE'),[1]);
  assert.deepEqual(query('status',['pi','codex'],'evidence'),[3]);
  assert.deepEqual(query('all',['lead'],'Kernel another'),[2]);
  assert.deepEqual(query('communication',['codex'],'License'),[]);
});

test('template application, adoption of runner defaults and review carry the exact selected revisions and identities', async t => {
  const [{ collaboration }] = await loadGuiModules(t, [api]);
  const sent = [];
  installGuiFetch(t, (_, init) => { sent.push(JSON.parse(init.body)); return ok({}); });
  await collaboration.applyTemplate('atlas','triage-template',3,'apply-1','manager');
  const entity = { id: 'triage', revision: 7, model: 'project-override' };
  await collaboration.saveMember('atlas', entity);
  await collaboration.saveMember('atlas', entity, true);
  await collaboration.review({ projectId: 'atlas', taskId: 'T-42', attemptId: 'A2' }, 'review-of-A2', 'revise', 'Need the original attachment', 'review-request-1');
  assert.deepEqual(sent, [
    { action: 'template.apply', projectId: 'atlas', templateId: 'triage-template', templateRevision: 3, requestId: 'apply-1', managerId: 'manager' },
    { action: 'member.save', projectId: 'atlas', entity, expectedRevision: 7, adoptRegistration: false },
    { action: 'member.save', projectId: 'atlas', entity, expectedRevision: 7, adoptRegistration: true },
    { action: 'task.review', projectId: 'atlas', taskId: 'T-42', attemptId: 'A2', decisionId: 'review-of-A2', decision: 'revise', note: 'Need the original attachment', requestId: 'review-request-1' },
  ]);
});

test('attention lists follow an explicit dependency or pending review on the current attempt', async t => {
  const [{ projectAttention }] = await loadGuiModules(t, [views]);
  const tasks = [
    { id: 't1', attempts: [{ id: 'a1', status: 'failed' }, { id: 'a2', status: 'succeeded', review: { status: 'pending' } }] },
    { id: 't2', attempts: [{ id: 'a3', status: 'succeeded', review: { status: 'revisionRequested' } }, { id: 'a4', status: 'running' }] },
    { id: 't3', attempts: [{ id: 'a5', status: 'waiting', replyTo: 'q3' }] },
  ];
  const w = { memberId: 'a', requestId: 'dep', replyTo: 'q2', runId: 'r' };
  const snapshot = { tasks, waiting: [w], events: [{ type: 'message.acknowledged', memberId: 'b' }] };
  const attention = projectAttention(snapshot);
  assert.deepEqual(attention.reviews.map(row => row.attempt.id), ['a2']);
  assert.deepEqual(attention.waiting.map(row => row.attempt.id), ['a5']);
  assert.deepEqual(attention.memberWaits, [w]);
});

test('member activity uses an active Session even without a project task and preserves the actual waiting reason', async t => {
  const [{ memberActivity }] = await loadGuiModules(t, [views]);
  for (const status of ['running', 'waiting', 'releasing', 'releaseFailed', 'indeterminate']) {
    const run = { runId: 'r1', status, waitingReason: status === 'waiting' ? 'approval' : undefined };
    assert.deepEqual(memberActivity(true, false, run, []), { kind: 'session', run });
    assert.deepEqual(memberActivity(true, true, run, []), { kind: 'project', status: 'waiting' });
    assert.deepEqual(memberActivity(false, true, run, []), { kind: 'project', status: 'disabled' });
  }
  assert.equal(memberActivity(true, false, { status: 'completed' }, []).status, 'idle');
  assert.equal(memberActivity(true, false, null, [{status: 'queued'}, {status: 'running'}]).status, 'running');
});

test('failure triage follows the recorded owner and linked task, keeping unresolved active triage across an original retry', async t => {
  const [{ projectAttention, supervisionStage }] = await loadGuiModules(t, [views]);
  const failed = (id, supervision) => ({id, status: 'failed', supervision});
  const source = (id, extra={}) => ({status: 'assigned', taskId: 'original', attemptId: id, reason: 'runtime error', ...extra});
  const tasks = [
    {id:'original', attempts:[failed('old', source('old', {ownerId:'supervisor', triageTaskId:'triage'})), {id:'new', status:'running'}]},
    {id:'triage', status:'running', attempts:[{id:'check',status:'running'}]},
    {id:'no-owner', attempts:[{id:'no-owner1', status:'waiting', supervision:{...source('no-owner1'),status:'human',reason:'planner_role_changed'}}]},
    {id:'notified', attempts:[failed('notify1',source('notify1',{ownerId:'lead',messageId:'m',deliveryId:'d'}))]},
    {id:'legacy', attempts:[failed('without-supervision')]},
    {id:'parked', attempts:[{id:'interrupted',status:'cancelled'},{id:'resumed',status:'waiting'}]},
  ];
  const snapshot = {tasks, waiting:[]};
  assert.deepEqual(projectAttention(snapshot).incidents.map(({attempt,stage}) => [attempt.id,stage]), [['old','running'],['no-owner1','human'],['notify1','notified']]);
  tasks[1].status='succeeded';
  assert.deepEqual(projectAttention(snapshot).incidents.map(row => row.attempt.id), ['no-owner1','notify1']);
  assert.equal(supervisionStage(tasks[0].attempts[0].supervision, tasks[1]), 'succeeded');
  assert.equal(supervisionStage({...tasks[3].attempts[0].supervision, inspectedBy:'lead'}), 'inspected');
});

test('rail summaries preserve ordinary titles and resolve waiting peers from the exact message or delegated work', async t => {
  const [{ taskHeading, waitReference }] = await loadGuiModules(t, [views]);
  const task = { id: 'task', memberId: 'reviewer', title: '【调研】主题：核对协议与 SDK。 请附证据。', attempts: [{ id: 'attempt' }] };
  const snapshot = { tasks: [task] };
  assert.equal(taskHeading(task.title), '核对协议与 SDK');
  assert.equal(taskHeading('Subject: Runtime tests. Include an error log.'), 'Runtime tests');
  assert.equal(taskHeading('核对证据。附原始记录。'), '核对证据');
  assert.equal(taskHeading('普通标题'), '普通标题');
  const events = [{ type: 'message.sent', payload: { messageId: 'question', to: ['researcher'], text: 'Review the evidence' } },
    { type: 'message.sent', payload: { messageId: 'answer', replyTo: 'question', to: ['manager'], text: 'Reviewed' } }];
  for (const id of ['task', 'attempt']) assert.deepEqual(waitReference(snapshot, events, id), { title: '核对协议与 SDK', recipients: ['reviewer'] });
  assert.deepEqual(waitReference(snapshot, events, 'question'), { title: 'Review the evidence', recipients: ['researcher'] });
  assert.equal(waitReference(snapshot, events, 'outside-the-loaded-journal'), undefined);
});

test('member Shell history retains its command through settlement and opens scoped details on demand', async t => {
  const [{ AttemptActivity }] = await loadGuiModules(t, ['/src/components/collaboration/AttemptActivity.tsx']);
  const target = {projectId:'p',scopeSessionId:'parent',memberId:'m',taskId:'t',attemptId:'a'};
  const first = {itemId:'i',sequence:1,kind:'tool',state:'running',createdAt:'2026-12-03T09:00:00Z',
    label:'commandExecution', commandPreview:'git status --short'};
  const view = state => renderToStaticMarkup(createElement(AttemptActivity, {
    events:[first,{itemId:'i',sequence:2,kind:'tool',state,createdAt:'2026-12-03T09:01:00Z',text:'Recorded tool details.'}],
    status:'succeeded',target,language:'en-US'}));
  assert.match(view('failed'), /class="project-recorded-tool" data-tool-item="i"/);
  assert.match(view('failed'), /project-activity-line--shell/);
  assert.match(view('failed'), /<strong>git status --short<\/strong>/);
  assert.match(view('failed'), />Unfinished</);
  assert.doesNotMatch(view('failed'), /Recorded tool details|data-tool-part|data-status="failed"/);
  assert.doesNotMatch(view('completed'), /Unfinished|data-shell-status|data-tool-part/);
});

test('registering starts with six local setup choices and never saves by selecting a preset', async t => {
  const [{ RegistrationPicker }, { Button }] = await loadGuiModules(t, [
    '/src/components/collaboration/RegistrationPicker.tsx', '/src/ui-components/index.ts',
  ]);
  const drafts = [];
  let cancelled = false;
  const writes = [];
  installGuiFetch(t, (url, options) => { writes.push([url.pathname, options.method]); return ok({}); });
  const picker = RegistrationPicker({ language: 'zh-CN', onChoose: value => drafts.push(value), onCancel() { cancelled = true; } });
  const html = renderToStaticMarkup(picker);
  const resting = html.replace(/<span[^>]*role="tooltip"[^>]*>[\s\S]*?<\/span>/g, '');
  assert.doesNotMatch(resting, /<h3|Codex app-server|Pi RPC|ACP|单次文本|帮我配置/);
  assert.match(resting, /aria-label="配置帮助"/);
  assert.match(html, /帮我配置 Codex CLI/);
  const cases = [['Codex CLI', 'codex'], ['DeepSeek Harness', 'dsh'], ['Pi CLI', 'pi'],
    ['Claude Code', 'custom'], ['Antigravity', 'custom'], ['Hermes', 'custom'], ['自定义执行器', 'custom']];
  for (const [name, kind] of cases) {
    const row = findReactElement(picker, node => node.props.name === name && typeof node.props.onChoose === 'function');
    let tree;
    function RowProbe() { tree = row.type(row.props); return tree; }
    renderToStaticMarkup(createElement(RowProbe));
    const button = findReactElement(tree, node => node.type === Button && node.props['aria-label'] === name);
    const tooltip = findReactElement(tree, node => node.props.role === 'tooltip');
    assert.equal(button.props['aria-describedby'], tooltip.props.id);
    assert.equal(tooltip.props.popover, 'manual');
    assert.equal(typeof button.props.onFocus, 'function');
    assert.equal(typeof button.props.onMouseEnter, 'function');
    if (name !== '自定义执行器') assert.match(tooltip.props.children, kind === 'custom' ? /单次文本/ : /Codex app-server|ACP|Pi RPC/);
    button.props.onClick();
    const draft = drafts.at(-1);
    assert.equal(draft.kind, kind);
    assert.equal(draft.name, name === '自定义执行器' ? '' : name);
    assert.equal(draft.accountProfile, kind === 'codex' ? 'official' : undefined);
    assert.equal(draft.revision, 0);
    assert.equal(draft.enabled, false);
    assert.equal(draft.networkAccess, false);
    assert.equal(draft.executable, '');
  }
  assert.equal(new Set(drafts.map(row => row.id)).size, cases.length);
  findReactElement(picker, node => node.type === Button && node.props.children === '取消').props.onClick();
  assert.equal(cancelled, true);
  assert.deepEqual(writes, []);
});

// TCR: external-agent-setup-20261204/Registration-GUI-TCR.md.
test('setup messages distinguish a supplied destination from an invitation to choose one on the target Host', async t => {
  const [{ registrationMessage, absoluteHostPath }] = await loadGuiModules(t, ['/src/components/collaboration/RegistrationSetup.tsx']);
  for (const path of ['/opt/my agent', 'C:\\Agents\\helper.exe', 'C:/工具', '\\\\server\\share\\tool'])
    assert.equal(absoluteHostPath(path), true, path);
  for (const path of ['', ' ', '~/.local/bin', 'dsh', 'C:tool.exe', '\\relative-to-drive'])
    assert.equal(absoluteHostPath(path), false, path);
  const source = registrationMessage('zh-CN', 'DeepSeek Harness', 'source', '/work/src/dsh', '');
  assert.match(source, /DeepSeek Harness/);
  assert.match(source, /本地源码仓库「\/work\/src\/dsh」/);
  assert.match(source, /建议一个安装目录，并在写入前向我确认/);
  const official = registrationMessage('en-US', 'Custom runner', 'official', '/not-selected', 'D:\\My Tools');
  assert.match(official, /Custom runner/);
  assert.match(official, /official source/);
  assert.ok(official.includes('D:\\My Tools'));
  assert.doesNotMatch(official, /not-selected|ask me to confirm/);
});

test('an edited setup request and its retry target one independent catalog conversation', async t => {
  const [{ agentSetupConversations }] = await loadGuiModules(t, ['/src/components/collaboration/agentSetupConversation.ts']);
  const service = new SessionService(new InMemoryCommandJournal(), { async create() {
    return { composition: { kernel: emptyKernel(), runPreparation: fakeRunPreparation().port,
      provider: { async *stream() { assert.fail('the HTTP retry fixture does not run a provider'); } }, async dispose() {} } };
  } });
  t.after(() => service.dispose(true));
  const id = 'session:agent-setup:test-draft';
  const projection = await service.createSession({ sessionId: id, displayTitle: 'New', workspaceBindings: [] });
  const requests = [];
  const opened = [];
  let attempts = 0;
  installGuiFetch(t, async (url, init) => {
    const body = JSON.parse(init.body);
    if (url.pathname.endsWith('/sessions')) {
      assert.deepEqual(body, { sessionId: id });
      if (attempts++) return Response.json({ ok: false, error: 'conversation_session_exists' });
      return ok(projection);
    }
    if (init.method === 'PATCH') {
      assert.deepEqual(body, { title: '配置 Codex CLI' });
      assert.equal(decodeURIComponent(url.pathname), '/api/conversation/sessions/' + id);
      return ok({ projects: [], sessions: [] });
    }
    assert.equal(decodeURIComponent(url.pathname), '/api/conversation/sessions/' + id + '/commands');
    requests.push(body);
    if (requests.length === 1) throw new Error('lost acknowledgement');
    return ok({ schemaVersion: 'achbit.command-reply.v3', commandId: body.commandId, sessionId: id, status: 'replayed', revision: 3 });
  });
  const catalog = [{ id, title: 'My renamed setup chat' }, { id: 'session:ordinary', title: '配置 Codex CLI' }];
  const actions = agentSetupConversations(catalog, 'zh-CN', async id => { opened.push(id); return true; });
  const draft = { requestId: 'test-draft', agentName: 'Codex CLI', message: '我的编辑\n保留这一行  ' };
  assert.deepEqual(actions.recent, [{ sessionId: id, title: 'My renamed setup chat' }]);
  await assert.rejects(actions.start(draft), /lost acknowledgement/);
  assert.deepEqual(opened, []);
  await actions.start(draft);
  assert.deepEqual(requests[0], requests[1]);
  assert.equal(requests[1].text, draft.message);
  assert.deepEqual(opened, [id]);
});
