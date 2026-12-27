import { MarkdownContent } from '../../src/components/local-agent/BufferedMarkdown';
import readme from '../../../../README.md?raw';
import development from '../../../../docs/development.md?raw';
import React from 'react';
import { fileHintSession } from './fileHintSession';
import { changeOverlaySession } from './changeOverlaySession';
import { BrowserChrome } from '../../src/components/local-agent/BrowserChrome';
import { measureBrowserSurface } from '../../src/components/local-agent/nativeBrowserLayout';
import '../../src/components/local-agent/documentPreview.css';
import type { BrowserViewport, NativePage } from '../../src/services/nativeBrowser';
import { mountReaderTreeReplay } from './readerTreeReplay';
import { attachmentWorkbench } from './attachmentWorkbench';
import { artifactOpeningSession } from './artifactOpeningSession';
import { InteractionPreview } from './InteractionPreview';
import { emptySessionState, projectSession } from '../../../session-core/src/local-agent/reducer';
import { createRoot } from 'react-dom/client';
import AchbitWorkbenchLayout from '../../src/achbit-gui/layout/AchbitWorkbenchLayout';
import { ConversationDisplayProvider } from '../../src/components/local-agent/ConversationDisplayProvider';
import { useConversationHost } from '../../src/components/local-agent/ConversationHost';
import { requestReader, saveViewState } from '../../src/components/local-agent/readerState';
import { useLocalAgentStore } from '../../src/state/localAgentStore';
import { useSettingsStore } from '../../src/state/settingsStore';
import { installPaletteDefaults } from '../../src/theme/palette';
import { UiPluginsProvider } from '../../src/ui-plugins/UiPlugins';
import '../../src/achbit-gui/styles/achbitDesignTokens.css';
import '../../src/theme/paletteBase.css';
import '../../src/achbit-gui/achbitGui.css';
import '../../src/components/shared/focus.css';

const cards = new URLSearchParams(location.search).get('attachmentCards');
const sessionId = cards ? `session:attachment-workbench:${cards}` : 'session:reader-workbench';
const file = (name: string) => ({ kind: 'file' as const, path: '/fixture/' + name });
const host = useConversationHost();
const opened: string[] = [];
const folders: string[] = [], external: string[] = [];
const watching = new Set<string>();
let treeGeneration = 0;
const treeResources: { generation: number; ref: WeakRef<object> }[] = [];
const directoryListeners = new Set<() => void>();
const doc = 'notes/index.md';
const progressiveSource = ['# Progressive document', '[Go to final heading](#last-section) · [defined below][end]', '',
  '| left | right |', '|---|---|', '| A &amp; B | &copy; |', '', ...Array.from({ length: 1250 }, (_, n) => 'Paragraph ' + n + ' with **formatted text** and a named reference [end].\n'),
  '## Last section', 'FINAL-READER-MARKER $x^2$', '', '[end]: ../Agent.md'].join('\n');
const saves: { bytes: number; type: string; width: number; height: number }[] = [];
const designImages: Blob[] = [];
host.saveImage = async ({ blob }) => {
  const image = await createImageBitmap(blob);
  if (artifactCase === 'design') designImages.push(blob);
  saves.push({ bytes: blob.size, type: blob.type, width: image.width, height: image.height });
  image.close();
};
const directorySize = new URLSearchParams(location.search).get('files') === '5000' ? 5000 : 0;
const largeFiles = Array.from({ length: directorySize }, (_, index) => {
  const name = 'large-' + String(index + 1).padStart(5, '0') + '.md';
  return { kind: 'file' as const, name, resource: { workspaceId: 'fixture', logicalPath: name } };
});
const openingFence = '```text\n';
const longCode = 'a'.repeat(4096 - 5 - openingFence.length) + 'BOUNDARYMARKER' + 'b'.repeat(28_000) + 'FENCE-END';
const manyCodeLines = Array.from({ length: 1000 }, (_, i) => 'source line ' + i + ' (complete immutable code)').join('\n');
const copies: string[] = [];
host.copyText = async value => { copies.push(value); };
const imageReads: string[] = [];
const pictureDoc = '首处[^1]、再引[^1]。\n\n![样图](fig%20one.svg)\n\n' + '阅读正文。\n\n'.repeat(170) + '[^1]: 本文注释。';
const documents = new Map([
  ['notes/illustrated.md', pictureDoc], ['other/illustrated.md', pictureDoc],
  ['notes/long-code.md', openingFence + longCode + '\n```'],
  ['notes/many-lines.md', openingFence + manyCodeLines + '\n```'],
  ['notes/progressive.md', progressiveSource],
  ['notes/review.md', '## 两点说明\n\n- 内置预览的 `vw` 单位取的是预览窗宽度。\n- 内置预览的快捷键与听感有待验证。'],
  ['notes/paths.md', 'A path /fixture/2026#2.md and a path /fixture/draft?again.md or `/fixture/literal%23.md`.'],
  ['2026#2.md', '# Physical number sign'],
  ['draft?again.md', '# Physical question mark'],
  ['literal%23.md', '# Physical percent sequence'],
  [doc, '[Notes folder](../notes/) · [Agent file](../Agent.md) · [Website](https://example.org/reader) · [Build](../README.md#build-from-source) · [Literal](encoded%23%3F.md?v=1#same-1)'],
  ['README.md', readme], ['docs/development.md', development],
  ['notes/encoded#?.md', '# Same\n\n' + 'filler paragraph\n\n'.repeat(60) + '## Same\n\nEnd.'],
  ['Agent.md', '# Agent file opened from a workspace'],
  ['responsive.html', '<!doctype html><meta name="viewport" content="width=device-width,initial-scale=1"><style>body{margin:0}main{display:grid;grid-template-columns:repeat(2,1fr)}@media(max-width:720px){main{grid-template-columns:1fr}}</style><main><p>Panel width</p><p>Second column</p></main>'],
]);
for (const file of largeFiles) documents.set(file.name, '# Document ' + file.name);
host.resolveResource = async (_session, workspace, path) => {
  if (workspace !== 'fixture') throw new Error('unknown workspace');
  if (path === '.' || path === 'notes') return { path: path === '.' ? '/fixture' : '/fixture/' + path, kind: 'directory' };
  if (!documents.has(path)) throw new Error('missing ' + path);
  return { path: '/fixture/' + path, kind: 'file' };
};
host.resources = { ...host.resources,
  async listResourceRoots() {
    return [{ kind: 'directory', category: 'project', name: 'Fixture project', resource: { workspaceId: 'fixture', logicalPath: '' } }];
  },
  async listResourceDirectory(_session, reference) {
    if (reference.logicalPath) return [];
    if (largeFiles.length) return largeFiles;
    const name = 'generation-' + treeGeneration + '.md';
    const resource = { kind: 'file' as const, name, resource: { workspaceId: 'fixture', logicalPath: name } };
    treeResources.push({ generation: treeGeneration, ref: new WeakRef(resource) });
    return [resource, { kind: 'file', name: 'Agent.md', resource: { workspaceId: 'fixture', logicalPath: 'Agent.md' } }];
  },
  async resolveResourceReference(session, reference) {
    if (!('workspaceId' in reference)) throw new Error('unknown reference');
    return host.resolveResource(session, reference.workspaceId, reference.logicalPath);
  },
  async readResourceBlob(session, reference, format) {
    if (format === 'image') {
      if (session !== sessionId || !('workspaceId' in reference) || reference.workspaceId !== 'fixture') throw Error('Image outside test workspace');
      const width = reference.logicalPath === 'notes/fig one.svg' ? 120 : reference.logicalPath === 'other/fig one.svg' ? 200 : 0;
      if (!width) throw Error('Unrecognized test image');
      imageReads.push(reference.logicalPath);
      return new Blob([`<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="60"><rect width="100%" height="100%" fill="#406e7d"/></svg>`], { type: 'image/svg+xml' });
    }
    const text = documents.get(reference.logicalPath);
    if (text === undefined) throw new Error('missing ' + reference.logicalPath);
    return new Blob([text], { type: reference.logicalPath.endsWith('.html') ? 'text/html' : 'text/markdown' });
  },
  async watchResources(_session, references, signal, changed) {
    const key = references[0].logicalPath;
    const directory = references.findIndex(item => item.logicalPath === '');
    const update = () => changed([directory]);
    if (directory !== -1) directoryListeners.add(update);
    watching.add(key);
    changed([0]);
    await new Promise<void>(done => signal.addEventListener('abort', () => { watching.delete(key); directoryListeners.delete(update); done(); }, { once: true }));
  },
};
const diffExample = new URLSearchParams(location.search).get('diffExample');
const changePath = diffExample ? 'index.html' : 'many-changes.txt';
let changeReads = 0;
const openDiff = () => requestReader(sessionId, { kind: 'diff', file: { key: changePath, path: changePath, changes: [{
  recordId: 'record:many-changes', index: 0, change: { workspaceId: 'fixture', path: changePath, kind: 'modify',
    before: { exists: true }, after: { exists: true } },
}] } });
host.readChange = async (_session, recordId, index) => {
  if (recordId !== 'record:many-changes' || index !== 0) throw new Error('Unknown test record');
  changeReads++;
  if (diffExample) {
    const css = (before: boolean) => [
      '<style>', ...Array(210).fill('/* neutral */'),
      '.card {', '  position: absolute;', '  display: flex;',
      '  backdrop-filter: blur(' + (before ? '10' : '12') + 'px); /* 背景模糊 Blur */',
      '  max-width: ' + (before ? '640' : '760') + 'px;', '}',
      ...Array(25).fill('/* unchanged */'),
      '.title {', '  font-size: ' + (before ? '18px' : '20px') + ';', '}',
      ...(before ? [] : ['.meta {', '  color: #a8d4f0;', '  font-family: system-ui;', '}']),
      ...Array(90).fill('/* unchanged */'),
      '.footer {', '  margin: ' + (before ? '12px' : '16px') + ';', '}',
      '/* ' + 'long-value-'.repeat(40) + '*/', '</style>',
    ].join('\n');
    return {workspaceId:'fixture',path:changePath,before:diffExample==='add'?'':css(true),
      after:diffExample==='remove'?'':css(diffExample==='equal')};
  }
  const side = (prefix: string) => Array.from({ length: 6000 }, (_, i) => {
    const line = i + 1;
    const tag = line === 1 || line % 50 === 0 ? (prefix === 'OLD' ? 'OLD 🧪' : 'NEW 🦊') : 'unchanged 🧭';
    const singleCR = line === 1 ? '\r' + prefix + '-CR-ONE' : '';
    const ending = line === 6000 ? '' : (line + (prefix === 'OLD' ? 0 : 1)) % 2 ? '\r\n' : '\n';
    return tag + ' row ' + line + ' value ' + line * line + singleCR + ending;
  }).join('');
  return { workspaceId: 'fixture', path: changePath, before: side('OLD'), after: side('NEW') };
};
host.openExternalLink = async url => { external.push(url); };
host.locatePath = async path => { folders.push(path); };
host.selectedFilePath = async path => path;
host.readLocalFile = async path => new Blob(['# ' + path], { type: 'text/plain' });
host.openFile = async path => { opened.push(path); };
const overlayCase = new URLSearchParams(location.search).get('changeOverlay');
const artifactCase = new URLSearchParams(location.search).get('artifactOpening');
const surfaceReview = new URLSearchParams(location.search).has('surfaceReview');
if (surfaceReview) {
  // The isolated settings source must also serve the user-settings watcher during startup.
  const settings = { ...useSettingsStore.getState().effectiveSettings, 'gui.composerPet': new URLSearchParams(location.search).get('surfacePet') ?? 'feiwan' };
  useSettingsStore.setState({ userSettings: settings, effectiveSettings: settings,
    loadUserSettings: async () => { useSettingsStore.setState({ userSettings: settings, effectiveSettings: settings }); } });
}
const fixtureLanguage = new URLSearchParams(location.search).get('language');
if (fixtureLanguage === 'en-US' || fixtureLanguage === 'zh-CN') {
  const settings = { ...useSettingsStore.getState().effectiveSettings, 'workbench.language': fixtureLanguage };
  useSettingsStore.setState({ userSettings: settings, effectiveSettings: settings });
}
const paneMotion = new URLSearchParams(location.search).get('paneMotion');
if (overlayCase === 'split') saveViewState('panel-width', 62);
// Delivery scenarios start with an unopened Reader; document/layout fixtures start with Agent.md.
saveViewState(sessionId + ':selection', artifactCase ? null : file('Agent.md'));
saveViewState(sessionId + ':visible', !cards && !artifactCase && overlayCase !== 'wide');
saveViewState('file-tree', false);
const base = projectSession(emptySessionState(sessionId));
useLocalAgentStore.setState({ sessionId, runtimeReady: true, profileRead: { phase: 'ready' },
  projection: artifactCase ? artifactOpeningSession(base, host, artifactCase)
    : new URLSearchParams(location.search).has('fileHints') ? fileHintSession(base, host)
    : overlayCase ? changeOverlaySession(base, host) : base });
if (paneMotion) {
  const date = '2026-12-11T00:00:00Z';
  const title = paneMotion === 'empty' ? '' : '项目文件与阅读进度';
  const messages = Array.from({ length: paneMotion === 'empty' ? 0 : 32 }, (_, i) => ({
    commandId: 'pane-command-' + i, messageId: 'pane-message-' + i, role: 'user' as const, sequence: i + 1,
    content: '阅读记录 ' + (i + 1) + '\n' + '核对文档中的改动，保留当前会话的阅读位置。'.repeat(3),
    createdAt: date, filesystemReferences: [], pluginSelections: [], feedback: null,
  }));
  useLocalAgentStore.setState({ catalogStatus: 'ready', catalog: { projects: [], sessions: Array.from({ length: 60 }, (_, i) => ({
    id: i === 0 ? sessionId : 'pane-session-' + i, title: i === 0 ? title : '文档复核 ' + i,
    workspaceBindings: [], createdAt: date, updatedAt: date,
  })) }, projection: { ...base, display: { ...base.display, creationTitle: title }, revision: messages.length, messages,
    timeline: messages.map(m => ({ kind: 'message', sequence: m.sequence, messageId: m.messageId, timelineId: 'row-' + m.sequence })) } });
}
if (cards) attachmentWorkbench(host, sessionId, cards);
if (surfaceReview && overlayCase) {
  const full = useLocalAgentStore.getState().projection!;
  Object.assign(window, { setSurfacePlan(show: boolean) {
    const now='2026-11-30T00:00:00Z';
    useLocalAgentStore.setState(s=>({projection:{...s.projection!,revision:s.projection!.revision+1,
      run:show?{...full.run!,status:'waiting',waitingReason:'plan'}:full.run,
      pendingPlan:show?{planId:'p:geometry',runId:full.run!.runId,callId:'c:geometry',title:'检查输入项',summary:'等候确认',sequence:5,status:'published',responseMode:'confirmReviseOrCancel',revision:1,steps:[],mutationManifest:[],createdAt:now,updatedAt:now}:null}}));
  }, setSurfaceQueue(show: boolean) {
    useLocalAgentStore.setState(s => ({ projection: { ...s.projection!, revision:s.projection!.revision+1,
      queuedInputs:show ? [{commandId:'queued:accessories',messageId:'queued:1',status:'queued',text:'稍后发送的草稿',sequence:4,createdAt:'2026-11-30T00:00:00Z',runId:full.run!.runId,filesystemReferences:[],pluginSelections:[]}] : [] } }));
  }, setSurfaceFileCount(count: number) {
    useLocalAgentStore.setState(s => ({ projection: { ...full, revision: s.projection!.revision + 1,
      activities: full.activities.map(a => !a.tool?.fileChanges ? a : { ...a, tool: { ...a.tool, fileChanges: a.tool.fileChanges.slice(0, count) } }) } }));
  } });
}
Object.assign(window, { readerWorkbench: {
  setDiffLayout: (layout: 'inline' | 'split') => useSettingsStore.setState(s => ({
    effectiveSettings: { ...s.effectiveSettings, 'gui.diffLayout': layout },
  })),
  open: (name: string) => requestReader(sessionId, file(name)), openDiff, changeReads: () => changeReads, progressiveSource, imageReads, saves, designImages, copies, longCode, manyCodeLines, opened, folders, external, watching,
  changeDirectory() { treeGeneration++; directoryListeners.forEach(update => update()); },
  directoryMemory: () => ({ reads: treeResources.length, removed: treeResources.filter(item => item.generation < treeGeneration).length,
    retained: treeResources.filter(item => item.generation < treeGeneration && item.ref.deref()).map(item => item.generation) }),
  openDocument: (path = doc) => requestReader(sessionId, { kind: 'workspace', workspaceId: 'fixture', logicalPath: path }) } });
installPaletteDefaults();

function PageToolsFixture({ viewport }: { viewport: BrowserViewport }) {
  const page: NativePage = { hostInstanceId:'local', windowLabel:'main', previewId:'fixture:native', sessionId, kind:'page',
    url:'https://example.test/', status:'ready', visible:true, serviceOwner:'fixture', viewport, zoom:1, loadError:null,
    navigation:{ title:'Browser fixture', canGoBack:false, canGoForward:false },
    surface:{ generation:1, sequence:1, activationId:0, activationAck:0, reason:'visible', bounds:null } };
  const surface = React.useRef<HTMLDivElement>(null);
  const actions: Record<string,unknown>[] = []; Object.assign(window, {
    pageToolActions:actions, pageSurface:() => surface.current && measureBrowserSurface(surface.current, true),
  });
  return <><BrowserChrome page={page} active language="zh-CN" busy={false} reviewing={false}
    onAction={async action=>{actions.push(action);return page;}} onReview={()=>actions.push({action:'review'})} onExitReview={()=>{}} onClose={async()=>{actions.push({action:'close'});}}
    onFind={async()=>({found:false})} onEndFind={async()=>{}} onFocusPage={()=>{}} onFocusChrome={async()=>{}} onError={message=>{throw Error(message);}} />
    <div ref={surface} style={{height:300}} /></>;
}
const toolsFixture = new URLSearchParams(location.search).get('pageTools');
const container = document.getElementById('root')!;
if (new URLSearchParams(location.search).has('treeReplay')) mountReaderTreeReplay(container, host);
else createRoot(container).render(toolsFixture
  ? <InteractionPreview><PageToolsFixture viewport={toolsFixture === 'fixed' ? { mode:'fixed',width:1440,height:900 } : { mode:'adaptive' }} /></InteractionPreview>
  : <InteractionPreview><UiPluginsProvider><ConversationDisplayProvider>
    <AchbitWorkbenchLayout apiStatus="checking" />
    {artifactCase === 'scope-zip' && <div data-unscoped-artifact hidden><MarkdownContent>{'[无来源](artifact://artifact:Neighbour)'}</MarkdownContent></div>}
  </ConversationDisplayProvider></UiPluginsProvider></InteractionPreview>,
);
