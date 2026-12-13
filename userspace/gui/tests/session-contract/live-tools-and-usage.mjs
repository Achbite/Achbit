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
} from '../../../session-core/tests/local-agent-fixtures.mjs';

test('GUI receives and renders live tool output at the same journal revision before completion', async (t) => {
  const previousSelf = globalThis.self;
  globalThis.self = {};
  t.after(() => { if (previousSelf === undefined) delete globalThis.self; else globalThis.self = previousSelf; });
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:live-output-gui';
  await createSession(journal, sessionId, [workspaceBinding]);
  const tool = { toolBindingRef: 'tool-binding:progress:g1', name: 'fs.read', description: 'Read tool output.',
    inputSchema: { type: 'object', required: ['path'], properties: { path: { type: 'string' } } }, possibleEffects: ['workspaceRead'], availability: 'callable', origin: 'coreBuiltin' };
  let finish;
  const held = new Promise((resolve) => { finish = resolve; });
  let publish;
  let calls = 0;
  const provider = { async *stream(request) {
    if (calls++ === 0) yield providerEvent(request.requestId, 'tool.call', { callId: 'provider-call:progress', name: request.tools.find((entry) => entry.description === tool.description).name, input: { workspace: 'primary', path: 'output.log' } });
    else {
      assert.deepEqual(request.messages.filter(message => message.role === 'tool').map(message => message.content), ['finished']);
      yield providerEvent(request.requestId, 'assistant.message', { messageId: 'provider-message:done', content: 'Done.' });
    }
    yield providerEvent(request.requestId, 'completed', {});
  } };
  const kernel = emptyKernel({ execute: async (request, onProgress) => {
    let offset = 0;
    publish = async (text) => {
      const bytes = [...new TextEncoder().encode(text)];
      await onProgress({ type: 'output', stream: 'stdout', offset, bytes });
      offset += bytes.length;
    };
    await onProgress({ type: 'started', startedAt: String(Date.now()) });
    await publish('first line\n');
    await held;
    return completedExecutionReply(request, { content: 'finished' });
  } });
  const actor = actorWith(journal, sessionId, provider, kernel, fakeRunPreparation({ tools: [tool] }).port, 'live-output-gui');
  t.after(async () => { finish(); await actor.dispose(); });
  await actor.submit(messageCommand(sessionId, 'command:progress', 'Run the tool.'));
  const base = await waitForProjection(actor, (value) => value.activities.some((entry) => entry.liveOutput?.stdout === 'first line\n'));
  await publish('second line\n');
  const latest = await actor.snapshot();
  assert.equal(latest.revision, base.revision);
  assert.deepEqual(await decodeGuiProjection(latest), latest);
  installGuiFetch(t, async (url) => {
    if (url.pathname === '/api/conversation/statuses') return Response.json({ ok: true, data: [{
      sessionId, revision: latest.revision, run: { runId: latest.run.runId, status: latest.run.status },
    }] });
    assert.ok(url.pathname.endsWith('/projection'));
    return Response.json({ ok: true, data: latest });
  });
  const store = await loadGuiModelStore(t);
  store.setState({ sessionId, projection: base });
  await store.getState().refresh();
  assert.equal(store.getState().error, null);
  const activity = store.getState().projection.activities.find((entry) => entry.liveOutput);
  assert.equal(activity.liveOutput.stdout, 'first line\nsecond line\n');
  assert.equal(activity.status, 'active');
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const [{ ToolActivityGroup }, { ConversationVirtualRow }] = await loadGuiModules(t, [
    '/src/components/local-agent/ToolActivityDetails.tsx', '/src/components/local-agent/ConversationVirtualRow.tsx',
  ]);
  const layout = { state: new Map() };
  const renderActivity = (current = activity) => renderToStaticMarkup(createElement(ConversationVirtualRow, {
    rowKey: 'live-progress', eager: true, virtualizer: { layout: () => layout },
    children: () => createElement(ToolActivityGroup, { sessionId, activities: [current], language: 'zh-CN', onExpand() {}, onOpenWorkspaceResource() {} }),
  }));
  assert.equal(renderActivity().includes('<pre>'), false, 'output arriving does not expand details');
  assert.match(renderActivity(), /<strong>读取文件<\/strong>/);
  layout.state.set('tool-group:expanded', true);
  layout.state.set(`tool:${activity.activityId}:expanded`, true);
  const html = renderActivity();
  assert.match(html, /<pre>first line\nsecond line\n<\/pre>/);
  assert.equal(html.includes('退出码'), false, 'active output does not fabricate a final result');
  layout.state.set(`tool:${activity.activityId}:expanded`, false);
  assert.equal(renderActivity().includes('<pre>'), false, 'a user can keep an active tool collapsed');
  layout.state.set(`tool:${activity.activityId}:expanded`, true);
  finish();
  const final = await waitForProjection(actor, (value) => value.run?.status === 'completed');
  assert.equal(final.activities.some((entry) => entry.liveOutput), false);
  const completed = final.activities.find((entry) => entry.activityId === activity.activityId);
  assert.match(renderActivity(completed), /<button\b(?=[^>]*class="[^"]*\blocal-agent__tool-entry-heading\b)(?=[^>]*aria-expanded="true")[^>]*>/,
    'completion does not collapse details the user opened');
  assert.deepEqual(await decodeGuiProjection(final), final);
  assert.deepEqual((await readEvents(journal, sessionId)).filter((event) => event.type.startsWith('tool.')).map((event) => event.type), ['tool.requested', 'tool.started', 'tool.completed']);
});

test('scope-only Plan review foregrounds additions and keeps the complete confirmed phases available', async (t) => {
  const previousSelf = globalThis.self;
  globalThis.self = {};
  t.after(() => { if (previousSelf === undefined) delete globalThis.self; else globalThis.self = previousSelf; });
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const { default: PlanCard, PlanCardContent } = await loadGuiModule(t, '/src/components/local-agent/PlanCard.tsx');
  const { planScopeAddition } = await loadGuiModule(t, '/src/components/local-agent/planReview.ts');
  const { ConversationComposer } = await loadGuiModule(t, '/src/components/local-agent/ConversationComposer.tsx');
  const previous = {
    planId: 'plan:scope-review', revision: 1, runId: 'run:scope', callId: 'call:initial', status: 'confirmed',
    title: 'Implement pool', summary: 'Build and verify the pool.',
    steps: [{ stepId: 'core', title: 'Implement core', details: 'Maintain mutual exclusion.', verification: ['Run `--werror`'] }],
    mutationManifest: [{ workspaceId: 'workspace:pool', operation: 'fs.write', target: 'src' , targetKind: 'directoryTree' }],
  };
  const current = { ...previous, revision: 2, status: 'published', callId: 'call:extra',
    summary: `${previous.summary}\n\nExpose the shared options in \`include/pool/demo.hpp\`.`,
    mutationManifest: [...previous.mutationManifest, { workspaceId: 'workspace:pool', operation: 'fs.write', target: 'include/pool/demo.hpp' }],
  };
  const addition = planScopeAddition(previous, current);
  assert.equal(addition.operations.length, 1);
  assert.equal(addition.reason, 'Expose the shared options in `include/pool/demo.hpp`.');
  const html = renderToStaticMarkup(createElement(PlanCardContent, { plan: current, previousPlan: previous, language: 'zh-CN' }));
  const disclosure = html.indexOf('<details');
  assert.ok(disclosure > 0);
  assert.ok(html.slice(0, disclosure).includes('include/pool/demo.hpp'));
  assert.ok(html.slice(0, disclosure).includes('Expose the shared options'));
  assert.equal(html.slice(0, disclosure).includes('Maintain mutual exclusion'), false);
  assert.equal(html.includes('新增 0 步'), false);
  assert.match(html.slice(disclosure), /^<details[^>]*><summary class="ac-disclosure-summary" data-ui-component="DisclosureSummary">查看完整方案与全部范围<svg\b[^>]*data-ui-icon="chevronRight"[^>]*aria-hidden="true"/);
  assert.ok(html.slice(disclosure).includes('Maintain mutual exclusion'));
  assert.ok(html.slice(disclosure).includes('--werror'));
  assert.equal(planScopeAddition(previous, { ...current, steps: [{ ...current.steps[0], verification: [] }] }), null);
  assert.equal(planScopeAddition(previous, { ...current, mutationManifest: current.mutationManifest.slice(1) }), null);
  assert.equal(planScopeAddition(previous, { ...current, summary: 'A different objective.' }), null);
  const decision = renderToStaticMarkup(createElement(ConversationComposer, { language: 'zh-CN', uiActionError: null, composer: {
    pendingPlan: current, pendingScopeAddition: addition, textareaRef: { current: null }, draft: '', submitting: false,
    recoveredContent: { filesystemReferences: [], guidanceReferences: [], restoredInputIds: [] },
    profiles: [], selectedProfileId: null, pastedTexts: [], pastedImages: [], failedDrafts: [], pendingFilesystemPaths: [],
    pluginSelections: [], filteredPlugins: [], commandSuggestions: [], textDecision: true,
  } }));
  assert.match(decision, />确认新增范围<\/b>/);
  assert.ok(decision.includes('Expose the shared options'));
  assert.ok(decision.includes('include/pool/demo.hpp'));
  assert.ok(decision.includes('保留已有进度'));
  assert.equal((decision.match(/<textarea\b/g) ?? []).length, 1);
  const adjustment = renderToStaticMarkup(createElement(PlanCard, { plan: current, previousPlan: previous, active: false, language: 'zh-CN' }));
  assert.ok(adjustment.includes('计划范围调整'));
  assert.equal(adjustment.includes('local-agent__plan-card'), false, 'a scope adjustment is a compact record, not a second Plan card');
  assert.equal(adjustment.includes(previous.summary), false);
});

test('last-call, per-run, and Session cache rates use their own input token totals', async (t) => {
  const { inputCacheMetric, lastCallInputCacheMetric } = await loadGuiModule(t, '/src/utils/providerUsage.ts');
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:cache-scopes';
  await createSession(journal, sessionId, [workspaceBinding]);
  const preparation = fakeRunPreparation();
  const usages = [
    { inputTokens: 100, outputTokens: 20, cacheReadInputTokens: 75, cacheMissInputTokens: 25 },
    { inputTokens: 300, outputTokens: 90, cacheReadInputTokens: 25, cacheMissInputTokens: 275 },
  ];
  let callIndex = 0;
  const provider = {
    async *stream(request) {
      const usage = usages[callIndex++];
      yield providerEvent(request.requestId, 'assistant.message', {
        messageId: `provider-message:cache-${callIndex}`,
        content: `Answer ${callIndex}.`,
      });
      yield providerEvent(request.requestId, 'completed', {
        usage: { ...usage, contextWindowTokens: 4_096 },
      });
    },
  };
  const actor = actorWith(journal, sessionId, provider, emptyKernel(), preparation.port, 'cache-scopes');
  t.after(() => actor.dispose());
  let projection;
  for (let index = 0; index < usages.length; index += 1) {
    await actor.submit(messageCommand(sessionId, `command:cache-${index}`, `Question ${index}.`));
    projection = await waitForProjection(actor, (value) => (
      value.run?.status === 'completed' && value.tokenUsage.providerCallCount === index + 1
    ));
  }
  assert.deepEqual(await decodeGuiProjection(projection), projection);
  const sessionCache = inputCacheMetric(projection.tokenUsage);
  const lastCallCache = lastCallInputCacheMetric(projection.contextUsage);
  assert.equal(sessionCache.inputTokens, 400);
  assert.equal(sessionCache.hitTokens, 100);
  assert.equal(sessionCache.hitPercent, 25);
  assert.equal(lastCallCache.inputTokens, 300);
  assert.equal(lastCallCache.hitTokens, 25);
  assert.equal(lastCallCache.hitPercent, 25 / 300 * 100);
  assert.deepEqual(projection.tokenUsageHistory.map((round) => ({
    input: round.inputTokens,
    hit: round.cacheReadInputTokens,
    miss: round.cacheMissInputTokens,
    ratio: round.cacheHitRatio,
  })), [
    { input: 300, hit: 25, miss: 275, ratio: 25 / 300 },
    { input: 100, hit: 75, miss: 25, ratio: 75 / 100 },
  ]);
  const lastReceipt = projection.contextCompositions.find((receipt) => (
    receipt.providerRequestId === projection.contextUsage.providerRequestId
  ));
  assert.ok(lastReceipt);
  assert.equal(lastReceipt.partitions.reduce((sum, part) => sum + part.estimatedInputTokens, 0), 300);
  assert.equal(lastCallInputCacheMetric(null), null);
  assert.equal(lastCallInputCacheMetric({
    inputTokens: 0, outputTokens: 0, contextWindowTokens: 4_096,
    cacheReadInputTokens: 0, cacheMissInputTokens: 0,
  }), null);
});

test('compaction preserves Agent usage and an unreported Agent call clears it without losing Session totals', async (t) => {
  const { inputCacheMetric, lastCallInputCacheMetric } = await loadGuiModule(t, '/src/utils/providerUsage.ts');
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:cache-latest';
  await createSession(journal, sessionId, [workspaceBinding]);
  const preparation = fakeRunPreparation();
  let releaseLastCall;
  const lastCallHeld = new Promise((resolve) => { releaseLastCall = resolve; });
  let callCount = 0;
  const requests = [];
  const provider = {
    async *stream(request) {
      requests.push(structuredClone(request));
      const index = ++callCount;
      if (index === 3) await lastCallHeld;
      yield providerEvent(request.requestId, 'assistant.message', {
        messageId: `provider-message:cache-latest-${index}`,
        content: request.purpose === 'contextCompaction' ? 'Keep the established facts.' : `Answer ${index}.`,
      });
      yield providerEvent(request.requestId, 'completed', index === 3 ? {} : {
        usage: {
          inputTokens: index === 1 ? 100 : 200,
          outputTokens: 10,
          cacheReadInputTokens: index === 1 ? 75 : 20,
          cacheMissInputTokens: index === 1 ? 25 : 180,
          contextWindowTokens: 4_096,
        },
      });
    },
  };
  const actor = actorWith(journal, sessionId, provider, emptyKernel(), preparation.port, 'cache-latest');
  t.after(async () => { releaseLastCall(); await actor.dispose(); });
  await actor.submit(messageCommand(sessionId, 'command:cache-latest-seed', 'Establish the facts.'));
  await waitForProjection(actor, (value) => value.run?.status === 'completed');
  await actor.submit({
    schemaVersion: 'achbit.command.v3',
    type: 'context.focus',
    commandId: 'command:cache-latest-focus',
    sessionId,
    task: 'Preserve the established facts.',
  });
  const waiting = await waitForProjection(actor, (value) => (
    value.run?.status === 'running' && callCount === 3
  ));
  assert.deepEqual(requests.map((request) => request.purpose), ['agent', 'contextCompaction', 'agent']);
  assert.equal(waiting.contextUsage.providerRequestId, requests[0].requestId);
  assert.equal(lastCallInputCacheMetric(waiting.contextUsage).hitPercent, 75);
  const compactedReceipt = waiting.contextCompositions.find((receipt) => (
    receipt.providerRequestId === waiting.contextUsage.providerRequestId
  ));
  assert.equal(compactedReceipt.purpose, 'agent');
  assert.equal(compactedReceipt.partitions.reduce((sum, part) => sum + part.estimatedInputTokens, 0), 100);
  assert.deepEqual(await decodeGuiProjection(waiting), waiting);
  releaseLastCall();
  const completed = await waitForProjection(actor, (value) => value.run?.status === 'completed');
  assert.equal(completed.contextUsage, null);
  assert.equal(lastCallInputCacheMetric(completed.contextUsage), null);
  assert.equal(completed.contextCompositions.at(-1).providerRequestId, requests[2].requestId);
  assert.equal(completed.contextCompositions.length, 1);
  const historyService = new SessionService(journal, {
    async create() { throw new Error('historical_read_must_not_open_actor'); },
  });
  const historical = await historyService.contextComposition(sessionId, requests[0].requestId);
  assert.equal(historical.providerRequestId, requests[0].requestId);
  historical.messages.length = 0;
  assert.ok((await historyService.contextComposition(sessionId, requests[0].requestId)).messages.length > 0);
  await assert.rejects(historyService.contextComposition(sessionId, 'provider-request:missing'), /context_composition_not_found/u);
  assert.equal(completed.tokenUsage.inputTokens, 300);
  assert.equal(completed.tokenUsage.cacheReadInputTokens, 95);
  assert.equal(completed.tokenUsage.cacheHitRatio, 95 / 300);
  assert.equal(completed.tokenUsage.providerCallCount, 3);
  assert.equal(completed.tokenUsage.reportedCallCount, 2);
  assert.equal(completed.tokenUsage.cacheComplete, false);
  assert.equal(inputCacheMetric(completed.tokenUsage).complete, false);
  assert.deepEqual(await decodeGuiProjection(completed), completed);
});


test('GUI consumes complete phase plans and Todo beyond the former item count', async (t) => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:many-phases';
  await createSession(journal, sessionId, [workspaceBinding]);
  let finish;
  const held = new Promise((resolve) => { finish = resolve; });
  let calls = 0;
  const provider = { async *stream(request) {
    if (++calls === 1) {
      const tool = request.tools.find((entry) => entry.inputSchema.properties?.mutationManifest);
      yield providerEvent(request.requestId, 'tool.call', { callId: 'provider-call:phase-plan', name: tool.name, input: {
        title: 'Current task phases', summary: 'Many file targets can belong to a phase.',
        steps: Array.from({ length: 13 }, (_, index) => ({ stepId: `phase-${index}`, title: `Phase ${index}`, details: 'Deliver the outcome.' })),
        mutationManifest: Array.from({ length: 129 }, (_, index) => ({ workspace: 'primary', operation: 'fs.write', target: `src/file-${index}.ts` })),
      } });
    } else if (calls === 2) {
      assert.equal((await actor.snapshot()).todoList, null, 'confirmed Plan keeps Todo optional');
      const progress = request.tools.find(entry => entry.name === 'todo_update');
      yield providerEvent(request.requestId, 'tool.call', { callId: 'provider-call:phase-progress', name: progress.name,
        input: { items: Array.from({ length: 13 }, (_, index) => ({ text: `Phase ${index}`, status: 'pending' })) } });
    } else {
      await held;
      yield providerEvent(request.requestId, 'assistant.message', { messageId: 'provider-message:stop', content: 'Work remains pending.' });
    }
    yield providerEvent(request.requestId, 'completed', {});
  } };
  const actor = actorWith(journal, sessionId, provider, emptyKernel(), fakeRunPreparation({
    contextWindowTokens: 100_000, permissions: { 'agent.permissions.workspaceMutation': 'plan' },
  }).port, 'many-phases');
  t.after(async () => { finish(); await actor.dispose(); });
  await actor.submit(messageCommand(sessionId, 'command:phase-plan', 'Plan the requested work.'));
  const waiting = await waitForProjection(actor, (value) => value.pendingPlan !== null);
  assert.deepEqual(await decodeGuiProjection(waiting), waiting);
  assert.equal(waiting.pendingPlan.steps.length, 13);
  assert.equal(waiting.pendingPlan.mutationManifest.length, 129);
  assert.equal(waiting.todoList, null, 'a proposal cannot seed the active Todo');
  await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'plan.respond', commandId: 'command:phase-confirm', sessionId,
    runId: waiting.run.runId, planId: waiting.pendingPlan.planId, revision: 1, response: { kind: 'confirm' } });
  const confirmed = await waitForProjection(actor, (value) => value.todoList?.items.length === 13);
  assert.deepEqual(await decodeGuiProjection(confirmed), confirmed);
  assert.deepEqual(confirmed.todoList.items.map((item) => item.text), waiting.pendingPlan.steps.map((step) => step.title));
});

test('Provider status separates request elapsed time from the last observed content', async (t) => {
  const previousSelf = globalThis.self;
  globalThis.self = {};
  t.after(() => { if (previousSelf === undefined) delete globalThis.self; else globalThis.self = previousSelf; });
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const { default: Status } = await loadGuiModule(t, '/src/components/local-agent/ProviderStageStatus.tsx');
  const now = Date.parse('2026-09-12T12:00:30Z');
  t.mock.method(Date, 'now', () => now);
  const props = { run: { runId: 'run:status', status: 'running' }, language: 'zh-CN', toolPending: false };
  assert.ok(renderToStaticMarkup(createElement(Status, props)).includes('已接收，正在准备'));
  const activity = { purpose: 'agent', phase: 'waitingResponse', startedAt: '2026-09-12T12:00:00Z' };
  const waiting = renderToStaticMarkup(createElement(Status, { ...props, activity }));
  assert.ok(waiting.includes('等待模型响应'));
  assert.ok(waiting.includes('本次请求已用时 30 秒'));
  assert.ok(waiting.includes('title="尚未收到模型内容"'));
  const reasoning = renderToStaticMarkup(createElement(Status, { ...props, activity: {
    ...activity, phase: 'reasoning', lastContentAt: '2026-09-12T12:00:28Z',
  } }));
  assert.ok(reasoning.includes('本次请求已用时 30 秒'));
  assert.ok(reasoning.includes('title="最近内容输出距今 2 秒"'));
});
