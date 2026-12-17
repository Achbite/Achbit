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

for (const projectId of ['project:team-setup',null]) test(`${projectId ? 'project' : 'independent'} drafts reveal team setup before a message and resume a single scoped session after a lost receipt`, async t => {
  const [{ useLocalAgentStore: store }, { useCollaborationMode }, { default: TaskPanel }, { ConversationDisplayProvider }, {CollaborationControl}] =
    await loadGuiModules(t, ['/src/state/localAgentStore.ts', views, '/src/achbit-gui/layout/AchbitTaskPanel.tsx',
      '/src/components/local-agent/ConversationDisplayProvider.tsx','/src/components/collaboration/CollaborationControl.tsx']);
  const service = new SessionService(new InMemoryCommandJournal(), { async create() {
    return { composition: { kernel: emptyKernel(), runPreparation: fakeRunPreparation().port,
      provider: { async *stream(request) { yield { type: 'completed', requestId: request.requestId }; } }, async dispose() {} } };
  } });
  t.after(() => service.dispose(true));
  const projects = projectId ? [{ id: projectId, title: 'Atlas', workspaceBindings: [], createdAt: 'now', updatedAt: 'now' }] : [];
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
      const rail = TaskPanel({ active: true, language: 'en-US', collaborationProjectId, projection: store.getState().projection });
      return rail;
    }
    return renderToStaticMarkup(createElement(ConversationDisplayProvider, null, createElement(Rail)));
  }
  Object.assign(store.getInitialState(), store.getState());
  const mode=renderToStaticMarkup(createElement(CollaborationControl,{language:'en-US',disabled:false}));
  assert.match(mode,/value="planner"/);
  assert.equal(store.getState().sessionId,null);assert.deepEqual(creates,[]);
  await store.getState().setCollaborationRole('planner');
  assert.match(renderRail(), /project-rail-expanded/);
  assert.doesNotMatch(renderRail(), /id="project-work-open"|data-project-manage|data-project-overview-back/);
  assert.match(renderRail(), /project-session-members/);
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
  assert.equal(creates[0].projectId, projectId ?? undefined);
  if (!projectId) assert.equal(creates[0].sessionId, store.getState().independentDraftSessionId);
  assert.equal(creates[0].profileId, 'profile:test');
  assert.deepEqual(commands.map(cmd => cmd.type), ['session.collaboration.set']);
  assert.equal(store.getState().projection.collaborationRole, 'planner');
  assert.equal(store.getState().projection.run, null);
  assert.match(renderRail(), /project-rail-expanded/);
  assert.match(renderRail(), /project-rail-heading/);
  assert.doesNotMatch(renderRail(), /id="project-work-open"|data-project-manage/);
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
    deliveryItemId:'delivery-message', events:[
      {...fact,sequence:1,itemId:'read',label:'read_evidence',text:'Public request for one source.'},
      {...fact,sequence:2,itemId:'read',state:'completed',text:'Public result from the source.'},
      {...fact,sequence:3,kind:'message',itemId:'delivery-message',text:'Already shown as the delivery.'},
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
  assert.deepEqual(sent.pop(), { action:'member.history', ...target, limit:20 });
  for (const mismatch of [{projectId:'other'}, {sessionId:'another'}, {member:{id:'other'}}, {tasks:[{...task,memberId:'other'}]}]) {
    response = {...history, ...mismatch};
    await assert.rejects(readMemberHistory(target,signal), /member_history_mismatch/);
  }
  const before = {createdSequence:5,taskId:'inspect'};
  response = history;
  assert.deepEqual(await readMemberHistory(target,signal,{before}), history);
  assert.deepEqual(sent.pop(), {action:'member.history',...target,before,limit:20});
  response = {...history,tasks:[],revision:'r1',unchanged:true};
  assert.deepEqual(await readMemberHistory(target,signal,{ifRevision:'r1'}), response);
  assert.deepEqual(sent.pop(), {action:'member.history',...target,ifRevision:'r1',limit:20});
  await assert.rejects(readMemberHistory(target,signal,{ifRevision:'r2'}), /member_history_mismatch/);
  response = {...history,focusedTask:{...task,id:'wrong'}};
  await assert.rejects(readMemberHistory(target,signal,{focusTaskId:task.id}), /member_history_mismatch/);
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
  const official = view(member,[{attempts:[{status:'running',registration:{model:'requested-model'},
    historySource:{kind:'official',driver:'dsh',model:'acknowledged-model'}}]}]);
  assert.match(official,/acknowledged-model/);
  assert.doesNotMatch(official,/requested-model|next-model/);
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

test('the bus keeps its disclosure and filters per session while newer facts only update the collapsed count', async t => {
  const [{ProjectBus},{saveViewState}]=await loadGuiModules(t,['/src/components/collaboration/ProjectBus.tsx','/src/components/local-agent/readerState.ts']);
  const values=new Map(), previous=Object.getOwnPropertyDescriptor(globalThis,'sessionStorage');
  Object.defineProperty(globalThis,'sessionStorage',{configurable:true,value:{getItem:key=>values.get(key) ?? null,setItem:(key,value)=>values.set(key,value)}});
  t.after(()=>{if(previous) Object.defineProperty(globalThis,'sessionStorage',previous);else delete globalThis.sessionStorage;});
  const events=['requested information','unrelated note'].map((summary,index)=>({
    type:'message.sent',category:'communication',sequence:17+index,createdAt:'2026-12-05T10:00:00Z',payload:{},summary,
  }));
  const render=(session,total)=>renderToStaticMarkup(createElement(ProjectBus,{scope:{projectId:'P',scopeSessionId:session},events,total,
    members:[],tasks:[],language:'zh-CN',name:id=>id,inspect(){},open(){},earlier:false,loading:false,loadEarlier(){}}));
  const closed=render('A',18);
  assert.match(closed,/<summary[^>]*[\s\S]*?会话总线/);
  assert.match(closed,/18 条/);
  assert.doesNotMatch(closed,/project-bus-tools|requested information|unrelated note/);
  const filter={agents:[],words:'requested'};
  saveViewState('A:project-bus',{expanded:true,category:'all',filter});
  const restored=render('A',19);
  assert.match(restored,/project-bus-tools/);
  assert.match(restored,/<small class="project-bus-count">19 条<\/small>/);
  assert.match(restored,/已显示 1 条匹配记录，会话共 19 条/);
  assert.match(restored,/requested information/);
  const legacy=render('A',undefined);
  assert.match(legacy,/<small class="project-bus-count">已加载 2 条<\/small>/);
  assert.match(legacy,/已加载的 2 条记录中，有 1 条符合筛选/);
  assert.match(render('B',0),/<small class="project-bus-count">0 条<\/small>/);
  assert.doesNotMatch(restored,/unrelated note/);
  saveViewState('A:project-bus',{expanded:true,category:'all',filter:{agents:[],words:'',objectId:'requested',tag:'unrelated'}});
  assert.match(render('A',19),/已显示 2 条匹配记录，会话共 19 条/);
  assert.doesNotMatch(render('B',32),/project-bus-tools|requested information/);
  saveViewState('A:project-bus',{expanded:false,category:'all',filter});
  assert.match(render('A',20),/20 条/);
  assert.doesNotMatch(render('A',20),/project-bus-tools|requested information/);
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

test('bus detail renders the communication body once and keeps a generated assignment prompt in diagnostics', async t => {
  const [{EventRow},{projectText}]=await loadGuiModules(t,['/src/components/collaboration/ProjectBus.tsx',views]);
  const render=(event,task)=>renderToStaticMarkup(createElement(EventRow,{
    event:{sequence:1,createdAt:'2026-12-05T12:00:00Z',...event}, members:[], task, name:id=>id,
    inspect(){},open(){},tr:projectText('en-US'),language:'en-US',
  }));
  const message=render({type:'message.sent',payload:{text:'Check the **delivery receipt**.',role:'user'}});
  assert.equal(message.split('delivery receipt').length-1,1);
  assert.match(message,/<strong>delivery receipt<\/strong>/);
  assert.doesNotMatch(message,/data-author="human"/);
  const previousFailure=render({type:'attempt.failed',payload:{text:'Recorded failure detail'}});
  assert.match(previousFailure,/Recorded failure detail/);
  assert.doesNotMatch(previousFailure,/role="alert"/);
  const prompt='Review delivered project work. Use projectInspect for each pending attempt.';
  const dispatch=render({type:'task.created',taskId:'T',payload:{text:prompt}},
    {id:'T',memberId:'m',title:prompt,attempts:[],reviewWake:true});
  assert.equal(dispatch.split(prompt).length-1,1);
  assert.match(dispatch,/Check the delivery against the request/);
  assert.ok(dispatch.indexOf(prompt)>dispatch.indexOf('class="project-bus-technical"'));
});

test('automatic dispatch uses typed workflow flags on the first layer and preserves the original task', async t => {
  const [{EventRow},{projectText}]=await loadGuiModules(t,['/src/components/collaboration/ProjectBus.tsx',views]);
  const title='Read your delivered independent opinions';
  const row=(task,type='task.created')=>renderToStaticMarkup(createElement(EventRow,{
    event:{type,sequence:12,createdAt:'2026-12-03T10:00:00Z',summary:title,payload:{}},
    task:{id:'T',title,memberId:'A',attempts:[],...task},members:[],inspect:()=>{},name:id=>id,tr:projectText('zh-CN'),open:()=>{},
  }));
  for(const [task,label] of [[{reviewWake:true},'审查已返回的工作'],[{inboxWake:true},'处理定向来信'],[{opinionFor:{messageId:'M'}},'提交独立复核意见']]) {
    const html=row(task), summary=html.slice(0,html.indexOf('</summary>'));
    assert.ok(summary.includes(label)); assert.ok(!summary.includes(title));
    const technical=html.slice(html.indexOf('class="project-bus-technical"')).split('</details>')[0];
    assert.ok(technical.includes(title));
  }
  assert.ok(row({}).split('</summary>')[0].includes(title));
  assert.ok(row({reviewWake:true},'message.sent').split('</summary>')[0].includes(title));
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

test('bus filters intersect route participants or status subject with any term across title and text',async t=>{
  const [{filterProjectEvents}]=await loadGuiModules(t,['/src/components/collaboration/ProjectBus.tsx']);
  const base={type:'message.sent',senderId:'lead',recipientIds:['pi','harness'],taskId:'check',payload:{text:'Official License Document'}};
  const events=[{...base,sequence:1},{...base,sequence:2,recipientIds:['codex'],payload:{text:'another reply'}},
    {sequence:3,type:'attempt.running',memberId:'pi',toStatus:'running',taskId:'check',payload:{}}];
  const tasks=[{id:'check',title:'Kernel evidence'}];
  const query=(category,agents,words)=>filterProjectEvents(events,tasks,category,{agents,words}).map(e=>e.sequence);
  assert.deepEqual(query('all',[],''),[3,2,1]);
  assert.deepEqual(query('communication',['harness'],'KERnel LICENSE'),[1]);
  assert.deepEqual(query('status',['pi','codex'],'evidence'),[3]);
  assert.deepEqual(query('all',['lead'],'Kernel another'),[2,1]);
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
  assert.doesNotMatch(html,/role="tooltip"|popover=/);
  assert.match(html,/class="settings-field__description"/);
  assert.match(html,/帮我配置 Codex CLI/);
  const cases = [['Codex CLI', 'codex'], ['DeepSeek Harness', 'dsh'], ['Pi CLI', 'pi'],
    ['Claude Code', 'custom'], ['Antigravity', 'custom'], ['Hermes', 'custom'], ['自定义执行器', 'custom']];
  for (const [name, kind] of cases) {
    const row = findReactElement(picker, node => node.props.name === name && typeof node.props.onChoose === 'function');
    let tree;
    function RowProbe() { tree = row.type(row.props); return tree; }
    renderToStaticMarkup(createElement(RowProbe));
    const button = findReactElement(tree, node => node.type === Button && node.props['aria-label'] === name);
    const detail=findReactElement(tree,node=>Boolean(node.props.id) && node.props.id===button.props['aria-describedby']);
    assert.equal(button.props.onMouseEnter,undefined);
    if(name==='Antigravity')assert.match(detail.props.children,/stream-json/);
    else if(name!=='自定义执行器')assert.match(detail.props.children,kind==='custom'?/单次文本/:/Codex app-server|ACP|Pi RPC/);
    button.props.onClick();
    const draft = drafts.at(-1);
    assert.equal(draft.kind, kind);
    assert.equal(draft.name, name === '自定义执行器' ? '' : name);
    if (name === 'Antigravity') assert.equal(draft.transport, 'antigravity-headless');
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


test('plugin adaptation submits only the reviewed draft to its own session, outside agent registration history', async t => {
  const [{ agentSetupConversations }, views] = await loadGuiModules(t, [
    '/src/components/collaboration/agentSetupConversation.ts', '/src/services/interfaceReload.ts',
  ]);
  const sessionId = 'session:plugin-adaptation:test';
  const draft = { requestId: 'test', pluginId: 'example/pkg', message: 'Only inspect this plugin.' };
  const opened = [];
  const requests = [];
  const release = views.registerInterfaceReloadGuard(() => ({label: 'Adaptation', busy: true}));
  t.after(release);
  t.after(views.registerInterfaceReloadGuard(() => ({label: 'Separate draft', busy: false})));
  installGuiFetch(t, async (url, init) => {
    const body = JSON.parse(init.body);
    requests.push(body);
    if (url.pathname.endsWith('/sessions')) return Response.json({ ok: false, error: 'conversation_session_exists' });
    if (init.method === 'PATCH') return ok({ projects: [], sessions: [] });
    assert.equal(decodeURIComponent(url.pathname), '/api/conversation/sessions/' + sessionId + '/commands');
    if (requests.length === 3) throw new Error('Lost response');
    return ok({ schemaVersion: 'achbit.command-reply.v3', commandId: body.commandId, sessionId, status: 'replayed', revision: 3 });
  });
  const actions = agentSetupConversations([{ id: sessionId, title: 'Adapt example/pkg' }], 'en-US', async id => {
    assert.deepEqual(views.interfaceReloadGuards(), [{label: 'Separate draft', busy: false}]);
    opened.push(id);
    return true;
  });
  assert.deepEqual(actions.recent, []);
  await assert.rejects(actions.start(draft, release), /Lost response/);
  assert.deepEqual(opened, []);
  assert.equal(views.interfaceReloadGuards().length, 2);
  await actions.start(draft, release);
  assert.deepEqual(requests[2], requests[5]);
  assert.deepEqual(requests.slice(0, 2), [{ sessionId }, { title: 'Adapt example/pkg' }]);
  assert.equal(requests[2].text, draft.message);
  assert.equal(requests[2].sessionId, sessionId);
  assert.equal(requests[2].commandId, 'command:plugin-adaptation:test');
  assert.deepEqual(opened, [sessionId]);
});

for (const [language, title] of [['en-US', 'source snapshot'], ['zh-CN', '源码快照']]) {
  test(`plugin snapshots bind to the independent session input, retry without duplication, and never enter the command text (${language})`, async t => {
    const [{ agentSetupConversations }] = await loadGuiModules(t, ['/src/components/collaboration/agentSetupConversation.ts']);
    const sessionId = 'session:plugin-adaptation:snapshot-test';
    const snapshot = JSON.stringify({ files: [{ path: 'example.ts', text: 'example contents 代码\n'.repeat(2600) }] });
    const attachment = 'example/demo · ' + title + '\n' + snapshot;
    const draft = { requestId: 'snapshot-test', pluginId: 'example/demo', message: 'Read only', snapshot, snapshotLanguage: language };
    const inputs = [], commands = [], opened = [];
    const reference = { referenceId: 'input:one', workspaceId: 'workspace:input', logicalPath: 'user-input.txt',
      displayName: 'example/demo · ' + title, kind: 'file', mediaType: 'text/plain', byteLength: Buffer.byteLength(attachment), source: 'pastedText' };
    installGuiFetch(t, async (url, init) => {
      const path = decodeURIComponent(url.pathname);
      if (path.endsWith('/sessions')) return Response.json({ ok: false, error: 'conversation_session_exists' });
      if (init.method === 'PATCH') return ok({ projects: [], sessions: [] });
      if (path.includes('/input-resources/')) {
        assert.ok(path.startsWith('/api/conversation/sessions/' + sessionId + '/input-resources/'));
        assert.equal(init.body, attachment);
        inputs.push(path.split('/').at(-1));
        if (inputs.length === 1) throw new Error('Upload interrupted');
        return ok({ text: '', reference });
      }
      assert.equal(path, '/api/conversation/sessions/' + sessionId + '/commands');
      commands.push(JSON.parse(init.body));
      if (commands.length === 1) throw new Error('Lost acknowledgement');
      return ok({ schemaVersion: 'achbit.command-reply.v3', commandId: commands[0].commandId, sessionId, status: 'replayed', revision: 3 });
    });
    const actions = agentSetupConversations([], language, async id => { opened.push(id); return true; });
    const otherLanguage = agentSetupConversations([], language === 'en-US' ? 'zh-CN' : 'en-US', async () => false);
    await assert.rejects(otherLanguage.start(draft), /Upload interrupted/);
    assert.equal(commands.length, 0);
    await assert.rejects(actions.start(draft), /Lost acknowledgement/);
    assert.deepEqual(opened, []);
    await actions.start(draft);
    assert.equal(inputs.length, 3);
    assert.equal(new Set(inputs).size, 1);
    assert.notEqual(inputs[0], commands[0].commandId, 'large editable drafts use commandId for a separate text upload');
    assert.deepEqual(commands[0], commands[1]);
    assert.equal(commands[0].text, draft.message);
    assert.deepEqual(commands[0].filesystemReferences, [reference]);
    assert.ok(!JSON.stringify(commands[0]).includes('example contents'));
    assert.deepEqual(opened, [sessionId]);
  });
}

test('bus filters use scoped identities, message types and tags, and detail reads reject a foreign session', async t=>{
  const [{filterProjectEvents},{collaboration}]=await loadGuiModules(t,['/src/components/collaboration/ProjectBus.tsx',api]);
  const event={sequence:9,scopeSessionId:'s',type:'message.sent',messageType:'question',category:'communication',
    messageId:'m1',recipientIds:['A'],replyTo:'older',tags:['page'],payload:{},createdAt:'2026-12-05T00:00:00Z'};
  const rows=[event,{...event,sequence:10,messageType:'delivery',tags:['other']}];
  const match=words=>filterProjectEvents(rows,[],'all',{agents:[],words}).map(row=>row.sequence);
  assert.deepEqual(match('QUEst missing'),[9]);
  assert.deepEqual(match('page delivery page'),[10,9]);
  assert.deepEqual(match('ldEr'),[10,9]);
  assert.deepEqual(match('unmatched'),[]);
  const write={...event,type:'file.write.finished',tags:['file.write'],payload:{approvalId:'file-AbCd1234'}};
  assert.deepEqual(filterProjectEvents([write],[],'all',{agents:[],words:'WRITE ABCd1234 write'}),[write]);
  installGuiFetch(t,(_,init)=>{
    const command=JSON.parse(init.body);
    if (command.action==='bus.detail') {
      assert.deepEqual(command,{action:'bus.detail',projectId:'P',scopeSessionId:'s',messageId:'m1'});
      return ok({event:{...event,scopeSessionId:'other'},deliveries:[],payload:{}});
    }
    assert.deepEqual(command.terms,['write','review']);
    assert.equal(command.scopeSessionId,'s');
    return ok({throughSequence:9,hasEarlierEvents:false,termsApplied:true,events:[event]});
  });
  const remotePage=await collaboration.busPage('P','s',{terms:['write','review']},new AbortController().signal);
  assert.equal(remotePage.termsApplied,true);

  await assert.rejects(collaboration.busDetail('P','s',{messageId:'m1'},new AbortController().signal),/scope|detail_mismatch/);
});

test('equal messages in separate official items stay visible, and a completed item replaces its own preview', async t=>{
  const [{AttemptActivity}]=await loadGuiModules(t,['/src/components/collaboration/AttemptActivity.tsx']);
  const fact={state:'completed',kind:'message',role:'assistant',createdAt:'2026-12-05T00:00:00Z'};
  const html=renderToStaticMarkup(createElement(AttemptActivity,{language:'en-US',status:'succeeded',deliveryItemId:'C',events:[
    {...fact,sequence:1,itemId:'A',text:'preview'},...['A','B','C'].map((itemId,i)=>({...fact,sequence:i+2,itemId,text:'same body'}))]}));
  assert.equal((html.match(/same body/g)??[]).length,2);
  assert.doesNotMatch(html,/preview/);
});

test('only an original message ID opens communication; native decisions belong to the current session and run', async t=>{
  const [{originalMessageId},{nativeDecisionItem}]=await loadGuiModules(t,[
    '/src/components/collaboration/ProjectBus.tsx','/src/components/collaboration/NativeMemberDecision.tsx',
  ]);
  assert.equal(originalMessageId({type:'message.sent',messageType:'task.result',payload:{},replyTo:'T1'}),undefined);
  assert.equal(originalMessageId({type:'message.acknowledged',messageId:'M1',payload:{}}),'M1');
  assert.equal(originalMessageId({type:'message.sent',messageType:'answer',replyTo:'M0',payload:{replyMessageId:'M1'}}),'M1');
  const run={runId:'R',status:'waiting',waitingReason:'plan'};
  const source={sessionId:'A',run,pendingPlan:{runId:'R',planId:'P',revision:3},effectivePermissions:{},interactions:[]};
  assert.equal(nativeDecisionItem('A','R',source).plan.revision,3);
  assert.equal(nativeDecisionItem('A','other',source),undefined);
  assert.equal(nativeDecisionItem('B','R',source),undefined);
  assert.equal(nativeDecisionItem('A','R',{...source,pendingPlan:null}),undefined);
  assert.equal(nativeDecisionItem('A','R',{...source,pendingPlan:{...source.pendingPlan,review:{status:'reviewing'}},
    effectivePermissions:{'agent.permissions.workspaceMutation':'review'}}),undefined);
  const question={...source,run:{...run,waitingReason:'userInput'},interactions:[{interactionId:'Q',runId:'R',status:'pending'}]};
  assert.equal(nativeDecisionItem('A','R',question).interaction.interactionId,'Q');
  assert.equal(nativeDecisionItem('A','R',{...question,interactions:[]}),undefined);
});

test('moved and independent chats keep their team scope on management commands', async t=>{
  const [{collaborationRoute},{collaboration}]=await loadGuiModules(t,[views, api]);
  assert.equal(collaborationRoute('S1',{projectId:'p2'},'p1'),'p2');
  assert.equal(collaborationRoute('S1',{},'p1'),'S1');
  assert.equal(collaborationRoute('S1',undefined,'p1'),'p1');
  assert.equal(collaborationRoute('S1',undefined,'p1',[{id:'p1'}]),'p1');
  assert.equal(collaborationRoute('S1',undefined,'deleted',[]),'S1');
  const sent=[]; installGuiFetch(t, (_,init)=>{sent.push(JSON.parse(init.body));return ok({});});
  const target={projectId:'S1',scopeSessionId:'S1',memberId:'A',taskId:'T',attemptId:'A2'};
  await collaboration.changeTask('retry','S1','T','retry-1','S1','A2');
  await collaboration.changeTask('cancel','S1','T','cancel-1','S1','A2');
  await collaboration.review(target,'decision','accept','checked','review-1');
  await collaboration.issuePairing(target);
  assert.equal(sent.at(-1).memberId, target.memberId);
  await collaboration.revokePairing('S1','pair','S1');
  await collaboration.decideEvidence('S1','ev','allow','S1');
  await collaboration.previewRule('S1','rule','S1');
  assert.deepEqual(sent.map(c=>c.action),['task.retry','task.cancel','task.review','pairing.issue','pairing.revoke','evidence.decide','rule.preview']);
  assert.ok(sent.every(c=>c.projectId==='S1' && c.scopeSessionId==='S1'));
  assert.ok(sent.slice(0,4).every(c=>c.taskId==='T' && c.attemptId==='A2'));
});

test('session move preview reads only its original scope and offers every project in a scrollable selector',async t=>{
  const [{sessionMoveImpact,SessionProjectChoices,deletionScope}]=await loadGuiModules(t,['/src/achbit-gui/layout/SessionMoveDialog.tsx']);
  const view={projectId:'p1',scopeSessionId:'S1',members:[],tasks:[],events:[]};
  assert.deepEqual(sessionMoveImpact(view,'p1','S1'),{linked:false,members:0,tasks:0});
  const linked={...view,members:[{sessionId:'S1'},{sessionId:'A'}],retiredMembers:[{historicalSessionId:'B'}],tasks:[{id:'T'}]};
  assert.deepEqual(sessionMoveImpact(linked,'p1','S1'),{linked:true,members:2,tasks:1});
  const deletion=deletionScope({...linked,tasks:[{id:'T',memberId:'A',title:'check',attempts:[
    {id:'A1',status:'succeeded'},{id:'A2',status:'waiting'},{id:'A3',status:'queued'}]}]},'S1');
  assert.equal(deletion.members.length,2);
  assert.deepEqual(deletion.attempts.map(row=>row.attempt.id),['A2','A3']);
  assert.throws(()=>sessionMoveImpact(linked,'p2','S1'),/scope|session_view/);
  const projects=Array.from({length:9},(_,i)=>({id:'p'+(i+1),title:'Project '+(i+1)}));
  let target;
  const tree=SessionProjectChoices({projects,source:'p1',value:'p1',change:value=>{target=value;},language:'en-US',disabled:false});
  const control=findReactElement(tree,node=>node.type==='select');
  const html=renderToStaticMarkup(tree);
  assert.equal(control.props.size,6);
  assert.equal((html.match(/<option\b/g) ?? []).length,10);
  assert.match(html,/value="p9"/);
  const filtered=SessionProjectChoices({projects,source:'p1',value:'p1',change:()=>{},language:'en-US',disabled:false,query:'PROJECT 9'});
  const options=renderToStaticMarkup(filtered);assert.match(options,/value="p9"/);assert.doesNotMatch(options,/value="p8"/);
  control.props.onChange({currentTarget:{value:'p9'}});assert.equal(target,'p9');
  control.props.onChange({currentTarget:{value:''}});assert.equal(target,'');
});

test('only human file requests reach the overview and the member decision stays bound to its attempt',async t=>{
  const [{FileApprovalNotices,MemberFileApproval},{decideFileApproval,readProjectAttempt}]=await loadGuiModules(t,[
    '/src/components/collaboration/MemberFileApproval.tsx',api]);
  const addr={projectId:'P',scopeSessionId:'S1',memberId:'A',taskId:'T1',attemptId:'A1'};
  const row={...addr,approvalId:'approval:1',requestId:'proposal:1',operation:'write',state:'human',target:'/external/order',
    reason:'Generate report',bytes:14,sha256:'sha-new',preview:'private <text>',authority:'user'};
  let opened;
  const notice=FileApprovalNotices({rows:[row,{...row,approvalId:'2'},{...row,approvalId:'3',state:'model'},
    {...row,approvalId:'4',state:'completed'}],name:id=>id,open:target=>{opened=target;},language:'en-US'});
  const overview=renderToStaticMarkup(notice);
  assert.match(overview,/Review file write · A \(2\)/);
  assert.doesNotMatch(overview,/private|\/external\/order|Generate report/);
  findReactElement(notice,node=>typeof node.props.onClick==='function').props.onClick();
  assert.deepEqual(opened,{taskId:'T1',attemptId:'A1',anchor:'file:approval:1'});
  const card=(state)=>renderToStaticMarkup(createElement(MemberFileApproval,{...addr,record:{...row,state},language:'en-US',refresh(){}}));
  assert.match(card('human'),/private &lt;text&gt;/);
  assert.match(card('human'),/Allow this write/);
  assert.match(card('approved'),/Approved, awaiting write result/);
  assert.doesNotMatch(card('reviewing'),/Allow this write|Deny this write/);
  assert.match(card('completed'),/Write completed/);
  const [{EventRow},{projectText}]=await loadGuiModules(t,['/src/components/collaboration/ProjectBus.tsx',views]);
  const summary=renderToStaticMarkup(createElement(EventRow,{event:{type:'file.write.requested',sequence:1,createdAt:'2026-12-05T12:00:00Z',
    senderId:'A',recipientIds:['@user'],summary:'file.write.requested',payload:{status:'human'}},members:[],inspect(){},name:id=>id,open(){},tr:projectText('en-US')})).split('</summary>')[0];
  assert.match(summary,/Member requested a file write/);
  assert.match(summary,/Awaiting your decision/);
  assert.doesNotMatch(summary,/file\.write\.requested|@user/);
  assert.match(card('executing'),/Writing file/);
  assert.doesNotMatch(card('executing'),/Allow this write|Deny this write|Write completed/);
  const command={action:'file.decide',...addr,approvalId:row.approvalId,decision:'allow',requestId:'user:1'};
  const replies=[{...row,state:'approved'},{...row,attemptId:'A2'},
    {task:{id:'T1',memberId:'A'},attempt:{id:'A1'},fileApprovals:[{...row,memberId:'B'}]}];
  installGuiFetch(t,async(_url,init)=>{
    const cmd=JSON.parse(init.body);
    if (cmd.action==='file.decide') assert.deepEqual(cmd,command);
    return ok(replies.shift());
  });
  assert.equal((await decideFileApproval(command)).state,'approved');
  await assert.rejects(decideFileApproval(command),/identity_mismatch/);
  await assert.rejects(readProjectAttempt(addr),/attempt_mismatch/);
});

test('official account usage renders measured windows and wallet currencies with no imputed balance',async t=>{
  const [{OfficialUsage,ExternalAccount,accountErrorKey}]=await loadGuiModules(t,['/src/components/collaboration/ExternalAccount.tsx']);
  assert.equal(accountErrorKey('codex_account_login_callback_failed'),'accountError.callbackFailed');
  assert.equal(accountErrorKey('codex_account_login_transport_failed'),'accountError.loginTransport');
  assert.equal(accountErrorKey('codex_account_login_failed'),'accountError.loginFailed');
  assert.equal(accountErrorKey(undefined),'');
  assert.equal(accountErrorKey('unknown_vendor_failure'),'accountReadError');
  const account=(kind,accountProfile)=>renderToStaticMarkup(createElement(ExternalAccount,{entry:{id:'entry',kind,accountProfile},language:'en-US'}));
  assert.match(account('codex','official'),/Local Codex CLI account/);
  assert.match(account('dsh','official'),/Local DSH CLI account/);
  assert.doesNotMatch(account('dsh',undefined),/Local DSH CLI account/);
  const [{collaboration}]=await loadGuiModules(t,[api]);
  const target={accountTarget:'member',projectId:'P',scopeSessionId:'S',memberId:'A',instanceId:'registration:1'};
  const record={provider:'dsh',registrationId:'entry',state:'signedIn',accountProfile:'managed',executionBinding:'member',
    accountScope:'member',scopeSessionId:'S',memberId:'A'};
  const replies=[record,{...record,accountScope:undefined},{...record,memberId:'B'},record];
  const calls=[];
  installGuiFetch(t,async(_url,init)=>{calls.push(JSON.parse(init.body));return ok(replies.shift());});
  const query=where=>collaboration.account('entry','status',new AbortController().signal,undefined,where);
  assert.equal((await query(target)).executionBinding,'member');
  for(const where of [target,target,undefined]) await assert.rejects(query(where),/account_identity_mismatch/);
  for(const [k,v] of Object.entries(target))assert.equal(calls[0][k],v);
  assert.equal(calls.at(-1).accountTarget,undefined);
  const render=usage=>renderToStaticMarkup(createElement(OfficialUsage,{usage,language:'en-US'}));
  const week=render({kind:'rateLimits',windows:[{label:'Official bucket',usedPercent:29,windowMinutes:10080}]});
  assert.match(week,/7 days/);
  assert.match(week,/29% used|Used 29%/i);
  assert.match(week,/71% remaining/);
  const wallet=render({kind:'balance',balances:[{wallet:'recharge',currency:'CNY',total:'0.00'}]});
  assert.match(wallet,/0\.00 CNY/);
  const empty=render({kind:'balance'});
  assert.doesNotMatch(empty,/%|0\.00/);
});

test('member reading mounts original input, tools, deliveries and coordinator history only after their stage opens',async t=>{
  const [{MemberReadingSection,memberReadingPreview},{MemberHistoryHeading},{AttemptActivity}]=await loadGuiModules(t,[
    '/src/components/collaboration/MemberReadingSection.tsx','/src/components/collaboration/MemberHistoryPage.tsx','/src/components/collaboration/AttemptActivity.tsx']);
  let reads=0;
  function FullText(){reads++;return 'Original full contents';}
  for(const stage of ['input','execution','delivery','conversation']){
    const html=renderToStaticMarkup(createElement(MemberReadingSection,{stage,title:stage},createElement(FullText)));
    assert.ok(html.includes('data-member-stage="'+stage+'"'));assert.doesNotMatch(html,/Original full contents/);
  }
  assert.equal(reads,0);
  const opened=renderToStaticMarkup(createElement(MemberReadingSection,{stage:'delivery',title:'Delivery',reveal:true},createElement(FullText)));
  assert.match(opened,/Original full contents/);assert.equal(reads,1);
  assert.equal(memberReadingPreview('  🐈协作𠀀！\nsecond line',3),'🐈协作…');
  const unknown=renderToStaticMarkup(createElement(MemberHistoryHeading,{language:'zh-CN',
    data:{member:{id:'A',enabled:true,name:'A',model:'future'},tasks:[{attempts:[{status:'running',registration:{model:''}}]}]}}));
  assert.doesNotMatch(unknown,/agent-tasks__model|跟随运行器|future/);
  const facts=renderToStaticMarkup(createElement(AttemptActivity,{language:'en-US',status:'succeeded',
    events:[{sequence:1,kind:'message',state:'completed',itemId:'A',role:'assistant',text:'First finding\nLong original paragraph',createdAt:'2026-12-05T00:00:00Z'},
      {sequence:2,kind:'tool',state:'completed',itemId:'B',label:'read_file',text:'Full private output',createdAt:'2026-12-05T00:00:00Z'}],
    target:{projectId:'P',scopeSessionId:'S',memberId:'M',taskId:'T',attemptId:'A1'}}));
  assert.match(facts,/First finding/);assert.match(facts,/data-tool-item="B"/);assert.doesNotMatch(facts,/Long original paragraph|Full private output/);
});

test('human questions follow verified incident ownership through multiple levels and use the originating run and question',async t=>{
  const [{questionLineage,activeQuestions,ProjectQuestionCards},{usesProjectQuestionCards}]=await loadGuiModules(t,[
    '/src/components/collaboration/ProjectQuestions.tsx','/src/components/collaboration/projectView.ts']);
  const receipt=(taskId,attemptId,ownerId,triageTaskId,ownerRole)=>({status:'assigned',taskId,attemptId,ownerId,triageTaskId,ownerRole});
  const first={id:'T1',memberId:'A',title:'Reconcile reports',attempts:[{id:'A1',supervision:receipt('T1','A1','B','T2','specialist')}]};
  const second={id:'T2',memberId:'B',supervises:{taskId:'T1',attemptId:'A1',memberId:'A'},attempts:[{id:'A2',supervision:receipt('T2','A2','C','T3','coordinator')}]};
  const third={id:'T3',memberId:'C',supervises:{taskId:'T2',attemptId:'A2',memberId:'B'}};
  const snapshot={tasks:[first,second,third],members:['A','B','C'].map(id=>({id,name:id}))};
  assert.deepEqual(questionLineage(snapshot,third,'en-US'),{names:['A','B','C'],subject:'Reconcile reports'});
  assert.equal(questionLineage(snapshot,first,'en-US'),undefined);
  assert.equal(questionLineage(snapshot,{...third,memberId:'X'},'en-US'),undefined);
  first.attempts[0].supervision.ownerRole=undefined; assert.equal(questionLineage(snapshot,third,'en-US'),undefined);
  const q={interactionId:'Q',callId:'call',runId:'R',status:'pending',kind:'question',mode:'wait',prompt:'Choose a route',allowFreeform:true,options:[{id:'rerun',label:'Run again'}]};
  const view={sessionId:'S',collaborationRole:'planner',run:{runId:'R',collaborationRole:'planner',status:'waiting',waitingReason:'userInput'},interactions:[q,{...q,interactionId:'Q2',prompt:'Second choice'},{...q,status:'answered'},{...q,runId:'old'}]};
  assert.deepEqual(activeQuestions(view,'S','R').map(x=>x.interactionId),['Q','Q2']);
  assert.deepEqual(activeQuestions(view,'Other','R'),[]); assert.deepEqual(activeQuestions({...view,run:{...view.run,status:'completed'}},'S','R'),[]);
  assert.equal(usesProjectQuestionCards(view),true);assert.equal(usesProjectQuestionCards({...view,agentContext:{ownerSessionId:'P'}}),false);
  assert.equal(usesProjectQuestionCards({...view,run:{...view.run,mode:'minimal'}}),false);
  const keys=[];
  const html=renderToStaticMarkup(createElement(ProjectQuestionCards,{sessionId:'S',questions:activeQuestions(view,'S','R'),names:['A','B','C'],subject:'Reconcile reports',language:'en-US',
    drafts:{read:key=>{keys.push(key);return 'Unsaved answer';},write(){}},busy:false,respond:async()=>{}}));
  assert.match(html,/data-question-source="S"/);assert.match(html,/data-question-id="Q2"/);
  assert.match(html,/A › B › C/);assert.match(html,/Reconcile reports/);assert.match(html,/Run again/);assert.match(html,/Unsaved answer/);
  assert.equal((html.match(/<textarea/g)??[]).length,1);assert.deepEqual(keys,[JSON.stringify(['S','R','Q'])]);
});

test('member reading merges native and official records by recorded time and proves human authorship',async t=>{
  const [{memberFlow,sourceSpeaker,readingClock},{MemberConversationRow,ReadingMessage,AttemptMessage,TaskAnnouncement}]=await loadGuiModules(t,[
    '/src/components/collaboration/memberReadingFlow.ts','/src/components/collaboration/MemberReadingRows.tsx']);
  const at=n=>new Date(Date.UTC(2026,11,5,12,0,n)).toISOString();
  const sessionId='S';
  const native={id:'A',runId:'R',sessionId,status:'succeeded',registration:{kind:'native'},completedAt:at(10),result:'Final answer'};
  const codex={id:'B',status:'succeeded',registration:{kind:'codex'},completedAt:at(15),result:'Delivered',deliveryItemId:'item-4'};
  const first={id:'T1',title:'A complete assignment\n\nA second paragraph',status:'succeeded',createdAt:at(1),attempts:[native]};
  const second={id:'T2',reviewWake:true,title:'internal review prompt',status:'succeeded',createdAt:at(7),attempts:[codex]};
  const input=(id,n,role,extra={})=>({messageId:id,createdAt:String(+new Date(at(n))),content:id,role,sequence:n,...extra});
  const messages=[input('accepted',2,'user',{commandId:'agent-input:public-api-idempotency-key'}),input('assignedByRun',3,'user',{commandId:'legacy-worker'}),
    input('assignedByCommand',4,'user',{commandId:'A'}),input('unenrolled',5,'user'),input('machine',6,'system',{commandId:'gui-x'}),
    input('raw tool',7,'tool'),input('answer',8,'assistant',{runId:'normal'}),input('final-native',10,'assistant',{runId:'R',content:'Final answer'})];
  const session={sessionId,messages,narratives:[],activities:[],plans:[],interactions:[],
    timeline:messages.map(m=>({kind:'message',sequence:m.sequence,messageId:m.messageId})),
    tokenUsageHistory:[{runId:'R',inputMessageId:'assignedByRun'}]};
  const fact=(itemId,sequence,role,text,extra={})=>({itemId,sequence,role,text,kind:'message',state:'completed',createdAt:at(sequence),...extra});
  const events=[fact('item-1',7,'user','Official CLI input'),fact('item-2',9,'assistant','part'),fact('item-2',11,'assistant','same'),
    fact('item-3',12,'assistant','same'),fact('item-4',13,'assistant','Delivered')];
  const nativeEvents=[fact('confirmedChildUser',3,'user','A real Achbit intervention',{source:'achbit.userInput'}),
    fact('accepted',2,'user','accepted',{source:'achbit.userInput'}),fact('old-client',4,'user','Unverified client input')];
  const facts=new Map([['A',{attempt:native,activity:nativeEvents}],['B',{attempt:codex,activity:events}]]);
  const flow=memberFlow([first,second],session,facts);
  assert.deepEqual(flow.map(row=>row.kind==='assignment'?row.task.id:row.kind==='attempt'?row.attempt.id:
    row.kind==='session'?row.item.value.messageId:row.fact.itemId),['T1','accepted','confirmedChildUser','T2','answer','A','item-2','item-3','B']);
  assert.equal(readingClock(String(+new Date(at(1)))),readingClock(at(1)));
  assert.equal(readingClock(undefined),undefined);
  assert.equal(sourceSpeaker({...nativeEvents[0],source:'achbit.userInput'},codex),undefined);
  const html=flow.map(row=>{
    if(row.kind==='assignment')return renderToStaticMarkup(createElement(TaskAnnouncement,{task:row.task,language:'en-US'}));
    if(row.kind==='session')return renderToStaticMarkup(createElement(MemberConversationRow,{row,projection:session,member:'Coordinator',language:'en-US'}));
    if(row.kind==='reply')return renderToStaticMarkup(createElement(AttemptMessage,{row,name:'Member',active:true,language:'en-US'}));
    return renderToStaticMarkup(createElement(ReadingMessage,{name:'Member',author:'assistant',text:row.attempt.result,at:row.at,language:'en-US'}));
  }).join('');
  assert.equal((html.match(/data-member-message="human"/g)??[]).length,2);
  assert.equal((html.match(/local-agent__message--user/g)??[]).length,2);
  assert.equal((html.match(/>same</g)??[]).length,2);
  assert.match(html,/data-task-id="T1"/);assert.match(html,/data-task-id="T2"/);
  assert.doesNotMatch(html.replace(/<[^>]+>/g,''),/T1|T2/,'task references stay available to navigation without becoming chat text');
  assert.match(html,/<strong>Task<\/strong>/);assert.match(html,/A second paragraph/);assert.match(html,/Review a delivery/);
  assert.doesNotMatch(html,/Official CLI input|internal review prompt|assignedByRun|unenrolled|Unverified client input/);
});

test('legacy member history keeps directory order, and earlier pages retain the explicitly located attempt',async t=>{
  const [{memberFlow,visibleFlow}]=await loadGuiModules(t,['/src/components/collaboration/memberReadingFlow.ts']);
  const tasks=Array.from({length:28},(_,i)=>({id:'T'+i,title:'task '+i,
    attempts:[{id:'A'+i,status:'succeeded',registration:{kind:'native'},result:'ok'}]}));
  const attempt=tasks[27].attempts[0];
  const records=Array.from({length:100},(_,sequence)=>({sequence,kind:'message',text:'reply '+sequence,itemId:String(sequence)}));
  const history=memberFlow(tasks,undefined,new Map([[attempt.id,{attempt,activity:records}]]));
  assert.deepEqual(history.filter(row=>row.kind==='assignment').map(row=>row.task.id),tasks.map(task=>task.id));
  assert.ok(history.every(row=>row.at===undefined));
  const recent=visibleFlow(history,20,'A0');
  assert.ok(recent.earlier>0);
  assert.equal(recent.rows.filter(row=>row.kind==='reply').length,20);
  assert.ok(recent.rows.some(row=>row.key==='task:T0'));assert.ok(recent.rows.some(row=>row.key==='attempt:A0'));
  assert.deepEqual(recent.rows.filter(row=>row.kind==='reply').map(row=>row.fact.sequence),records.slice(-20).map(row=>row.sequence));
  const all=visibleFlow(history,200);
  assert.equal(all.earlier,0);assert.deepEqual(all.rows,history);
});

test('a native progress excerpt opens the original narrative at its session, run, sequence and item only',async t=>{
  const [{AttemptMessage,originalNarrative}]=await loadGuiModules(t,['/src/components/collaboration/MemberReadingRows.tsx']);
  const text='猫'.repeat(512);
  const native={id:'A',sessionId:'S',runId:'R',registration:{kind:'native'}};
  const fact={itemId:'N',sequence:42,kind:'message',role:'assistant',state:'completed',text};
  const view=(attempt,f)=>renderToStaticMarkup(createElement(AttemptMessage,{row:{kind:'reply',task:{id:'T'},fact:f,attempt},name:'Member',language:'en-US',active:true}));
  assert.match(view(native,fact),/Read original message/);
  assert.doesNotMatch(view(native,{...fact,text:'short'}),/Read original message/);
  assert.doesNotMatch(view({...native,registration:{kind:'codex'}},fact),/Read original message/);
  const page={sessionId:'S',content:{narratives:[{narrativeId:'N',runId:'R',sequence:42,content:text+' full ending'}]}};
  assert.equal(originalNarrative(page,'S','R',42,'N'),text+' full ending');
  for(const invalid of [['another','R',42,'N'],['S','other',42,'N'],['S','R',43,'N'],['S','R',42,'wrong']])
    assert.throws(()=>originalNarrative(page,...invalid),/narrative_not_found/);
});

test('member transcript interleaves business mail, tool calls and speech without replaying a vendor prompt', async t => {
  const [{memberFlow}, {MemberMail, AttemptMessage, TaskAnnouncement}, {MemberToolRow}] = await loadGuiModules(t, [
    '/src/components/collaboration/memberReadingFlow.ts', '/src/components/collaboration/MemberReadingRows.tsx',
    '/src/components/collaboration/MemberToolRow.tsx']);
  const at = second => new Date(Date.UTC(2026, 11, 6, 0, 0, second)).toISOString();
  const attempt = {id:'attempt', registration:{kind:'codex'}, status:'succeeded', result:'已交付', completedAt:at(11)};
  const task = {id:'task', title:'请整理花名', createdAt:at(1), attempts:[attempt]};
  const nextTask = {id:'next', title:'请核对清单', createdAt:at(12), attempts:[]};
  const event = (sequence, itemId, kind, second, fields) => ({sequence,itemId,kind,createdAt:at(second), ...fields});
  const speech = (sequence, itemId, second, text) => event(sequence,itemId,'message',second,{role:'assistant',text});
  const mail = (direction, type, sequence, second, text) => ({direction,type,sequence,createdAt:at(second),text,
    messageId:'backend-routing-id-'+sequence, sender:{id:'sender',name:'顾问'},recipients:[{id:'receiver',name:'顾问'}]});
  const question = mail('sent','question',231,5,'你选哪个花名？');
  const answer = {...mail('received','answer',228,2,'我选木槿。'),receivedAt:at(8)};
  const tool = {label:'project_mailbox',state:'running'};
  const progress = [
    event(1,'vendor-user','message',2,{role:'user',text:'Task contacts: INTERNAL. Resume this task from its saved checkpoint: INTERNAL'}),
    speech(2,'start',3,'我先问顾问。'), event(3,'send','tool',4,tool),
    event(4,'send','tool',6,{...tool,state:'completed'}), speech(5,'continue',7,'收到后我会核对。'),
    speech(6,'end',10,'核对完成。')];
  const evidence = event(1200,'evidence:receipt','tool',9,{label:'evidence.read',state:'completed'});
  const details = new Map([[attempt.id,{attempt,activity:progress,communications:[answer,question,question],hostActivity:[evidence]}]]);
  const rows = memberFlow([task,nextTask],undefined,details);
  assert.deepEqual(rows.map(row => row.fact?.itemId ?? row.mail?.type ?? row.kind),
    ['assignment','start','send','question','continue','answer','evidence:receipt','end','attempt','assignment']);
  assert.equal(rows.find(row => row.kind === 'tool').fact.state,'completed');
  const html = rows.map(row => {
    const props = {row, language:'zh-CN', active:true};
    if (row.kind === 'assignment') return renderToStaticMarkup(createElement(TaskAnnouncement,{...props,task:row.task}));
    if (row.kind === 'reply') return renderToStaticMarkup(createElement(AttemptMessage,{...props,name:'整理员'}));
    if (row.kind === 'tool') return renderToStaticMarkup(createElement(MemberToolRow,{...props,fact:row.fact,target:{}}));
    if (row.kind === 'mail') return renderToStaticMarkup(createElement(MemberMail,{...props,initiallyOpen:true}));
    return '';
  }).join('');
  assert.match(html,/发出问题/);
  assert.match(html,/收到答复/);
  assert.equal(html.split('你选哪个花名？').length-1,1);
  assert.match(html,/我选木槿。/);
  assert.doesNotMatch(html.replace(/<[^>]+>/g,''),/Task contacts|saved checkpoint|INTERNAL|backend-routing-id/);
  assert.doesNotMatch(html,/data-member-message="human"/);
});

test('the collaboration gear opens the selected conversation inside a shared project', async t => {
  const [{ TeamSettingsButton, TeamSettingsNavigation }, { default: SettingsCenter }, { useLocalAgentStore: store }] =
    await loadGuiModules(t, ['/src/components/collaboration/TeamSettingsButton.tsx',
      '/src/components/settings-center/SettingsCenter.tsx', '/src/state/localAgentStore.ts']);
  const before = store.getInitialState();
  const catalog = { ...before.catalog, sessions: [{ id: 'one', title: 'Morning team' }, { id: 'two', title: 'Evening team' }] };
  const originalCatalog = before.catalog;
  before.catalog = catalog;
  t.after(() => { before.catalog = originalCatalog; });
  const visits = [];
  let control;
  function Capture({ sessionId }) {
    const button = TeamSettingsButton({ projectId: 'museum', sessionId, language: 'en-US' });
    control = findReactElement(button, node => node.props['data-project-settings'] === true);
    return button;
  }
  for (const sessionId of ['one', 'two']) {
    renderToStaticMarkup(createElement(TeamSettingsNavigation.Provider, { value: target => visits.push(target) },
      createElement(Capture, { sessionId })));
    assert.equal(control.props.disabled, false);
    await control.props.onClick();
  }
  assert.deepEqual(visits, [
    { projectId: 'museum', scopeSessionId: 'one' }, { projectId: 'museum', scopeSessionId: 'two' },
  ]);
  const page = renderToStaticMarkup(createElement(SettingsCenter, { apiStatus: 'connected', initialTeam: visits[1] }));
  assert.match(page, /id="setting-page-members"/);
  assert.match(page, /id="setting-team-settings"/);
  assert.doesNotMatch(page, /id="setting-page-collaboration"/);
  assert.match(page, /Evening team/);
  assert.doesNotMatch(page, /Morning team/);
});

test('each change of the conversation member policy carries its own Host request identity', async t => {
  const [{ collaboration }] = await loadGuiModules(t, [api]);
  const requests = [];
  installGuiFetch(t, async (url, init) => {
    assert.equal(url.pathname, '/api/conversation/collaboration');
    const body = JSON.parse(init.body);
    assert.equal(body.action, 'team.setCustomizationPolicy');
    assert.equal(body.projectId, 'museum');
    assert.equal(body.scopeSessionId, 'evening');
    assert.match(body.requestId, /^[0-9a-f-]{36}$/i);
    requests.push(body);
    return ok({ allowCustomMembers: body.enabled });
  });
  await collaboration.setCustomizationPolicy('museum', 'evening', true);
  await collaboration.setCustomizationPolicy('museum', 'evening', false);
  assert.deepEqual(requests.map(req => req.enabled), [true, false]);
  assert.notEqual(requests[0].requestId, requests[1].requestId);
});

test('conversation history follows the Host cursor across sparse ids, older pages and live bursts', async t => {
  const [{includeBusPage},{collaboration}] = await loadGuiModules(t, [
    '/src/components/collaboration/useBusHistory.ts', api,
  ]);
  const page = (ids, more) => ({events:ids.map(sequence=>({sequence,scopeSessionId:'s'})),hasEarlierEvents:more});
  const range = (start, count) => Array.from({length:count},(_,i)=>i+start);
  assert.equal(includeBusPage(undefined,page([44],false),44).before,undefined);
  const first = includeBusPage(undefined,page(range(22,80),true),101);
  assert.equal(first.before,22);
  const live = includeBusPage(first,page(range(23,80),true),102);
  assert.equal(live.before,22);
  const all = includeBusPage(live,page(range(1,21),false),21);
  assert.deepEqual(all.events.map(e=>e.sequence),range(1,102));
  assert.equal(all.before,undefined);
  const disjoint = includeBusPage(all,page([200,205],true),205);
  assert.equal(disjoint.before,200);
  const joined = includeBusPage(disjoint,page([102,114,119],true),199);
  assert.equal(joined.before,undefined);
  assert.deepEqual(joined.events.slice(-4).map(e=>e.sequence),[114,119,200,205]);
  assert.equal(includeBusPage(first,page([],false),21).before,undefined);
  let response = page([44],false);
  installGuiFetch(t, (_,init) => {
    assert.deepEqual(JSON.parse(init.body), {action:'events.read', projectId:'p', scopeSessionId:'s', beforeSequence:75, waitMs:0, afterSequence:0});
    return ok(response);
  });
  const read = () => collaboration.busPage('p','s',undefined,new AbortController().signal,75);
  assert.deepEqual(await read(),response);
  response = page([75],false);
  await assert.rejects(read(), /scope_mismatch/);
  response = page([43],false);
  response.events[0].scopeSessionId = 'wrong';
  await assert.rejects(read(), /scope_mismatch/);
});

test('one scoped observation serves simultaneous readers until the last leaves, without sharing across sessions or Hosts', async t => {
  const [{subscribeProject}] = await loadGuiModules(t, ['/src/components/collaboration/projectSubscription.ts']);
  const pending = [];
  installGuiFetch(t, (_, init) => new Promise(resolve => pending.push({ ...JSON.parse(init.body), signal:init.signal, resolve })));
  const received = [];
  const open = (id, session = 's', host = 'h', initializeTeam = false) =>
    subscribeProject('project', session, host, {initializeTeam,publish:({snapshot})=>received.push([id, snapshot?.snapshotRevision])});
  const release = async (request, revision, members = [{id:'m'}]) => {
    request.resolve(ok({projectId:'project', scopeSessionId:request.scopeSessionId, snapshotRevision:revision, members}));
    await new Promise(r => setImmediate(r));
  };
  const question = open('question'), rail = open('rail','s','h',true);
  assert.equal(pending.length,1);
  await release(pending[0],'r1');
  assert.equal(pending[1].afterRevision,'r1');
  assert.equal(pending[1].waitMs,25000);
  const reader = open('reader');
  assert.equal(pending.length,2);
  assert.deepEqual(received,[['question','r1'],['rail','r1'],['reader','r1']]);
  const sibling = open('sibling','s2'), replaced = open('replacement','s','new-host');
  assert.equal(pending.length,4);
  assert.equal(pending[2].scopeSessionId,'s2');
  question.unsubscribe(); rail.unsubscribe();
  assert.equal(pending[1].signal.aborted,false);
  await release(pending[1],'r2');
  assert.deepEqual(received.slice(3),[['reader','r2']]);
  reader.unsubscribe();
  assert.equal(pending[4].signal.aborted,true);
  assert.equal(pending[2].signal.aborted,false);
  sibling.unsubscribe(); replaced.unsubscribe();
  await release(pending[4],'late');
  assert.deepEqual(received.slice(3),[['reader','r2']]);
});

test('a read-only observer cannot activate an empty team, even after a planner departs mid-read', async t => {
  const [{subscribeProject}] = await loadGuiModules(t, ['/src/components/collaboration/projectSubscription.ts']);
  const pending = [];
  installGuiFetch(t, (_, init) => new Promise(resolve => pending.push({ ...JSON.parse(init.body), signal:init.signal, resolve })));
  const open = initializeTeam => subscribeProject('p','s','h',{initializeTeam,publish(){}});
  const finish = async (index, members=[]) => {
    pending[index].resolve(ok({projectId:'p',scopeSessionId:'s',snapshotRevision:'v'+index,members}));
    await new Promise(r => setImmediate(r));
  };
  const readOnly = open(false), transient = open(true);
  transient.unsubscribe();
  await finish(0);
  assert.equal(pending[1].action,'project.snapshot');
  assert.equal(pending[1].afterRevision,'v0');
  const planner = open(true);
  assert.equal(pending[1].signal.aborted,true);
  await finish(2);
  assert.equal(pending[3].action,'team.activate');
  await finish(3);
  await finish(4,[{id:'coordinator'}]);
  assert.equal(pending[5].afterRevision,'v4');
  planner.unsubscribe(); readOnly.unsubscribe();
  assert.equal(pending[5].signal.aborted,true);
});


test('a portable copy keeps selected roles, restricted reporting and prompts without local executors', async t=>{
  const [{classicStructure}]=await loadGuiModules(t,['/src/components/collaboration/RoleBindings.tsx']);
  const identity=(id,contacts=[],managerId='owner')=>({id,name:id,registrationId:'local',contacts,managerId,
    subscriptions:['tag'],sendTypes:['question'],canDelegate:true});
  const rows=[{id:'planner',member:identity('design',['code','omitted'])},
    {id:'worker',member:identity('code',['design'])},
    {id:'worker-2',member:identity('docs',[],'code')},
    {id:'reviewer',member:identity('audit')}];
  const copy=classicStructure(rows,{worker:{roleDescription:'Write tests'}},'audit');
  assert.deepEqual(copy.members.map(m=>m.contacts),[['worker'],['planner'],[],[]]);
  assert.equal(copy.members[2].managerId,'worker');
  assert.equal(copy.members[1].roleDescription,'Write tests');
  assert.deepEqual(copy.members[0].sendTypes,['question']);
  assert.equal(copy.failureReviewerRoleId,'reviewer');
  assert.ok(copy.members.every(m=>!m.registrationId));
  assert.equal(classicStructure([{id:'planner',center:true},...rows.slice(1)],{}).members.length,3);
  const basic=classicStructure([{id:'planner'},{id:'worker'},{id:'reviewer'}],{});
  assert.deepEqual(basic.members[0].contacts,['worker','reviewer']);
});

test('forwarding uses ordinary message permissions and only changes the targeted role', async t=>{
  const [{deliveryTargets},{selectedBindings,changeExecutor,templateRows}]=await loadGuiModules(t,[
    '/src/components/collaboration/ProjectEditors.tsx','/src/components/collaboration/RoleBindings.tsx']);
  const members=['a','b','c','d','e'].map(id=>({id,enabled:id!=='e'}));
  const teamRoutes=members.map(({id})=>({from:'b',to:id,message:id!=='c',question:true,delegate:true}));
  assert.deepEqual(deliveryTargets({members,teamRoutes},'b').map(m=>m.id),['a','d']);
  assert.deepEqual(deliveryTargets({members,teamRoutes},'a'),[]);
  const roles=[{id:'plan',name:'Planner'},{id:'do',name:'Worker',registrationId:'registered',model:'m'}];
  const rows=templateRows(roles);
  assert.equal(rows[0].registrationId,'');
  const patch={plan:changeExecutor(rows[0],'native')};
  assert.deepEqual(selectedBindings(rows,patch),[{id:'plan',registrationId:'native',model:'',effort:''}]);
  assert.equal(roles[0].registrationId,undefined);
  assert.equal(rows[1].model,'m');
});

test('direct dispatch uses a live non-coordinator and task dependencies keep their scope', async t => {
  const [{dispatchTargets, DispatchEditor},{ProjectTasks}] = await loadGuiModules(t, [
    '/src/components/collaboration/ProjectEditors.tsx', '/src/components/collaboration/ProjectTasks.tsx',
  ]);
  const info={registrationDefaults:{name:'Local',model:'alpha',effort:'max'},enabled:true,contacts:[]};
  const member={...info,id:'actor',name:'Writer'};
  const snapshot = {projectId:'p',scopeSessionId:'s',members:[
    member,{...info,id:'root',sessionId:'s'}, {...info,id:'off',enabled:false},
    {...info,id:'leaving',lifecycle:'draining'}, {...info,id:'c',plannerMandate:true},
  ], tasks:[
    {id:'first',title:'Prepare',memberId:'actor',status:'succeeded',dependsOn:[],attempts:[]},
    {id:'second',title:'Verify',memberId:'actor',status:'queued',dependsOn:['first'],attempts:[]},
  ]};
  assert.deepEqual(dispatchTargets(snapshot,'s'),[member]);
  const render = (component, props) => renderToStaticMarkup(createElement(component,{language:'en-US',snapshot,...props}));
  const tasks=render(ProjectTasks,{open(){}});
  assert.match(tasks,/Team tasks/);
  assert.match(tasks,/Verify/);
  assert.match(tasks,/Prepare/);
  assert.ok(tasks.indexOf('Prepare') < tasks.indexOf('Finished'), 'the dependency is visible before the history section');
  assert.match(tasks,/Finished/);
  // Render the actual form fields without mounting the native dialog portal in Node.
  function DispatchFields(props) { return DispatchEditor(props).props.children; }
  const form=render(DispatchFields,{scopeSessionId:'s',initialMemberId:'actor'});
  assert.match(form,/value="actor" selected=""/);
  assert.match(form,/Local · alpha · max/);
  assert.doesNotMatch(form,/value="(?:root|off|leaving)"/);
  assert.match(render(DispatchFields,{scopeSessionId:'s',initialMemberId:'off'}), /member is unavailable/i);
});

test('the main conversation has one manager identity and the tree keeps every conversation member once', async t => {
  const [{ projectRoster, reportingTree }, { ManagerSelect }, { MemberEditor, memberFromRole }] =
    await loadGuiModules(t,[views, '/src/components/collaboration/TemplateLibrary.tsx','/src/components/collaboration/ProjectEditors.tsx']);
  const shared = { enabled:true,canDelegate:true,registrationId:'native',contacts:[],subscriptions:[],revision:1 };
  const lead = { ...shared, sessionId:'s',id:'owner',name:'项目统筹',plannerMandate:true };
  const planner = { ...shared,id:'plan',name:'规划',managerId:lead.id };
  const worker = { ...shared,id:'do',name:'执行',managerId:planner.id,canDelegate:false };
  const reviewer = { ...shared,id:'review',name:'Reviewer',managerId:lead.id };
  const snapshot = {projectId:'p',scopeSessionId:'s',members:[lead,worker,planner,reviewer]};
  const roster = projectRoster(snapshot);
  assert.equal(roster.lead,lead);
  assert.equal(roster.members.length,3);
  assert.deepEqual(reportingTree(roster.members), [
    {member:planner,children:[{member:worker,children:[]}]},{member:reviewer,children:[]},
  ]);
  const stale = [ {id:'a',managerId:'b'}, {id:'b',managerId:'a'}, {id:'c',managerId:'gone'} ];
  const ids = nodes => nodes.flatMap(node => [node.member.id,...ids(node.children)]);
  assert.deepEqual(ids(reportingTree(stale)).sort(),['a','b','c']);
  const render = (component, props = {}) => renderToStaticMarkup(createElement(component,{language:'zh-CN',snapshot,...props}));
  const select = render(ManagerSelect, {memberId:'do'});
  assert.equal((select.match(/项目统筹/g) ?? []).length, 1);
  assert.match(select,/value="owner" selected=""/);
  assert.doesNotMatch(select,/主 Agent|value="do"/);
  assert.equal(render(ManagerSelect,{memberId:'owner'}),'');
  assert.match(render(ManagerSelect), /value="do"/);
  assert.match(render(ManagerSelect,{memberId:'review'}), /value="do"/);
  assert.doesNotMatch(render(ManagerSelect,{memberId:'plan'}), /value="(?:do|plan)"/);
  assert.match(render(ManagerSelect,{memberId:'plan'}), /value="review"/);
  const role = {...worker,registrationId:'cli',roleDescription:'Inspect',model:'alpha',effort:'max',
    contacts:['other-role'],subscriptions:['done'],canBroadcast:true,sendTypes:['question'],receiveTypes:['reply']};
  const member = memberFromRole('new',role,'owner');
  assert.deepEqual([member.id,member.revision,member.managerId,member.contacts,member.templateId],['new',0,'owner',[],undefined]);
  for (const key of ['name','registrationId','roleDescription','model','effort','canDelegate','canBroadcast','sendTypes','receiveTypes','subscriptions']) {
    assert.deepEqual(member[key],role[key]);
  }
  member.name = 'New role'; member.subscriptions.push('review');
  assert.equal(role.name,'执行');
  assert.deepEqual(role.subscriptions,['done']);
  function Fields(props) { return MemberEditor(props).props.children; }
  const form = render(Fields,{initial:member});
  assert.match(form,/成员模板/);
  assert.match(form,/自定义/);
  assert.match(form,/value="session" selected=""/);
  assert.match(form,/alpha · max/);
  assert.doesNotMatch(render(Fields,{initial:lead}),/成员模板|汇报给/);
});

test('classic assignments show the real handoff, pending automatic review needs no human action', async t => {
  const [{projectAttention},{ProjectTasks},{ClassicTeamEditor},{AttemptControls}]=await loadGuiModules(t,[views,
    '/src/components/collaboration/ProjectTasks.tsx','/src/components/collaboration/ClassicTeamEditor.tsx',
    '/src/components/collaboration/AttemptControls.tsx']);
  const members=['项目统筹','方案策划者','执行者','Reviewer'].map((name,i)=>({id:String(i),name,enabled:true,
    managerId:'0',contacts:[],...(i===0?{sessionId:'s',plannerMandate:true}:{registrationDefaults:{name:i===2?'DeepSeek Harness':'Codex CLI'}})}));
  const tasks=['plan','execute','review'].map((stage,i)=>({id:'t'+i,memberId:String(i+1),title:i?'generated':'Plan',
    dependsOn:[],classic:{orderId:'t0',stage},status:i<2?'succeeded':'running',
    attempts:[{id:'a'+i,registration:{kind:'native'},status:i<2?'succeeded':'running',
      ...(i<2?{review:{status:'pending',classicWaiting:true}}:{})}]}));
  const snapshot={projectId:'p',scopeSessionId:'s',members,tasks};
  assert.equal(projectAttention(snapshot).reviews.length,0);
  const render = language=>renderToStaticMarkup(createElement(ProjectTasks,{language,snapshot}));
  assert.match(render('zh-CN'),/等待执行和复核/);
  assert.match(render('zh-CN'),/等待 Reviewer 复核/);
  assert.match(render('en-US'),/Check the delivery/);
  assert.doesNotMatch(render('en-US'),/generated/);
  const controls = ()=>renderToStaticMarkup(createElement(AttemptControls,{projectId:'p',scopeSessionId:'s',language:'zh-CN',task:tasks[1],attempt:tasks[1].attempts[0],snapshot}));
  assert.doesNotMatch(controls(),/project-manual-review/);
  tasks[1].attempts[0].review.classicReport={ownerId:'0',workerId:'2',taskId:'t2',attemptId:'a2',reviewerId:'3'};
  assert.match(render('en-US'),/Report ready, waiting for other deliveries/);
  assert.doesNotMatch(render('en-US'),/Passed/);
  assert.match(controls(),/审查报告/);
  assert.match(controls(),/Reviewer/);
  delete tasks[1].attempts[0].review.classicWaiting;
  assert.match(controls(),/project-manual-review/);
  assert.equal(projectAttention(snapshot).reviews.length,1);
  function Fields(props) {return ClassicTeamEditor(props).props.children;}
  const setup=renderToStaticMarkup(createElement(Fields,{language:'zh-CN',snapshot}));
  assert.match(setup,/value="1" selected=""/);
  assert.match(setup,/value="3" selected=""/);
  assert.match(setup,/执行者 · DeepSeek Harness/);
  assert.match(setup,/仅当前对话/);
  assert.match(setup,/aria-label="执行"[^>]*>[\s\S]*?value="2" selected=""/);
  const base=renderToStaticMarkup(createElement(Fields,{language:'zh-CN',snapshot:{...snapshot,members:[members[0]]}}));
  assert.equal(base.match(/value="@new" selected=""/g)?.length,3);
  assert.match(base,/身份提示词（可选）[\s\S]*?<textarea[^>]*>按需求和验收标准独立审查。涉及代码时，遵循项目 Skill 和代码风格。/);
  const english=renderToStaticMarkup(createElement(Fields,{language:'en-US',snapshot:{...snapshot,members:[members[0]]}}));
  assert.match(english,/Role prompt \(optional\)[\s\S]*?<textarea[^>]*>Review independently against the request/);
  for(const title of ['中心Agent','策划','执行','审查']){
    assert.ok(base.includes('aria-label="'+title+' · 请求模型"'));
  }
  assert.equal(base.match(/aria-label="执行"/g)?.length,1);
  const bound={...members[0],classicTeam:{plannerId:'1',workerIds:['2'],reviewerId:'3'}};
  const active=renderToStaticMarkup(createElement(Fields,{language:'zh-CN',snapshot:{...snapshot,members:[bound,...members.slice(1)]}}));
  assert.doesNotMatch(active,/value="@new"|type="checkbox"[^>]*value="2"/);
  assert.match(active,/value="2" selected=""/);
});

test('the map separates configured contacts, directional Host permissions, and actual bus events', async t=>{
  const [{teamNodes,teamLinks,smallMap}]=await loadGuiModules(t,['/src/components/collaboration/teamRelations.ts']);
  const lead={id:'a',name:'renamed',plannerMandate:true,contacts:[],classicTeam:{plannerId:'b',workerIds:['c'],reviewerId:'d'}};
  const make=(id,contacts)=>({id,managerId:'a',name:id,contacts});
  const snapshot={members:[make('d',['c']),make('c',['b','d']),lead,make('b',['c','d'])],
    teamRoutes:[{from:'b',to:'c',question:true,delegate:false},{from:'c',to:'b',question:false,delegate:true}],
    tasks:[],events:[]};
  const nodes=teamNodes(snapshot);
  assert.deepEqual(nodes.map(n=>[n.label,n.member.id]),[['A','a'],['B','b'],['C','c'],['D','d']]);
  const org=teamLinks(nodes,snapshot,'reporting');
  assert.deepEqual(org.filter(e=>!e.contact).map(e=>[e.from,e.to]),[[1,0],[2,0],[3,0]]);
  assert.deepEqual(org.filter(e=>e.both).map(e=>[e.from,e.to]),[[1,2],[2,3]]);
  assert.deepEqual(teamLinks(nodes,snapshot,'direct'),[{from:1,to:2,both:false,contact:false}]);
  assert.deepEqual(teamLinks(nodes,snapshot,'delegation'),[{from:2,to:1,both:false,contact:false}]);
  assert.deepEqual(teamLinks(nodes,{...snapshot,teamRoutes:undefined},'direct'),[]);
  for(const width of [260,330,640,720]){
    const map=smallMap(width,4);
    assert.equal(Object.keys(map.paths).length,6);
    for(const [x,y] of map.nodes)assert.ok(x>=map.half && x+map.half<=map.width && y>28 && y+28<=map.height);
    assert.ok(map.nodes[2][0]-map.nodes[1][0]>map.half*2+24);
  }
  snapshot.members.push({...make('e',[]),managerId:'c'});
  assert.ok(teamLinks(teamNodes(snapshot),snapshot,'reporting').some(e=>e.from===4 && e.to===2));
});

test('the graph uses Host relationships, keeps parallel links and previews only the selected changes', async t=>{
  const [{teamNodes,teamLinks,teamLayout,edgePath,changedMember,previewLinks},{reportingCandidates}]=await loadGuiModules(t,[
    '/src/components/collaboration/teamRelations.ts','/src/components/collaboration/TemplateLibrary.tsx']);
  const members=Array.from({length:28},(_,i)=>({id:String(i).padStart(2,'0'),name:'same',contacts:[],enabled:true,
    ...(i ? {managerId:String(Math.floor((i-1)/3)).padStart(2,'0')} : {plannerMandate:true})}));
  const snapshot={members, teamRelations:[
    ...members.slice(1).map(m=>({kind:'report',from:m.id,to:m.managerId})),
    {kind:'contact',from:'01',to:'00',mutual:true},
    {kind:'contact',from:'07',to:'21',mutual:false},
    {kind:'contact',from:'18',to:'03',mutual:true},
    {kind:'contact',from:'00',to:'unknown',mutual:true}
  ]};
  const nodes=teamNodes(snapshot);
  const edges=teamLinks(nodes,snapshot,'reporting');
  assert.equal(edges.length,30);
  assert.equal(edges.filter(e=>e.from===1 && e.to===0).length,2);
  assert.ok(edges.some(e=>e.contact && !e.both && e.from===7 && e.to===21));
  assert.equal(teamLinks(nodes,snapshot,'direct').length,0);
  assert.equal(teamLinks(nodes,{...snapshot,teamRelations:[]},'reporting').length,0);
  const draft={base:members[1],managerId:'02',contacts:new Map([['21',{revision:1,enabled:true}]])};
  const preview=previewLinks(nodes,edges,draft);
  assert.ok(preview.some(e=>!e.contact && e.from===1 && e.to===2));
  assert.ok(preview.some(e=>e.contact && e.both && e.from===1 && e.to===21));
  assert.ok(preview.some(e=>e.contact && e.from===1 && e.to===0));
  assert.deepEqual(changedMember(draft).contacts,['21']);
  assert.deepEqual(members[1].contacts,[]);
  assert.equal(members[1].managerId,'00');
  assert.ok(!reportingCandidates(members,'01').some(m=>['01','04','13'].includes(m.id)));
  for(const width of [265,320,480,700]) {
    const layout=teamLayout(width,nodes.length,edges);
    assert.equal(layout.nodes.length,nodes.length);
    for(const [i,[x,y]] of layout.nodes.entries()) {
      assert.ok(x>=layout.half && x+layout.half<=layout.width && y>=29 && y+29<=layout.height);
      for(const [u,v] of layout.nodes.slice(i+1)) assert.ok(Math.abs(x-u)>=layout.half*2 || Math.abs(y-v)>=58);
    }
    for(const link of preview) assert.doesNotMatch(edgePath(layout,link),/NaN|undefined/);
    assert.notEqual(edgePath(layout,edges[0]),edgePath(layout,edges[27]));
  }
  const branches=[1,2,3,4,5,6].map(from=>({from,to:from<4?0:1,contact:false,both:false}));
  const graph=teamLayout(632,7,branches);
  const peer=(from,to)=>edgePath(graph,{from,to,contact:true,both:true});
  // Each manager arrow has a separate port. Only neighbors have a clear horizontal path.
  assert.equal(new Set(branches.slice(3).map(e=>edgePath(graph,e).split(' ')[0])).size,3);
  assert.match(peer(4,5),/^M[\d.]+ [\d.]+ H[\d.]+$/);
  assert.match(peer(4,6),/V[\d.]+ H[\d.]+ V/);
});
