import assert from 'node:assert/strict';
import test from 'node:test';
import { InMemoryCommandJournal } from '../../../session-core/tests/support/memoryJournal.mjs';
import { DEFAULT_USER_SETTINGS } from '../../../protocol/dist/index.js';
import { loadGuiModelStore, loadGuiModule, loadGuiModules, installGuiFetch } from '../gui-projection-contract.mjs';
import {
  actorWith,
  fakeRunPreparation,
  emptyKernel,
  messageCommand,
  createSession,
  waitForProjection,
} from '../../../session-core/tests/local-agent-fixtures.mjs';

test('tool rows accumulate across adjacent requests without crossing message or run boundaries', async (t) => {
  const { projectionItems } = await loadGuiModule(t, '/src/components/local-agent/conversationItems.ts');
  const activities = [1, 2, 3, 4].map((id) => ({ activityId: `a${id}`, runId: id === 4 ? 'run:two' : 'run:one' }));
  const group = (id) => ({ kind: 'toolGroup', timelineId: `group:${id}`, sequence: id, activityIds: [`a${id}`] });
  const projection = { interactions: [], activities, narratives: [], plans: [], messages: [{ messageId: 'message:boundary', runId: 'run:one', role: 'user' }], timeline: [group(1), group(2), { kind: 'message', sequence: 3, messageId: 'message:boundary' }, group(3), group(4)] };
  const items = projectionItems(projection);
  assert.deepEqual(items.map((item) => item.type), ['toolGroup', 'message', 'toolGroup', 'toolGroup']);
  assert.equal(items[0].groupId, 'group:1');
  assert.deepEqual(items[0].values.map((activity) => activity.activityId), ['a1', 'a2']);
  assert.equal(projection.timeline.length, 5, 'presentation grouping leaves the canonical timeline intact');
  assert.equal(projectionItems(projection), items, 'revisiting the same snapshot reuses display rows');
});

test('plan preview occupies its native output position and has no confirmation identity', async (t) => {
  const { assistantDraftItems } = await loadGuiModule(t, '/src/components/local-agent/conversationItems.ts');
  const preview = { callIndex: 1, providerCallId: 'call:plan', outputIndex: 1, title: 'Plan', summary: '', steps: ['Inspect'], truncated: false };
  const draft = { runId: 'run:one', turnId: 'request:one', planPreview: preview, blocks: [
    { kind: 'narrative', streamId: 'stream:before', outputIndex: 0, content: 'Before' },
    { kind: 'message', streamId: 'stream:after', outputIndex: 2, content: 'After' },
  ] };
  const items = assistantDraftItems(draft);
  assert.deepEqual(items.map((item) => item.type), ['text', 'planPreview', 'text']);
  assert.deepEqual(items[1].value, preview);
  assert.equal(items[1].value.planId, undefined);
  assert.equal(items[1].value.revision, undefined);
});

test('Plan documents and previews render Markdown entities, code names and verification consistently', async (t) => {
  const previousSelf = globalThis.self;
  globalThis.self = {};
  t.after(() => { if (previousSelf === undefined) delete globalThis.self; else globalThis.self = previousSelf; });
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const { default: PlanCard, PlanCardContent } = await loadGuiModule(t, '/src/components/local-agent/PlanCard.tsx');
  const { PlanPreviewCard, PlanPreviewContent } = await loadGuiModule(t, '/src/components/local-agent/PlanPreviewCard.tsx');
  const { MarkdownInline } = await loadGuiModule(t, '/src/components/local-agent/BufferedMarkdown.tsx');
  const { ComposerDecisionPanels, ComposerQuestionPrompt } = await loadGuiModule(t, '/src/components/local-agent/ComposerDecisionPanels.tsx');
  const [{ InteractionReplyQuote }, { ConversationVirtualRow }, { ConversationLayoutCache, ConversationVirtualizer }] = await loadGuiModules(t, [
    '/src/components/local-agent/ConversationTranscript.tsx',
    '/src/components/local-agent/ConversationVirtualRow.tsx',
    '/src/components/local-agent/conversationVirtualizer.ts',
  ]);
  const plan = {
    planId: 'plan:document', revision: 1, runId: 'run:document', callId: 'call:document', status: 'published',
    title: '对象池 ObjectPool&lt;T,N&gt; 升级', summary: '保留 **互斥访问** 与 `C++17`。',
    steps: [{ stepId: 'write', title: '实现 `ObjectPool<T,N>`', details: '修改 `src/pool.hpp`。\n\n- 构造对象\n- 归还对象', verification: ['编译 **通过**；`exit 0`。'] }],
    mutationManifest: [{ workspaceId: 'workspace:private-id', operation: 'bash', writablePaths: [{ path: 'build', kind: 'directory' }] }],
  };
  const published = renderToStaticMarkup(createElement(PlanCard, { plan, active: false, language: 'zh-CN' }));
  assert.ok(published.includes('aria-expanded="false"'), 'published plans wait for the reader to expand');
  assert.ok(published.includes('ObjectPool&lt;T,N&gt;'));
  const html = renderToStaticMarkup(createElement(PlanCardContent, { plan, language: 'zh-CN' }));
  assert.ok(html.includes('ObjectPool&lt;T,N&gt;'));
  assert.equal(html.includes('&amp;lt;'), false, 'entities must be interpreted once by the Markdown parser');
  assert.match(html, /<code>ObjectPool&lt;T,N&gt;<\/code>/);
  assert.match(html, /<strong>通过<\/strong>/);
  assert.match(html, /<code>exit 0<\/code>/);
  assert.equal(html.includes('undefined'), false, 'optional command examples must not leak undefined');
  assert.equal(html.includes('workspace:private-id'), false, 'single-workspace review does not need internal IDs');
  assert.ok(html.includes('写入范围'));
  assert.ok(html.includes('build/'));
  const revisedPlan = { ...plan, revision: 2,
    steps: [{ ...plan.steps[0], verification: ['ctest 通过'] }],
    mutationManifest: [{ workspaceId: 'workspace:private-id', operation: 'fs.edit', target: 'src', targetKind: 'directoryTree' }],
  };
  const beforeRevision = { ...plan, steps: [{ ...plan.steps[0], verification: ['`--werror` 通过'] }] };
  const revisionHtml = renderToStaticMarkup(createElement(PlanCardContent, { plan: revisedPlan, previousPlan: beforeRevision, language: 'zh-CN' }));
  assert.ok(revisionHtml.includes('新增范围：'));
  assert.ok(revisionHtml.includes('移除范围：'));
  assert.ok(revisionHtml.includes('目录内文件，含新建'));
  assert.match(revisionHtml, /移除验收：[\s\S]*<code>--werror<\/code>/);
  assert.match(revisionHtml, /新增验收：[\s\S]*ctest 通过/);
  const englishRevision = renderToStaticMarkup(createElement(PlanCardContent, { plan: revisedPlan, previousPlan: beforeRevision, language: 'en-US' }));
  assert.ok(englishRevision.includes('Removed verification:'));
  const previewProps = { language: 'zh-CN', preview: {
    callIndex: 0, providerCallId: 'call:preview', title: plan.title, summary: plan.summary, steps: plan.steps.map((step) => step.title), truncated: false,
  } };
  const previewCard = renderToStaticMarkup(createElement(PlanPreviewCard, previewProps));
  assert.ok(previewCard.includes('aria-expanded="false"'));
  assert.equal(previewCard.includes('确认执行'), false);
  const preview = renderToStaticMarkup(createElement(PlanPreviewContent, previewProps));
  for (const rendered of [html, preview]) {
    assert.match(rendered, /<code>ObjectPool&lt;T,N&gt;<\/code>/);
  }
  assert.equal(preview.includes('确认执行'), false, 'a display-only preview cannot authorize execution');
  const inline = renderToStaticMarkup(createElement(MarkdownInline, { children: '**对象池** [文档](https://example.com) `T<N>`' }));
  assert.match(inline, /<strong>对象池<\/strong>/);
  assert.equal(inline.includes('<a '), false, 'summary buttons cannot contain nested interactive links');
  const collapsed = renderToStaticMarkup(createElement(PlanCard, { plan: { ...plan, status: 'confirmed' }, active: true, language: 'zh-CN' }));
  assert.equal(collapsed.includes('&amp;lt;'), false);
  assert.ok(collapsed.includes('aria-expanded="false"'));
  const Decision = props => createElement('div', null, createElement(ComposerQuestionPrompt, props), createElement(ComposerDecisionPanels, props));
  const initialDecision = renderToStaticMarkup(createElement(Decision, { language: 'zh-CN', composer: {
    pendingPlan: plan, pendingScopeAddition: null, submitting: false,
  } }));
  assert.ok(initialDecision.includes('ObjectPool&lt;T,N&gt;'));
  assert.ok(initialDecision.includes('确认执行'));
  const workspaceDecision = renderToStaticMarkup(createElement(Decision, { language: 'zh-CN', composer: {
    pendingPlan: { ...plan, workspaceRequests: [{ workspaceId: 'workspace:join-private', rootPath: '/projects/benchmark' }] },
    pendingScopeAddition: null, submitting: false,
  } }));
  assert.ok(workspaceDecision.includes('将以下目录加入工作区？'));
  assert.ok(workspaceDecision.includes('/projects/benchmark'));
  assert.ok(workspaceDecision.includes('加入工作区并确认计划'));
  assert.ok(workspaceDecision.includes('不加入并取消计划'));
  assert.equal(workspaceDecision.includes('workspace:join-private'), false);
  const workspaceEnglish = renderToStaticMarkup(createElement(Decision, { language: 'en-US', composer: {
    pendingPlan: { ...plan, workspaceRequests: [{ workspaceId: 'workspace:join-private', rootPath: '/projects/benchmark' }] },
    pendingScopeAddition: null, submitting: false,
  } }));
  assert.ok(workspaceEnglish.includes('Add folders and confirm Plan'));
  assert.ok(workspaceEnglish.includes('Cancel without adding folders'));
  assert.equal(initialDecision.includes('互斥访问'), false, 'the complete Plan body belongs only to its document card');
  const prompt = '保留 **容器环境** 吗？\n\n- 保留 `Dockerfile`\n- 删除演示产物';
  const question = renderToStaticMarkup(createElement(Decision, { language: 'zh-CN', composer: {
    pendingInteraction: { prompt, allowFreeform: true, options: [{ id: 'keep', label: '**保留**环境', description: '保留 `Makefile`，参见[说明](https://example.com)。' }] },
    textareaRef: { current: null }, draft: '',
    submitting: true,
  } }));
  assert.match(question, /<strong>容器环境<\/strong>/);
  assert.match(question, /<code>Dockerfile<\/code>/);
  assert.match(question, /<code>Makefile<\/code>/);
  const optionButton = [...question.matchAll(/<button[^>]*>[\s\S]*?<\/button>/g)].map(([button]) => button).find((button) => button.includes('Makefile'));
  assert.ok(optionButton, 'the option remains a native action button');
  assert.match(optionButton, /disabled=""/);
  assert.match(optionButton, /<code>Makefile<\/code>/, 'the description is part of the option hit target and accessible name');
  assert.ok(optionButton.includes('说明'));
  assert.equal(optionButton.includes('<a '), false, 'an option cannot contain a second interactive link');
  const virtualizer = new ConversationVirtualizer(new ConversationLayoutCache().session('session:reply'), () => {});
  const renderReply = () => renderToStaticMarkup(createElement(ConversationVirtualRow, {
    rowKey: 'message:reply', virtualizer, eager: true,
    children: () => createElement(InteractionReplyQuote, { prompt, language: 'zh-CN' }),
  }));
  const reply = renderReply();
  assert.match(reply, /aria-expanded="false"/);
  assert.match(reply, /<strong>容器环境<\/strong>/);
  assert.equal(reply.includes('Dockerfile'), false, 'the collapsed quote only mounts its first-paragraph preview');
  virtualizer.layout('message:reply').state.set('interaction-reply:expanded', true);
  const expandedReply = renderReply();
  assert.match(expandedReply, /aria-expanded="true"/);
  assert.match(expandedReply, /aria-label="收起问题"/);
  assert.equal(expandedReply.match(/容器环境/g)?.length, 1, 'expanding replaces the preview instead of repeating the question');
  assert.match(expandedReply, /<li>保留 <code>Dockerfile<\/code><\/li>/, 'the full question retains its Markdown after answering');
  assert.ok(expandedReply.includes('删除演示产物'));
  virtualizer.layout('message:reply').state.set('interaction-reply:expanded', false);
  assert.equal(renderReply(), reply, 'collapsing restores the original preview');
});

test('reasoning details are a default-off shell preference in the real Settings catalog', async (t) => {
  const { SETTING_DEFINITIONS } = await loadGuiModule(t, '/src/state/settingsStore.ts');
  const definition = SETTING_DEFINITIONS.find((definition) => definition.key === 'gui.showReasoning');
  assert.ok(definition);
  const { DEFAULT_USER_SETTINGS } = await import('../../../protocol/dist/index.js');
  assert.equal(DEFAULT_USER_SETTINGS['gui.showReasoning'], false);
  assert.equal(definition.control, 'boolean');
  assert.equal(definition.group, 'gui');
});

test('response language uses the shared Settings catalog and a compact labelled control', async (t) => {
  const { SETTING_DEFINITIONS, agentSettingDefinitions } = await loadGuiModule(t, '/src/state/settingsStore.ts');
  const { DEFAULT_USER_SETTINGS, shellPreferenceSettingsIndex } = await import('../../../protocol/dist/index.js');
  const definition = SETTING_DEFINITIONS.find((item) => item.key === 'agent.responseLanguage');
  const registered = agentSettingDefinitions().find((item) => item.key === definition.key);
  assert.ok(registered);
  const { catalog, ...registeredDefinition } = registered;
  assert.equal(catalog.domain, 'agent');
  assert.deepEqual(registeredDefinition, definition);
  assert.equal(DEFAULT_USER_SETTINGS[definition.key], 'auto');
  assert.equal(shellPreferenceSettingsIndex('gui').some((item) => item.key === definition.key), false);
  assert.deepEqual(definition.options.map((option) => option.value), ['auto', 'zh-CN', 'en-US']);
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const { default: SettingsField } = await loadGuiModule(t, '/src/components/settings-center/SettingsField.tsx');
  const html = renderToStaticMarkup(createElement(SettingsField, {
    definition, value: 'zh-CN', source: 'user', language: 'en-US', compact: true, onChange() {},
  }));
  assert.match(html, /<select[^>]+aria-label="Response language"/);
  assert.match(html, /<option value="zh-CN" selected="">简体中文<\/option>/);
  assert.equal(html.includes('agent.responseLanguage'), false, 'the user control does not expose the internal setting key');
});

test('GUI refresh accepts plan preview changes without a new journal revision or activity timestamp', async (t) => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:gui-plan-preview';
  await createSession(journal, sessionId);
  const provider = { async *stream(_request, signal) {
    if (!signal.aborted) await new Promise((resolve) => signal.addEventListener('abort', resolve, { once: true }));
  } };
  const actor = actorWith(journal, sessionId, provider, emptyKernel(), fakeRunPreparation().port, 'gui-plan-preview');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:gui-preview', 'Plan the work.'));
  const base = structuredClone(await waitForProjection(actor, (value) => Boolean(value.assistantDraft)));
  base.assistantDraft.activity.phase = 'generatingOutput';
  let incoming = structuredClone(base);
  installGuiFetch(t, async (url) => {
    if (url.pathname === '/api/conversation/statuses') return Response.json({ ok: true, data: [] });
    assert.equal(url.pathname, `/api/conversation/sessions/${encodeURIComponent(sessionId)}/projection`);
    return Response.json({ ok: true, data: incoming });
  });
  const store = await loadGuiModelStore(t);
  store.setState({ sessionId, projection: base });
  incoming.assistantDraft.planPreview = { callIndex: 0, providerCallId: 'call:plan-preview', title: 'Inspect source', summary: '', steps: [], truncated: false };
  await store.getState().refresh();
  assert.equal(store.getState().error, null);
  assert.equal(store.getState().projection.assistantDraft.planPreview.title, 'Inspect source');
  incoming.assistantDraft.planPreview.steps.push('Read the current implementation');
  await store.getState().refresh();
  assert.deepEqual(store.getState().projection.assistantDraft.planPreview.steps, ['Read the current implementation']);
  assert.equal(store.getState().projection.pendingPlan, null);
  assert.equal(store.getState().projection.revision, base.revision);
  delete incoming.assistantDraft.planPreview;
  await store.getState().refresh();
  assert.equal(store.getState().projection.assistantDraft.planPreview, undefined);
});
