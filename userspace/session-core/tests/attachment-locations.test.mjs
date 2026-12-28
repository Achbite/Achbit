import assert from 'node:assert/strict';
import test from 'node:test';
import { buildAgentProviderRequest } from '../dist/local-agent/contextComposer.js';
import { decodeProviderToolInput, providerFilesystemReferences } from '../dist/local-agent/providerToolCodec.js';
import { runtimeSnapshot, workspaceBinding } from './local-agent-fixtures.mjs';
import { assertRuntimeContract } from './support/runtimeContract.mjs';
import { fileAddresses, fileWorkspace } from '../dist/local-agent/fileAddresses.js';
import { toolResultContent } from '../dist/local-agent/modelToolResult.js';
import { skillScopeInputs } from '../dist/local-agent/skillDiscovery.js';
import { projectToolRecord } from '../dist/local-agent/projection/tools.js';

test('verified and missing references are unambiguous and frozen with the original input', async () => {
  const sessionId = 'session:files', runId = 'run:files';
  const runtime = runtimeSnapshot(runId, { contextWindowTokens: 32768 });
  const events = [];
  const append = (type, payload) => events.push({ type, payload, sessionId, runId, sequence: events.length + 1 });
  const name = '开发规划方案.md';
  const file = id => ({ referenceId: 'reference:' + id, workspaceId: 'workspace:' + id,
    kind: 'file', displayName: name, logicalPath: name, byteLength: 10656, mediaType: 'text/markdown' });
  const selected = file('selected'), other = file('other');
  const workspaceBindings = [workspaceBinding, ...[selected, other].map(({ workspaceId }) => ({ workspaceId, displayName: name }))];
  append('session.created', { displayTitle: 'Project', workspaceBindings: [workspaceBinding] });
  const message = { role: 'user', messageId: 'message:first', content: '核对主规划', filesystemReferences: [selected, other] };
  append('message.committed', message);
  append('run.started', { inputMessageId: message.messageId, workspaceBindings: [workspaceBinding], runtimeSnapshot: runtime });
  const lookups = [], runFileRoots = new Map();
  const build = providerRequestId => buildAgentProviderRequest({ sessionId, runId, runtime, events,
    runFileRoots, workspaceBindings, directoryBindings: [workspaceBinding], providerRequestId, responseConstraint: 'normal',
    async resolveAttachmentLocations(query) {
      lookups.push(query);
      return { roots: [{workspaceId: workspaceBinding.workspaceId, path:'/project'},
        {workspaceId:selected.workspaceId,path:'/project/技术方案'},{workspaceId:other.workspaceId,path:'/outside'}], locations: [
        { sequence: 2, referenceId: selected.referenceId, workspaceId: selected.workspaceId, path: '/project/技术方案/' + name },
        { sequence: 2, referenceId: other.referenceId, workspaceId: other.workspaceId, error: 'NotFound' },
        { sequence: 2, referenceId: selected.referenceId, workspaceId: 'workspace:unbound', path: '/unknown/' + name }] };
    } });
  const first = await build('request:first');
  assertRuntimeContract('ProviderRequest', first.request);
  assertRuntimeContract('ContextCompositionReceipt', first.receipt);
  const userText = value => value.request.messages.find(m => m.content.includes('核对主规划')).content;
  const [one, missing] = JSON.parse(userText(first).split('User-attached resources.\n').at(-1));
  assert.equal(one.path, '/project/技术方案/' + name);
  assert.equal(one.byteLength,10656);
  assert.equal(missing.error, 'NotFound');
  assert.equal(missing.displayName,name);
  assert.equal(missing.path,undefined);
  assert.doesNotMatch(userText(first), /workspace|sameFileAs|unknown/u);
  assert.equal('path' in selected,false);
  const codec = { ...first.toolCodec, workspaceToolNames: new Set(['fs.read']) };
  assert.deepEqual(decodeProviderToolInput(codec, 'fs.read', {path:one.path}),
    {workspaceId:workspaceBinding.workspaceId,path:one.path});
  // An unrelated extension can expose the same tool name and input shape.
  const reader = pluginUri => ({ ...codec, workspaceToolNames: new Set(['pdf.read']),
    workspaceIdByHandle: new Map([['primary', 'workspace:other']]),
    receiptTools: [{ origin: 'extension', pluginUri, canonicalName: 'pdf.read', wireName: 'pdf_read', availability: 'callable' }] });
  const trusted = reader('plugin://pdf@first-party');
  const infer = (view, fields = {}) => decodeProviderToolInput(view, 'pdf.read', { path: one.path, ...fields }).workspaceId;
  assert.equal(infer(trusted), workspaceBinding.workspaceId);
  assert.equal(infer(reader('plugin://other@example')), 'workspace:other');
  assert.equal(infer(trusted, { workspace: 'primary' }), 'workspace:other');
  assert.throws(() => infer(trusted, { workspaceId: 'workspace:other' }), /canonical workspaceId/);
  append('context.composed', first.receipt);
  assert.equal(userText(await build('request:again')), userText(first));
  assert.deepEqual(lookups.map(q => [q.sessionId,q.runId,q.sequences]), [[sessionId,runId,[2]]]);
});


test('history pages verify current-session selections by original sequence, preserving the exact record', async () => {
  const sessionId = 'session:current', runId = 'run:current';
  const reference = { kind: 'file', workspaceId: 'workspace:note', referenceId:'ref:9',
    logicalPath: ' AGENTS.md', displayName: ' AGENTS.md', mediaType: 'text/markdown', byteLength: 100 };
  const message = sequence => ({ type: 'message.committed', sessionId, runId, sequence,
    payload: { role:'user', messageId: String(sequence), filesystemReferences: [reference] } });
  const output = {sessionId, view:'messages', items: [{sequence:9, type:'message.committed', filesystemReferences:[reference]}]};
  const record = { toolName:'session.read', outcome:'completed', preparedEffect:{origin:'coreBuiltin'}, input:{sessionId}, output };
  const original = structuredClone(record);
  const calls = [];
  const scope = {
    sessionId, runId, runtime:runtimeSnapshot(runId), directoryBindings:[workspaceBinding],
    workspaceBindings:[workspaceBinding, reference],
    events:[message(9), message(11), {type:'context.composed',sequence:12,payload:{modelView:{throughSequence:10}}},
      {type:'tool.completed',sequence:13,payload:{record}}],
    async resolveAttachmentLocations(query) {
      calls.push(query.sequences);
      return { roots:[{workspaceId: reference.workspaceId,path:'/external'}], locations:query.sequences.map(sequence =>
        ({ sequence, workspaceId:reference.workspaceId, referenceId:reference.referenceId, path:'/external/ AGENTS.md' })) };
    },
  };
  const addresses = await fileAddresses(scope);
  assert.deepEqual(calls, [[9,11]]);
  assert.equal(fileWorkspace(addresses,'/external/ AGENTS.md'), reference.workspaceId);
  for (const path of ['/external/AGENTS.md','/external/../external/ AGENTS.md','/external/copy/ AGENTS.md']) {
    assert.equal(fileWorkspace(addresses,path),undefined);
  }
  const render = r => JSON.parse(toolResultContent(r,undefined,new Map(),false,undefined,undefined,addresses)).items[0].filesystemReferences[0];
  assert.equal(render(record).path,'/external/ AGENTS.md');
  assert.deepEqual(record,original);
  const foreign = structuredClone(original);
  foreign.output.sessionId = foreign.input.sessionId = 'session:other';
  assert.equal(render(foreign).historicalOnly,true);
  assert.equal(render(foreign).path,undefined);
  const other = structuredClone(original);
  other.output.items[0].filesystemReferences[0].workspaceId = 'workspace:other';
  assert.equal(render(other).historicalOnly,true);
  assert.equal(render(other).path,undefined);
  await fileAddresses({...scope,events:scope.events.slice(0,3)});
  assert.deepEqual(calls[1],[11]);
  const runtime = {...scope.runtime,environment:{...scope.runtime.environment,executionTarget:{kind:'wsl'}}};
  assert.equal(await fileAddresses({...scope,runtime}),undefined);
  assert.equal(calls.length,2);
});

test('Windows drive and network shares use the nearest exact binding without rewriting user input', async () => {
  const bindings = [workspaceBinding,{workspaceId:'nested'},{workspaceId:'unc'}];
  const addresses = await fileAddresses({
    sessionId:'current', runId:'windows', runtime:runtimeSnapshot('windows'), events:[],
    directoryBindings:bindings, workspaceBindings:bindings,
    async resolveAttachmentLocations() {
      return { roots:bindings.map((binding,i) => ({workspaceId:binding.workspaceId,
        path:['C:\\repo','C:\\repo\\code','\\\\server\\share'][i]})),locations:[] };
    },
  });
  assert.equal(fileWorkspace(addresses,'C:/repo/code/AGENTS.md'),'nested');
  assert.equal(fileWorkspace(addresses,'C:\\repo-copy\\AGENTS.md'),undefined);
  assert.equal(fileWorkspace(addresses,'\\\\server\\share\\预算.md'),'unc');
  assert.equal(fileWorkspace(addresses,'\\\\server\\share2\\预算.md'),undefined);
});


test('a selected directory for a child or assigned task routes descendants without becoming a formal workspace', async () => {
  const ref = { kind:'directory', workspaceId:'resource', referenceId:'dir', logicalPath:'.', displayName:'intake' };
  const directoryBindings = [workspaceBinding];
  for (const role of ['user','system']) {
    const file = {...ref, kind:'file', referenceId:'file', logicalPath:'spec.md'};
    const selections = role === 'user' ? [file,ref] : [ref,file];
    const events = [
      {type:'message.committed', sequence:1, payload:{role,messageId:'input',filesystemReferences:selections}},
      {type:'run.started', sequence:2, payload:{inputMessageId:'input',runtimeSnapshot:{projectAssignment:role==='system'}}},
    ];
    const addresses = await fileAddresses({ sessionId:'session', runId:'run', runtime:runtimeSnapshot('run'),
      events, workspaceBindings:[workspaceBinding,ref], directoryBindings,
      async resolveAttachmentLocations({sequences}) {
        assert.deepEqual(sequences,[1]);
        return {roots:[{workspaceId:'resource',path:'/intake'}],
          locations:[{sequence:1,workspaceId:'resource',referenceId:'dir',path:'/intake'},
            {sequence:1,workspaceId:'resource',referenceId:'file',path:'/intake/spec.md'}]};
      },
    });
    for (const path of ['/intake','/intake/opt/file.md']) assert.equal(fileWorkspace(addresses,path),'resource');
    for (const path of ['/intake2','/intake/../opt/file.md']) assert.equal(fileWorkspace(addresses,path),undefined);
    assert.deepEqual(directoryBindings,[workspaceBinding]);
    const [unbound, child] = providerFilesystemReferences([ref,file], [workspaceBinding,ref], addresses, 1);
    assert.equal(unbound.path,'/intake');
    assert.equal('workspace' in unbound,false);
    assert.equal(child.path,'/intake/spec.md');
    assert.equal('planWorkspace' in child,false);
    assert.deepEqual(skillScopeInputs(events,directoryBindings).skillSourceBindingIds,[workspaceBinding.workspaceId]);
  }
});

test('an absolute image read retains its reader destination and does not discover new project skills', () => {
  const path = '/project/ chart.png', workspaceId = workspaceBinding.workspaceId;
  const record = { toolName:'fs.read', recordId:'record:image', input:{path}, outcome:'completed',
    preparedEffect:{origin:'coreBuiltin',operation:'fs.read',workspaceId,logicalTargets:[path],canonicalInvocation:{arguments:{path}}},
    output:{verifiedProjectPath:' chart.png',content:[{type:'image'}]} };
  assert.deepEqual(projectToolRecord(record,{}).tool.resources,
    [{kind:'workspacePath',label:path,logicalPath:' chart.png',workspaceId}]);
  assert.equal(projectToolRecord({...record,output:{}},{}).tool.resources[0].kind,'logicalTarget');
  const events = [
    { type:'tool.completed',callId:'img',payload:{record} },
    { type:'provider.turn.settled',payload:{purpose:'agent',outcome:'completed',orderedCallIds:['img']} },
  ];
  assert.deepEqual(skillScopeInputs(events,[workspaceBinding]).skillReadCallIds,[]);
});

test('clipboard images and branch snapshots keep their private handles without opening a root on replay', async () => {
  const refs = ['input-workspace-paste','workspace:branch'].map(workspaceId =>
    ({kind:'file',workspaceId,referenceId:workspaceId,logicalPath:'paste.png',displayName:'paste.png'}));
  const events = [{type:'message.committed',sequence:1,payload:{role:'user',messageId:'1',filesystemReferences:refs}}];
  const calls = [];
  const input = { sessionId:'session',runId:'run',runtime:runtimeSnapshot('run'),events,
    runFileRoots:new Map(),workspaceBindings:[workspaceBinding,...refs],directoryBindings:[workspaceBinding],
    async resolveAttachmentLocations(query) {
      calls.push(query);
      return {roots:[{workspaceId:refs[1].workspaceId,path:null}],locations:[]};
    } };
  const initial = await fileAddresses(input);
  assert.equal(initial.resourceOnly.size,0);
  assert.equal(initial.selected.size,0);
  events.push({type:'context.composed',sequence:2,payload:{modelView:{throughSequence:1}}});
  await fileAddresses(input);
  assert.equal(calls.length,1);
});

test('only a bound directory exposes the selector required for a relative Plan target', async () => {
  const dir = { kind:'directory',workspaceId:'scope',referenceId:'directory',logicalPath:'.',displayName:'outside' };
  const file = { ...dir,kind:'file',referenceId:'file',logicalPath:'item.md',displayName:'item.md' };
  const workspaceBindings = [workspaceBinding,dir];
  const refs = [dir,file];
  const addresses = await fileAddresses({
    sessionId:'session',runId:'run',runtime:runtimeSnapshot('run'),workspaceBindings,directoryBindings:workspaceBindings,
    events:[{type:'message.committed',sequence:5,payload:{role:'user',messageId:'a',filesystemReferences:refs}}],
    async resolveAttachmentLocations() {
      return {roots:[{workspaceId:'scope',path:'/outside'}],locations:refs.map((ref,i) => ({
        sequence:5,referenceId:ref.referenceId,workspaceId:ref.workspaceId,path:i ? '/outside/item.md' : '/outside',
      }))};
    },
  });
  const [root, child] = providerFilesystemReferences(refs,workspaceBindings,addresses,5);
  assert.equal(root.path,'/outside');
  assert.equal(root.workspace,'workspace2');
  assert.equal(child.path,'/outside/item.md');
  assert.equal('workspace' in child,false);
  assert.equal(fileWorkspace(addresses,child.path),dir.workspaceId);
  const output = {sessionId:'session', items:[{sequence:5,type:'message.committed',filesystemReferences:refs}]};
  const record = {toolName:'session.read', outcome:'completed',preparedEffect:{origin:'coreBuiltin'},input:{sessionId:'session'},output};
  const handles = new Map([[dir.workspaceId,root.workspace]]);
  const [readDir, readFile] = JSON.parse(toolResultContent(record,undefined,handles,false,undefined,undefined,addresses))
    .items[0].filesystemReferences;
  assert.equal(readDir.workspace,root.workspace);
  assert.equal(readDir.path,root.path);
  assert.equal(readFile.path,child.path);
  assert.equal('workspace' in readFile,false);
});

test('PDF paths keep exact spelling in results and legacy relative targets keep their workspace', () => {
  const handles = new Map([['scope','workspace2']]);
  const render = (path, providerRef = 'tool-provider:first-party:pdf', toolName = 'pdf.read') => {
    const output = {path,workspaceId:'scope',text:'observed'};
    const record = {toolName,preparedEffect:{origin:'extension',providerRef},input:{path},output,outcome:'completed'};
    const projected = JSON.parse(toolResultContent(record,undefined,handles));
    assert.deepEqual(output,{path,workspaceId:'scope',text:'observed'});
    return projected;
  };
  assert.deepEqual(render('/ext/ 预算.pdf '),{path:'/ext/ 预算.pdf ',text:'observed'});
  assert.equal(render(' 预算.pdf ').workspace,'workspace2');
  assert.equal(render('/ext/example.pdf','other').workspace,'workspace2');
  assert.equal(render('/ext/example.pdf',undefined,'pdf.other').workspace,'workspace2');
  assert.equal(render('/ext/example.pdf','tool-provider:first-party:arxiv','arxiv.read').workspace,'workspace2');
});

test('an absent catalog entry revokes stale routing hints without changing the original file selection', async () => {
  const ref = {kind:'file',workspaceId:'gone',referenceId:'ref:gone',logicalPath:'AGENTS.md',displayName:'AGENTS.md'};
  const bindings = [workspaceBinding,ref];
  const addresses = await fileAddresses({
    sessionId:'session',runId:'run',runtime:runtimeSnapshot('run'),workspaceBindings:bindings,directoryBindings:[workspaceBinding],
    events:[{type:'message.committed',sequence:5,payload:{role:'user',messageId:'late',filesystemReferences:[ref]}}],
    runFileRoots:new Map([['gone','/old']]),
    async resolveAttachmentLocations() {
      return {roots:[],locations:[{sequence:5,workspaceId:'gone',referenceId:'ref:gone',error:'workspace_not_found'}]};
    },
  });
  assert.equal(fileWorkspace(addresses,'/old/AGENTS.md'),undefined);
  assert.ok(addresses.resourceOnly.has('gone'));
  assert.deepEqual(providerFilesystemReferences([ref],bindings,addresses,5),[
    {kind:'file',referenceId:'ref:gone',displayName:'AGENTS.md',error:'workspace_not_found'},
  ]);
  assert.equal(ref.logicalPath,'AGENTS.md');
});
