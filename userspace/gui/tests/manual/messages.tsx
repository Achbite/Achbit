// Real transcript/composer components; isolated facts and command capture, no Provider or user session.
import React, { useEffect, useMemo, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { COMMAND_REPLY_VERSION, type CommandReply, type InteractionProjection, type SessionProjection } from '@achbit/protocol';
import { emptySessionState, projectSession } from '../../../session-core/src/local-agent/reducer';
import { ConversationTranscript } from '../../src/components/local-agent/ConversationTranscript';
import { ConversationComposer } from '../../src/components/local-agent/ConversationComposer';
import { ConversationLayoutCache } from '../../src/components/local-agent/conversationVirtualizer';
import { useAgentComposer } from '../../src/components/local-agent/useAgentComposer';
import { useConversationViewport } from '../../src/components/local-agent/useConversationViewport';
import { projectionItems } from '../../src/components/local-agent/conversationItems';
import { usePresentedCommittedContent } from '../../src/presentation/PresentationRuntime';
import { useLocalAgentStore } from '../../src/state/localAgentStore';
import { installPaletteDefaults } from '../../src/theme/palette';
import { ConversationDisplayProvider, useDisplayedConversation } from '../../src/components/local-agent/ConversationDisplayProvider';
import AchbitTaskPanel from '../../src/achbit-gui/layout/AchbitTaskPanel';
import '../../src/achbit-gui/styles/achbitDesignTokens.css';
import '../../src/theme/paletteBase.css';
import '../../src/components/local-agent/localAgentPanel.css';
import '../../src/components/shared/focus.css';
import '../../src/achbit-gui/styles/achbitShell.css';

installPaletteDefaults();
const previewParams = new URLSearchParams(location.search);
document.documentElement.dataset.theme = previewParams.get('theme') === 'dark' ? 'dark' : 'light';
const initialMode = previewParams.get('mode')?.startsWith('question') ? previewParams.get('mode')! : 'message';
const navigationCheck = previewParams.get('navigation') === 'true';
const layoutCheck = previewParams.get('layout') === 'true';
const disclosureCheck = previewParams.get('disclosure') === 'true';
const sessionId = 'session:message-preview';
const base = projectSession(emptySessionState(sessionId));
const messages = [
  { role: 'user', content: '分析一下当前的项目环境\n第二行保留换行与文字选择。' },
  { role: 'assistant', runId: 'run:first', providerRequestId: 'provider:first', content: '已完成环境分析。\n\n- 工作区包含 C++ 源文件。\n- 容器内运行构建和测试。' },
  { role: 'user', content: '跑测一下编译和 test' },
  { role: 'assistant', runId: 'run:second', providerRequestId: 'provider:second', content: '编译与测试已全部跑通。\n\n**工作区变更**\n\n保留用户原有的文件修改。' },
].map((message, i) => ({ ...message, messageId: `message:${i}`, sequence: i + 1, createdAt: '2026-09-16T08:35:00Z',
  filesystemReferences: i === 0 ? [{ referenceId: 'reference:notes', workspaceId: 'workspace:preview', logicalPath: 'notes.txt',
    displayName: 'notes.txt', kind: 'file', mediaType: 'text/plain', byteLength: 120 }] : [], pluginSelections: [], feedback: null })) as SessionProjection['messages'];
if (previewParams.has('code-spacing')) {
  messages[3]!.content = [
    '1. **状态** `enabled`', '   ```ts', '   const enabled = false;', '   ```', '   `false` 表示已停用。',
    '', '普通段落 `enabled`', '', '```ts', 'showStatus();', '```',
  ].join('\n');
}
if (previewParams.has('markdown-notes')) {
  messages[1]!.content = '甲轮引用[^注]。\n\n[^注]: 注释只属于第一条消息。';
  messages[3]!.content = '### 公共视觉规范\n\n- **字体与对比度：**页面标题。\n- **阴影与层级：**普通分组。\n- **按钮与容器：**布局根据**实际窗格宽度**换行。\n\n' + '长文附录。'.repeat(5000) + '\n\n乙轮首次[^注]、再次[^注]。\n\n[^注]: 注释只属于第二条消息。';
}
if (previewParams.has('thumbnails')) {
  // Actual message/attachment components with four local, known image sizes; no Host needed.
  const assets = new Map<string, Blob>();
  const samples = [[1440, 810], [500, 900], [1800, 240], [16, 16]] as const;
  messages[2]!.content = '这几张图片在对话里是什么样子？';
  messages[2]!.filesystemReferences = samples.map(([width, height], i) => {
    const name = `${width}x${height}.svg`;
    const skies = ['#b8d6df', '#ecd7bd', '#d0dee4', '#d2e8d6'];
    const art = `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="0 0 160 100" preserveAspectRatio="xMidYMid slice"><rect width="160" height="100" fill="${skies[i]}"/><circle cx="100" cy="32" r="15" fill="#fff0c8"/><path d="M0 64 46 24 79 58 110 39 160 64V100H0Z" fill="#688d8c"/><path d="M0 77 40 51 92 74 144 48 160 53V100H0Z" fill="#305c66"/></svg>`;
    const blob = new Blob([art], { type: 'image/svg+xml' }); assets.set(name, blob);
    return { referenceId: `ref:${name}`, workspaceId: 'fixture:images', logicalPath: name, displayName: name,
      kind: 'file', mediaType: blob.type, byteLength: blob.size };
  });
  const originalFetch = window.fetch.bind(window);
  window.fetch = async (input, init) => {
    if (new URL(input instanceof Request ? input.url : String(input), location.href).pathname === `/api/conversation/sessions/${encodeURIComponent(sessionId)}/resources/read` && init?.method === 'POST') {
      const { workspaceId, logicalPath } = JSON.parse(String(init.body));
      if (workspaceId === 'fixture:images') return assets.has(logicalPath) ? new Response(assets.get(logicalPath)) : new Response(null, { status: 404 });
    }
    return originalFetch(input, init);
  };
}
if (navigationCheck) {
  messages[1]!.content = Array.from({ length: 12 }, (_, index) => `历史说明 ${index + 1}：保留多轮消息，检查到底部时最新标题无需顶到阅读线。`).join('\n\n');
  messages[3]!.content = '这是最新一轮的短回答。';
}
const initial: SessionProjection = { ...base, revision: 4, messages, timeline: messages.map((message) => ({
  kind: 'message', timelineId: `timeline:${message.messageId}`, messageId: message.messageId, sequence: message.sequence,
  ...(message.role === 'assistant' ? { streamId: `stream:${message.messageId}`, runId: message.runId } : {}),
})) };
if (previewParams.has('queue')) {
  initial.queuedInputs = ['带末尾换行的排队消息。' + '\n'.repeat(24), '长文本不应撑开输入区域。'.repeat(100)].map((text, i) => ({
    commandId: `command:queued:${i}`, messageId: `message:queued:${i}`, runId: 'run:second', status: 'queued', text,
    filesystemReferences: [], pluginSelections: [], sequence: 10 + i, createdAt: '2026-11-09T14:00:00Z',
  }));
}
if (layoutCheck) {
  const narrative = { narrativeId: 'narrative:layout', runId: 'run:second', providerRequestId: 'provider:second', sequence: 4,
    createdAt: '2026-10-15T08:00:00Z', content: '先检查字体、长命令和表格布局。执行完成后，这段过程说明会自动折叠，最终回答保持可见。' };
  if (disclosureCheck) narrative.content = Array.from({ length: 24 }, (_, i) =>
    `执行过程 ${i + 1}：检查当前工作区、读取相关代码并核对实际输出。展开后应从此处向下阅读，收起后仍能看到当前回答。`).join('\n\n');
  const activity = { activityId: 'activity:layout', kind: 'tool' as const, status: 'completed' as const, runId: 'run:second', sequence: 5,
    label: `printf 'Reading layout'; ${'rg --files userspace/gui/src/components/local-agent; '.repeat(20)}` };
  messages[3] = { ...messages[3]!, sequence: 6, content: '字体与阅读布局检查完成。正文保持居中，宽内容可以在两侧留白中展开。\n\n| 项目 | 当前设置 | 实际表现 | 操作说明 | 状态 |\n| --- | --- | --- | --- | --- |\n| 正文 | 14px | 居中阅读列 | 设置可调整 | 完成 |\n| 代码 | 12px | 独立字号 | 长行在块内滚动 | 完成 |\n\n```ts\nconst view = { body: 14, code: 12, align: "center", description: "Keep long content inside its own readable surface." };\n```' };
  initial.narratives = [narrative]; initial.activities = [activity]; initial.revision = 6;
  initial.timeline = [...initial.timeline.slice(0, 3),
    { kind: 'narrative', narrativeId: narrative.narrativeId, timelineId: 'timeline:layout-narrative', streamId: 'stream:layout-narrative', sequence: 4, providerRequestId: narrative.providerRequestId },
    { kind: 'toolGroup', timelineId: 'timeline:layout-tool', activityIds: [activity.activityId], sequence: 5 },
    { ...initial.timeline[3]!, sequence: 6 },
  ];
  initial.run = { runId: 'run:second', profileId: 'profile:preview', status: 'running', workspaceBindings: [] };
  if (disclosureCheck) {
    initial.run.status = 'completed';
    messages[3]!.content += '\n\n' + Array.from({ length: 10 }, (_, i) => `最终回答 ${i + 1}：正文保持原有顺序与折叠语义，检查展开时按钮的位置。`).join('\n\n');
  }
}
// Long mixed terminal summaries must remain readable on hover, keyboard focus and expansion.
if (previewParams.has('tool-summary')) {
  const operations = ['plugin.search', 'plugin.activate', 'fs.read', 'fs.write', 'powershell'];
  initial.activities = Array.from({ length: 26 }, (_, index) => ({
    activityId: `activity:summary:${index}`, kind: 'tool', runId: 'run:second', sequence: 5,
    status: index < 22 ? 'completed' : index < 24 ? 'rejected' : index === 24 ? 'failed' : 'cancelled',
    label: operations[index % operations.length]!,
    tool: { operation: operations[index % operations.length]!, resources: [] },
  }));
  initial.messages[3] = { ...initial.messages[3]!, sequence: 6, content: '工具汇总阅读检查。展开、悬停及键盘聚焦均应显示完整摘要。' };
  initial.timeline = [...initial.timeline.slice(0, 3),
    { kind: 'toolGroup', timelineId: 'timeline:summary', activityIds: initial.activities.map(activity => activity.activityId), sequence: 5 },
    { ...initial.timeline[3]!, sequence: 6 },
  ];
  initial.revision = 6;
}
if (previewParams.has('computer')) {
  const activity: SessionProjection['activities'][number] = {
    activityId: 'activity:computer', kind: 'tool', status: 'completed', runId: 'run:second', sequence: 5,
    label: 'browser.page', tool: { operation: 'browser.page', resources: [], computer: {
      action: 'inspect', input: { action: 'inspect', previewId: 'preview:design' },
      page: { title: 'Design preview' }, result: { status: 'ready' },
    } },
  };
  initial.activities = [activity];
  initial.messages[3] = { ...initial.messages[3]!, sequence: 6, content: '已检查界面。' };
  initial.timeline = [...initial.timeline.slice(0, 3),
    { kind: 'toolGroup', timelineId: 'timeline:computer', activityIds: [activity.activityId], sequence: 5 },
    { ...initial.timeline[3]!, sequence: 6 },
  ];
  initial.revision = 6;
}
const approval = { approvalId: 'approval:preview', callId: 'call:preview', runId: 'run:second', sequence: 5, createdAt: '2026-09-16T08:35:00Z', preview: { summary: '执行 bash：make test', effects: ['external'], logicalTargets: ['host:container'],
  authorizationScope: 'runHostShell', authorizationContext: { workspaceRoot: '/project/example' } } };
const question: InteractionProjection = { interactionId: 'question:preview', callId: 'call:question-preview',
  runId: 'run:first', sequence: 5, createdAt: '2026-10-11T02:00:00Z', status: 'pending', mode: 'continue', kind: 'question',
  prompt: '“左上角的电脑控制图标”具体指哪个位置？这会决定它属于现有窗口内的显示插件，还是需要一个不抢焦点的原生桌面浮层。\n\n我会继续核查与位置无关的接口、插件更新和调用边界。',
  options: [
    { id: 'desktop', label: '系统桌面左上角', description: previewParams.has('markdown-option') ? '第一段\n\n第二段含 [![图示说明](fig.png)](notes.md) 结束。' : '切换到其他应用后仍可见，点击展开电脑控制预览。' },
    { id: 'window', label: 'Achbit 窗口左上角', description: '放在应用标题栏或导航区域内，作为预览与状态入口。' },
  ], allowFreeform: previewParams.get('freeform') !== 'false',
};
const questionProjection = (long: boolean): SessionProjection => ({ ...initial, revision: 5,
  messages: initial.messages.slice(0, 2),
  interactions: [{ ...question, prompt: long ? `${question.prompt}\n\n${'长问题检查：保留原文、换行与完整的可操作区域，不应出现横向溢出。'.repeat(8)}` : question.prompt }],
  activities: [{ activityId: question.interactionId, kind: 'interaction', status: 'waiting', label: question.prompt,
    runId: question.runId, callId: question.callId, sequence: question.sequence }],
  timeline: [...initial.timeline.slice(0, 2), { kind: 'toolGroup', timelineId: 'timeline:question', sequence: 5, activityIds: [question.interactionId] }],
});
function answeredQuestionProjection():SessionProjection {
  const source = questionProjection(true);
  const question = {...source.interactions[0]!,status:'answered' as const,response:'window'};
  const answer = {...messages[0]!,messageId:'answered-choice',sequence:6,content:'window',commandId:'gui-answer',
    filesystemReferences:[],replyToInteraction:{interactionId:question.interactionId,prompt:question.prompt}};
  return {...source, revision:6, interactions:[question], messages:[...source.messages,answer],
    timeline:[...source.timeline,{kind:'message',timelineId:'timeline:answer',messageId:answer.messageId,sequence:6}]};
}
useLocalAgentStore.setState({ sessionId, projection: initialMode==='question-answered' ? answeredQuestionProjection() : initialMode.startsWith('question') ? questionProjection(initialMode === 'question-long') : initial, loading: false, submitting: false, catalogBusy: false,
  profiles: [{ id: 'profile:preview', name: 'DeepSeek Flash', enabled: true }] as never, selectedProfileId: 'profile:preview' });

function Preview() {
  const projection = useLocalAgentStore((state) => state.projection)!;
  const display = useDisplayedConversation();
  const [mode, setMode] = useState(initialMode);
  const [result, setResult] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [layoutCache] = useState(() => new ConversationLayoutCache());
  const [failEdit, setFailEdit] = useState(false);
  const [language, setLanguage] = useState<'zh-CN' | 'en-US'>(previewParams.get('language') === 'en-US' ? 'en-US' : 'zh-CN');
  const presentation = usePresentedCommittedContent(projection, language);
  const viewport = useConversationViewport({ sessionId, loading: false, projection, presentationLayoutKey: presentation.layoutKey,
    assistantDraftLayoutKey: '', timelineExtentKey: String(projection.revision) });
  const composer = useAgentComposer(language, viewport.setLatestFollowMode);
  const items = useMemo(() => projectionItems(projection), [projection]);
  useEffect(() => {
    if (!disclosureCheck) return;
    const record = (event: MouseEvent) => {
      const button = (event.target as Element).closest<HTMLElement>('.conversation-process-toggle');
      if (!button) return;
      const before = button.getBoundingClientRect().top;
      requestAnimationFrame(() => requestAnimationFrame(() => {
        document.documentElement.dataset.disclosureCheck = JSON.stringify({
          before, after: button.getBoundingClientRect().top, expanded: button.getAttribute('aria-expanded'),
        });
      }));
    };
    document.addEventListener('click', record, true);
    return () => document.removeEventListener('click', record, true);
  }, []);
  useEffect(() => { useLocalAgentStore.setState({
    editMessage: async (messageId, text, expectedRevision): Promise<CommandReply> => {
      setResult(JSON.stringify({ messageId, text, expectedRevision }));
      if (failEdit) { useLocalAgentStore.setState({ error: 'fixture_edit_failed' }); throw new Error('fixture_edit_failed'); }
      useLocalAgentStore.setState({ error: null });
      return { schemaVersion: COMMAND_REPLY_VERSION, status: 'accepted', commandId: 'command:fixture:edit', sessionId, revision: expectedRevision + 1 };
    },
    respondInteraction: async (response, interactionId): Promise<CommandReply> => {
      setResult(JSON.stringify({ interactionId, response }));
      if (failEdit) throw new Error('fixture_answer_failed');
      const current = useLocalAgentStore.getState().projection!;
      const revision = current.revision + 1;
      useLocalAgentStore.setState({ projection: { ...current, revision,
        interactions: current.interactions.map(value => value.interactionId === interactionId ? { ...value, status: 'answered', response } : value),
      } });
      return { schemaVersion: COMMAND_REPLY_VERSION, status: 'accepted', commandId: 'command:fixture:answer', sessionId, revision };
    },
    respondApproval: async (decision, scope): Promise<CommandReply> => {
      setResult(JSON.stringify({ decision, scope })); setMode('message');
      const revision = projection.revision + 1;
      useLocalAgentStore.setState({ projection: { ...projection, revision, pendingApproval: null, pendingApprovals: [],
        activities: projection.activities.map((activity) => activity.kind === 'approval'
          ? { ...activity, status: decision === 'allow' ? 'completed' : 'denied' } : activity) } });
      return { schemaVersion: COMMAND_REPLY_VERSION, status: 'accepted', commandId: 'command:fixture:approval', sessionId, revision };
    },
  }); }, [failEdit, projection]);
  const changeMode = (next: string) => {
    setMode(next); setResult('');
    if (next.startsWith('question')) {
      useLocalAgentStore.setState({ projection: questionProjection(next === 'question-long') });
      return;
    }
    const permission = next === 'approval';
    useLocalAgentStore.setState({ projection: { ...initial, pendingApproval: permission ? approval : null, pendingApprovals: permission ? [approval] : [],
      run: permission ? { runId: approval.runId, profileId: 'profile:preview', status: 'waiting', waitingReason: 'approval', workspaceBindings: [] } : initial.run,
      activities: permission ? [{ activityId: 'approval:preview', kind: 'approval', status: 'waiting',
        label: approval.preview.summary, runId: approval.runId, callId: approval.callId, sequence: 5 }] : [],
      timeline: permission ? [...initial.timeline.slice(0, 3), { kind: 'toolGroup', timelineId: 'permission:preview', sequence: 5,
        activityIds: ['approval:preview'] }, initial.timeline[3]!] : initial.timeline,
    } as SessionProjection });
  };
  return <>
    <style>{`*{box-sizing:border-box}html,body,#root{height:100%;margin:0;font-family:var(--ac-font-ui);color:var(--ac-foreground);background:var(--ac-surface)}#root{display:grid;grid-template-rows:auto minmax(0,1fr) auto}.fixture-toolbar{display:flex;gap:12px;flex-wrap:wrap;padding:12px 24px;font-size:14px}.fixture-toolbar select{font:inherit}.fixture-main{width:min(100%,${previewParams.get('width') === 'narrow' ? '420px' : '1000px'});margin:auto;grid-template-rows:minmax(0,1fr) auto}.fixture-main .local-agent__transcript{padding:22px 0}.fixture-result{font-size:12px;margin:0;padding:8px 24px;white-space:pre-wrap}`}</style>
    {layoutCheck && <style>{`.fixture-workbench{display:grid;grid-template-columns:minmax(0,1fr) 260px;min-height:0}.fixture-workbench>.fixture-main{width:100%}@media(max-width:900px){.fixture-workbench{grid-template-columns:minmax(0,1fr)}.fixture-workbench>aside{display:none}}`}</style>}
    <nav className="fixture-toolbar"><select aria-label="检查模式" value={mode} onChange={(event) => changeMode(event.target.value)}>
      <option value="message">消息操作</option><option value="approval">宿主权限</option><option value="question">回答卡片</option><option value="question-long">长问题</option></select>
      <button type="button" onClick={() => changeMode('question')}>重置回答卡片</button>
      {layoutCheck && <button type="button" onClick={() => useLocalAgentStore.setState({ projection: { ...projection,
        run: { ...projection.run!, status: projection.run?.status === 'completed' ? 'running' : 'completed' } } })}>
        {projection.run?.status === 'completed' ? '重新执行' : '完成执行'}
      </button>}
      {navigationCheck && <><button onClick={viewport.scrollToLatest}>滚动到底部</button>
        <button onClick={() => useLocalAgentStore.setState({ projection: { ...projection, revision: projection.revision + 1,
          messages: projection.messages.map((message, index) => index === projection.messages.length - 1
            ? { ...message, content: `${message.content}\n\n追加最新正文，检查布局增长后的高亮。` } : message) } })}>追加最新正文</button>
        <button onClick={() => { if (viewport.bodyRef.current) { viewport.setLatestFollowMode(false); viewport.bodyRef.current.scrollTop = 0; } }}>回看历史</button></>}
      <select aria-label="配色模式" defaultValue={document.documentElement.dataset.theme} onChange={(event) => { document.documentElement.dataset.theme = event.target.value; }}><option value="light">浅色</option><option value="dark">深色</option></select>
      <select aria-label="语言" value={language} onChange={(event) => setLanguage(event.target.value as typeof language)}><option value="zh-CN">中文</option><option value="en-US">English</option></select>
      <label><input type="checkbox" checked={failEdit} onChange={(event) => setFailEdit(event.target.checked)} />模拟提交失败</label>
      <button type="button" onClick={() => setError('preview_action_failed')}>显示操作错误</button>
    </nav>
    <div className={layoutCheck ? 'fixture-workbench' : undefined} style={{ minHeight: 0 }}>
    <main className={`local-agent fixture-main${layoutCheck ? ' local-agent--workbench' : ''}`}><div className="local-agent__viewport"><div className="local-agent__body" ref={viewport.bodyRef} {...viewport.bodyHandlers}>
      <ConversationTranscript layoutCache={layoutCache} language={language} loading={false} projection={projection} activeProject={undefined}
        hasConversationContent displaySettledRunIds={layoutCheck ? display.displaySettledRunIds : new Set(mode.startsWith('question') ? ['run:second'] : ['run:first', 'run:second'])} onDisplayed={display.onDisplayed}
        conversationItems={items} draftItems={[]} presentation={presentation} viewport={viewport}
        openAttachment={async source => { Object.assign(window, { openedMessageAttachment: source }); }} openWorkspaceResource={async () => {}} setUiActionError={setError} canEditMessage={composer.canEditMessage} onEditMessage={composer.beginMessageEdit} />
    </div></div><ConversationComposer onOpenAttachment={async source => { Object.assign(window, { openedDraftAttachment: source }); }} conversationBodyRef={viewport.bodyRef} language={language} composer={composer} uiActionError={error}
      onDismissUiActionError={() => setError(null)} onEditBrowserReview={review => setResult(`浏览器批注：${JSON.stringify(review)}`)} /></main>
    {layoutCheck && <AchbitTaskPanel active projection={projection} language={language} />}
    </div>
    <output className="fixture-result" aria-label="命令回执">{result}</output>
  </>;
}
createRoot(document.getElementById('root')!).render(<ConversationDisplayProvider><Preview /></ConversationDisplayProvider>);
