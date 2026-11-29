import designDocument from '../../../../examples/inline-design-preview/conversation.html?raw';
import type { ArtifactProjection, SessionProjection } from '@achbit/protocol';
import type { ConversationHost } from '../../src/components/local-agent/ConversationHost';

/** Versions share a workspace path but not bytes. Only the Host responses are fixtures. */
export function artifactOpeningSession(base: SessionProjection, host: ConversationHost, mode: string) {
  const sessionId = base.sessionId, logicalPath = 'reviews/multi-window.html', workspaceId = 'fixture';
  const createdAt = '2026-11-28T00:00:00Z', runId = 'run:preview-delivery';
  const fixture = (version: string) => `<!doctype html><meta charset="utf-8"><title>${version}</title><main id="app"></main><noscript>请启用 JavaScript 体验拖动。</noscript>
    <script>const b=document.createElement('button');b.id='try';b.textContent='${version} · 0';document.querySelector('#app').append(b);let n=0;b.onclick=()=>b.textContent='${version} · '+(++n)</script>`;
  const artifact = (id: string): ArtifactProjection => ({ artifactId: id, runId, sessionId, label: 'multi-window.html',
    recordId: 'record:'+id, callId:'call:'+id, createdAt, logicalPath, workspaceId, contentMode: 'fixed', contentType: 'text/html', uri:'artifact://'+id });
  const old = artifact('artifact:review-v1'), latest = artifact('artifact:review-v2'), broken = artifact('artifact:missing-bytes');
  const design = { ...artifact('artifact:design'), label: '一句话的旅程' };
  const reads: string[] = [], fileReads: string[] = [];
  host.readArtifact = async (owner, id, signal) => {
    if (owner !== sessionId) throw Error('wrong_archive_owner');
    reads.push(id);
    if (id === broken.artifactId) throw Error('test_archive_unavailable');
    if (id === design.artifactId && mode === 'design') return new Blob([designDocument], {type:'text/html'});
    if (id !== old.artifactId && id !== latest.artifactId) throw Error('unexpected_archive');
    if (mode === 'sample' && id === old.artifactId) {
      const response = await fetch('/previously-delivered.html', {signal});
      if (!response.ok) throw Error('missing_test_sample');
      return response.blob();
    }
    return new Blob([fixture(id === old.artifactId ? 'v1' : 'v2')], {type:'text/html'});
  };
  const resolveResource = host.resolveResource, read = host.resources.readResourceBlob, directories = host.resources.listResourceDirectory;
  host.resolveResource = async (owner, workspace, path) => workspace === workspaceId && path === logicalPath && owner === sessionId
    ? { path:'/fixture/'+logicalPath, kind:'file' } : resolveResource(owner, workspace, path);
  host.resources = { ...host.resources,
    async listResourceDirectory(owner, ref, ...args) {
      const entries = await directories(owner, ref, ...args);
      if (owner === sessionId && ref.logicalPath === '') return [...entries, { kind:'file', name:'multi-window.html', resource:{workspaceId, logicalPath} }];
      return entries;
    },
    async readResourceBlob(owner, ref, ...args) {
      if ('workspaceId' in ref && ref.workspaceId === workspaceId && ref.logicalPath === logicalPath && owner === sessionId) {
        fileReads.push(ref.logicalPath); return new Blob([fixture('current file')], {type:'text/html'});
      }
      return read(owner, ref, ...args);
    },
  };
  Object.assign(window, { artifactOpening: { reads, fileReads } });
  const common = {createdAt, filesystemReferences:[], pluginSelections:[], feedback:null};
  const content = mode === 'design' ? ['先在正文试一试：切换场景，再调整这一轮对话的外观。', '', '```achbit-preview', design.uri, '```', '', '调整只在这个预览里生效。'].join('\n') : `[体验多窗口实时预览（离线动态样例）](${old.uri}) · [更新后的版本](${latest.uri}) · [缺失归档](${broken.uri})\n\n[只读打开工作区文件](workspace://fixture/${logicalPath})`;
  return { ...base, revision:2, artifacts:mode === 'design' ? [design] : [old,latest,broken], deliverables:[{ ...(mode === 'design' ? design : latest), deliveryId:'delivery:review', presentationRunId:runId, updatedAt:createdAt, presentedAt:createdAt, sequence:2 }],
    messages:[{ ...common, sequence:1, role:'user', messageId:'request', content:'请给我交互预览。' },
      { ...common, sequence:2, role:'assistant', messageId:'answer', providerRequestId:'provider:review', runId, content }],
    timeline:[{kind:'message',sequence:1,timelineId:'timeline:req',messageId:'request'},
      {kind:'message',sequence:2,timelineId:'timeline:ans',messageId:'answer',streamId:'stream:review'}],
  } satisfies SessionProjection;
}
