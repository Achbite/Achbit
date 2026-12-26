// Production workbench and submit path. Only HTTP facts and their delivery order are controlled here.
import React from 'react';
import { createRoot } from 'react-dom/client';
import { bundledSkills, COMMAND_REPLY_VERSION, DEFAULT_USER_SETTINGS, type ConversationCommand, type SessionProjection } from '@achbit/protocol';
import { projectSession, emptySessionState } from '../../../session-core/src/local-agent/reducer';
import AchbitWorkbenchLayout from '../../src/achbit-gui/layout/AchbitWorkbenchLayout';
import { ConversationDisplayProvider } from '../../src/components/local-agent/ConversationDisplayProvider';
import { UiPluginsProvider } from '../../src/ui-plugins/UiPlugins';
import { useLocalAgentStore as store } from '../../src/state/localAgentStore';
import { installProductUpdateMonitor } from '../../src/services/productUpdates';
import { useSettingsStore } from '../../src/state/settingsStore';
import { installPaletteDefaults } from '../../src/theme/palette';
import { InteractionPreview } from './InteractionPreview';
import { directChatFixture } from './directChatFixture';
import '../../src/achbit-gui/styles/achbitDesignTokens.css';
import '../../src/theme/paletteBase.css';
import '../../src/achbit-gui/achbitGui.css';

const query = new URLSearchParams(location.search);
const memberBenchmark = query.has('member-benchmark');
const benchmarkSize = Number(query.get('size') ?? '1200');
const benchmarkDelay = Number(query.get('delay') ?? '150');
const benchmark = {memberReads:0, attemptReads:0, projectionReads:0, historyBytes:0,
  detailsBytes:0, cancelled:0, unchanged:0, olderPages:0, returnedTasks:0, firstPageTasks:0, firstPageBytes:0, version:0, delay:benchmarkDelay};
const richFixture = ['## 成员丰富文本', '', '| 编号 | '+ Array.from({length:9},(_,i)=>'宽列 '+(i+1)).join(' | ')+' |',
  '| --- | '+ Array.from({length:9},()=> '---').join(' | ')+' |',
  ...Array.from({length:7},(_,row)=>'| '+row+' | '+ Array.from({length:9},(_,i)=>'prefix_'+ 'longvalue'.repeat(8)+'_'+row+'_'+i).join(' | ')+' |'),
  '', '```mermaid','flowchart LR','A[Input] --> B[Process] --> C[Result]','```','',
  '```mermaid','flowchart LR','A[unfinished','```','',
  '```mermaid','%% '+ 'x'.repeat(50_100),'flowchart LR','A --> B','```','',
  '图表后正文仍可阅读'].join('\n');
const syntheticPause = (signal:AbortSignal|undefined, delay:number) => new Promise<void>((resolve,reject)=>{
  const abort=()=>{clearTimeout(timer);benchmark.cancelled++;reject(new DOMException('Aborted','AbortError'));};
  const timer=setTimeout(()=>{signal?.removeEventListener('abort',abort);resolve();},delay);
  if(signal?.aborted) abort();
  else signal?.addEventListener('abort',abort,{once:true});
});
const scenario = query.get('scene');
const direct = scenario === 'directChat' ? directChatFixture(query.get('language') === 'en-US') : null;
if (direct && query.get('theme') === 'dark') document.documentElement.dataset.theme = 'dark';
const pluginTip = query.has('plugin-tip');
// This case starts with an empty draft, not attachments saved by another fixture in the same tab.
if (scenario === 'new') sessionStorage.removeItem('achbit:composer:new:independent');
const id = scenario === 'folders' ? 'session:folder-picker' : 'session:echo', other = 'session:other', epoch = '2026-01-01T00:00:00Z';
const profile = { id: 'profile:echo', connectionId: 'connection:fixture', name: 'Fixture', model: 'fixture',
  providerFlavor: 'openai', kind: 'responses', thinking: 'disabled', enabled: true } as const;
const settings = { ...DEFAULT_USER_SETTINGS, 'workbench.language': query.get('language') === 'en-US' ? 'en-US' : 'zh-CN' };
useSettingsStore.setState({ effectiveSettings: settings, userSettings: settings, storePath: pluginTip ? null : '/fixture/settings.json' });
const blank = (sessionId: string): SessionProjection => ({ ...projectSession(emptySessionState(sessionId)), revision: 1,
  modelSettings: { profileId: profile.id, reasoningEffortOverride: null } });
let p = blank(id);
const otherView = blank(other);
const run = { runId: 'run:fixture', profileId: profile.id, status: 'running' as const, workspaceBindings: [] };
const summary = (sid: string) => ({ id: sid, title: sid, createdAt: epoch, updatedAt: epoch, workspaceBindings: [], profileId: profile.id });
// Representative navigation data goes through the real catalog, projection and selection paths.
const navProjects = ['工作台设计', '资料归档'].map((title, n) => ({ id: `project:${n}`, title, createdAt: epoch, updatedAt: epoch, workspaceBindings: [] }));
const navCatalog = { projects: navProjects, sessions: [
  { ...summary(id), projectId: navProjects[0].id, title: query.get('title') || '左侧导航与设置入口' },
  ...['窗口与布局', '阅读栏联动', '会话交接', '文件缩略图', '键盘回焦', '项目整理'].map((title, n) => ({ ...summary(`session:nav:${n}`), projectId: navProjects[0].id, title })),
  { ...summary(other), title: '一条独立对话' },
  ...Array.from({ length: 24 }, (_, n) => ({ ...summary(`session:loose:${n}`), title: `笔记 ${n + 1}` })),
] };
const catalog = () => direct ? direct.catalog : scenario === 'navigation' ? navCatalog : { projects: [], sessions: [summary(other), ...(created ? [summary(id)] : [])] };
let created = !direct && scenario !== 'new', serial = 0;
function message(commandId: string, text: string, messageId = `server:${++serial}`, runId?: string) {
  const sequence = p.revision + 1;
  p = { ...p, revision: sequence, messages: [...p.messages, { commandId, messageId, content: text, role: 'user', sequence,
    createdAt: epoch, filesystemReferences: [], pluginSelections: [], feedback: null, ...(runId ? { runId } : {}) }],
    timeline: [...p.timeline, { kind: 'message', sequence, timelineId: 'row:' + messageId, messageId }] };
}
if (scenario !== 'new') message('command:old', '同一句话');
if (scenario === 'opening') p = { ...p, run: { ...run, status: 'completed' } };
if (scenario === 'reading-rail') {
  for (let i=0;i<16;i++) message('command:turn:'+i, '阅读位置 '+i);
}
if (scenario === 'queue' || scenario === 'approval-message') p = { ...p, run };
if (scenario === 'unsent-attachments') {
  const attachmentNames = ['数据采样说明.txt', 'experiment-output-'.repeat(9) + '.log', '运行记录.pdf'];
  store.setState({ localInputs: [{ sessionId: id, commandId: 'command:local', submissionId: 'local', text: '待发送', attachmentNames }] });
  p = { ...p, queuedInputs: [{ commandId: 'queued:ended', messageId: 'message:ended', runId: 'run:ended',
    status: 'notApplied', text: '未处理', sequence: 2, createdAt: epoch, pluginSelections: [],
    filesystemReferences: attachmentNames.map((name, index) => ({ referenceId: 'ref:' + index,
      workspaceId: 'workspace:fixture', logicalPath: name, displayName: name, kind: 'file',
      mediaType: name.endsWith('.pdf') ? 'application/pdf' : 'text/plain', byteLength: 1024 })) }] };
}
const attempts: ConversationCommand[] = [];
function setApproval(phase: 'automatic' | 'human', decision?: 'question' | 'plan') {
  if (scenario !== 'approval-message') throw Error('Not the approval fixture');
  const seq = p.revision + 1, identity = { runId: run.runId, sequence: seq, createdAt: epoch };
  const a: NonNullable<SessionProjection['pendingApproval']> = { ...identity, approvalId: 'approval:fixture-read', callId: 'call:read',
    preview: { summary: 'Read fixture.txt', effects: ['workspaceRead'], logicalTargets: ['fixture.txt'], approvalReviewer: 'agent',
      ...(phase === 'human' ? {review: {decision:'ask',reason:'Fixture requires a human decision.'}} : {}) } };
  const question: SessionProjection['pendingInteraction'] = decision !== 'question' ? null : { ...identity, kind: 'question', mode: 'wait',
    interactionId: 'question:separate', callId:'call:q', status:'pending', prompt:'Which layout?', allowFreeform:true };
  const plan = decision === 'plan' ? { ...identity, planId:'plan:separate', revision:1, callId:'call:p',
    title:'Review the layout',summary:'Review only',steps:[{stepId:'inspect',title:'Inspect',details:'Check the layout.'}],mutationManifest:[],status:'published' as const,updatedAt:epoch } : null;
  p = { ...p, revision:seq, run: phase === 'human' ? {...run,status:'waiting',waitingReason:'approval'} : run,
    pendingApprovals:[a],pendingApproval:a, pendingInteraction:question,interactions:question?[question]:[],
    pendingPlan:plan ? { ...plan,responseMode:'confirmReviseOrCancel' } : null, plans:plan?[plan]:[],
    timeline:[...p.timeline.filter(item => item.kind !== 'plan'), ...(plan ? [{kind:'plan' as const,timelineId:'row:plan',
      sequence:seq,providerRequestId:'request:plan',planId:plan.planId,revision:plan.revision}] : [])] };
  return store.getState().refresh();
}
const profiles = direct ? [] : [profile];
const defaultProfileId = direct ? null : profile.id;
store.setState({ sessionId: created ? id : null, projection: created ? p : null, profiles,
  selectedProfileId: defaultProfileId, defaultProfileId, runtimeReady: true, profileRead: { phase: scenario === 'opening' ? 'loading' : 'ready' },
  catalogStatus: 'ready', catalog: pluginTip ? { sessions: [], projects: [] } : catalog(), welcomeIndex: 0 });
if(memberBenchmark) store.getState().observeHistory('ready');
function gate() { let release!: () => void; const promise = new Promise<void>(done => { release = done; }); return { release, promise }; }
const createGate = gate();
let memberRevision = 0;
let memberActivityChanged = new AbortController();
let readGate: ReturnType<typeof gate> | null = null;
let pending: { command: Extract<ConversationCommand, {type: 'message.submit'}>; receipt: ReturnType<typeof gate>; rejected: boolean } | undefined;
const ok = (data: unknown) => Response.json({ ok: true, data });
window.fetch = async (input, init) => {
  const path = new URL(input instanceof Request ? input.url : String(input), location.href).pathname;
  if (direct && path.endsWith('/collaboration')) return direct.handle(JSON.parse(String(init?.body)));
  if (scenario === 'folders') {
    const root = '/fixture';
    if (path === '/api/fs/initial-locations') return ok({ platform: 'linux', locations: [{ kind: 'home', label: 'Fixture', absolutePath: root }] });
    if (path === '/api/fs/browse') return ok({ absolutePath: root, parentPath: '/', entries: ['source.v2', '资料 甲', 'one.bin', 'two.bin'].map((name, index) => ({
      name, type: index < 2 ? 'directory' : 'file', absolutePath: `${root}/${name}`, hidden: false, isCodeWorkspace: false,
    })) });
    if (path.endsWith('/filesystem-references/resolve')) {
      const { references } = JSON.parse(String(init?.body)) as { references: { path: string; kind: 'directory' | 'file' }[] };
      return ok(references.map(({path, kind}, index) => ({ referenceId: `ref:${index}`, workspaceId: `workspace:${index}`,
        kind, logicalPath: kind === 'directory' ? '.' : path.split('/').at(-1), displayName: path.split('/').at(-1),
        ...(kind === 'file' ? { mediaType: 'application/octet-stream', byteLength: 0 } : {}) })));
    }
  }
  if (path.endsWith('/sessions') && init?.method === 'POST') { await createGate.promise; created = true; return ok(p); }
  if ((scenario==='reading-rail' || scenario==='navigation') && path.endsWith('/collaboration')) {
    const {action,projectId,scopeSessionId,afterRevision,...identity}=JSON.parse(String(init?.body));
    const member={id:'helper',name:'花名顾问',enabled:true,registrationId:'dsh',contacts:[],subscriptions:[],revision:1};
    const members=query.has('member-reading')?[{...member,id:'center',name:'中心Agent',sessionId:scopeSessionId,plannerMandate:true},member]:[];
    if(memberBenchmark) {
      const makeTask=(n:number) => {
        const rich=n===benchmarkSize-1, t=epoch;
        const attempt={id:'scale-a:'+n,status:'succeeded',startedAt:t,completedAt:t,
          registration:{id:'codex',kind:'codex'},result:rich ? richFixture+'\n\n回执版本 '+benchmark.version : '历史正文 '+n+' '+ '短段复核结果。'.repeat(20)};
        return {id:'scale-t:'+n,title:'归档工单 '+n,memberId:'helper',inputOrigin:'user',status:'succeeded',attempts:[attempt]};
      };
      if(action==='member.history') {
        benchmark.memberReads++;
        const revision='fixture-'+benchmark.version;
        const before=identity.before?.createdSequence;
        const end=typeof before==='number' ? before : benchmarkSize;
        const start=Math.max(0,end-Number(identity.limit ?? benchmarkSize));
        const unchanged=identity.ifRevision===revision;
        const tasks=unchanged ? [] : Array.from({length:end-start},(_,i)=>makeTask(i+start));
        const response={projectId,sessionId:scopeSessionId,member,tasks,throughSequence:99+benchmark.version,
          revision,unchanged,nextBefore:!unchanged && start>0 ? {createdSequence:start,taskId:'scale-t:'+start} : null};
        if(unchanged) benchmark.unchanged++;
        if(before!==undefined) benchmark.olderPages++;
        benchmark.returnedTasks=tasks.length;
        benchmark.historyBytes=new TextEncoder().encode(JSON.stringify(response)).length;
        if(!benchmark.firstPageTasks && !unchanged && before===undefined) {
          benchmark.firstPageTasks=tasks.length;
          benchmark.firstPageBytes=benchmark.historyBytes;
        }
        await syntheticPause(init?.signal ?? undefined,benchmark.delay);
        return ok(response);
      }
      if(action==='attempt.read') {
        benchmark.attemptReads++;
        const n=Number(String(identity.attemptId).split(':').at(-1));const task=makeTask(n);
        const item={task,attempt:task.attempts[0], activity:[{kind:'message',role:'assistant',state:'completed',
          itemId:'activity:'+n,sequence:1,createdAt:epoch,text:'过程正文 '+n+' '+ '中间说明。'.repeat(32)}],nextBeforeActivitySequence:null};
        benchmark.detailsBytes+=new TextEncoder().encode(JSON.stringify(item)).length;
        await syntheticPause(init?.signal ?? undefined,22);
        return ok(item);
      }
      if(action==='project.snapshot'){
        if(afterRevision) return new Promise<Response>((_,reject)=>init?.signal?.addEventListener('abort',()=>reject(new DOMException('Aborted','AbortError')),{once:true}));
        return ok({projectId,scopeSessionId,snapshotRevision:'scale',throughSequence:0,busEventCount:0,members,tasks:[],rules:[],waiting:[],events:[]});
      }
    }
    const live=query.has('member-live');
    if (live && action === 'attempt.read' && identity.attemptId === 'A' && identity.afterActivityCursor === String(memberRevision)) {
      const signal = init?.signal ? AbortSignal.any([memberActivityChanged.signal, init.signal]) : memberActivityChanged.signal;
      if (!signal.aborted) await new Promise<void>(wake => signal.addEventListener('abort', () => wake(), { once: true }));
      init?.signal?.throwIfAborted();
    }
    const done=!live || memberRevision>=3;
    const sourceTurns=query.has('member-source-turns');
    const waitingRound=query.has('member-waiting-round');
    const waitingAttempt={id:'paused-mail',status:'waiting',replyTo:'question:mail',startedAt:'2026-01-01T00:00:01Z',
      completedAt:'2026-01-01T00:00:04Z',registration:{id:'codex',kind:'codex'}};
    const attempt={id:'A',status:done?'succeeded':'running',result:done?'完成核查':undefined,registration:{id:'dsh',kind:'dsh'},
      ...(sourceTurns ? {historySource:{kind:'official',driver:'dsh'}} : {}),
      ...(waitingRound ? {replyTo:'question:mail',startedAt:'2026-01-01T00:00:06Z',completedAt:'2026-01-01T00:00:10Z',
        registration:{id:'codex',kind:'codex'}} : {})};
    const task={id:'T',title:'检查资料',memberId:member.id,status:attempt.status,dependsOn:[],attempts:waitingRound?[waitingAttempt,attempt]:[attempt],
      ...(sourceTurns || waitingRound ? {inputOrigin:'user'} : {})};
    const oldAttempt={...attempt,id:'old',status:'succeeded',result:Array.from({length:45},(_,n)=>'历史正文 '+n).join('\n\n')};
    const oldTask={...task,id:'old-task',title:'上一项交付',status:'succeeded',attempts:[oldAttempt]};
    const tasks=members.length?(live?[oldTask,task]:[task]):[];
    if(action==='member.history')return ok({projectId,sessionId:scopeSessionId,member,tasks,throughSequence:9+memberRevision});
    if(action==='attempt.read' && identity.attemptId==='old')return ok({task:oldTask,attempt:oldAttempt,activity:[]});
    if(action==='attempt.read' && query.has('member-pages')) {
      const last=200+memberRevision;
      const window=(before?:number)=>{const end=before===undefined?last:before-1;
        return Array.from({length:Math.min(100,end)},(_,i)=>Math.max(1,end-99)+i);};
      const activity=window(identity.beforeActivitySequence), letters=window(identity.beforeCommunicationSequence);
      const at=(n:number)=>new Date(Date.UTC(2026,0,1,0,0,n)).toISOString();
      return ok({task,attempt,activityCursor:String(memberRevision),
        activity:activity.map(n=>({kind:'message',role:'assistant',state:'completed',sequence:n,itemId:'paged-'+n,
          createdAt:at(n),text:'活动 '+n+(n===199?' r'+memberRevision:'')})),
        nextBeforeActivitySequence:activity[0]>1?activity[0]:null,
        communications:letters.map(n=>({messageId:'letter-'+n,sequence:n,createdAt:at(n),receivedAt:at(n),readerInput:true,direction:'received',type:'message',
          sender:{id:'center',name:'中心'},recipients:[{id:'helper',name:'成员'}],text:'信件 '+n})),
        nextBeforeCommunicationSequence:letters[0]>1?letters[0]:null});
    }
    if(action==='attempt.read' && waitingRound) {
      const paused=identity.attemptId===waitingAttempt.id;
      const at=(second:number)=>new Date(Date.UTC(2026,0,1,0,0,second)).toISOString();
      return ok({task,attempt:paused?waitingAttempt:attempt,activity:[
        {kind:'message',role:'assistant',sequence:1,itemId:paused?'before-pause':'after-reply',
          createdAt:at(paused?2:7),state:'completed',text:paused?'准备邮寄问题':'收到答复后核对'},
        {kind:'tool',sequence:2,itemId:paused?'send-first':'read-second',createdAt:at(paused?3:8),state:'completed',
          label:paused?'projectSend':'projectRead'},
      ]});
    }
    if(action==='attempt.read' && sourceTurns) {
      const fact=(sequence:number, kind:string, fields:object) => ({sequence,kind,state:'completed',
        createdAt:new Date(Date.UTC(2026,0,1,0,0,sequence)).toISOString(),itemId:'turn-fixture-'+sequence,...fields});
      return ok({task,attempt,nextBeforeActivitySequence:null,activity:[
        fact(1,'message',{role:'user',text:'PROMPT-PRIVATE'}),
        fact(2,'message',{role:'assistant',text:'第一轮前置说明',vendorTurn:1}),
        fact(3,'tool',{label:'commandExecution',commandPreview:'pwd',vendorTurn:1}),
        fact(4,'message',{role:'assistant',text:'第一轮中间说明',vendorTurn:1}),
        fact(5,'message',{role:'assistant',phase:'final',text:'第一轮正式答复',vendorTurn:1}),
        fact(6,'message',{role:'user',phase:'turnStart',vendorTurn:2}),
        fact(7,'message',{role:'assistant',text:'第二轮前置说明',vendorTurn:2}),
        fact(8,'tool',{label:'commandExecution',commandPreview:'ls',vendorTurn:2}),
        fact(9,'message',{role:'assistant',phase:'final',text:'第二轮正式答复',vendorTurn:2}),
      ]});
    }
    if(action==='attempt.read')return ok({task,attempt,...(live ? { activityCursor: String(memberRevision) } : {}),activity:[
      {kind:'tool',state:'completed',itemId:'read',sequence:1,label:'read',inputPreview:'project/文档/'+ 'long-path-'.repeat(18)+'notes.md'},
      {kind:'tool',state:'failed',itemId:'search',sequence:2,label:'grep',inputPreview:'boundary'},
      ...(live ? [
        {kind:'tool',state:'completed',itemId:'edit',sequence:3,label:'fileChange',inputPreview:'src/reader.ts'},
        {kind:'tool',state:'completed',itemId:'shell',sequence:4,label:'commandExecution',commandPreview:'node --test reader.mjs'},
      ] : []),
      ...Array.from({length:Math.min(memberRevision,2)},(_,n)=>({kind:'message',role:'assistant',state:'completed',
        itemId:'comment-'+n,sequence:5+n,text:'正在核对第 '+(n+1)+' 批资料'})),
    ],nextBeforeActivitySequence:null});
    if(action==='attempt.tool.read') {
      const calls=Number(document.documentElement.dataset.toolReads??0);
      document.documentElement.dataset.toolReads=String(calls+1);
      return ok({projectId,scopeSessionId,...identity,available:true,text:'记录内容',nextOffset:null});
    }
    if (action==='team.activate') return ok({});
    if (action==='project.snapshot') {
      if (afterRevision) return new Promise<Response>((_,reject)=>init?.signal?.addEventListener('abort',()=>reject(new DOMException('Aborted','AbortError')),{once:true}));
      return ok({projectId,scopeSessionId,snapshotRevision:'fixture',throughSequence:0,busEventCount:0,members,tasks,rules:[],waiting:[],events:[]});
    }
  }
  if (path.endsWith('/commands')) {
    const command = JSON.parse(String(init?.body)) as ConversationCommand;
    if (scenario === 'navigation' && command.type === 'session.collaboration.set' && command.sessionId === id) {
      attempts.push(command);
      p = { ...p, revision: p.revision + 1, collaborationRole: command.role };
      return ok({ schemaVersion: COMMAND_REPLY_VERSION, commandId: command.commandId, sessionId: id, revision: p.revision, status: 'accepted' });
    }
    if (scenario === 'approval-message') attempts.push(command);
    if (command.type !== 'message.submit' || command.sessionId !== id || pending) throw Error('unexpected fixture command');
    const item = pending = { command, receipt: gate(), rejected: false };
    await item.receipt.promise; pending = undefined;
    return ok({ schemaVersion: COMMAND_REPLY_VERSION, commandId: command.commandId, sessionId: id, revision: p.revision,
      ...(item.rejected ? { status: 'rejected', error: { code: 'input_declined', message: '此消息未送达。' } } : { status: 'accepted' }) });
  }
  if (path.endsWith('/projection')) {
    if(memberBenchmark) benchmark.projectionReads++;
    if (decodeURIComponent(path).includes('/'+other+'/')) return ok(otherView);
    if (scenario === 'navigation') {
      const sid = decodeURIComponent(path.split('/').at(-2) ?? '');
      if (sid !== id && navCatalog.sessions.some(s => s.id === sid)) return ok(blank(sid));
    }
    if (readGate) await readGate.promise;
    return ok(p);
  }
  if (path.endsWith('/statuses')) return ok([p, otherView].map(v => ({ sessionId: v.sessionId, revision: v.revision,
    run: v.run ? { runId:v.run.runId,status:v.run.status,waitingReason:v.run.waitingReason } : null })));
  if (path.endsWith('/catalog')) return ok(catalog());
  if (pluginTip && path.endsWith('/conversation/plugins')) {
    const items = [
      ...['github', 'arxiv', 'pdf'].map(id => ({ id, origin: 'first-party', kind: 'host', name: id, summary: id })),
      ...Object.entries(bundledSkills).map(([id, skill]) => ({ id, origin: 'builtin', kind: 'skill', ...skill })),
    ];
    return ok({ revision: 'fixture', plugins: items.map(({ id, origin, kind, name, summary }) => ({
      uri: 'plugin://' + id + '@' + origin, displayName: name, shortDescription: summary, activationMediaTypes: [],
      enabled: true, available: true, source: 'builtin', category: 'reference', contributionKind: kind, discovery: 'searchOnly',
      management: { key: 'plugins.disabled', id },
    })) });
  }
  if (pluginTip && path.endsWith('/plugin-services')) return ok({ services: [] });
  if (pluginTip && path.endsWith('/plugin-services/events')) return new Response(new ReadableStream({ start(controller) {
    controller.enqueue(new TextEncoder().encode('event: ready\ndata: {}\n\n'));
    init?.signal?.addEventListener('abort', () => controller.close(), { once: true });
  } }), { headers: { 'Content-Type': 'text/event-stream' } });
  if (path.endsWith('/plugins')) return ok({ revision: 'fixture', plugins: [] });
  if (path.endsWith('/llm/profiles')) return ok({ profiles, connections: [], defaultProfileId });
  if (path.endsWith('/llm/usage')) return ok({ query: JSON.parse(String(init?.body)), coverageFrom: 0, currency: 'USD',
    totals: { calls: 0, reportedCalls: 0, pricedCalls: 0, cacheReportedCalls: 0, cacheReportedInputTokens: 0, inputTokens: 0,
      outputTokens: 0, cacheReadTokens: 0, estimatedCost: 0 }, buckets: [], connections: [], sessions: [] });
  throw Error('unexpected fixture route: ' + path);
};
Object.assign(window, { echoFixture: {
  direct,
  removeDirectProjects() {
    if (!direct) throw Error('Missing direct chat fixture');
    direct.detach();
    store.setState({ catalog: direct.catalog });
  },
  installProductUpdateMonitor,
  readMarker: () => store.getState().readRunMarkers[id] ?? null,
  finishRun(runId: string) {
    p = { ...p, revision: p.revision + 1, run: { ...run, runId, status: 'completed' } };
    store.setState({ projection: p });
  },
  profilePhase(phase: 'error' | 'ready') {
    store.setState({ profileRead: phase === 'ready' ? { phase } : { phase, message: 'profile_read_failed' } });
  },
  navigationDensity(density: 'compact' | 'comfortable') {
    useSettingsStore.setState(({effectiveSettings}) => ({effectiveSettings: {...effectiveSettings, 'gui.navigationDensity':density}}));
  },
  settingsReady() { useSettingsStore.setState({ storePath: '/fixture/settings.json' }); },
  disabledPlugins: () => useSettingsStore.getState().userSettings['plugins.disabled'],
  create: createGate.release,
  advanceMember() { memberRevision++; memberActivityChanged.abort(); memberActivityChanged = new AbortController(); },
  readerBenchmark:()=>({...benchmark}),
  changeMemberReceipt() { benchmark.version++; },
  slowMember(delay:number) { benchmark.delay=delay; },
  openPrimary:()=>store.getState().activateSession(id),
  readingContent(kind: 'empty'|'task'|'output'|'project') {
    if (scenario!=='reading-rail') throw Error('Wrong reading fixture');
    const revision=p.revision+1;
    p={...p,revision,collaborationRole:kind==='project'?'planner':'standard',
      todoList:kind==='task'?{runId:run.runId,revision,sequence:revision,updatedAt:epoch,items:[{text:'Read the source',status:'pending'}]}:null,
      deliverables:kind==='output'?[{sessionId:id,runId:run.runId,presentationRunId:run.runId,recordId:'record',callId:'call',
        deliveryId:'delivery',artifactId:'file',sequence:revision,contentType:'text/plain',contentMode:'fixed',label:'Actual output',
        createdAt:epoch,presentedAt:epoch,updatedAt:epoch}]:[]};
    store.setState({projection:p});
  },
  setApproval, attempts: () => attempts, permission: () => p.pendingApproval?.approvalId,
  command: () => pending?.command,
  selected: () => store.getState().sessionId,
  openOther: () => store.getState().activateSession(other), // same selection operation used by a desktop completion-open event
  commit() {
    const c = pending!.command;
    if (c.runId) p = { ...p, revision: p.revision + 1, queuedInputs: [...p.queuedInputs, { commandId: c.commandId,
      messageId: `queued:${++serial}`, text: c.text, createdAt: epoch, status: 'queued', sequence: p.revision + 1,
      runId: c.runId, filesystemReferences: [], pluginSelections: [] }] };
    else { message(c.commandId, c.text); p = { ...p, run }; }
  },
  foreign() { message('command:other-window', pending!.command.text); },
  refresh: () => store.getState().refresh(),
  reply(reject = false) { pending!.rejected = reject; pending!.receipt.release(); },
  holdRead() { readGate = gate(); },
  releaseRead() { readGate?.release(); readGate = null; },
  async consume() { const [q, ...rest] = p.queuedInputs; if (!q) throw Error('queue empty'); p = { ...p, queuedInputs: rest };
    message(q.commandId, q.text, q.messageId, q.runId); await store.getState().refresh(); },
} });
installPaletteDefaults();
createRoot(document.querySelector('#root')!).render(<InteractionPreview><UiPluginsProvider><ConversationDisplayProvider>
  <AchbitWorkbenchLayout apiStatus={pluginTip ? 'connected' : 'checking'} />
</ConversationDisplayProvider></UiPluginsProvider></InteractionPreview>);
