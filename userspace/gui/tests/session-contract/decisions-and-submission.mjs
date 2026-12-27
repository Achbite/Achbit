import assert from 'node:assert/strict';
import test from 'node:test';
import { InMemoryCommandJournal } from '../../../session-core/tests/support/memoryJournal.mjs';
import { SessionService } from '../../../session-core/dist/index.js';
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
  completedExecutionReply,
  providerEvent,
  messageCommand,
  createSession,
  readEvents,
  waitForProjection,
  waitUntil,
} from '../../../session-core/tests/local-agent-fixtures.mjs';

test('composer submission receipts preserve newer text and retain the complete failed draft', async (t) => {
  const { submitComposerState, emptyComposerState } = await loadGuiModule(t, '/src/components/local-agent/composerSubmission.ts');
  const original = { ...emptyComposerState(), draft: 'First request',
    pastedTexts: [{ inputId: 'paste:one', text: 'Complete pasted content', expanded: false,
      browserReview: { previewId: 'preview:one', screenshot: '/project/capture.png', annotation: {
        id: 'annotation:one', mode: 'element', url: 'https://example.test', title: 'Example', selector: 'h1', text: 'Heading',
        rect: { x: 10, y: 20, width: 120, height: 40 }, viewport: { width: 800, height: 600, scrollX: 0, scrollY: 0 }, comment: '调整标题间距',
      } } }],
    filesystemPaths: [{ path: '/project/one.txt', kind: 'file' }, { path: '/project/capture.png', kind: 'file' }],
    pluginSelections: [{ selectionId: 'selection:one', uri: 'plugin://example@1', label: 'Example' }] };
  for (const fails of [false, true]) {
    let current = original;
    const retained = [];
    let complete;
    const pending = new Promise((resolve, reject) => { complete = () => fails ? reject(new Error('command failed')) : resolve(); });
    const submission = submitComposerState('session:one', original, {
      read: () => current,
      write: (key, value) => { assert.equal(key, 'session:one'); current = value; },
      retainFailed: (key, value) => retained.push({ key, value }),
      send: () => pending,
    });
    assert.deepEqual(current, emptyComposerState(), 'the submitted text and attachments move together');
    current = { ...emptyComposerState(), draft: 'Second request', filesystemPaths: [{ path: '/project/two.txt', kind: 'file' }] };
    complete();
    assert.equal(await submission, !fails);
    assert.equal(current.draft, 'Second request');
    assert.equal(current.filesystemPaths[0].path, '/project/two.txt');
    assert.deepEqual(retained, fails ? [{ key: 'session:one', value: original }] : []);
  }
  let current = original;
  await submitComposerState('session:one', original, {
    read: () => current, write: (_key, value) => { current = value; },
    retainFailed: () => assert.fail('an untouched composer restores in place'),
    send: async () => { throw new Error('rejected'); },
  });
  assert.deepEqual(current, original);
});

test('artifact delivery waits for final text display and keeps historical or interrupted output available', async (t) => {
  const { conversationDisplay } = await loadGuiModule(t, '/src/components/local-agent/conversationDisplay.ts');
  const artifacts = [{ artifactId: 'image:old', runId: 'run:old', presentationRunId: 'run:old' }, { artifactId: 'image:new', runId: 'run:new', presentationRunId: 'run:new' }];
  const resources = [...artifacts, { artifactId: 'image:observation', runId: 'run:old' }];
  const projection = { run: { runId: 'run:new', status: 'running' }, messages: [], timeline: [], artifacts: resources, deliverables: artifacts,
    assistantDraft: { runId: 'run:new', blocks: [{ content: 'Still writing' }] } };
  const live = new Set(['run:new']);
  const shown = new Map();
  assert.deepEqual(conversationDisplay(projection, live, shown).artifacts, [artifacts[0]]);
  const committed = { ...projection, assistantDraft: null, run: { ...projection.run, status: 'completed' },
    messages: [{ messageId: 'final', runId: 'run:new', role: 'assistant', content: 'The complete final answer.' }],
    timeline: [{ kind: 'message', messageId: 'final', streamId: 'stream:final' }],
  };
  shown.set('stream:final', 'The complete');
  assert.deepEqual(conversationDisplay(committed, live, shown).artifacts, [artifacts[0]], 'settlement must not skip the UI display buffer');
  assert.deepEqual(conversationDisplay({ ...committed, run: { runId: 'run:next', status: 'running' } }, live, shown).artifacts,
    [artifacts[0]], 'starting the next run does not bypass the previous answer display');
  shown.set('stream:final', 'The complete final answer.');
  assert.deepEqual(conversationDisplay(committed, live, shown).artifacts, artifacts);
  assert.deepEqual(conversationDisplay({ ...committed, run: { ...committed.run, status: 'releasing' } }, live, shown).artifacts, [artifacts[0]], 'showing text does not invent a settled run');
  assert.deepEqual(conversationDisplay(committed, new Set(), new Map()).artifacts, artifacts, 'settled history does not replay a reveal animation');
  const interrupted = { ...projection, assistantDraft: null, run: { ...projection.run, status: 'cancelled' } };
  assert.deepEqual(conversationDisplay(interrupted, live, shown).artifacts, artifacts, 'actual output is retained after cancellation without a final answer');
  assert.deepEqual(projection.artifacts, resources, 'observations remain archived without becoming deliverables');
});

test('pending approvals sit above the ordinary input and preserve its separate draft', async (t) => {
  const previousSelf = globalThis.self;
  globalThis.self = {};
  t.after(() => { if (previousSelf === undefined) delete globalThis.self; else globalThis.self = previousSelf; });
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const [{ ConversationComposer }, { StoppedRunStatus }] = await loadGuiModules(t, [
    '/src/components/local-agent/ConversationComposer.tsx', '/src/components/local-agent/RunFailureDetails.tsx',
  ]);
  const composer = {
    pendingApproval: { approvalId: 'approval:one', preview: { summary: 'Write the requested file', effects: [], logicalTargets: [] } },
    projection: { contextCompositions:[], queuedInputs: [{ commandId: 'queued:one', text: 'Keep the public API unchanged', status: 'queued', filesystemReferences: [] }] },
    recoveredContent: { filesystemReferences: [], guidanceReferences: [], restoredInputIds: [] },
    profiles: [], selectedProfileId: null, draft: 'Second request', pastedTexts: [], pastedImages: [], failedDrafts: [],
    pendingFilesystemPaths: [], pluginSelections: [], filteredPlugins: [], commandSuggestions: [], showStopAction: false, canSend: false, submitting: true,
    textareaRef: { current: null }, respondApproval() {},
  };
  const html = renderToStaticMarkup(createElement(ConversationComposer, { language: 'zh-CN', composer, uiActionError: null }));
  assert.match(html, /Write the requested file/);
  assert.match(html, /Write the requested file[\s\S]*<textarea[^>]*>Second request<\/textarea>/);
  assert.equal((html.match(/<textarea\b/g) ?? []).length, 1);
  assert.doesNotMatch(html, /composer.controls.show-message/);
  assert.doesNotMatch(html, /aria-label="发送"/);
  assert.match(html, /data-ui-action="composer.controls.submit"[^>]*aria-label="提交中"[^>]*disabled/);
  assert.match(html, /aria-label="拒绝" aria-keyshortcuts="Escape"/);
  assert.match(html, /aria-label="允许" aria-keyshortcuts="Enter"/);
  const resumed = renderToStaticMarkup(createElement(ConversationComposer, { language: 'zh-CN', composer: { ...composer, pendingApproval: null }, uiActionError: null }));
  assert.match(resumed, /<textarea[^>]*>Second request<\/textarea>/);
  const retry = renderToStaticMarkup(createElement(ConversationComposer, { language: 'zh-CN', composer: { ...composer, pendingApproval: null,
    projection: { ...composer.projection, run: { runId: 'run:one', status: 'cancelled', approvalRecovery: 'retry' } },
  }, uiActionError: null }));
  assert.match(retry, /composer.controls.retry-reassess[\s\S]*重新检查并继续[\s\S]*<textarea[^>]*>Second request<\/textarea>/);
  assert.doesNotMatch(retry, /composer.decision.(allow|deny|stop-run)/);
  const stopped = approvalRecovery => renderToStaticMarkup(createElement(StoppedRunStatus, {
    language: 'zh-CN', projection: { run: { status: 'cancelled', approvalRecovery } },
  }));
  assert.match(stopped(), /已停止.*继续/);
  assert.match(stopped('retry'), /已停止/);
  assert.doesNotMatch(stopped('retry'), /继续/);
  const browser = renderToStaticMarkup(createElement(ConversationComposer, { language: 'zh-CN', composer: { ...composer,
    pendingApproval: { ...composer.pendingApproval, preview: { ...composer.pendingApproval.preview, authorizationScope: 'sessionBrowser' } },
  }, uiActionError: null }));
  assert.match(browser, /允许当前对话使用内置浏览器/);
  assert.match(browser, /aria-label="允许本会话"/);
  const runPreview = { ...composer.pendingApproval.preview, authorizationScope: 'runHostShell', authorizationScopes: ['runCommand', 'sessionCommand', 'runHostShell', 'sessionHostShell'], authorizationContext: { workspaceId: 'workspace:one', workspaceRoot: '/project' } };
  const run = renderToStaticMarkup(createElement(ConversationComposer, { language: 'zh-CN', composer: { ...composer,
    pendingApproval: { ...composer.pendingApproval, preview: runPreview },
  }, uiActionError: null }));
  assert.match(run, /<button[^>]*data-ui-action="composer.decision.allow-session"[^>]*aria-label="本会话允许 Host Shell" title="本会话允许 Host Shell"[^>]*>本会话允许<\/button>/);
  assert.match(run, /aria-label="仅允许本次" aria-keyshortcuts="Enter"/);
  assert.match(run, /<button[^>]*data-ui-action="composer.decision.allow-host-run"[^>]*aria-label="本次任务允许 Host Shell" title="本次任务允许 Host Shell"[^>]*>本任务允许<\/button>/);
  assert.doesNotMatch(run, /<option value="(?:runCommand|sessionHostShell)"/);
  const perCall = renderToStaticMarkup(createElement(ConversationComposer, { language: 'zh-CN', composer: { ...composer,
    pendingApproval: { ...composer.pendingApproval, preview: { ...runPreview, authorizationScopes: [] } },
  }, uiActionError: null }));
  assert.doesNotMatch(perCall, /允许本轮|允许本会话|本会话允许|本任务允许|composer\.decision\.allow-(?:host-run|session)/);
  assert.match(perCall, /aria-label="仅允许本次" aria-keyshortcuts="Enter"/);
  const { emptySessionState, projectSession } = await import('../../../session-core/dist/index.js');
  const wire = projectSession(emptySessionState('session:browser-wire'));
  wire.pendingApproval = { ...composer.pendingApproval, runId: 'run:browser', callId: 'call:browser', sequence: 3,
    createdAt: '2026-09-16T00:00:00Z', preview: { ...composer.pendingApproval.preview, authorizationScope: 'sessionBrowser' },
  };
  assert.deepEqual(await decodeGuiProjection(wire), wire, 'explicit scope survives the strict GUI wire decoder');
  wire.pendingApproval.preview = runPreview;
  assert.deepEqual(await decodeGuiProjection(wire), wire, 'run grant and Kernel context survive the GUI decoder');
  wire.pendingApproval.preview = { ...runPreview, reviewPolicy: { subject: 'shell', mode: 'ask', reviewGrant: 'thisCallOnly' },
    revalidation: { authorityId: 'authority:previous', reason: 'revoked' } };
  assert.deepEqual(await decodeGuiProjection(wire), wire, 'Kernel policy and revalidation facts survive the strict GUI decoder');
  const invalidRevalidation = structuredClone(wire);
  invalidRevalidation.pendingApproval.preview.revalidation.reason = 'invented';
  await assert.rejects(decodeGuiProjection(invalidRevalidation), /conversation_projection_invalid/);
  const invalidScope = structuredClone(wire);
  invalidScope.pendingApproval.preview.authorizationScope = 'unknown';
  await assert.rejects(decodeGuiProjection(invalidScope), /conversation_projection_invalid/);
  assert.match(html, /等待加入当前任务/);
  assert.match(html, /Keep the public API unchanged/);
});

test('questions use a dedicated answer and Plan revisions retain one primary action', async (t) => {
  const previousSelf = globalThis.self;
  globalThis.self = {};
  t.after(() => { if (previousSelf === undefined) delete globalThis.self; else globalThis.self = previousSelf; });
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const { ConversationComposer } = await loadGuiModule(t, '/src/components/local-agent/ConversationComposer.tsx');
  const base = { recoveredContent: { filesystemReferences: [], guidanceReferences: [], restoredInputIds: [] },
    profiles: [], selectedProfileId: null, draft: '保留构建配置', pastedTexts: [], pastedImages: [], failedDrafts: [],
    pendingFilesystemPaths: [], pluginSelections: [], filteredPlugins: [], commandSuggestions: [], textareaRef: { current: null },
    canSend: true, showStopAction: false, textDecision: true, readInteractionDraft: () => '问题的回答' };
  for (const decision of [
    { textDecision: false, pendingInteraction: { interactionId: 'question:one', prompt: '需要保留什么？', allowFreeform: true, options: [] } },
    { pendingPlan: { planId: 'plan:one', revision: 1, title: '清理工作区', summary: '清理已确认文件，保留构建配置。' } },
  ]) {
    const html = renderToStaticMarkup(createElement(ConversationComposer, {
      language: 'zh-CN', composer: { ...base, ...decision }, uiActionError: null,
    }));
    assert.equal((html.match(/<textarea\b/g) ?? []).length, decision.pendingPlan ? 1 : 2);
    const primary = html.match(/<button\b[^>]*data-ui-action="composer\.controls\.submit"[^>]*>/g) ?? [];
    assert.equal(primary.length, 1);
    assert.match(primary[0], decision.pendingPlan ? /aria-label="提交修改意见"/ : /aria-label="发送"/);
    const replies = html.match(/<button\b[^>]*data-ui-action="composer\.question\.submit"[^>]*>/g) ?? [];
    assert.equal(replies.length, decision.pendingInteraction ? 1 : 0);
    if (decision.pendingInteraction) {
      assert.match(html, /问题的回答<\/textarea>[\s\S]*保留构建配置<\/textarea>/);
      assert.equal((html.match(/<textarea\b[^>]*aria-label="回答"/g) ?? []).length, 1);
      assert.equal((html.match(/<button[^>]+type="submit"/g) ?? []).length, 1);
      assert.match(replies[0], /type="submit"/);
      assert.match(replies[0], /aria-label="回答"/);
      assert.match(html, /<button[^>]*data-ui-action="composer\.question\.close"[^>]*aria-label="跳过"[^>]*>跳过<\/button>/);
    } else {
      assert.match(html, /aria-label="关闭方案确认"/);
    }
    const primaryLabel = decision.pendingPlan ? '提交修改意见' : '回答';
    assert.equal((html.match(/<button\b[^>]*>/g) ?? []).filter(tag => tag.includes(`aria-label="${primaryLabel}"`)).length, 1);
    assert.match(html, /保留构建配置<\/textarea>/);
    assert.doesNotMatch(html, /aria-label="停止当前运行"/);
    const secondary = decision.pendingPlan ? '<span>取消并停止</span>' : 'title="跳过"';
    assert.equal(html.split(secondary).length - 1, 1);
  }
  const running = renderToStaticMarkup(createElement(ConversationComposer, {
    language: 'zh-CN', composer: { ...base, textDecision: false, draft: '', canSend: false, showStopAction: true }, uiActionError: null,
  }));
  assert.match(running, /aria-label="停止当前运行"/);
  const editing = renderToStaticMarkup(createElement(ConversationComposer, {
    language: 'zh-CN', composer: { ...base, textDecision: false }, uiActionError: null,
  }));
  assert.match(editing, /保留构建配置<\/textarea>/);
  assert.match(editing, /aria-label="发送"/);
  assert.doesNotMatch(editing, /aria-label="停止当前运行"/);
  const plan = renderToStaticMarkup(createElement(ConversationComposer, { language: 'zh-CN', uiActionError: null,
    composer: { ...base, draft: '', canSend: false, pendingPlan: { planId: 'plan:one', revision: 1, title: '清理工作区', summary: '清理已确认文件，保留构建配置。' } },
  }));
  assert.equal((plan.match(/<textarea\b/g) ?? []).length, 1);
  assert.match(plan, />确认执行<\/b>/);
  assert.match(plan, /<button[^>]*aria-label="提交修改意见"[^>]*disabled=""/);
  assert.doesNotMatch(plan, /aria-label="添加"/);
});

test('resource preview keeps expansion beside the shared sidebar control while committed content projects only displayed text', async (t) => {
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const { ResourcePreview, ReaderControls } = await loadGuiModule(t, '/src/components/local-agent/ResourcePreview.tsx');
  const html = renderToStaticMarkup(createElement(ResourcePreview, { language: 'zh-CN', preview: {
    sessionId:'session:reader', tabs:[{id:'readme',target:{kind:'workspace',workspaceId:'workspace:one',logicalPath:'README.md'}}],
    activeId:'readme', visible:true, expanded:false, width:55, error:null,
    pane: { ref: { current: null }, displayed: 'split', leaving: false },
    selectTab(){},closeTab(){},newPage(){},expand(){},resize(){},openTarget(){},
  } }));
  assert.match(html, /role="separator"/);
  // The pane and its toggle share the file sidebar label.
  assert.doesNotMatch(html, /<button[^>]*aria-label="(?:铺满工作区|文件与预览)"/);
  assert.match(html, /<aside[^>]*aria-label="文件与预览"/);
  for (const expanded of [false, true]) {
    const controls = renderToStaticMarkup(createElement(ReaderControls, { language: 'zh-CN', disabled: false,
      preview: { tabs: [], activeId: null, visible: true, expanded, expand() {}, toggle() {} } }));
    const label = expanded ? '返回并排' : '铺满工作区';
    assert.ok(controls.includes(`aria-label="${label}"`));
    assert.match(controls, /aria-label="文件与预览"/);
    assert.match(controls, /aria-pressed="true"/);
  }
  assert.doesNotMatch(html, /<dialog\b/);
  assert.match(html, /README.md/);
  const { projectCommittedText } = await loadGuiModule(t, '/src/presentation/projectCommittedText.ts');
  const projection = { messages: [
    { messageId: 'user:one', role: 'user', content: '<plain>' },
    { messageId: 'assistant:one', role: 'assistant', content: '**Answer**' },
    { messageId: 'tool:one', role: 'tool', content: 'Tool internal output' },
  ], narratives: [{ narrativeId: 'narrative:one', content: 'Checking.' }] };
  assert.deepEqual([...projectCommittedText(projection).values()], [
    { blockId: 'message:user:one:content', text: '<plain>', format: 'plain' },
    { blockId: 'message:assistant:one:content', text: '**Answer**', format: 'markdown' },
    { blockId: 'narrative:narrative:one', text: 'Checking.', format: 'markdown' },
  ]);
});

test('unavailable plugins preserve their source error and cannot be selected in the picker', async (t) => {
  const previousSelf = globalThis.self;
  globalThis.self = {};
  t.after(() => { if (previousSelf === undefined) delete globalThis.self; else globalThis.self = previousSelf; });
  const plugin = { uri: 'plugin://broken@1', displayName: 'Broken plugin', shortDescription: 'Optional extension',
    source:'mounted',category:'functional',contributionKind:'mcp',discovery:'default',
    activationMediaTypes: [], enabled: true, available: false, error: { code: 'plugin_load_failed', message: 'Manifest cannot be read' } };
  installGuiFetch(t, () => Response.json({ ok: true, data: { revision: 'catalog:one', plugins: [plugin] } }));
  const { getPluginCatalog } = await loadGuiModule(t, '/src/services/localAgentApi.ts');
  assert.deepEqual((await getPluginCatalog()).plugins, [plugin]);
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const { ConversationComposer } = await loadGuiModule(t, '/src/components/local-agent/ConversationComposer.tsx');
  const html = renderToStaticMarkup(createElement(ConversationComposer, { language: 'zh-CN', uiActionError: null, composer: {
    recoveredContent: { filesystemReferences: [], guidanceReferences: [], restoredInputIds: [] },
    profiles: [], selectedProfileId: null, draft: '@', pastedTexts: [], pastedImages: [], failedDrafts: [],
    pendingFilesystemPaths: [], pluginSelections: [], filteredPlugins: [plugin], commandSuggestions: [], pluginPickerOpen: true,
    textareaRef: { current: null },
  } }));
  assert.match(html, /role="option"[^>]*disabled=""/);
  assert.match(html, /plugin_load_failed: Manifest cannot be read/);
});

test('collapsed tool failures retain their original errors in manual details', async (t) => {
  const previousSelf = globalThis.self;
  globalThis.self = {};
  t.after(() => { if (previousSelf === undefined) delete globalThis.self; else globalThis.self = previousSelf; });
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const [{ ToolActivityGroup }, { ConversationVirtualRow }] = await loadGuiModules(t, [
    '/src/components/local-agent/ToolActivityDetails.tsx', '/src/components/local-agent/ConversationVirtualRow.tsx',
  ]);
  const layout = { state: new Map() };
  const render = () => renderToStaticMarkup(createElement(ConversationVirtualRow, {
    rowKey: 'tool-failure', eager: true, virtualizer: { layout: () => layout },
    children: () => createElement(ToolActivityGroup, { activities: [{
      activityId: 'activity:one', runId: 'run:one', status: 'failed', kind: 'tool', label: 'read',
      tool: { operation: 'fs.read', resources: [], error: { code: 'path_not_directory', message: 'a.txt is not a directory' },
        projectionError: { code: 'tool_error_diagnostics_invalid', message: 'Original record retained.' } },
    }], language: 'zh-CN', onExpand() {}, onOpenWorkspaceResource() {} }),
  }));
  assert.equal(render().includes('path_not_directory'), false);
  assert.doesNotMatch(render(), /失败/);
  layout.state.set('tool-group:expanded', true);
  assert.match(render(), /失败/);
  layout.state.set('tool:activity:one:expanded', true);
  const html = render();
  assert.match(html, /path_not_directory/);
  assert.match(html, /a.txt is not a directory/);
  assert.match(html, /tool_error_diagnostics_invalid/);
  assert.match(html, /Original record retained/);
});

test('GUI consumes Session-normalized tool errors and record-local detail failures', async (t) => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:projection-details';
  await createSession(journal, sessionId, [workspaceBinding]);
  let turns = 0;
  let executions = 0;
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    if (++turns === 1) {
      for (const callId of ['denied', 'details']) yield providerEvent(request.requestId, 'tool.call', {
        callId, name: request.tools[0].name, input: { path: 'README.md' },
      });
    } else yield providerEvent(request.requestId, 'text.delta', { text: 'Final answer remains readable.' });
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel({ async execute(request) {
    const reply = completedExecutionReply(request, { artifacts: [{ artifactId: 'bad' }] });
    if (++executions === 1) {
      reply.record.outcome = 'denied';
      delete reply.record.output;
      reply.record.error = { code: 'plan_scope_required', message: 'Original refusal.' };
    }
    return reply;
  } }), fakeRunPreparation({ tools: [{
    toolBindingRef: 'tool-binding:read:g1', name: 'fs.read', description: 'Read a file.',
    inputSchema: { type: 'object', required: ['path'], properties: { path: { type: 'string' } } },
    possibleEffects: ['workspaceRead'], availability: 'callable', origin: 'coreBuiltin',
  }] }).port, 'projection-details');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:projection-details', 'Inspect files.'));
  const projection = await waitForProjection(actor, (value) => value.run?.status === 'completed');
  assert.deepEqual(await decodeGuiProjection(projection), projection);
  assert.ok(projection.messages.some((message) => message.content === 'Final answer remains readable.'));
  assert.deepEqual(projection.activities.find((activity) => activity.status === 'denied').tool.error,
    { code: 'plan_scope_required', message: 'Original refusal.' });
  assert.equal(projection.activities.find((activity) => activity.tool?.projectionError).status, 'completed');
  const before = await readEvents(journal, sessionId);
  const service = new SessionService({ async *read() { yield* before; } }, { async create() { throw new Error('Read only'); } });
  assert.deepEqual(await decodeGuiProjection(await service.snapshot(sessionId)), projection);
  assert.deepEqual(await readEvents(journal, sessionId), before);
  const inputRejected = structuredClone(projection);
  const activity = inputRejected.activities.find((item) => item.status === 'denied');
  delete activity.tool;
  activity.status = 'rejected';
  activity.inputRejection = { code: 'tool_input_invalid', message: 'Original input error.',
    diagnostics: { source: 'kernel', phase: 'prepare', category: 'input', retryable: false, causes: [] },
    issues: [{ path: '$.path', rule: 'type', message: 'Expected a string.' }] };
  assert.deepEqual(await decodeGuiProjection(inputRejected), inputRejected);
  assert.deepEqual(await decodeGuiProjection({ ...projection, pendingApprovals: [] }), { ...projection, pendingApprovals: [] });
  await assert.rejects(decodeGuiProjection({ ...projection, pendingApprovals: [{ approvalId: 'invalid' }] }), /conversation_projection_invalid/);
  const { toolActivitySummary } = await loadGuiModule(t, '/src/components/local-agent/ToolActivityDetails.tsx');
  for (const [reason, status, zh, en] of [
    ['cancelled', 'cancelled', '未执行：已取消', 'Not executed: cancelled'],
    ['dependencyFailed', 'rejected', '未执行：前序调用未成功', 'Not executed: predecessor did not succeed'],
    ['approvalRequired', 'rejected', '未执行：读取需要额外授权', 'Not executed: reading requires additional approval'],
  ]) {
    const notExecuted = structuredClone(inputRejected);
    const item = notExecuted.activities.find((entry) => entry.activityId === activity.activityId);
    delete item.inputRejection;
    item.status = status;
    item.notExecuted = { reason, ...(reason === 'dependencyFailed' ? { predecessorCallId: 'call:predecessor' } : {}) };
    assert.deepEqual(await decodeGuiProjection(notExecuted), notExecuted);
    assert.ok(toolActivitySummary(item, 'zh-CN').includes(zh));
    assert.ok(toolActivitySummary(item, 'en-US').includes(en));
    item.notExecuted.reason = 'unknown';
    await assert.rejects(decodeGuiProjection(notExecuted), /conversation_projection_invalid/);
    item.notExecuted.reason = reason;
    item.inputRejection = activity.inputRejection;
    await assert.rejects(decodeGuiProjection(notExecuted), /conversation_projection_invalid/);
  }
});

test('GUI ordinary input queues during a decision without answering it or changing the active model', async (t) => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:gui-queued-decision';
  await createSession(journal, sessionId);
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    yield providerEvent(request.requestId, 'tool.call', {
      callId: 'question:gui', name: request.tools.find((tool) => tool.inputSchema.properties?.prompt).name,
      input: { kind: 'question', prompt: 'Which option?', allowFreeform: true },
    });
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel(), fakeRunPreparation().port, 'gui-queued-decision');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:gui-decision-start', 'Ask a question.'));
  const waiting = await waitForProjection(actor, (value) => value.pendingInteraction !== null);
  const commands = [];
  const catalog = { projects: [], sessions: [] };
  let delayReply = false;
  let releaseReply;
  let receivedMessage;
  const replyGate = new Promise((resolve) => { releaseReply = resolve; });
  const messageReceived = new Promise((resolve) => { receivedMessage = resolve; });
  installGuiFetch(t, async (url, init) => {
    if (url.pathname.endsWith('/commands')) {
      const command = JSON.parse(init.body);
      commands.push(command);
      const reply = await actor.submit(command);
      if (delayReply && command.type === 'message.submit') {
        receivedMessage();
        await replyGate;
      }
      return Response.json({ ok: true, data: reply });
    }
    if (url.pathname.endsWith('/projection')) return Response.json({ ok: true, data: await actor.snapshot() });
    if (url.pathname.endsWith('/catalog')) return Response.json({ ok: true, data: catalog });
    if (url.pathname.endsWith('/plugins')) return Response.json({ ok: true, data: { revision: 'plugins:queued', plugins: [] } });
    throw new Error(`unexpected_gui_request:${url.pathname}`);
  });
  const store = await loadGuiModelStore(t);
  store.setState({ sessionId, projection: waiting, catalog,
    selectedProfileId: 'profile:next-run', reasoningEffortOverride: 'high', profiles: [] });
  for (const approvalRecovery of ['reassess', 'stop']) {
    store.setState({ projection: { ...waiting, run: { ...waiting.run, approvalRecovery } } });
    await assert.rejects(store.getState().sendMessage('Hold this file.', [{ kind: 'file', path: '/project/notes.txt' }]), /run_binding_lost/);
  }
  assert.equal(commands.length, 0);
  store.setState({ projection: waiting });
  await store.getState().sendMessage('Keep the original file layout.');
  assert.equal(commands.length, 1);
  assert.equal(commands[0].type, 'message.submit');
  assert.equal(commands[0].runId, waiting.run.runId);
  assert.equal(commands[0].profileId, undefined);
  assert.equal(commands[0].reasoningEffortOverride, undefined);
  await waitUntil(() => store.getState().projection.queuedInputs.some(input => input.status === 'queued'));
  const queued = store.getState().projection;
  assert.deepEqual(queued.pendingInteraction, waiting.pendingInteraction);
  assert.equal(queued.run.runId, waiting.run.runId);
  assert.equal(queued.queuedInputs[0].text, 'Keep the original file layout.');
  assert.equal(queued.queuedInputs[0].status, 'queued');
  assert.equal(queued.messages.some((message) => message.content === 'Keep the original file layout.'), false);
  delayReply = true;
  const sending = store.getState().sendMessage('Preserve this second supplement too.');
  await messageReceived;
  assert.equal(store.getState().submitting, true);
  await Promise.all([store.getState().cancelRun(sessionId, waiting.run.runId), store.getState().cancelRun(sessionId, waiting.run.runId)]);
  assert.equal(commands.filter((command) => command.type === 'run.cancel').length, 1, 'repeated stop uses the existing command flight');
  assert.equal(store.getState().projection.run.status, 'cancelled');
  assert.equal(store.getState().submitting, true, 'a pending ordinary submission retains its own lifecycle');
  releaseReply();
  await sending;
  assert.equal(store.getState().submitting, false);
  assert.deepEqual(store.getState().projection.queuedInputs.map((input) => input.status), ['notApplied', 'notApplied']);
  store.setState({ projection: waiting });
  await assert.rejects(store.getState().sendMessage('A supplement sent from the older snapshot.'), /queued_input_run_unavailable/);
  assert.equal(store.getState().projection.run.runId, waiting.run.runId);
  assert.equal(store.getState().projection.run.status, 'cancelled');
});

test('new-session submission identifies the draft destination before publishing the session', async (t) => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:gui-created-draft';
  await createSession(journal, sessionId);
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    yield providerEvent(request.requestId, 'assistant.message', { messageId: 'answer:created', content: 'Received.' });
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel(), fakeRunPreparation().port, 'gui-created-draft');
  t.after(() => actor.dispose());
  const catalog = { projects: [], sessions: [] };
  installGuiFetch(t, async (url, init) => {
    if (url.pathname.endsWith('/sessions')) return Response.json({ ok: true, data: await actor.snapshot() });
    if (url.pathname.endsWith('/commands')) return Response.json({ ok: true, data: await actor.submit(JSON.parse(init.body)) });
    if (url.pathname.endsWith('/projection')) return Response.json({ ok: true, data: await actor.snapshot() });
    if (url.pathname.endsWith('/catalog')) return Response.json({ ok: true, data: catalog });
    if (url.pathname.endsWith('/plugins')) return Response.json({ ok: true, data: { revision: 'plugins:created', plugins: [] } });
    throw new Error(`unexpected_gui_request:${url.pathname}`);
  });
  const store = await loadGuiModelStore(t);
  store.setState({ sessionId: null, projection: null, catalog,
    selectedProfileId: 'profile:test', profiles: [{ id: 'profile:test', enabled: true }] });
  const destinations = [];
  await store.getState().sendMessage('Start the task.', [], [], [], (createdSessionId) => {
    assert.equal(store.getState().sessionId, null);
    destinations.push(createdSessionId);
  });
  assert.deepEqual(destinations, [sessionId]);
  assert.equal(store.getState().sessionId, sessionId);
});
