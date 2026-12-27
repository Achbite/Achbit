import assert from 'node:assert/strict';
import test from 'node:test';
import { decodeGuiProjection, loadGuiModule, loadGuiModules, installGuiFetch } from '../gui-projection-contract.mjs';
import { waitUntil } from '../../../session-core/tests/local-agent-fixtures.mjs';

test('historical file change content waits for its virtual row to become visible', async t => {
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const [{ ConversationVirtualRow }, { FileChanges }, { ConversationSessionScope }] = await loadGuiModules(t, [
    '/src/components/local-agent/ConversationVirtualRow.tsx', '/src/components/local-agent/FileChanges.tsx',
    '/src/components/local-agent/ConversationSessionScope.tsx',
  ]);
  const activities = [{ tool: { recordId: 'record:history', fileChanges: [{ workspaceId: 'workspace:session',
    path: 'history.txt', kind: 'create', before: { exists: false }, after: { exists: true, sizeBytes: 5 } }] } }];
  let mounts = 0;
  const render = eager => renderToStaticMarkup(createElement(ConversationSessionScope.Provider, { value: 'session:history' },
    createElement(ConversationVirtualRow, { rowKey: 'run:history:file-changes', eager,
      virtualizer: { layout: () => ({ height: 80, state: new Map() }) }, children: () => {
        mounts++; return createElement(FileChanges, { activities });
      } })));
  const offscreen = render(false);
  assert.equal(mounts, 0);
  assert.match(offscreen, /data-conversation-anchor="run:history:file-changes"/);
  assert.equal(offscreen.includes('history.txt'), false);
  const visible = render(true);
  assert.equal(mounts, 1);
  assert.match(visible, /history\.txt/);
});

test('resource notifications use explicit references and preserve stream failures', async (t) => {
  const { watchResources } = await loadGuiModule(t, '/src/services/conversationResources.ts');
  const reference = { fileGrant: { authorityId: 'grant:selected', access: 'read', index: 0 }, logicalPath: '' };
  installGuiFetch(t, (url, init) => {
    assert.equal(url.pathname, '/api/conversation/sessions/session%3Afiles/resources/watch');
    assert.deepEqual(JSON.parse(init.body), { resources: [reference] });
    return new Response('event: ready\ndata: {"indices":[0]}\n\nevent: change\ndata: {"indices":[0]}\n\nevent: error\ndata: {"message":"watch failed"}\n\n', { headers: { 'Content-Type': 'text/event-stream' } });
  });
  const changes = [];
  await assert.rejects(watchResources('session:files', [reference], new AbortController().signal, indices => changes.push(indices)), /watch failed/);
  assert.deepEqual(changes, [[0], [0]]);
});

test('GUI hosted search projections preserve omitted action and reject invalid action values', async () => {
  const { emptySessionState, projectSession } = await import('../../../session-core/dist/index.js');
  const projection = projectSession(emptySessionState('session:hosted-action'));
  const hosted = { providerCallId: 'ws_omitted', providerToolType: 'web_search' };
  projection.assistantDraft = { runId: 'run:search', turnId: 'turn:search', blocks: [
    { outputIndex: 0, kind: 'providerHosted', ...hosted, status: 'completed' },
  ] };
  projection.activities = [{ activityId: 'activity:search', kind: 'providerHosted', status: 'completed',
    label: 'web.search', runId: 'run:search', sequence: 1, providerHosted: hosted }];
  projection.revision = 1;
  projection.timeline = [{ kind: 'toolGroup', timelineId: 'timeline:search', sequence: 1,
    providerRequestId: 'request:search', activityIds: ['activity:search'] }];
  assert.deepEqual(await decodeGuiProjection(projection), projection);
  const explicit = structuredClone(projection);
  explicit.assistantDraft.blocks[0].action = { type: 'search', queries: ['compiler release'] };
  explicit.activities[0].providerHosted.action = structuredClone(explicit.assistantDraft.blocks[0].action);
  assert.deepEqual(await decodeGuiProjection(explicit), explicit);
  for (const select of [p => p.assistantDraft.blocks[0], p => p.activities[0].providerHosted]) {
    for (const invalid of [null, 'search', []]) {
      const malformed = structuredClone(projection);
      select(malformed).action = invalid;
      await assert.rejects(decodeGuiProjection(malformed), /conversation_projection_invalid/);
    }
  }
});

test('tool groups and nested details keep manual disclosure across output and settlement', async t => {
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const [{ ToolActivityGroup }, { ConversationVirtualRow }, { hostedEntryKey }] = await loadGuiModules(t, [
    '/src/components/local-agent/ToolActivityDetails.tsx', '/src/components/local-agent/ConversationVirtualRow.tsx', '/src/components/local-agent/conversationItems.ts',
  ]);
  const layout = {state:new Map()};
  const activities = ['A','B','C'].map((id,index) => ({activityId:id,runId:'run:manual',callId:id,sequence:index+1,
    kind:'tool',status:'active',label:id,startedAt:String(Date.now()),
    liveOutput:{stdout:`${id} output`,stderr:'',stdoutBytes:8,stderrBytes:0,truncated:false},
    tool:{operation:'process',resources:[]}}));
  const render = (hosted = false) => renderToStaticMarkup(createElement(ConversationVirtualRow, {
    rowKey:'manual-tools', eager:true, virtualizer:{layout:()=>layout}, children:()=>hosted
      ? createElement(ToolActivityGroup, {activities:[], hostedDraft:{type:'providerHostedGroup', runId:'run:manual',turnId:'request:manual',blocks:activities.slice(0,2).map((a,index)=>({kind:'providerHosted',
        providerCallId:a.callId,providerToolType:'web_search',status:'completed',outputIndex:index,
        ...(index === 0 ? {} : {action:{query:a.label}})}))},language:'en-US',onExpand(){},onOpenWorkspaceResource(){}})
      : createElement(ToolActivityGroup,{activities,language:'en-US',onExpand(){},onOpenWorkspaceResource(){}}),
  }));
  assert.equal(render().includes('tool-entry-heading'),false);
  layout.state.set('tool-group:expanded',true);
  assert.equal((render().match(/tool-entry-heading/g)||[]).length,3);
  assert.equal(render().includes('<pre>'),false);
  layout.state.set('tool:C:expanded',true);
  assert.match(render(), /C output/);
  assert.equal(render().includes('A output'),false);
  activities[2].liveOutput.stdout = 'C second output';
  assert.match(render(), /C second output/);
  activities[2].status = 'failed';
  delete activities[2].liveOutput;
  activities[2].tool.error = {code:'exit_nonzero',message:'original failure'};
  assert.match(render(), /original failure/);
  assert.equal(layout.state.get('tool-group:expanded'),true);
  assert.equal(layout.state.get('tool:C:expanded'),true);
  layout.state.set('tool-group:expanded',false);
  assert.equal(render().includes('original failure'),false);
  assert.equal(render(true).includes('tool-entry-heading'),false);
  layout.state.set('tool-group:expanded',true);
  assert.equal((render(true).match(/tool-entry-heading/g)||[]).length,2);
  layout.state.set(`hosted:${hostedEntryKey('run:manual','request:manual','A')}:expanded`,true);
  assert.match(render(true), /<code>A<\/code>/);
  assert.match(render(true), /<code>web_search<\/code>/);
});

test('settled managed processes render stored output without live output', async t => {
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const [{ ToolActivityGroup }, { ConversationVirtualRow }] = await loadGuiModules(t, [
    '/src/components/local-agent/ToolActivityDetails.tsx', '/src/components/local-agent/ConversationVirtualRow.tsx',
  ]);
  const layout = { state: new Map([['tool-group:expanded', true], ['tool:managed:expanded', true]]) };
  const activity = {
    activityId: 'managed', runId: 'run:managed', callId: 'call:managed', sequence: 1,
    kind: 'tool', status: 'completed', label: 'bash', startedAt: '1',
    tool: { operation: 'bash', resources: [], process: {
      jobId: 'job:managed', command: 'make build',
      output: { stdout: 'Build finished', stderr: 'Build warning', stdoutBytes: 14, stderrBytes: 13, truncated: false },
      result: { exitCode: 0, durationMs: 100, timedOut: false },
    } },
  };
  const html = renderToStaticMarkup(createElement(ConversationVirtualRow, {
    rowKey: 'managed-output', eager: true, virtualizer: { layout: () => layout },
    children: () => createElement(ToolActivityGroup, {
      activities: [activity], language: 'en-US', onExpand() {}, onOpenWorkspaceResource() {},
    }),
  }));
  assert.match(html, /Build finished/);
  assert.match(html, /Build warning/);
  assert.doesNotMatch(html, /No output yet/);
});


test('an archived foreground Host cleanup failure expands with its recorded streams and duration', async t => {
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const [{ ToolActivityGroup }, { ConversationVirtualRow }] = await loadGuiModules(t, [
    '/src/components/local-agent/ToolActivityDetails.tsx', '/src/components/local-agent/ConversationVirtualRow.tsx']);
  const host = { executionScope: 'host', commandOutcome: 'exited', exitCode: 7, tempCleanup: 'failed',
    stdout: 'archived standard output', stderr: 'archived standard error', durationMs: 37, truncated: true };
  const activity = { activityId: 'historical', kind: 'tool', status: 'failed', label: 'bash',
    tool: { operation: 'bash', resources: [], shell: { command: 'fixture', executionScope: 'host', cwd: '.', terminal: false, host } } };
  const layout = { state: new Map([['tool-group:expanded', true]]) };
  const render = () => renderToStaticMarkup(createElement(ConversationVirtualRow, {
    rowKey: 'host-history', eager: true, virtualizer: { layout: () => layout },
    children: () => createElement(ToolActivityGroup, { activities: [activity], language: 'zh-CN', onExpand() {}, onOpenWorkspaceResource() {} }),
  }));
  assert.doesNotMatch(render(), /archived standard/);
  layout.state.set('tool:historical:expanded', true);
  const html = render();
  for (const text of [host.stdout, host.stderr, '37 ms', '临时目录清理失败']) assert.ok(html.includes(text), text);
  delete host.durationMs;
  delete host.stdout;
  delete host.stderr;
  assert.doesNotMatch(render(), /0 ms|37 ms|<pre>/);
});

test('mixed tool results keep the group neutral and retain the original failure in details', async t => {
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const [{ ToolActivityGroup }, { ConversationVirtualRow }] = await loadGuiModules(t, [
    '/src/components/local-agent/ToolActivityDetails.tsx', '/src/components/local-agent/ConversationVirtualRow.tsx']);
  const layout = { state: new Map() };
  const activities = ['completed', 'failed'].map((status, index) => ({ activityId: String(index), runId: 'run:mix',
    kind: 'tool', status, label: 'browser.page', tool: { operation: 'browser.page', resources: [],
      ...(status === 'failed' ? { error: { code: 'native_browser_page_not_visible', message: 'reason=covered' } } : {}) } }));
  const render = () => renderToStaticMarkup(createElement(ConversationVirtualRow, { rowKey: 'mixed', eager: true,
    virtualizer: { layout: () => layout }, children: () => createElement(ToolActivityGroup, { activities, language: 'zh-CN', onExpand() {}, onOpenWorkspaceResource() {} }) }));
  assert.doesNotMatch(render(), /失败|reason=covered/);
  assert.match(render(), /2/);
  layout.state.set('tool-group:expanded', true); layout.state.set('tool:1:expanded', true);
  assert.match(render(), /reason=covered/);
  assert.match(render(), /失败/);
});

test('browser geometry clips to the viewport rather than shifting a full-width surface', async t => {
  const { clippedBrowserBounds } = await loadGuiModule(t, '/src/components/local-agent/nativeBrowserLayout.ts');
  assert.deepEqual(clippedBrowserBounds({ x: -20, y: 50, width: 900, height: 600 }, 800, 620), { x: 0, y: 50, width: 800, height: 570 });
  assert.deepEqual(clippedBrowserBounds({ x: 250, y: 120, width: 950, height: 580 }, 1200, 700), { x: 250, y: 120, width: 950, height: 580 });
});

test('browser page subscription retains updates during the initial snapshot and releases its listener', async t => {
  const previousWindow = globalThis.window, previousDocument = globalThis.document;
  t.after(() => { globalThis.window = previousWindow; globalThis.document = previousDocument; });
  let receive, resolveList, unsubscribed = 0;
  const snapshots = [], commands = [];
  globalThis.document = { documentElement: { dataset: { product: 'achbit-gui' } } };
  globalThis.window = { location: { protocol: 'achbit-gui:', hostname: 'localhost' }, __TAURI__: {
    core: { invoke: async (command, input) => {
      commands.push({ command, input });
      assert.ok(receive, 'events must be subscribed before requesting the snapshot');
      return new Promise(resolve => { resolveList = resolve; });
    } },
    event: { listen: async (_, listener) => { receive = listener; return () => { unsubscribed++; receive = null; }; } },
  } };
  const { watchNativePages } = await loadGuiModule(t, '/src/services/nativeBrowser.ts');
  const binding = { hostInstanceId: 'host:reader', windowLabel: 'main', sessionId: 'session:reader' };
  const page = (previewId, status = 'ready') => ({ ...binding, previewId, status, url: 'file:///preview.html' });
  const ready = watchNativePages(binding, pages => snapshots.push(pages));
  await waitUntil(() => Boolean(resolveList));
  receive({ payload: page('closed', 'closed') });
  receive({ payload: page('new', 'loading') });
  receive({ payload: { ...page('original'), control: { activeRuns: [] } } });
  receive({ payload: { ...page('foreign'), sessionId: 'session:other' } });
  resolveList({ pages: [page('closed'), { ...page('original'), control: { activeRuns: ['run:a'] } }] });
  const dispose = await ready;
  t.after(() => { if (receive) dispose(); });
  assert.deepEqual(snapshots.at(-1).map(page => [page.previewId, page.status]), [['original', 'ready'], ['new', 'loading']]);
  assert.deepEqual(snapshots.at(-1).find(page => page.previewId === 'original').control.activeRuns, [],
    'a completed run received during the initial snapshot cannot leave a stale control indicator');
  receive({ payload: { ...page('original'), control: { activeRuns: ['run:a', 'run:b'] } } });
  receive({ payload: { ...page('original'), control: { activeRuns: ['run:b'] } } });
  assert.deepEqual(snapshots.at(-1).find(page => page.previewId === 'original').control.activeRuns, ['run:b']);
  receive({ payload: page('new') });
  assert.equal(snapshots.at(-1).find(page => page.previewId === 'new').status, 'ready');
  receive({ payload: page('original', 'closed') });
  assert.deepEqual(snapshots.at(-1).map(page => page.previewId), ['new']);
  assert.deepEqual(commands[0], { command: 'achbit_browser_command', input: { binding, input: { action: 'list' } } });
  dispose();
  assert.equal(unsubscribed, 1);
  assert.equal(receive, null);
});

test('Reader discovers Agent pages while preserving manual selection and panel state', async t => {
  const { reconcileReaderPages } = await loadGuiModule(t, '/src/components/local-agent/readerState.ts');
  const page = previewId => ({ previewId, sessionId: 'session:reader', status: 'ready', url: `file:///${previewId}.html` });
  const file = { id: 'file:source', target: { kind: 'file', path: '/source.ts' } };
  const initial = { sessionId: 'session:reader', tabs: [file], activeId: file.id, visible: false, expanded: false };
  const discovered = reconcileReaderPages(initial, [page('preview-1'), { ...page('other'), sessionId: 'session:other' }]);
  assert.deepEqual(discovered.tabs.map(tab => tab.id), ['file:source', 'browser:preview-1']);
  assert.equal(discovered.activeId, file.id);
  assert.equal(discovered.visible, false);
  const selected = { ...discovered, activeId: 'browser:preview-1', visible: true, expanded: true };
  const updated = reconcileReaderPages(selected, [page('preview-1'), page('preview-20')]);
  assert.equal(updated.activeId, 'browser:preview-1');
  assert.equal(updated.expanded, true);
  assert.deepEqual(updated.tabs.map(tab => tab.id), ['file:source', 'browser:preview-1', 'browser:preview-20']);
  const closed = reconcileReaderPages(updated, [page('preview-20')]);
  assert.equal(closed.activeId, null, 'a closed page is not silently replaced by another one');
  const empty = { ...initial, tabs: [], activeId: null };
  assert.equal(reconcileReaderPages(empty, [page('preview-20')], { kind: 'browser', previewId: 'preview-20' }).activeId, 'browser:preview-20');
  assert.equal(reconcileReaderPages(empty, [page('preview-20')], { kind: 'browser', previewId: 'closed' }).activeId, null);
});

test('queued tools and permission review never claim that execution has started', async (t) => {
  const [{ toolActivitySummary, toolGroupSummary, ToolActivityGroup }, { ApprovalActivity }, { ApprovalOperationDetails }, { ConversationVirtualRow }] = await loadGuiModules(t, [
    '/src/components/local-agent/ToolActivityDetails.tsx', '/src/components/local-agent/ApprovalActivity.tsx',
    '/src/components/local-agent/ApprovalOperationDetails.tsx', '/src/components/local-agent/ConversationVirtualRow.tsx',
  ]);
  const tool = { activityId: 'tool:queued', kind: 'tool', status: 'requested', label: 'bash', runId: 'run:test', sequence: 1,
    tool: { operation: 'bash', resources: [], shell: { command: 'git status', cwd: '/project', executionScope: 'workspace', terminal: false } } };
  for (const status of ['requested', 'waiting', 'active']) {
    assert.equal(toolActivitySummary({ ...tool, status }, 'zh-CN'), 'git status');
  }
  const mixed = toolGroupSummary([{ ...tool, status: 'active' }, tool, tool, tool], 'zh-CN');
  assert.equal(mixed, '运行命令', 'a mixed group describes commands without counts or a claim that queued calls have run');
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const renderApproval = reviewing => renderToStaticMarkup(createElement(ApprovalActivity, {
    activity: { ...tool, kind: 'approval', status: 'waiting' }, pending: true, reviewing, language: 'zh-CN', onExpand() {},
  }));
  assert.match(renderApproval(true), /模型正在审查权限/);
  assert.match(renderApproval(false), /等待你决定/);
  const history = approvalRecovery => renderToStaticMarkup(createElement(ConversationVirtualRow, {
    rowKey: 'permissions', eager: true, virtualizer: { layout: () => ({ state: new Map([['tool-group:expanded', true]]) }) },
    children: () => createElement(ToolActivityGroup, {
      run: { runId: tool.runId, status: 'waiting', approvalRecovery }, language: 'zh-CN',
      pendingApproval: { runId: tool.runId, callId: 'call:one' },
      activities: [{ ...tool, callId: 'call:one' }, { ...tool, callId: 'call:one', activityId: 'approval:one', kind: 'approval' }],
    }),
  }));
  assert.match(history(), /待授权.*等待你决定/);
  const detached = history('reassess');
  assert.doesNotMatch(detached, /待授权|等待你决定|等待授权|排队中/);
  assert.match(detached, /git status.*未处理/);
  const details = renderToStaticMarkup(createElement(ApprovalOperationDetails, { language: 'zh-CN', preview: {
    summary: 'Inspect git status', effects: ['shell'], logicalTargets: ['workspace'],
    operation: { toolName: 'bash', arguments: { command: 'git status' }, workspaceRoot: '/project', executionScope: 'workspace' },
  } }));
  assert.match(details, /git status/);
  assert.match(details, /\/project/);
  assert.match(details, /workspace/);
});

test('failure details count retries within each model request and retain source links', async (t) => {
  const [{ groupProviderAttempts, RunFailureDetails, RunFailureDiagnostics }, { SourceReferences }] = await loadGuiModules(t, [
    '/src/components/local-agent/RunFailureDetails.tsx', '/src/components/local-agent/SourceReferences.tsx',
  ]);
  const attempts = Array.from({ length: 6 }, (_, index) => ({ providerRequestId: `request:${index}`, providerAttemptId: `attempt:${index}`,
    attempt: 1, purpose: index === 2 ? 'approvalReview' : 'agent', phase: index === 5 ? 'failed' : 'completed' }));
  assert.equal(groupProviderAttempts(attempts).length, 6);
  assert.equal(groupProviderAttempts(attempts).reduce((sum, group) => sum + group.retries, 0), 0);
  const repeated = [...attempts, { ...attempts[5], providerAttemptId: 'attempt:retry', attempt: 2 }];
  assert.equal(groupProviderAttempts(repeated).at(-1).retries, 1);
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const error = { code: 'provider_failed', message: 'Original upstream message' };
  const projection = {
    sessionId: 'session:failure', run: { runId: 'run:test', status: 'failed' }, terminalError: error, providerAttempts: attempts,
    failureSnapshot: { revision: 1, phase: 'provider', error, providerRequestId: 'request:5', providerAttemptIds: attempts.map(a => a.providerAttemptId), toolRecordIds: [], pendingCallIds: [] },
  };
  const html = renderToStaticMarkup(createElement(RunFailureDetails, { language: 'zh-CN', onError() {}, projection }));
  assert.match(html, /Original upstream message/);
  assert.doesNotMatch(html, /local-agent__continuity-details/);
  const details = renderToStaticMarkup(createElement(RunFailureDiagnostics, { language: 'zh-CN', projection }));
  assert.match(details, /6 个模型请求，发送 6 次/);
  assert.match(details, /权限审查/);
  assert.doesNotMatch(details, /重试 6 次/);
  for (const language of ['zh-CN', 'en-US']) {
    const cancelled = renderToStaticMarkup(createElement(RunFailureDetails, { language, onError() {}, projection: {
      sessionId: 'session:cancelled', run: { runId: 'run:cancelled', status: 'cancelled' }, terminalError: null,
      providerAttempts: [{ ...attempts[0], phase: 'failed', error: { code: 'agent_loop_failed', message: 'user_cancelled' } }],
    } }));
    assert.equal(cancelled, '', 'normal cancellation does not create an error or recovery panel');
    const cleanupFailure = renderToStaticMarkup(createElement(RunFailureDetails, { language, onError() {}, projection: {
      sessionId: 'session:cleanup', run: { runId: 'run:cleanup', status: 'releaseFailed' }, providerAttempts: [],
      terminalError: { code: 'cleanup_failed', message: 'Original cleanup failure',
        diagnostics: { source: 'session', phase: 'loop', category: 'internal', retryable: false, causes: [], stopReason: 'user_cancelled' } },
    } }));
    assert.match(cleanupFailure, /Original cleanup failure/u);
  }
  const source = renderToStaticMarkup(createElement(SourceReferences, { language: 'zh-CN', references: {
    citations: [{ title: 'Actual documentation', url: 'https://example.test/docs' }], unresolved: true,
  } }));
  assert.match(source, /href="https:\/\/example.test\/docs"/);
  assert.match(source, /Actual documentation/);
  assert.match(source, /部分引用来源未返回/);
});
