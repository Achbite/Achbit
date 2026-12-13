import assert from 'node:assert/strict';
import test from 'node:test';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { findReactElement, installGuiFetch, loadGuiModules } from './gui-projection-contract.mjs';

// TCR: .task-artifacts/T-075-Session_History-20261212/paper/links-TCR.md
const root = '/src/components/local-agent/';
const owner = 'session:child', workspace = 'workspace:export';
const loaded = (t, ...paths) => loadGuiModules(t, paths.map(path => path.startsWith('/') ? path : root + path));
const current = () => true;
const flush = () => new Promise(resolve => setImmediate(resolve));

test('archive aliases beat incorrect text MIME without consuming ordinary preview formats', async t => {
  const [{ isUnpreviewableBinary: binary, needsBinaryProbe: probe }, { thumbnailFormat }] =
    await loaded(t, 'documentResources.ts', 'attachmentPreview.ts');
  for (const path of ['archive.TAR.BZ2', 'build.tGz', 'build.tbz2', 'build.txz', 'build.tar.zst',
    'build.TZST', 'x.7Z', 'x.RAR', 'setup.deb', 'setup.RPM', 'package.dmg', 'service.so.1', 'bundle.node']) {
    assert.equal(binary(path, 'text/plain; charset=utf-8'), true, path);
    assert.equal(thumbnailFormat(path, 'text/plain'), 'binary', path);
    assert.equal(probe(path), false, path);
  }
  for (const mime of ['application/x-7z-compressed', 'application/x-tar', 'application/vnd.rar', 'application/zstd']) {
    assert.equal(binary('download', mime), true);
  }
  for (const path of ['report.PDF', 'app.png', 'source.ts', 'archive.zip.md', 'guide.txt', 'a.html', 'a.json']) {
    assert.equal(binary(path, 'application/octet-stream'), false);
    assert.equal(probe(path, 'application/octet-stream'), false);
  }
  for (const path of ['README', 'download.unknown']) {
    assert.equal(binary(path, 'application/octet-stream'), false);
    assert.equal(probe(path, 'text/plain'), true);
  }
});

test('clicking real live output buttons uses the child authority and never passes a desktop archive to the reader', async t => {
  const [{ ArtifactLinks }, { useConversationHost }] = await loaded(t, 'ArtifactLinks.tsx', 'ConversationHost.tsx');
  const host = useConversationHost();
  const original = { ...host }, resolved = [], locations = [], readers = [], editors = [], web = [];
  t.after(() => Object.assign(host, original));
  host.resolveResource = async (session, id, path, probe) => {
    resolved.push([session, id, path, probe]);
    return { kind: path === 'out' ? 'directory' : 'file', path: '/authorized/' + path, binary: path === 'package.unknown' };
  };
  host.locatePath = async path => locations.push(path);
  host.openFile = async path => editors.push(path);
  host.openExternalLink = async href => web.push(href);
  const click = async (location, item) => {
    let button;
    function Probe() {
      const tree = ArtifactLinks({ location, artifacts: [{ artifactId: 'artifact:one', sessionId: owner,
        label: 'display only', contentMode: 'live', contentType: 'text/plain', ...item }],
      onOpen: async (id, path) => readers.push([id, path]) });
      button = findReactElement(tree, node => node.props['aria-label'] === 'display only');
      return null;
    }
    renderToStaticMarkup(createElement(Probe));
    button.props.onClick();
    await flush();
  };
  for (const location of ['outputs', 'agent', 'conversation', 'shortcuts']) {
    await click(location, { workspaceId: workspace, logicalPath: 'dist/程序 #1.ZIP' });
  }
  await click('outputs', { uri: 'workspace://workspace%3Aexport/package.unknown' });
  await click('outputs', { workspaceId: workspace, logicalPath: 'report.pdf', contentType: 'application/pdf' });
  await click('outputs', { workspaceId: workspace, logicalPath: 'out' });
  await click('outputs', { uri: 'https://example.org/download.zip' });
  assert.deepEqual(locations, [...Array(4).fill('/authorized/dist/程序 #1.ZIP'), '/authorized/package.unknown', '/authorized/out']);
  assert.deepEqual(readers, [[workspace, 'report.pdf']]);
  assert.deepEqual(editors, []);
  assert.deepEqual(web, ['https://example.org/download.zip']);
  assert.ok(resolved.every(([session, id]) => session === owner && id === workspace));
  assert.deepEqual(resolved.map(r => r[3]), [false, false, false, false, true, false, true]);
});

test('manual folder actions reuse link resolution, with no content probe, launch on denial, or web navigation', async t => {
  const [{ useConversationBodyLinks }, { useConversationHost }] = await loaded(t, 'useConversationBodyLinks.tsx', 'ConversationHost.tsx');
  const host = useConversationHost();
  const original = { ...host }, reads = [], launches = [], notices = [], errors = [];
  t.after(() => Object.assign(host, original));
  host.resolveResource = async (session, id, path, probe) => {
    reads.push([session, id, path, probe]);
    if (path === 'denied.txt') throw new Error('grant revoked');
    if (path === '.') return { kind: 'directory', path: '/workspace' };
    return { kind: 'file', path: '/workspace/' + path };
  };
  host.locatePath = async path => launches.push(path);
  host.openFile = host.openExternalLink = async path => notices.push(path);
  const projection = { sessionId: owner, workspaceBindings: [{workspaceId: workspace}], messages: [],
    artifacts: [{sessionId: owner, artifactId: 'A', workspaceId: workspace, logicalPath: 'original.md', contentMode: 'fixed'}] };
  let links;
  function Probe() {
    links = useConversationBodyLinks(projection, 'en-US', message => { if (message) errors.push(message); });
    return null;
  }
  renderToStaticMarkup(createElement(Probe));
  await links.showInFolder('file:///workspace/%E5%90%AB%20%23%20%E7%A9%BA%E6%A0%BC.pdf#L3C2');
  await links.showInFolder('workspace://workspace%3Aexport/README');
  await links.showInFolder('artifact://A');
  await links.showInFolder('https://example.org/site.zip');
  await links.showInFolder('denied.txt');
  await links.showInFolder('/outside/file.zip');
  assert.deepEqual(launches, ['/workspace/含 # 空格.pdf', '/workspace/README', '/workspace/original.md']);
  assert.deepEqual(notices, []);
  assert.ok(reads.every(([session, id, ,probe]) => session === owner && id === workspace && !probe));
  assert.match(errors[0], /grant revoked/);
  assert.match(errors[1], /No bound workspace/);
});

test('unknown tree, attachment and workspace files inspect only the selected original, preserving stale and remote guards', async t => {
  const [{ openReferencedFile, openFilesystemAttachment }, { openBoundResource }, { useSettingsStore }] =
    await loaded(t, 'fileOpening.ts', 'useConversationBodyLinks.tsx', '/src/state/settingsStore.ts');
  const before = useSettingsStore.getState().effectiveSettings;
  t.after(() => useSettingsStore.setState({effectiveSettings: before}));
  const locations = [], readers = [], resolutions = [];
  const host = {
    locatePath: async p => locations.push(p), openFile: assert.fail, selectedFilePath: assert.fail, readLocalFile: assert.fail,
    inspectSelectedFile: async p => ({kind:'file',path:'/chosen/' + p.split('/').at(-1), binary:true}),
    resolveResource: async (s,w,p,probe) => {
      resolutions.push([s,w,p,probe]);
      return {kind:'file', path:'/original/' + p, binary:probe && p === 'download'};
    },
    resources: { resolveResourceReference: async (s,ref,signal,probe) => {
      assert.equal(s, owner); assert.equal(ref.fileGrant.authorityId, 'authority:one'); assert.equal(probe,true);
      return {kind:'file',path:'/single/allowed',binary:true};
    }},
  };
  const show = x => readers.push(x);
  await openReferencedFile(host, owner, {kind:'resource',name:'allowed',resource:{logicalPath:'',fileGrant:{authorityId:'authority:one', access:'read', index:0}}}, show, current);
  await openFilesystemAttachment(host, {path:'/picked/unknown'}, 'file', show, current, 'application/octet-stream');
  await openFilesystemAttachment(host, {sessionId:owner,workspaceId:workspace,logicalPath:'download'},'file',show,current,'text/plain');
  await openBoundResource(host,owner,workspace,'README',undefined,current,show);
  let active = true;
  await openBoundResource({...host,resolveResource:async()=>{active=false;return {kind:'file',path:'/old/file',binary:true};}},
    owner, workspace, 'download', undefined, () => active, assert.fail);
  useSettingsStore.setState({effectiveSettings:{...before,'gui.defaultFileOpen':'vscode'}});
  const remote = {...host,locatePath:undefined};
  await openBoundResource(remote, owner, workspace, 'remote.tgz', undefined, current, show);
  await openReferencedFile(remote, owner, {kind:'workspace', workspaceId:workspace,logicalPath:'remote.zip'}, show, current);
  await assert.rejects(openBoundResource({...host,resolveResource:async()=>{throw new Error('denied');}},
    owner, workspace, 'denied', undefined, current, assert.fail), /denied/);
  assert.deepEqual(locations, ['/single/allowed','/chosen/unknown','/original/download']);
  assert.deepEqual(readers.map(t => t.logicalPath), ['README','remote.tgz','remote.zip']);
  assert.deepEqual(resolutions.map(x => x[3]), [true,true,false]);
});

test('resource RPC retains the path format for ordinary requests and validates explicit openPath receipts', async t => {
  const [{ resolveConversationResource }, { resolveResourceReference }] =
    await loaded(t, '/src/services/localAgentApi.ts', '/src/services/conversationResources.ts');
  const requests = [];
  installGuiFetch(t, (url, init) => {
    const body = JSON.parse(init.body);
    requests.push({ path: url.pathname, body });
    const binary = body.format === 'openPath' && body.logicalPath !== 'missing-hint' ? {binary:true} : {};
    return Response.json({ok:true, data:{path:'/authorized/download',kind:'file',...binary}});
  });
  const ref = {workspaceId: workspace, logicalPath:'download'};
  await resolveConversationResource(owner,workspace,'guide.txt');
  assert.equal((await resolveResourceReference(owner,ref,undefined,true)).binary,true);
  await assert.rejects(resolveConversationResource(owner,workspace,'missing-hint',true),/conversation_resource_path_invalid/);
  assert.ok(requests.every(r => r.path === '/api/conversation/sessions/session%3Achild/resources/read'));
  assert.deepEqual(requests[0].body,{workspaceId:workspace,logicalPath:'guide.txt',format:'path'});
  assert.deepEqual(requests[1].body,{...ref,format:'openPath'});
});
