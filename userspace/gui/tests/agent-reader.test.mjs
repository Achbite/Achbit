import test from 'node:test';
import assert from 'node:assert/strict';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { findReactElement, loadGuiModules } from './gui-projection-contract.mjs';

test('subagent navigation uses Reader identity and preserves nested parent and child scope', async t => {
  const [{ requestAgentConversation, AgentNavigationScope, useAgentNavigation }, { READER_OPEN_EVENT, readerTargetKey }] = await loadGuiModules(t, [
    '/src/components/local-agent/agentNavigation.tsx', '/src/components/local-agent/readerState.ts',
  ]);
  const previousWindow = globalThis.window;
  globalThis.window = new EventTarget();
  t.after(() => { globalThis.window = previousWindow; });
  const events = [];
  window.addEventListener(READER_OPEN_EVENT, event => events.push(event.detail));
  requestAgentConversation('session:root', 'session:child', 'activity:first');
  const target = events[0].target;
  assert.deepEqual(events[0], { sessionId: 'session:root', target: {
    kind: 'agent', parentSessionId: 'session:root', agentSessionId: 'session:child', entryId: 'activity:first',
  } });
  assert.equal(readerTargetKey(target), readerTargetKey({ ...target, entryId: 'activity:later' }));
  assert.equal(readerTargetKey(target), readerTargetKey({ ...target, sourceSessionId: 'session:root' }));
  assert.equal(readerTargetKey(target), readerTargetKey({ ...target, agentSessionId: 'session:grandchild' }), 'child selection updates the single subagents tab');
  assert.equal(readerTargetKey(target), readerTargetKey({ kind: 'agent', parentSessionId: 'session:root' }), 'overview shares the same tab');
  let closed = 0;
  function NestedNavigation() {
    const navigation = useAgentNavigation();
    assert.equal(navigation.selected, null, 'a parent entry does not select a nested child entry');
    navigation.open({ sessionId: 'session:grandchild', entryId: 'activity:nested' });
    navigation.open(null);
    return null;
  }
  renderToStaticMarkup(createElement(AgentNavigationScope, { sessionId: 'session:root', activeAgent: target, onCloseAgent: () => { closed += 1; } },
    createElement(AgentNavigationScope, { sessionId: 'session:child' }, createElement(NestedNavigation))));
  assert.deepEqual(events[1], { sessionId: 'session:child', target: {
    kind: 'agent', parentSessionId: 'session:child', agentSessionId: 'session:grandchild', entryId: 'activity:nested',
  } });
  assert.equal(closed, 1, 'nested navigation shares the Reader close operation');
});

test('subagent page information displays the child model configuration with copyable identity', async t => {
  const [{ AgentPageInformation }] = await loadGuiModules(t, ['/src/components/local-agent/AgentTasksPanel.tsx']);
  const projection = { run: { reasoningEffort: 'max', thinking: 'enabled' }, agentContext: { model: {
    profileId: 'profile:child', model: 'child-model', reasoningEffort: 'low', thinking: 'disabled',
    parameters: { contextWindowTokens: 128000, maxOutputTokens: 8192 },
  } } };
  const html = renderToStaticMarkup(createElement(AgentPageInformation, {
    name: 'Image reviewer', sessionId: 'session:child-with-a-long-identifier', projection, language: 'en-US',
  }));
  for (const value of ['Image reviewer', 'session:child-with-a-long-identifier', 'child-model', 'profile:child', 'Max', 'Enabled', '128,000', '8,192']) {
    assert.ok(html.includes(value), value);
  }
  assert.doesNotMatch(html, />Low<|>Disabled</, 'the active child run supplies its effective effort and thinking mode');
  const chinese = renderToStaticMarkup(createElement(AgentPageInformation, { name: '审阅', sessionId: 'session:child', projection, language: 'zh-CN' }));
  assert.match(chinese, /> · 最高</);
  assert.match(chinese, /> · 启用</);
  assert.doesNotMatch(chinese, />max<|>enabled</);
  assert.match(html, /aria-label="Copy name"/);
  assert.match(html, /aria-label="Copy ID"/);
  const unavailable = renderToStaticMarkup(createElement(AgentPageInformation, {
    name: 'Child', sessionId: 'session:child', projection: {}, language: 'en-US',
  }));
  assert.match(unavailable, /Not provided/);
  assert.doesNotMatch(unavailable, /child-model|profile:child/);
});

test('selected subagent details render as Reader content instead of an overlay', async t => {
  const [{ AgentTasksPanel }] = await loadGuiModules(t, ['/src/components/local-agent/AgentTasksPanel.tsx']);
  const projection = { agentChildren: [{ agentSessionId: 'session:child', displayName: 'Reviewer', closed: false }], agentTasks: [], pendingAgentDecisions: [] };
  const html = renderToStaticMarkup(createElement(AgentTasksPanel, {
    projection, language: 'zh-CN', selectedSessionId: 'session:child', entryId: 'activity:child',
  }));
  assert.match(html, /<section\b[^>]*aria-label="子智能体"/);
  assert.doesNotMatch(html, /<strong>子智能体<\/strong>|关闭子智能体页面/, 'the Reader tab owns the title and close control');
  assert.match(html, /aria-label="子智能体信息"/);
  assert.match(html, /aria-label="返回子智能体列表"/);
  assert.match(html, /Reviewer/);
  assert.match(html, /session:child/);
  assert.doesNotMatch(html, /<dialog\b|role="dialog"/);
  assert.equal(renderToStaticMarkup(createElement(AgentTasksPanel, { projection, language: 'en-US' })), '');
});

test('sidebar entry, grouped list, detail back and selection cycle all reuse the subagents tab', async t => {
  const [{ AgentOverview, AgentOverviewList }, { AgentPageInformation }, { requestAgentOverview }, { READER_OPEN_EVENT, readerTargetKey }] = await loadGuiModules(t, [
    '/src/components/local-agent/AgentOverview.tsx', '/src/components/local-agent/AgentTasksPanel.tsx',
    '/src/components/local-agent/agentNavigation.tsx', '/src/components/local-agent/readerState.ts',
  ]);
  const previousWindow = globalThis.window;
  globalThis.window = new EventTarget();
  t.after(() => { globalThis.window = previousWindow; });
  const requests = [];
  window.addEventListener(READER_OPEN_EVENT, event => requests.push(event.detail));
  const projection = { sessionId: 'session:parent', agentTasks: [
    { agentSessionId: 'session:working', displayName: 'Worker', status: 'running', text: 'Inspect the source' },
    { agentSessionId: 'session:finished', displayName: 'Reviewer', status: 'completed', text: 'Review', result: { content: 'Review complete' } },
  ] };
  const sidebar = AgentOverview({ projection, language: 'en-US' });
  findReactElement(sidebar, node => node.type === 'button' && node.props.className === 'achbit-gui-agent-member'
    && renderToStaticMarkup(node).includes('Reviewer')).props.onClick();
  findReactElement(sidebar, node => node.type === 'button'
    && node.props['aria-label'] === 'View all subagents').props.onClick();
  const list = AgentOverviewList({ projection, language: 'en-US' });
  const html = renderToStaticMarkup(list);
  assert.match(html, /aria-label="Running"/);
  assert.match(html, /aria-label="Completed"/);
  assert.match(html, /Inspect the source/);
  assert.match(html, /Review complete/);
  const member = name => findReactElement(list, node => node.type === 'button'
    && renderToStaticMarkup(node).replace(/<[^>]*>/g, '').includes(name));
  member('Worker').props.onClick();
  function BackProbe() {
    const information = AgentPageInformation({ name: 'Worker', sessionId: 'session:working', projection: {}, language: 'en-US',
      onBack: () => requestAgentOverview(projection.sessionId) });
    const back = findReactElement(information, node => node.props['aria-label'] === 'Back to subagents');
    assert.match(renderToStaticMarkup(back), /^<button\b/);
    back.props.onClick();
    return information;
  }
  renderToStaticMarkup(createElement(BackProbe));
  member('Reviewer').props.onClick();
  assert.deepEqual(requests.map(request => request.target.agentSessionId), ['session:finished', undefined, 'session:working', undefined, 'session:finished']);
  assert.ok(requests.every(request => request.sessionId === projection.sessionId && request.target.parentSessionId === projection.sessionId));
  assert.equal(new Set(requests.map(request => readerTargetKey(request.target))).size, 1);
});

test('ordinary agent history groups by assigned run and can show a retained result without a child transcript', async t => {
  const [{ AgentConversationHistory }] = await loadGuiModules(t, ['/src/components/local-agent/AgentTasksPanel.tsx']);
  const messages=[
    {messageId:'assigned',role:'user',runId:'run:verified',content:'Task from agent session:parent: Read the first document'},
    {messageId:'typed-schema',role:'user',assignmentTaskId:'a',runId:'run:verified',content:'Typed original delegated payload'},
    {messageId:'m1',role:'assistant',runId:'run:verified',content:'Observed answer'},
    {messageId:'unproven',role:'user',runId:'run:human',content:'Recorded input without a matching receipt'},
    {messageId:'typed',role:'user',commandId:'chat-send',runId:'run:human',content:'Task from agent session:parent: Read the first document'},
  ];
  const projection={sessionId:'session:child',messages,narratives:[],plans:[],activities:[],interactions:[],
    tokenUsageHistory:[{runId:'run:verified',inputMessageId:'assigned'},{runId:'run:human',inputMessageId:'typed'}],
    timeline:messages.map((m,i)=>({kind:'message',messageId:m.messageId,timelineId:'row'+i,sequence:i+1}))};
  const tasks=[{taskId:'a',text:'Read the first document',childRunId:'run:verified',status:'completed'},
    {taskId:'b',text:'Older runner has no journal',status:'failed',result:{content:'Reported failure'}}];
  const view=renderToStaticMarkup(createElement(AgentConversationHistory,{projection,tasks,expanded:true,name:'Worker',language:'en-US'}));
  const cards=[...view.matchAll(/<details\b[^>]*class="project-history-task"[^>]*>[\s\S]*?<\/details>/g)].map(match=>match[0]);
  assert.equal(cards.length,2);
  assert.doesNotMatch(view,/Typed original delegated payload/);
  assert.equal(view.split('Task from agent session:parent:').length - 1,1);
  assert.equal((view.match(/data-member-message="human"/g)??[]).length,1);
  assert.match(view,/data-member-message="human" data-source-item="typed"[^>]*local-agent__message--user/);
  assert.match(view,/data-member-message="input" data-source-item="unproven"/);
  assert.match(view,/data-member-message="assistant" data-source-item="m1"/);
  assert.doesNotMatch(view,/<span>Worker<\/span>/);
  assert.match(cards[0],/Read the first document/); assert.match(cards[0],/Observed answer/);
  assert.match(cards[1],/Reported failure/); assert.doesNotMatch(cards[1],/Observed answer/);
});

test('subagent task summaries stay inline and expanded assignments keep the complete text before the result', async t => {
  const [{ AgentConversationHistory }] = await loadGuiModules(t, ['/src/components/local-agent/AgentTasksPanel.tsx']);
  const projection = { sessionId: 'child', messages: [], narratives: [], plans: [], activities: [], interactions: [], timeline: [] };
  const text = '### Review **changes**\n\nInspect `example.ts` and preserve the last line.';
  const view = renderToStaticMarkup(createElement(AgentConversationHistory, {
    projection, expanded: true, language: 'en-US', tasks: [
      { taskId: 'a', text, status: 'failed' },
      { taskId: 'b', text, status: 'completed', result: { content: 'Verified **result**.' } },
    ],
  }));
  const summaries = [...view.matchAll(/<summary\b[^>]*>([\s\S]*?)<\/summary>/g)].map(match => match[1]);
  assert.equal(summaries.length, 2);
  assert.match(summaries[0], /Review <strong>changes<\/strong>/);
  for (const summary of summaries) assert.doesNotMatch(summary, /###|\*\*|<h3>|last line/);
  assert.equal(view.split('last line').length - 1, 1, 'a collapsed task defers its full assignment');
  assert.match(view, /<h3>Review <strong>changes<\/strong><\/h3>[\s\S]*?<code>example.ts<\/code> and preserve the last line\.[\s\S]*?Verified <strong>result<\/strong>/);
});

test('a coordinator starts with five recent rounds while ordinary agent histories retain their original reading order',async t=>{
  const [{AgentConversationHistory}]=await loadGuiModules(t,['/src/components/local-agent/AgentTasksPanel.tsx']);
  const messages=Array.from({length:8},(_,n)=>['user','assistant'].map(role=>({
    role,messageId:role+n,runId:'run:'+n,content:(role==='user'?'问题 ':'答复 ')+(n+1),
  }))).flat();
  const projection={sessionId:'session:center',messages,narratives:[],plans:[],activities:[],interactions:[],
    tokenUsageHistory:messages.filter(m=>m.role==='user').map(m=>({runId:m.runId,inputMessageId:m.messageId})),
    timeline:messages.map((m,i)=>({kind:'message',messageId:m.messageId,timelineId:'row'+i,sequence:i+1}))};
  const render=props=>renderToStaticMarkup(createElement(AgentConversationHistory,{projection,language:'zh-CN',expanded:true,name:'中心',...props}));
  const sliced=render({recentRoundLimit:5});
  assert.equal((sliced.match(/class="member-reading-round"/g)??[]).length,5);
  assert.match(sliced,/查看更早的 3 轮/);
  assert.match(sliced,/问题 4/);
  assert.match(sliced,/答复 8/);
  assert.doesNotMatch(sliced,/问题 3|答复 4/);
  const ordinary=render({});
  assert.match(ordinary,/答复 1/); assert.match(ordinary,/答复 8/);
});

test('the child reader folds commentary only after its committed final is settled', async t => {
  const [{ AgentConversationHistory }] = await loadGuiModules(t, ['/src/components/local-agent/AgentTasksPanel.tsx']);
  const runId = 'child-run';
  const projection = {sessionId:'child', activities:[], plans:[], interactions:[],
    messages:[{runId, role:'assistant', messageId:'final', content:'交付正文'}],
    narratives:[{runId, narrativeId:'step', content:'正在核对资料'}],
    timeline:[{kind:'narrative', narrativeId:'step', streamId:'step-stream', sequence:1},
      {kind:'message', messageId:'final', sequence:2}]};
  const read = status => renderToStaticMarkup(createElement(AgentConversationHistory,
    {projection:{...projection,run:{runId,status}}, language:'zh-CN', expanded:true, name:'成员'}));
  const live = read('running');
  assert.match(live,/正在核对资料/);
  assert.doesNotMatch(live,/展开执行过程/);
  const done = read('completed');
  assert.match(done,/aria-expanded="false"[^>]*>[\s\S]*展开执行过程/);
  assert.match(done,/交付正文/);
  assert.doesNotMatch(done,/正在核对资料/);
  const partial = {...projection, messages:[], timeline:projection.timeline.slice(0,1)};
  const archived = renderToStaticMarkup(createElement(AgentConversationHistory,{projection:partial,
    tasks:[{taskId:'saved',text:'核对资料',childRunId:runId,status:'completed',result:{finalMessageId:'retained',content:'留存的交付正文'}}],
    language:'zh-CN',expanded:true,name:'成员'}));
  assert.match(archived,/data-source-item="retained"/);
  assert.match(archived,/留存的交付正文/);
  assert.doesNotMatch(archived,/正在核对资料/);
});

test('subagent summary keeps a collapsed member list and at most four marks per conversation', async t => {
  const [{ AgentOverview }] = await loadGuiModules(t, ['/src/components/local-agent/AgentOverview.tsx']);
  const projection = { sessionId: 'session:many', agentTasks: Array.from({ length: 6 }, (_, index) => ({
    taskId: 'task:' + index, agentSessionId: 'session:' + index, displayName: 'Reviewer ' + index, status: 'completed',
  })) };
  const html = renderToStaticMarkup(AgentOverview({ projection, language: 'en-US' }));
  assert.match(html, /<details[^>]*><summary/);
  assert.doesNotMatch(html, /<details[^>]* open/);
  assert.equal(html.match(/data-history-member=/g)?.length, 6);
  assert.equal(html.match(/class="achbit-gui-agent-mark"/g)?.length, 4);
  assert.match(html, /6 Completed/);
});
