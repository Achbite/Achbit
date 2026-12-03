import test from 'node:test';
import assert from 'node:assert/strict';
import { loadGuiModules } from './gui-projection-contract.mjs';

const session = 'session:child', workspaceId = 'workspace:exports';
const logicalPath = 'build/含 空格 #1/game.APK', path = String.raw`G:\project\build\含 空格 #1\game.APK`;
const ref = { workspaceId, logicalPath };
const apk = { ...ref, sessionId: session, artifactId: 'artifact:apk', contentMode: 'fixed',
  label: 'display name, not a path', contentType: 'application/octet-stream' };
const modules = ['/src/components/local-agent/fileOpening.ts', '/src/components/local-agent/useConversationBodyLinks.tsx', '/src/state/settingsStore.ts'];

test('opening a build output from an archive, workspace link, tree or attachment reveals the actual authorized file without a content read', async t => {
  const [{ openFixedArtifact, openReferencedFile, openFilesystemAttachment }, { openBoundResource }, { useSettingsStore: settings }] = await loadGuiModules(t, modules);
  const before = settings.getState().effectiveSettings; t.after(() => settings.setState({ effectiveSettings: before }));
  const located = [], resolves = [];
  const host = { locatePath: async p => located.push(p), openFile: assert.fail, readArtifact: assert.fail, readLocalFile: assert.fail,
    resolveResource: async (s,w,p) => { resolves.push([s,w,p]); return { kind:'file', path }; },
    resources: { readResourceReference: assert.fail, readResourceBlob: assert.fail,
      resolveResourceReference: (s,r) => host.resolveResource(s,r.workspaceId,r.logicalPath) } };
  for (const pref of ['reader','vscode']) {
    settings.setState({ effectiveSettings: { ...before, 'gui.defaultFileOpen': pref } });
    await openFixedArtifact(host, session, apk, 'delivery', assert.fail, () => true);
    await openBoundResource(host, session, workspaceId, logicalPath, undefined, () => true, assert.fail);
    await openReferencedFile(host, session, { kind:'resource', name:'game.APK', resource:ref }, assert.fail, () => true);
    await openFilesystemAttachment(host, {sessionId:session,...ref}, 'file', assert.fail, () => true);
  }
  assert.deepEqual(located, Array(8).fill(path));
  assert.deepEqual(resolves, Array(8).fill([session,workspaceId,logicalPath]));
});

test('a macOS installer reveals the POSIX original and preserves the fixed archive when that original disappears', async t => {
  const [{openFixedArtifact,openFilesystemAttachment}] = await loadGuiModules(t,modules.slice(0,1));
  const logicalPath = 'releases/含 空格 #1/Achbit.pkg', path = '/Volumes/Build Output/'+logicalPath;
  const fixed = { ...apk, artifactId:'artifact:installer', logicalPath };
  const opens = [], tabs = [];
  let available = true;
  const resolve = async () => {
    if (available) return { kind:'file', path };
    throw Object.assign(Error('original was removed'), { code:'host_inspection_path_not_found' });
  };
  const host = { resolveResource:resolve, locatePath:p=>opens.push(p), resources:{resolveResourceReference:resolve},
    readArtifact:assert.fail, readLocalFile:assert.fail, openFile:assert.fail };
  const show = target=>tabs.push(target);
  await openFilesystemAttachment(host,{sessionId:session,workspaceId,logicalPath},'file',show,()=>true);
  await openFixedArtifact(host,session,fixed,'delivery',show,()=>true);
  available = false;
  await openFixedArtifact(host,session,fixed,'delivery',show,()=>true);
  assert.deepEqual({ opens, tabs }, { opens:[path,path], tabs:[{kind:'artifact',artifact:fixed}] });
});

test('remote, missing, denied and stale originals cannot launch a file manager; an archive keeps its own identity', async t => {
  const [{openFixedArtifact,openReferencedFile}] = await loadGuiModules(t, modules.slice(0,1));
  const tabs = [], display = x => tabs.push(x), fixed = host => openFixedArtifact(host,session,apk,'delivery',display,()=>true);
  const remote = { resources:{resolveResourceReference:assert.fail}, readArtifact:assert.fail };
  await fixed(remote);
  const tree = {kind:'resource', name:'game.APK',resource:ref};
  await openReferencedFile(remote,session,tree,display,()=>true);
  const missing = Object.assign(Error('missing original'), {code:'host_inspection_path_not_found'});
  const rejects = error => ({ locatePath:assert.fail, resources:{ resolveResourceReference:async()=>{throw error;} } });
  await fixed(rejects(missing));
  const denied = Object.assign(Error('revoked grant'),{code:'conversation_resource_grant_unavailable'});
  await assert.rejects(fixed(rejects(denied)), e=>e===denied);
  await assert.rejects(openReferencedFile(rejects(missing),session,tree,display,()=>true),e=>e===missing);
  let current = true;
  const delayed = {locatePath:assert.fail, resources:{resolveResourceReference:async()=>{current=false;return {kind:'file',path};}}};
  await openFixedArtifact(delayed,session,apk,'delivery',assert.fail,()=>current);
  const archiveOnly = {...apk,workspaceId:undefined,logicalPath:undefined};
  await openFixedArtifact(rejects(denied),session,archiveOnly,'delivery',display,()=>true);
  assert.deepEqual(tabs,[{kind:'artifact',artifact:apk},tree,{kind:'artifact',artifact:apk},{kind:'artifact',artifact:archiveOnly}]);
});

test('binary hints are shared with thumbnails; generic MIME, previewable formats and unrelated read errors retain their behavior', async t => {
  const [{isUnpreviewableBinary:binary},{thumbnailFormat}, {ConversationRequestError, isBinaryResourceReadError:isBinary}] = await loadGuiModules(t,[
    '/src/components/local-agent/documentResources.ts','/src/components/local-agent/attachmentPreview.ts','/src/services/localAgentApi.ts']);
  for (const name of ['bundle.aab','bundle.APK','output.exe','out.zip']) { assert.ok(binary(name)); assert.equal(thumbnailFormat(name),'binary'); }
  assert.ok(binary('no-suffix','application/vnd.android.package-archive'));
  for (const name of ['README','a.txt','preview.PNG','notes.Pdf','test.apk.md','Install.pkg.md']) assert.equal(binary(name,'application/octet-stream'),false);
  for(const reason of ['binary_content','binary_extension']) assert.ok(isBinary(new ConversationRequestError('conversation_resource_read_failed','unsupported_file_content: '+reason)));
  for(const reason of ['invalid_utf8','permission denied']) assert.equal(isBinary(new ConversationRequestError('conversation_resource_read_failed','unsupported_file_content: '+reason)),false);
  assert.equal(isBinary(new ConversationRequestError('conversation_resource_grant_unavailable','unsupported_file_content: binary_content')),false);
});
