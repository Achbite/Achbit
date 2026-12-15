import { useLocalAgentStore } from '../../src/state/localAgentStore';
import zipFixtureUrl from './artifact-download.fixture?url';
import designDocument from '../../../../examples/inline-design-preview/conversation.html?raw';
import type { ArtifactProjection, SessionProjection } from '@achbit/protocol';
import { ConversationRequestError } from '../../src/services/localAgentApi';
import type { ConversationHost } from '../../src/components/local-agent/ConversationHost';

/** Versions share a workspace path but not bytes. Only the Host responses are fixtures. */
export function artifactOpeningSession(base: SessionProjection, host: ConversationHost, mode: string) {
  const sessionId = base.sessionId, logicalPath = 'reviews/multi-window.html', workspaceId = 'fixture';
  const createdAt = '2026-11-28T00:00:00Z', runId = 'run:preview-delivery';
  const fixture = (version: string) => `<!doctype html><meta charset="utf-8"><title>${version}</title><main id="app"></main><noscript>请启用 JavaScript 体验拖动。</noscript>
    <script>const b=document.createElement('button');b.id='try';b.textContent='${version} · 0';document.querySelector('#app').append(b);let n=0;b.onclick=()=>b.textContent='${version} · '+(++n)</script>`;
  const artifact = (id: string): ArtifactProjection => ({ artifactId: id, runId, sessionId, label: 'multi-window.html',
    recordId: 'record:'+id, callId:'call:'+id, createdAt, logicalPath, workspaceId, contentMode: 'fixed', contentType: 'text/html', uri:'artifact://'+id });
  const scrolling = mode === 'scroll' || mode === 'inline-sample';
  const old = artifact('artifact:review-v1'), latest = artifact('artifact:review-v2'), broken = artifact('artifact:missing-bytes');
  const design = { ...artifact('artifact:design'), label: '一句话的旅程' };
  const installer = mode === 'mac-installer', zip = mode.endsWith('-zip'), binary = installer || mode === 'binary' || zip;
  const name = installer ? 'Achbit.pkg' : zip ? 'T-052 PC0.zip' : 'game.APK';
  const binaryId = installer ? 'artifact:installer' : zip ? 'artifact:session:qa:attempt:zip:bn' : 'artifact:apk';
  const buildOutput = { ...artifact(binaryId), label: installer ? 'macOS installer' : zip ? 'T-052 验收' : 'Android debug package',
    logicalPath: 'build/含 空格 #1/'+name, contentType: 'application/octet-stream' };
  const opaque = 'build/opaque.payload', missing = { ...buildOutput, artifactId: 'artifact:deleted', uri: 'artifact://artifact:deleted', logicalPath: 'deleted/'+name };
  const canonical = installer || mode === 'mac-zip' ? '/Volumes/Build Output/'+buildOutput.logicalPath
    : mode === 'linux-zip' ? '/home/test/Build Output/'+buildOutput.logicalPath
      : String.raw`G:\project`+'\\'+buildOutput.logicalPath.replaceAll('/', '\\');
  const reads: string[] = [], fileReads: string[] = [];
  host.readArtifact = async (owner, id, signal) => {
    if (owner !== sessionId) throw Error('wrong_archive_owner');
    reads.push(id);
    if (zip && id === missing.artifactId) return (await fetch(zipFixtureUrl, {signal})).blob();
    if (binary && id === missing.artifactId) return new Blob([new Uint8Array(installer ? [120,97,114,33,0,0xff] : [0x50,0x4b,3,4,0,0xff])], {type:'application/octet-stream'});
    if (id === broken.artifactId) throw Error('test_archive_unavailable');
    if (id === design.artifactId && mode === 'design') return new Blob([designDocument], {type:'text/html'});
    if (id !== old.artifactId && id !== latest.artifactId) throw Error('unexpected_archive');
    if (mode === 'scroll' && id === old.artifactId) {
      // A responsive canvas player updates its controls every frame even at a fixed size.
      return new Blob([`<!doctype html><style>
        html,body{margin:0;min-height:100%}body{overflow-x:hidden}main{max-width:754px;margin:auto}
        canvas{display:block;width:100%;height:auto;background:#283642}footer{height:360px}
        output{display:inline-block;width:8em}
      </style><main><canvas width="1440" height="1440"></canvas><footer>
        <output></output><input type="range"><button>Pause</button></footer></main><script>
        let n=0,playing=true;
        document.querySelector('button').onclick=()=>{playing=!playing};
        function tick(){
          if(playing){
            document.querySelector('output').textContent=String(++n);
            document.querySelector('input').style.setProperty('--progress', n % 100 + '%');
          }
          requestAnimationFrame(tick);
        }
        tick();
      </script>`], {type:'text/html'});
    }
    if ((mode === 'sample' || mode === 'inline-sample') && id === old.artifactId) {
      const response = await fetch('/previously-delivered.html', {signal});
      if (!response.ok) throw Error('missing_test_sample');
      return response.blob();
    }
    return new Blob([fixture(id === old.artifactId ? 'v1' : 'v2')], {type:'text/html'});
  };
  const resolveResource = host.resolveResource, read = host.resources.readResourceBlob, directories = host.resources.listResourceDirectory;
  host.resolveResource = async (owner, workspace, path) => {
    if (workspace === workspaceId && owner === sessionId) {
      if (binary && path === buildOutput.logicalPath) return { path: canonical, kind: 'file' };
      if (binary && path === opaque) return { path: '/fixture/'+opaque, kind: 'file' };
      if (binary && path === missing.logicalPath) throw Object.assign(Error('missing original'), {code:'host_inspection_path_not_found'});
      if (path === logicalPath) return { path:'/fixture/'+logicalPath, kind:'file' };
    }
    return resolveResource(owner, workspace, path);
  };
  const previousText = host.resources.readResourceReference;
  host.resources = { ...host.resources,
    async listResourceDirectory(owner, ref, ...args) {
      const entries = await directories(owner, ref, ...args);
      if (owner === sessionId && ref.logicalPath === '') {
        const file = (path: string) => ({ kind: 'file' as const, name: path.split('/').at(-1)!, resource: { workspaceId, logicalPath: path } });
        return [...entries, file(logicalPath), ...(binary ? [file(buildOutput.logicalPath)] : [])];
      }
      return entries;
    },
    async readResourceReference(owner, ref, ...args) {
      if (binary && owner === sessionId) {
        fileReads.push(ref.logicalPath);
        if (ref.logicalPath === opaque) throw new ConversationRequestError('conversation_resource_read_failed','unsupported_file_content: binary_content');
        throw Error('unexpected text read: '+ref.logicalPath);
      }
      return previousText(owner, ref, ...args);
    },
    async readResourceBlob(owner, ref, ...args) {
      if ('workspaceId' in ref && ref.workspaceId === workspaceId && ref.logicalPath === logicalPath && owner === sessionId) {
        fileReads.push(ref.logicalPath); return new Blob([fixture('current file')], {type:'text/html'});
      }
      return read(owner, ref, ...args);
    },
  };
  const refreshes: string[] = [], boundary = mode === 'scope-zip';
  let delayed: Promise<void> | null = null, release: (() => void) | undefined;
  const neighbour = 'session:neighbour';
  if (boundary) {
    const originalFetch = window.fetch.bind(window);
    window.fetch = (input, init) => {
      const path = new URL(input instanceof Request ? input.url : String(input), location.href).pathname;
      if (!path.endsWith('/projection')) return originalFetch(input, init);
      refreshes.push(path);
      if (!path.endsWith('/sessions/'+encodeURIComponent(sessionId)+'/projection')) return Promise.resolve(new Response(null,{status:404}));
      return Promise.resolve(delayed).then(() => Response.json({ok:true,data:{...base,revision:3,artifacts:[buildOutput]}}));
    };
  }
  Object.assign(window, { artifactOpening: { reads, fileReads, canonical, refreshes,
    delayNextRefresh() { delayed = new Promise<void>(done => { release = done; }); },
    switchAway() { useLocalAgentStore.setState({sessionId:neighbour, projection:{...base,sessionId:neighbour,
      artifacts:[{...buildOutput,sessionId:neighbour}]}}); },
    finishRefresh() { release?.(); },
  } });
  const common = {createdAt, filesystemReferences:[], pluginSelections:[], feedback:null};
  const content = scrolling ? ['上文。\n\n'.repeat(18), '```achbit-preview', old.uri, '```', '', '预览下方的附件。'].join('\n') : boundary ? `[新到的归档](ARTIFACT://${binaryId}) · [不在本会话](artifact://artifact:Neighbour)` : binary ? `[安装包](${buildOutput.uri}) · [无扩展提示](workspace://fixture/${opaque}) · [已删除原件](${missing.uri})` : mode === 'design' ? ['先在正文试一试：切换场景，再调整这一轮对话的外观。', '', '```achbit-preview', design.uri, '```', '', '调整只在这个预览里生效。'].join('\n') : `[体验多窗口实时预览（离线动态样例）](${old.uri}) · [更新后的版本](${latest.uri}) · [缺失归档](${broken.uri})\n\n[只读打开工作区文件](workspace://fixture/${logicalPath})`;
  return { ...base, revision:2, artifacts:boundary ? [{...buildOutput,sessionId:'session:neighbour',logicalPath:'foreign.zip'}] : binary ? [buildOutput,missing] : mode === 'design' ? [design] : [old,latest,broken], deliverables:[{ ...(binary ? buildOutput : mode === 'design' ? design : scrolling ? old : latest), deliveryId:'delivery:review', presentationRunId:runId, updatedAt:createdAt, presentedAt:createdAt, sequence:2 }],
    messages:[{ ...common, sequence:1, role:'user', messageId:'request', content:'请给我交互预览。' },
      { ...common, sequence:2, role:'assistant', messageId:'answer', providerRequestId:'provider:review', runId, content }],
    timeline:[{kind:'message',sequence:1,timelineId:'timeline:req',messageId:'request'},
      {kind:'message',sequence:2,timelineId:'timeline:ans',messageId:'answer',streamId:'stream:review'}],
  } satisfies SessionProjection;
}
