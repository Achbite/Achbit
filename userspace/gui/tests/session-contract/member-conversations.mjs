import assert from 'node:assert/strict';
import test from 'node:test';
import { InMemoryCommandJournal } from '../../../session-core/tests/support/memoryJournal.mjs';
import {
  decodeGuiProjection,
  loadGuiModelStore,
  loadGuiModule,
  loadGuiModules,
  installGuiFetch,
} from '../gui-projection-contract.mjs';
import {
  workspaceBinding,
  actorWith,
  fakeRunPreparation,
  emptyKernel,
  providerEvent,
  messageCommand,
  createSession,
  waitForProjection,
} from '../../../session-core/tests/local-agent-fixtures.mjs';

test('settings contributions compose while tool renderers match their declared operation', async (t) => {
  const { UiPluginRuntime } = await loadGuiModule(t, '/src/ui-plugins/runtime.ts');
  const runtime = new UiPluginRuntime(async source => ({ apply(ctx) {
    ctx.register(source, () => ({ update() {}, dispose() {} }));
  } }), () => () => {});
  t.after(() => runtime.dispose());
  const file = (id, slot, toolId) => ({ path: `/plugins/${id}`, enabled: true,
    manifest: { id, name:id, entry:'index.js', slots:[slot], ...(toolId ? {toolId} : {}) }, source:slot, error:null });
  await runtime.replace([file('cost','settings.usage.panel'), file('counts','settings.usage.panel'),
    file('reader','tool.result','fs.read'), file('shell','tool.result','bash')]);
  assert.equal(runtime.getSnapshot().length, 4);
  assert.ok(runtime.getSnapshot().every(item => item.status === 'active'));
});

test('image attachments reach the Provider as bound visual inputs without embedding bytes in the journal', async (t) => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:image-input';
  await createSession(journal, sessionId, [workspaceBinding]);
  let request;
  const actor = actorWith(journal, sessionId, { async *stream(value) {
    request = value;
    yield providerEvent(value.requestId, 'text.delta', {text:'Image received.'});
    yield providerEvent(value.requestId, 'completed', {});
  } }, emptyKernel(), fakeRunPreparation().port, 'image-input');
  t.after(() => actor.dispose());
  const command = messageCommand(sessionId, 'command:image', 'Describe the attached picture.');
  command.filesystemReferences = [{ referenceId:'reference:image', workspaceId:workspaceBinding.workspaceId,
    logicalPath:'picture.png',displayName:'picture.png',kind:'file',mediaType:'image/png',byteLength:100 }];
  await actor.submit(command);
  const projection = await waitForProjection(actor, value => value.run?.status === 'completed');
  assert.equal(request.messages.find(item => item.role === 'user').images, undefined);
  assert.match(request.messages.find(item => item.role === 'user').content, /reference:image/);
  assert.deepEqual(request.messages.at(-1).images,
    [{workspaceId:workspaceBinding.workspaceId,logicalPath:'picture.png',mediaType:'image/png'}]);
  assert.match(request.messages.at(-1).content, /Current visual inputs/);
  assert.deepEqual(projection.messages[0].filesystemReferences, command.filesystemReferences);
});


test('reader identities separate current files, roots and each recorded diff', async (t) => {
  const { readerTargetKey } = await loadGuiModule(t, '/src/components/local-agent/readerState.ts');
  const current = { kind: 'workspace', workspaceId: 'workspace:project', logicalPath: 'same.cpp' };
  assert.equal(readerTargetKey(current), readerTargetKey({kind: 'resource', resource: {workspaceId: current.workspaceId, logicalPath: current.logicalPath}, name: 'same.cpp'}));
  const round = (recordId) => ({ kind: 'diff', file: { path: 'same.cpp', changes: [{ recordId, index: 0 }] } });
  assert.notEqual(readerTargetKey(current), readerTargetKey({ ...current, workspaceId: 'workspace:session' }));
  assert.notEqual(readerTargetKey(current), readerTargetKey(round('record:one')));
  assert.notEqual(readerTargetKey(round('record:one')), readerTargetKey(round('record:two')));
  assert.equal(readerTargetKey(round('record:one')), readerTargetKey(round('record:one')));
  const child = { ...current, sourceSessionId: 'session:child' };
  assert.notEqual(readerTargetKey(current), readerTargetKey(child), 'session work directories may use the same logical path');
  assert.equal(readerTargetKey(child), readerTargetKey({kind: 'resource', sourceSessionId: 'session:child',
    resource: {workspaceId: current.workspaceId, logicalPath: current.logicalPath}, name: 'same.cpp'}));
  assert.notEqual(readerTargetKey(child), readerTargetKey({ ...child, sourceSessionId: 'session:other-child' }));
});

test('GUI accepts child capability presets and places navigation only beside their history activities', async t => {
  const { emptySessionState, projectSession } = await import('../../../session-core/dist/index.js');
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const [{ AgentTasksPanel }, { AgentGroupSummary }] = await loadGuiModules(t, ['/src/components/local-agent/AgentTasksPanel.tsx', '/src/components/local-agent/agentNavigation.tsx']);
  const projection = projectSession(emptySessionState('session:parent'));
  projection.agentChildren = [
    { agentSessionId: 'session:one-shot', displayName: 'One-shot review', closed: true,
      capabilities: { messaging: 'parent', continuation: false, delegation: false } },
    { agentSessionId: 'session:continuing', displayName: 'Continuing work', closed: false,
      capabilities: { messaging: true, continuation: true, delegation: true } },
    { agentSessionId: 'session:custom', displayName: 'Custom scope', closed: false,
      capabilities: { messaging: false, continuation: true, delegation: false } },
  ];
  assert.deepEqual(await decodeGuiProjection(projection), projection);
  assert.equal(renderToStaticMarkup(createElement(AgentTasksPanel, { projection, language: 'en-US' })), '');
  const activities = projection.agentChildren.map((child, index) => ({
    activityId: `agent:task:${index}:completed`, kind: 'agent', runId: 'run:one', sequence: index,
    label: child.displayName, status: 'completed', agent: { taskId: `task:${index}`, agentSessionId: child.agentSessionId, phase: 'completed' },
  }));
  const html = renderToStaticMarkup(createElement(AgentGroupSummary, { activities: activities.slice(0, 2), language: 'en-US' }));
  for (const child of projection.agentChildren.slice(0, 2)) assert.ok(html.includes(child.displayName));
  assert.ok(!html.includes('Custom scope'), 'Other turns must not follow the current activity group');
  for (const mutate of [
    p => { delete p.agentChildren[0].capabilities; },
    p => { p.agentChildren[1].capabilities.messaging = 'yes'; },
    p => { p.agentChildren[2].capabilities.unknown = true; },
  ]) {
    const malformed = structuredClone(projection); mutate(malformed);
    await assert.rejects(decodeGuiProjection(malformed), /conversation_projection_invalid/);
  }
});

test('GUI reads the shared child instance configuration without dropping model or Loop facts', async () => {
  const { emptySessionState, projectSession } = await import('../../../session-core/dist/index.js');
  const state = emptySessionState('session:configured-child');
  state.agentContext = {
    capabilities: { messaging: 'parent', continuation: true, delegation: false },
    ownerSessionId: 'session:owner', parentSessionId: 'session:owner', parentRunId: 'run:owner', parentCallId: 'call:spawn',
    configuration: { context: { id: 'journal' }, compaction: { id: 'summary', parameters: { pressureRatio: 0.8 } },
      controls: { id: 'standard', parameters: { optionalTools: [] } } },
    model: { profileId: 'profile:configured', model: 'configured-model', reasoningEffort: 'low', thinking: 'enabled',
      parameters: { adapterId: 'openai', kind: 'responses', providerFlavor: null, contextWindowTokens: 128000,
        maxOutputTokens: 4096, imageInput: true, temperature: null, hostedWebSearch: null } },
  };
  const projection = projectSession(state);
  assert.deepEqual(await decodeGuiProjection(projection), projection);
  const missingParameter = structuredClone(projection);
  delete missingParameter.agentContext.model.parameters.adapterId;
  await assert.rejects(decodeGuiProjection(missingParameter), /conversation_projection_invalid/);
  const unknownField = structuredClone(projection);
  unknownField.agentContext.unknown = true;
  await assert.rejects(decodeGuiProjection(unknownField), /conversation_projection_invalid/);
});

test('child file changes render with the scoped Session even when no main Session is selected', async t => {
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const [{ FileChanges }, { ConversationSessionScope }] = await loadGuiModules(t, [
    '/src/components/local-agent/FileChanges.tsx', '/src/components/local-agent/ConversationSessionScope.tsx',
  ]);
  const activities = [{ tool: { recordId: 'record:child-write', fileChanges: [{ workspaceId: 'workspace:session',
    path: 'child-work.txt', kind: 'create', before: { exists: false }, after: { exists: true, sizeBytes: 3 } }] } }];
  assert.equal(renderToStaticMarkup(createElement(FileChanges, { activities })), '');
  const html = renderToStaticMarkup(createElement(ConversationSessionScope.Provider, { value: 'session:child' },
    createElement(FileChanges, { activities })));
  assert.match(html, /child-work\.txt/);
  assert.match(html, /conversation-change-file/);
});

test('child decisions use lightweight references without mounting collapsed history', async t => {
  const { emptySessionState, projectSession } = await import('../../../session-core/dist/index.js');
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const [{ AgentTasksPanel }, { AgentNavigationScope, AgentActivityDisclosure }] = await loadGuiModules(t, [
    '/src/components/local-agent/AgentTasksPanel.tsx', '/src/components/local-agent/agentNavigation.tsx',
  ]);
  const projection = projectSession(emptySessionState('session:root'));
  projection.pendingAgentDecisions = [{ agentSessionId: 'session:grandchild', displayName: 'Writer', runId: 'run:child',
    plan: { planId: 'plan:child', revision: 2 }, interactionIds: [], approval: { approvalId: 'approval:child', callId: 'call:child' } }];
  assert.deepEqual(await decodeGuiProjection(projection), projection);
  const task = { taskId: 'task:child', agentSessionId: 'session:grandchild', displayName: 'Writer', childRunId: 'run:child', status: 'running' };
  const activity = { activityId: 'activity:child', kind: 'agent', label: 'Writer', status: 'active',
    agent: { taskId: task.taskId, agentSessionId: task.agentSessionId, phase: 'started' } };
  const html = renderToStaticMarkup(createElement(AgentNavigationScope, { tasks: [task], pendingDecisions: projection.pendingAgentDecisions },
    createElement(AgentActivityDisclosure, { activities: [activity], language: 'en-US', expanded: true, onChange() {} }), createElement(AgentTasksPanel, { projection, language: 'en-US' })));
  assert.match(html, /Writer/);
  assert.match(html, /Needs your input/);
  assert.doesNotMatch(html, /Loading conversation|agent-tasks__drawer|<article/);
  const malformed = structuredClone(projection);
  malformed.pendingAgentDecisions[0].plan.revision = 0;
  await assert.rejects(decodeGuiProjection(malformed), /conversation_projection_invalid/);
  delete malformed.pendingAgentDecisions[0].plan;
  delete malformed.pendingAgentDecisions[0].approval;
  await assert.rejects(decodeGuiProjection(malformed), /conversation_projection_invalid/, 'an empty decision reference is not a pending question');
});

test('child updates have their own compact disclosure beside ordinary tools with one shared terminal status', async t => {
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const [{ ToolActivityGroup }, { AgentNavigationScope }, { ConversationVirtualRow }] = await loadGuiModules(t, [
    '/src/components/local-agent/ToolActivityDetails.tsx', '/src/components/local-agent/agentNavigation.tsx',
    '/src/components/local-agent/ConversationVirtualRow.tsx',
  ]);
  const tasks = [
    { taskId: 'task:a1', agentSessionId: 'session:a', displayName: 'Frontend', parentRunId: 'run:one', status: 'completed' },
    { taskId: 'task:a2', agentSessionId: 'session:a', displayName: 'Frontend', parentRunId: 'run:one', status: 'completed' },
    { taskId: 'task:b', agentSessionId: 'session:b', displayName: 'Tests', parentRunId: 'run:two', status: 'completed' },
  ];
  const agent = { activityId: 'activity:agent', kind: 'agent', label: 'Frontend', status: 'completed',
    agent: { taskId: 'task:a2', agentSessionId: 'session:a', phase: 'completed' } };
  const read = { activityId: 'activity:read', kind: 'tool', label: 'fs.read', status: 'completed', tool: { operation: 'fs.read', resources: [] } };
  const layout = { state: new Map() };
  const renderGroup = activities => renderToStaticMarkup(createElement(AgentNavigationScope, { tasks },
    createElement(ConversationVirtualRow, { rowKey: 'test', eager: true, virtualizer: { layout: () => layout },
      children: () => createElement(ToolActivityGroup, { activities, language: 'zh-CN', onExpand() {}, onOpenWorkspaceResource() {} }) })));
  const onlyAgent = renderGroup([agent]);
  assert.match(onlyAgent, /1 个子代理/);
  assert.match(onlyAgent, /aria-expanded="false"/);
  assert.match(onlyAgent, /class="agent-tasks__names"[^>]*>Frontend</);
  assert.doesNotMatch(onlyAgent, /data-agent-entry=|agent-tasks__event-list|local-agent__tool-group-summary/);
  assert.match(renderGroup([read]), /已读取文件/);
  layout.state.set('tool-group:expanded', true);
  assert.equal(renderGroup([agent]).match(/data-agent-entry="activity:agent"/g)?.length, 1, 'an expanded disclosure has one Reader control per activity');
  const secondAgent = { ...agent, activityId: 'activity:second', label: 'Tests',
    agent: { taskId: 'task:b', agentSessionId: 'session:b', phase: 'completed' } };
  assert.equal(renderGroup([agent, secondAgent]).match(/aria-pressed="false"/g)?.length, 2, 'each member retains its own clickable history entry');
  layout.state.set('tool-group:expanded', false);
  const twoMembers = renderGroup([agent, secondAgent]);
  assert.match(twoMembers, /2 个子代理/);
  assert.equal(twoMembers.match(/>已完成</g)?.length, 1, 'completed tasks have one shared status on the closed summary');
});

test('member updates stay at their arrival position and remain distinct from completed tasks', async t => {
  const { emptySessionState, projectSession } = await import('../../../session-core/dist/index.js');
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const [{ projectionItems }, { AgentNavigationScope, AgentGroupSummary }] = await loadGuiModules(t, [
    '/src/components/local-agent/conversationItems.ts', '/src/components/local-agent/agentNavigation.tsx',
  ]);
  const projection = projectSession(emptySessionState('session:parent'));
  projection.revision = 3;
  const update = { activityId: 'activity:update', kind: 'agent', label: 'Frontend', status: 'completed', runId: 'run:one', sequence: 2,
    agent: { agentSessionId: 'session:frontend', phase: 'updated' } };
  const finished = { ...update, activityId: 'activity:finished', sequence: 3, agent: { ...update.agent, phase: 'completed', taskId: 'task:frontend' } };
  const read = { activityId: 'activity:read', kind: 'tool', label: 'fs.read', status: 'completed', runId: 'run:one', sequence: 1,
    tool: { operation: 'fs.read', resources: [] } };
  projection.activities = [read, update, finished];
  projection.timeline = projection.activities.map(activity => ({ kind: 'toolGroup', timelineId: activity.activityId,
    sequence: activity.sequence, activityIds: [activity.activityId],
    ...(activity.kind === 'tool' ? { providerRequestId: 'provider-request:read' } : {}) }));
  assert.deepEqual(await decodeGuiProjection(projection), projection);
  const before = structuredClone(projection);
  const rows = projectionItems(projection);
  assert.deepEqual(rows.map(row => row.values.map(value => value.activityId)), [['activity:read'], ['activity:update', 'activity:finished']]);
  const html = renderToStaticMarkup(createElement(AgentNavigationScope, { tasks: [{ taskId: 'task:frontend', status: 'completed' }] },
    createElement(AgentGroupSummary, { activities: [update, finished], language: 'zh-CN' })));
  assert.match(html, /已更新/); assert.match(html, /已完成/);
  assert.equal((html.match(/aria-pressed="false"/g) ?? []).length, 2);
  assert.deepEqual(projection, before);
});

test('a reused child keeps historical task outcomes while only the matching live task needs input', async t => {
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const { AgentNavigationScope, AgentActivityDisclosure } = await loadGuiModule(t, '/src/components/local-agent/agentNavigation.tsx');
  const tasks = [
    { taskId: 'task:old', agentSessionId: 'session:reused', childRunId: 'run:old', status: 'completed' },
    { taskId: 'task:current', agentSessionId: 'session:reused', childRunId: 'run:current', status: 'running' },
  ];
  const decision = { agentSessionId: 'session:reused', displayName: 'North', runId: 'run:current',
    plan: { planId: 'plan:current', revision: 1 }, interactionIds: [] };
  const render = task => renderToStaticMarkup(createElement(AgentNavigationScope, { tasks, pendingDecisions: [decision] },
    createElement(AgentActivityDisclosure, { language: 'en-US', expanded: true, onChange() {}, activities: [{ activityId: `activity:${task.taskId}`, kind: 'agent',
      label: 'North', status: task.status === 'running' ? 'active' : task.status,
      agent: { taskId: task.taskId, agentSessionId: task.agentSessionId, phase: 'started' } }] })));
  assert.match(render(tasks[0]), />Completed</);
  assert.doesNotMatch(render(tasks[0]), /Needs your input/);
  assert.match(render(tasks[1]), />Needs your input</);
  const contiguous = renderToStaticMarkup(createElement(AgentNavigationScope, { tasks, pendingDecisions: [decision] },
    createElement(AgentActivityDisclosure, { language: 'en-US', expanded: true, onChange() {}, activities: tasks.map(task => ({
      activityId: `activity:${task.taskId}`, kind: 'agent', label: 'North',
      status: task.status === 'running' ? 'active' : task.status,
      agent: { taskId: task.taskId, agentSessionId: task.agentSessionId, phase: 'started' },
    })) })));
  assert.equal(contiguous.match(/aria-pressed="false"/g)?.length, 2, 'contiguous tasks on one Session keep separate history entries');
  assert.match(contiguous, /aria-label="1 subagent · North · Needs your input"/);
  assert.equal(contiguous.match(/>Started</g)?.length, 2, 'both distinct task starts stay in the event list');
  assert.doesNotMatch(contiguous, />Completed</, 'a mixed summary is not all complete');
  assert.match(contiguous, />Needs your input</);
  tasks[1].childRunId = 'run:other';
  assert.doesNotMatch(render(tasks[1]), /Needs your input/, 'Session identity alone does not match a current decision');
});

test('the side overview counts latest members without history reads or a panel for an empty Session', async t => {
  const { emptySessionState, projectSession } = await import('../../../session-core/dist/index.js');
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const { AgentOverview, agentOverviewMembers } = await loadGuiModule(t, '/src/components/local-agent/AgentOverview.tsx');
  const projection = projectSession(emptySessionState('session:overview'));
  assert.equal(renderToStaticMarkup(createElement(AgentOverview, { projection, language: 'en-US' })), '');
  projection.agentTasks = [
    { taskId: 'task:old', agentSessionId: 'session:a', displayName: 'North', status: 'completed' },
    { taskId: 'task:b', agentSessionId: 'session:b', displayName: 'South', status: 'completed' },
    { taskId: 'task:latest', agentSessionId: 'session:a', displayName: 'North', childRunId: 'run:current', status: 'running' },
  ];
  projection.pendingAgentDecisions = [{ agentSessionId: 'session:a', displayName: 'North', runId: 'run:current',
    plan: { planId: 'plan:current', revision: 1 }, interactionIds: [] }];
  const before = structuredClone(projection);
  assert.deepEqual(agentOverviewMembers(projection).map(member => [member.name, member.status]), [['North', 'needsInput'], ['South', 'completed']]);
  const html = renderToStaticMarkup(createElement(AgentOverview, { projection, language: 'en-US' }));
  assert.match(html, /1 Needs your input/);
  assert.match(html, /1 Completed/);
  assert.match(html, /aria-label="View all subagents"/);
  assert.doesNotMatch(html, /<article|Loading conversation/);
  assert.deepEqual(projection, before);
});

test('a message-only disclosure follows the assignment active at delivery within its parent run', async t => {
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const { AgentNavigationScope, AgentActivityDisclosure } = await loadGuiModule(t, '/src/components/local-agent/agentNavigation.tsx');
  const member = 'session:reused';
  const event = (sequence, phase, taskId, runId = 'parent-run') => ({ activityId: `a:${sequence}`, kind: 'agent',
    label: 'Worker', status: 'completed', sequence, runId, agent: { phase, ...(taskId ? { taskId } : {}), agentSessionId: member } });
  const activities = [event(1, 'started', 'old'), event(2, 'updated'), event(3, 'completed', 'old'),
    event(4, 'updated'), event(5, 'started', 'current'), event(6, 'updated'), event(7, 'updated', undefined, 'other-parent')];
  const tasks = [{ taskId: 'old', status: 'failed', agentSessionId: member, parentRunId: 'parent-run' },
    { taskId: 'current', status: 'running', agentSessionId: member, parentRunId: 'parent-run', childRunId: 'current-run' }];
  const render = (index, pendingDecisions = []) => renderToStaticMarkup(createElement(AgentNavigationScope, { tasks, activities, pendingDecisions },
    createElement(AgentActivityDisclosure, { activities: [activities[index]], expanded: false, language: 'en-US', onChange() {} })));
  assert.match(render(1), />Activity history</);
  assert.match(render(3), />Activity history</);
  assert.match(render(5), />Running</);
  assert.match(render(5, [{ agentSessionId: member, runId: 'current-run', interactionIds: ['pending'] }]), />Needs your input</);
  assert.match(render(6), />Activity history</);
});

test('a settled failure frees only a reusable member and reassignment preserves both task outcomes', async t => {
  const { agentOverviewMembers } = await loadGuiModule(t, '/src/components/local-agent/AgentOverview.tsx');
  const capabilities = { continuation: true, messaging: 'parent', delegation: false };
  const child = { agentSessionId: 'child', displayName: 'Worker', closed: false, capabilities };
  const failed = { ...child, taskId: 'one', childRunId: 'run:one', status: 'failed',
    result: { outcome: 'failed', error: { code: 'work_failed', message: 'first attempt failed' } } };
  const p = { sessionId: 'parent', agentChildren: [child], agentTasks: [failed] };
  const status = () => agentOverviewMembers(p)[0].status;
  assert.equal(status(), 'idle');
  child.capabilities = { ...capabilities, continuation: false };
  assert.equal(status(), 'ended');
  child.closed = true;
  assert.equal(status(), 'closed');
  child.closed = false;
  child.capabilities = capabilities;
  const reassigned = { ...child, taskId: 'two', childRunId: 'run:two', status: 'running' };
  p.agentTasks.push(reassigned);
  assert.equal(status(), 'running');
  p.pendingAgentDecisions = [{ agentSessionId: child.agentSessionId, runId: 'run:two', interactionIds: ['question'] }];
  assert.equal(status(), 'needsInput');
  p.pendingAgentDecisions = [];
  reassigned.status = 'indeterminate';
  assert.equal(status(), 'indeterminate');
  reassigned.status = 'completed';
  assert.equal(status(), 'completed');
  assert.equal(failed.result.error.message, 'first attempt failed');
});

test('child decision positioning follows the current decision identity, not every projection update', async t => {
  const { emptySessionState, projectSession } = await import('../../../session-core/dist/index.js');
  const { agentDecisionKey } = await loadGuiModule(t, '/src/components/local-agent/AgentTasksPanel.tsx');
  const projection = projectSession(emptySessionState('session:decision'));
  assert.equal(agentDecisionKey(projection), null);
  projection.pendingPlan = { planId: 'plan:review', revision: 1 };
  const key = agentDecisionKey(projection);
  assert.ok(key);
  projection.revision += 10;
  assert.equal(agentDecisionKey(projection), key, 'ordinary polling must not scroll the reader again');
  projection.pendingPlan.revision = 2;
  assert.notEqual(agentDecisionKey(projection), key);
  projection.pendingPlan = null;
  const reviewing = { runId: 'run:child', callId: 'call:A', approvalId: 'approval:A', preview: { approvalReviewer: 'agent' } };
  projection.pendingApproval = reviewing;
  projection.pendingApprovals = [reviewing];
  projection.run = { runId: reviewing.runId, status: 'running' };
  assert.equal(agentDecisionKey(projection), null, 'automatic review does not request a human reply');
  projection.run.status = 'waiting';
  assert.equal(agentDecisionKey(projection), null, 'an old run-level wait is not a handoff for A');
  const human = { runId: reviewing.runId, callId: 'call:B', approvalId: 'approval:B', preview: { approvalReviewer: 'user' } };
  projection.pendingApprovals = [reviewing, human];
  assert.equal(agentDecisionKey(projection), `approval:${human.approvalId}`, 'the Reader positions at the actual decision');
  projection.pendingApprovals = [{ ...reviewing, preview: { ...reviewing.preview, review: { decision: 'ask', reason: 'Human decision needed' } } }];
  assert.equal(agentDecisionKey(projection), `approval:${reviewing.approvalId}`, 'the final handoff for A is actionable');
});

test('a parent accepts changed child decision references at the same journal revision', async t => {
  const { emptySessionState, projectSession } = await import('../../../session-core/dist/index.js');
  const base = projectSession(emptySessionState('session:parent-pending'));
  const decision = { agentSessionId: 'session:child', displayName: 'Writer', runId: 'run:child',
    plan: { planId: 'plan:child', revision: 1 }, interactionIds: [] };
  let incoming = { ...base, pendingAgentDecisions: [decision] };
  installGuiFetch(t, (url) => {
    if (url.pathname === '/api/conversation/statuses') return Response.json({ ok: true, data: [] });
    assert.equal(url.pathname, `/api/conversation/sessions/${encodeURIComponent(base.sessionId)}/projection`, 'no child history is needed to show a pending entry');
    return Response.json({ ok: true, data: incoming });
  });
  const store = await loadGuiModelStore(t);
  store.setState({ sessionId: base.sessionId, projection: base });
  await store.getState().refresh();
  assert.deepEqual(store.getState().projection.pendingAgentDecisions, [decision]);
  incoming = base;
  await store.getState().refresh();
  assert.equal(store.getState().projection.pendingAgentDecisions, undefined, 'a replied decision disappears without fabricating a parent event');
  assert.equal(store.getState().projection.revision, base.revision);
});

test('child conversation details mount their canonical messages only when expanded', async t => {
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const { AgentConversationHistory } = await loadGuiModule(t, '/src/components/local-agent/AgentTasksPanel.tsx');
  const base = { name: 'Writer', language: 'en-US', onExpandedChange() {} };
  const closed = renderToStaticMarkup(createElement(AgentConversationHistory, { ...base, expanded: false,
    projection: { get timeline() { throw new Error('closed history must not be traversed'); },
      get assistantDraft() { throw new Error('closed draft must not be traversed'); } } }));
  assert.equal(closed, '');
  assert.equal(closed.includes('<article'), false);
  const projection = { messages: [
    { messageId: 'second', role: 'assistant', content: 'Second answer' },
    { messageId: 'first', role: 'user', content: 'First request' },
  ], narratives: [], timeline: [
    { kind: 'message', timelineId: 'timeline:1', messageId: 'first' },
    { kind: 'message', timelineId: 'timeline:2', messageId: 'second' },
  ], run: {runId:'run:child'}, assistantDraft: { runId:'run:child', turnId:'request:child', blocks: [
    { kind: 'narrative', streamId: 'draft:1', content: 'Live continuation' },
  ] } };
  Object.assign(projection, { narratives: [], plans: [], activities: [], interactions: [], sessionId: 'session:child' });
  const before = structuredClone(projection);
  const expanded = renderToStaticMarkup(createElement(AgentConversationHistory, { ...base, projection, expanded: true }));
  assert.ok(expanded.indexOf('First request') < expanded.indexOf('Second answer'));
  assert.match(expanded, /Live continuation/);
  assert.deepEqual(projection, before, 'presentation must not rewrite the Session projection');
});
