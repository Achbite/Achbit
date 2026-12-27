import assert from 'node:assert/strict';
import test from 'node:test';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { isLocalAgentErrorValue, KERNEL_REPLY_VERSION, LOCAL_AGENT_PROTOCOL_VERSION } from '../../protocol/dist/index.js';
import { buildAgentProviderRequest, buildConversationProviderRequest } from '../dist/local-agent/contextComposer.js';
import { corePromptInstructions } from '../dist/local-agent/coreInstructions.js';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { decodeProviderToolInput, encodeProviderMessage, providerMessageCodecsByCallId } from '../dist/local-agent/providerToolCodec.js';
import { prepareApprovalReview } from '../dist/local-agent/approvalReview.js';
import { preparePlanReview } from '../dist/local-agent/planReview.js';
import { emptySessionState } from '../dist/local-agent/reducer.js';
import { prepareContextCompaction } from '../dist/local-agent/compaction.js';
import { achbitProductComponents } from '../dist/local-agent/productInstructions.js';
import { SessionConfigurationRegistry } from '../dist/local-agent/sessionConfiguration.js';
import { SessionActor, SessionService, recoverSession } from '../dist/index.js';
import { HttpRunPreparationPort } from '../dist/local-agent/httpPorts.js';
import { actorWith, completedExecutionReply, createSession, emptyKernel, fakeRunPreparation, messageCommand,
  providerEvent, readEvents, runtimeSnapshot, waitForProjection, waitUntil } from './local-agent-fixtures.mjs';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import { assertRuntimeContract } from './support/runtimeContract.mjs';

// Exercise the production HTTP adapter with the same envelope fields emitted by
// Host prepare-run; actor FakePort fixtures cannot detect this decoder mismatch.
async function httpPreparation(t, promptContributions, codingTools = false, environmentInstructions, timing = {}) {
  const seed = runtimeSnapshot('run:http-native');
  let provider = structuredClone(seed.provider);
  let reviewer = structuredClone(seed.provider);
  let projectInstructions, userSystemPrompt, responseStyle, tools = [];
  let preparedFields;
  const requests = [], releases = [];
  const server = createServer(async (request, response) => {
    try {
      assert.equal(request.headers['x-achbit-session-service-token'], 'fixture-http-token');
      let body = '';
      for await (const chunk of request) body += chunk;
      const input = JSON.parse(body);
      let data;
      if (request.url === '/api/local-agent/runtime/prepare-run') {
        requests.push(input);
        await timing.onPrepare?.();
        data = { schemaVersion: LOCAL_AGENT_PROTOCOL_VERSION, type: 'run.runtime.prepared',
          sessionId: input.sessionId, runId: input.runId, mode: codingTools ? 'minimal' : 'full', provider, approvalReviewer: reviewer,
          ...(projectInstructions === undefined ? {} : { projectInstructions }),
          ...(userSystemPrompt === undefined ? {} : { userSystemPrompt }),
          ...(responseStyle === undefined ? {} : { responseStyle }),
          webSearch: seed.webSearch, extensionGenerationRef: seed.extensionGenerationRef,
          kernelCatalogSnapshotRef: seed.kernelCatalogSnapshotRef, tools, toolPromptProviders: [],
          toolSelection: { kernel: tools.map(tool => tool.name), controls: [], plugins: seed.selectedPlugins.plugins.length > 0 },
          pluginConfig: { extensionGenerationRef: seed.extensionGenerationRef, permissions: seed.permissions, selectedPlugins: [] },
          selectedPlugins: seed.selectedPlugins, environment: seed.environment,
          agentCapabilities: seed.agentCapabilities, agentToolsEnabled: true, subagentSettings: seed.subagentSettings, contextManagement: seed.contextManagement,
          ...preparedFields };
      } else if (request.url === '/api/local-agent/runtime/retire-tool-views') {
        data = { sessionId: input.sessionId, runId: input.runId, keepKernelCatalogSnapshotRef: input.keepKernelCatalogSnapshotRef };
      } else if (request.url === '/api/local-agent/runtime/release-run') {
        releases.push(input);
        data = { schemaVersion: KERNEL_REPLY_VERSION, type: 'tool.catalog.released', ...input,
          released: true, alreadyReleased: false };
      } else throw new Error(`unexpected_http_path:${request.url}`);
      response.writeHead(200, { 'content-type': 'application/json' });
      response.end(JSON.stringify({ ok: true, data }));
    } catch (error) {
      response.writeHead(500, { 'content-type': 'application/json' });
      response.end(JSON.stringify({ ok: false, error: String(error) }));
    }
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  t.after(async () => {
    server.closeAllConnections();
    await new Promise(resolve => server.close(resolve));
  });
  const port = new HttpRunPreparationPort({ apiBase: `http://127.0.0.1:${server.address().port}`,
    serviceToken: 'fixture-http-token', stableCoreInstructions: corePromptInstructions(false), promptContributions, codingTools, environmentInstructions,
    controlTimeoutMs: timing.controlTimeoutMs });
  const request = { sessionId: 'session:http-native', runId: 'run:http-native', profileId: seed.provider.profileId,
    workspaceBindingIds: [] };
  return { port, request, requests, releases,
    usePreparedFields(fields) { preparedFields = fields; },
    useTools(value) { tools = value; },
    useShell(name) { seed.environment.shell = {tool:name, dialect:name, executable:name}; },
    useProjectInstructions(value) { projectInstructions = value; },
    useUserSystemPrompt(value) { userSystemPrompt = value; },
    useResponseStyle(value) { responseStyle = value; },
    useGeneration(name) { seed.kernelCatalogSnapshotRef = `catalog:${name}`; seed.extensionGenerationRef = `extension:${name}`; },
    usePlugins(uris) { seed.selectedPlugins.plugins = uris.map(uri => ({ uri,
      pluginArtifactRef: `artifact:${uri}`, pluginInstanceRef: `instance:${uri}`,
      extensionGenerationRef: seed.extensionGenerationRef, capabilityRefs: [] })); },
    useProvider(extra) { provider = { ...seed.provider, ...extra }; },
    useReviewer(extra) { reviewer = { ...seed.provider, ...extra }; } };
}

test('the GUI setup conversation preserves its original compound runtime reference', async t => {
  const fixture = await httpPreparation(t);
  const sessionId = 'session:agent-setup:7d0e880e-2e67-4528-b531-126be2b850c9';
  const runId = sessionId + ':run:mq21yoj1:2';
  const expected = `run-runtime:${sessionId}:${runId}`;
  assert.ok(Buffer.byteLength(expected) >= 140);
  const { runtimeSnapshot } = await fixture.port.prepare({ ...fixture.request, sessionId, runId });
  assert.equal(runtimeSnapshot.runRuntimeSnapshotRef, expected);
});

test('the actor preserves long Unicode session identities through commit, release and replay', async t => {
  const sessionId = 'session:' + '会话🙂'.repeat(48);
  const journal = new InMemoryCommandJournal();
  await createSession(journal, sessionId);
  const fixture = await httpPreparation(t);
  fixture.useReviewer({ providerRuntimeRef: 'reviewer:identity-fixture' });
  const actor = new SessionActor(sessionId, journal, {
    kernel: emptyKernel(), runPreparation: fixture.port,
    provider: { async *stream(request) {
      yield providerEvent(request.requestId, 'text.delta', { text: 'Done.' });
      yield providerEvent(request.requestId, 'completed', {});
    } },
    async dispose() {},
  });
  t.after(() => actor.dispose());
  const reply = await actor.submit(messageCommand(sessionId, 'command:fixture', 'Test'));
  assert.equal(reply.status, 'accepted', JSON.stringify(reply));
  const final = await waitForProjection(actor, p => ['completed', 'failed', 'indeterminate'].includes(p.run?.status));
  assert.equal(final.run.status, 'completed', JSON.stringify(final.terminalError));
  const events = await readEvents(journal, sessionId);
  const started = events.find(e => e.type === 'run.started');
  const released = events.find(e => e.type === 'run.runtime.released');
  const ref = `run-runtime:${sessionId}:${started.runId}`;
  assert.ok(started.runId.startsWith(sessionId + ':run:'));
  assert.ok(started.payload.inputMessageId.startsWith(sessionId + ':'));
  assert.equal(started.payload.runtimeSnapshot.runRuntimeSnapshotRef, ref);
  assert.equal(released.payload.runRuntimeSnapshotRef, ref);
  assert.equal(recoverSession(sessionId, events).runRuntimeSnapshots[started.runId].runRuntimeSnapshotRef, ref);
  const historicalRef = 'custom:previously-persisted';
  const archived = structuredClone(events);
  archived.find(e => e.type === 'run.started').payload.runtimeSnapshot.runRuntimeSnapshotRef = historicalRef;
  archived.find(e => e.type === 'run.runtime.released').payload.runRuntimeSnapshotRef = historicalRef;
  assert.equal(recoverSession(sessionId, archived).runRuntimeSnapshots[started.runId].runRuntimeSnapshotRef, historicalRef);
});

test('initial cold preparation outlives the short control deadline and releases the original catalog', async t => {
  const f = await httpPreparation(t, [], false, undefined, {
    controlTimeoutMs: 100, onPrepare: () => new Promise(resolve => setTimeout(resolve, 250)),
  });
  const { runtimeSnapshot } = await f.port.prepare(f.request);
  const owner = { sessionId: f.request.sessionId, runId: f.request.runId, kernelCatalogSnapshotRef: runtimeSnapshot.kernelCatalogSnapshotRef };
  await f.port.release(owner);
  assert.equal(f.requests.length, 1);
  assert.deepEqual(f.releases, [owner]);
});

const shape = { type: 'string' }, integer = { type: 'integer' }, access = { type: 'object' };
const binding = { workspaceId: 'project:root', displayName: 'Project' };
const bound = (name, possibleEffect, props, required) => ({ name, toolBindingRef: `binding:${name}`, origin: 'coreBuiltin', availability: 'callable', possibleEffects: [possibleEffect], description: `Bounds for ${name}.`, inputSchema: {type:'object', additionalProperties:false, properties:props, required} });
const four = [bound('fs.read','workspaceRead',{path:shape,startLine:integer,maxLines:{...integer,maximum:5000},maxBytes:{...integer,maximum:1048576},startByte:integer,requestFileAccess:access},['path']), bound('bash','process',{command:shape,timeout:integer,terminal:access,requestHostPermission:shape,requestFileAccess:access,requestNetworkPermission:shape},['command']), bound('fs.edit','workspaceMutation',{path:shape,edits:{type:'array',maxItems:128},requestFileAccess:access},['path','edits']), bound('fs.write','workspaceMutation',{path:shape,content:shape,executable:{type:'boolean'},requestFileAccess:access},['path','content'])];
const hash = text => createHash('sha256').update(text).digest('hex');
// The CLI wire test and these HTTP preparation paths use the same independent literal.
const SHARED_RULES = readFileSync(new URL('../../../fixtures/shared-coding-rules.txt', import.meta.url), 'utf8');
for (const minimal of [false,true]) test(`prepared ${minimal?'minimal':'full'} shares the neutral four-tool prefix and preserves Kernel budgets`, async t => {
  const f=await httpPreparation(t,[],minimal);
  const extra=bound('process','process',{action:shape},['action']);
  f.useTools(minimal ? four : [...four,extra]);
  const {runtimeSnapshot:runtime}=await f.port.prepare({...f.request,workspaceBindingIds:[binding.workspaceId]});
  assertRuntimeContract('RunRuntimeSnapshot',runtime);
  const {request,toolCodec}=await buildAgentProviderRequest({...f.request,runtime,events:[],workspaceBindings:[binding],directoryBindings:[binding],providerRequestId:'request:contracts',responseConstraint:'normal'});
  assert.deepEqual(request.tools.map(t=>t.name),['read','bash','edit','write',...(minimal?[]:['process'])]);
  const systems=request.messages.filter(m=>m.role==='system').map(m=>m.content);
  assert.equal(hash(systems[0]),'d2a7862631cc65f606a2cb669722c8fb9eceaa31ce7cd2c585e0726445752caa');
  const rules=systems.find(text=>text.startsWith('<tools>'));
  assert.equal(`${rules}\n`, SHARED_RULES);
  assert.match(rules,/read to list a known directory or bash to search/);
  assert.doesNotMatch(systems.join('\n'), /instead of (?:cat|sed)|prefer (?:the )?read tool|\bPI_\*|<response>/iu);
  const [read,shell,edit,write]=request.tools.map(tool=>tool.inputSchema.properties);
  assert.equal(read.offset.type,'integer');assert.equal(read.limit.maximum,5000);assert.equal(read.maxBytes.maximum,1048576);
  assert.ok(read.startByte && read.requestFileAccess && edit.requestFileAccess && write.requestFileAccess && write.executable && shell.terminal);
  assert.ok(!('startLine' in read) && !('maxLines' in read));
  const decode=x=>decodeProviderToolInput(toolCodec,'fs.read',x);
  for (const field of ['startLine','maxLines','endLine']) assert.throws(() => decode({path:'a',[field]:2}), err=>err.code==='tool_input_invalid' && err.field===field);
  assert.deepEqual(decode({path:'a',offset:2,limit:3000}),{path:'a',startLine:2,maxLines:3000,workspaceId:binding.workspaceId});
  assert.deepEqual(decode({path:'a',startByte:51200,maxBytes:1048576}),{path:'a',startByte:51200,maxBytes:1048576,workspaceId:binding.workspaceId});
  assert.equal(encodeProviderMessage({role:'assistant',content:'',toolCalls:[{callId:'a',name:'fs.read',input:{path:'a',startLine:2,maxBytes:1048576}}]},toolCodec).toolCalls[0].input.maxBytes,1048576);
});

test('restricted shared views name only the available lookup routes, including PowerShell', async t => {
  const f = await httpPreparation(t);
  for (const [names, route] of [
    [['fs.read'], 'Use read to list a known directory;'],
    [['bash'], 'Use bash to search (ls or find);'],
    [['powershell'], 'Use powershell to search (Get-ChildItem or Select-String);'],
    [['fs.read', 'powershell'], 'Use read to list a known directory or powershell to search (Get-ChildItem or Select-String);'],
  ]) {
    const shell = names.includes('powershell') ? 'powershell' : 'bash';
    f.useShell(shell);
    f.useTools(names.map(name => name === 'fs.read' ? four[0] : {...four[1], name}));
    const { runtimeSnapshot: runtime } = await f.port.prepare(f.request);
    const { request } = await buildAgentProviderRequest({ ...f.request, runtime, events: [], workspaceBindings:[binding],
      providerRequestId:'p:restricted', responseConstraint:'normal' });
    assert.deepEqual(request.tools.map(tool=>tool.name), names.map(name=>name==='fs.read'?'read':name));
    const guide = request.messages.find(m=>m.content.startsWith('<tools>')).content;
    assert.ok(guide.includes(route));
    if (!names.includes('fs.read')) assert.doesNotMatch(guide, /- read:|Use read to list/);
    if (shell==='powershell') assert.doesNotMatch(guide, /- bash:|ls or find/);
  }
});

test('new runs reserve core names, but a same-run refresh and recorded old calls keep their original interface', async t => {
  const f = await httpPreparation(t, [], false);
  const plugin = { ...bound('read','localRead',{q:shape},['q']), origin:'extension', pluginUri:'plugin://search@local' };
  f.useTools([...four,plugin]);
  const oldAliases = [{canonicalName:'fs.read',wireName:'fs_read'},{canonicalName:'read',wireName:'read'}];
  const prepare = async partial => (await f.port.prepare({...f.request,...partial})).runtimeSnapshot;
  const existingPresentation = {instructions:[...corePromptInstructions(true),{id:'achbit.legacy-selection',text:'Previously selected prose.'}]};
  const old = await prepare({existingPresentation,previousProviderToolAliases:oldAliases});
  assert.ok(old.instructions.some(part=>part.text==='Previously selected prose.'));
  const fresh = await prepare({workspaceBindingIds:[binding.workspaceId],previousProviderToolAliases:old.providerToolAliases});
  f.useUserSystemPrompt('applies to the next run only');
  const refreshed = await prepare({existingPresentation:{coreToolInterface:'shared',instructions:fresh.instructions},previousProviderToolAliases:fresh.providerToolAliases});
  assert.deepEqual(refreshed.instructions,fresh.instructions);assert.ok(!fresh.instructions.some(part=>part.text==='Previously selected prose.'));
  assert.equal(old.coreToolInterface,undefined);assert.equal(fresh.coreToolInterface,'shared');
  assert.ok(f.requests.every(req=>!('existingPresentation' in req) && !('previousProviderToolAliases' in req)));
  const wire=(r,name)=>r.providerToolAliases.find(a=>a.canonicalName===name).wireName;
  assert.equal(wire(old,'fs.read'),'fs_read');assert.equal(wire(fresh,'fs.read'),'read');
  assert.notEqual(wire(fresh,'read'),'read');assert.deepEqual(refreshed.providerToolAliases,fresh.providerToolAliases);
  const input = {path:'a',startLine:2,maxBytes:1048576};
  const events=[{type:'run.started',runId:'old',payload:{runtimeSnapshot:old}},{type:'context.composed',runId:'old',payload:{kernelCatalogSnapshotRef:old.kernelCatalogSnapshotRef,providerRequestId:'p:old',workspaceBindings:[]}}, {type:'tool.requested',runId:'old',callId:'old-call',payload:{}}];
  const history=providerMessageCodecsByCallId(events);
  const {toolCodec}=await buildAgentProviderRequest({...f.request,runtime:fresh,events:[],workspaceBindings:[binding],providerRequestId:'p:new',responseConstraint:'normal'});
  const replay=encodeProviderMessage({role:'assistant',content:'',toolCalls:[{callId:'old-call',name:'fs.read',input}]},toolCodec,history).toolCalls[0];
  assert.equal(replay.name,'fs_read');assert.deepEqual(replay.input,input);assert.equal(toolCodec.canonicalByWire.get('fs_read'),undefined);
});

test('explicit response and environment selections reuse only their own original text', async t => {
  const registry = new SessionConfigurationRegistry(undefined, achbitProductComponents);
  for (const productComponents of [[], ['achbit.reply-format'], ['achbit.session-environment']]) {
    const recipe = { productComponents };
    const f = await httpPreparation(t, registry.productInstructions(recipe), false, registry.productEnvironmentInstructions(recipe));
    f.useTools(four);
    const { runtimeSnapshot: runtime } = await f.port.prepare(f.request);
    const { request } = await buildAgentProviderRequest({ ...f.request, runtime, events: [], workspaceBindings: [binding],
      providerRequestId: 'p:optional', responseConstraint:'normal' });
    const systems = request.messages.filter(m => m.role === 'system').map(m => m.content);
    assert.equal(systems.filter(s => s === corePromptInstructions(true)[1].text).length, Number(productComponents.includes('achbit.reply-format')));
    assert.equal(systems.filter(s => s.startsWith('Command environment:')).length, Number(productComponents.includes('achbit.session-environment')));
    assert.equal(`${systems.find(s => s.startsWith('<tools>'))}\n`, SHARED_RULES);
  }
});

test('HTTP preparation admits enabled inherited plugins while requiring every new explicit selection', async t => {
  const fixture = await httpPreparation(t);
  const selected = uri => ({ selectionId: uri, uri, label: uri });
  const explicit = 'plugin://explicit@local', retained = 'plugin://retained@local';
  const request = { ...fixture.request, pluginSelections: [selected(explicit)],
    inheritedPluginSelections: [selected(retained)] };
  for (const available of [[explicit, retained], [explicit]]) {
    fixture.usePlugins(available);
    const prepared = await fixture.port.prepare(request);
    assert.deepEqual(prepared.runtimeSnapshot.selectedPlugins.plugins.map(plugin => plugin.uri), available);
    assert.deepEqual(fixture.requests.at(-1).inheritedPluginSelections, request.inheritedPluginSelections);
  }
  for (const unavailable of [[retained], [explicit, 'plugin://unrequested@local']]) {
    fixture.usePlugins(unavailable);
    await assert.rejects(fixture.port.prepare(request), /selected_plugin_snapshot_identity_mismatch/);
  }
});

test('actor recovery checks original and active HTTP bindings separately without rolling back a lookup', async t => {
  const uri = 'plugin://guidance@project', selection = { selectionId: 'select:guidance', uri, label: 'Guidance' };
  for (const failure of [undefined, 'unexpected-initial', 'wrong-active-instance', 'missing-active']) {
    const f = await httpPreparation(t);
    const { sessionId, runId } = f.request;
    const journal = new InMemoryCommandJournal();
    await createSession(journal, sessionId);
    f.useGeneration('first');
    const { runtimeSnapshot: first } = await f.port.prepare(f.request);
    f.useGeneration('second'); f.usePlugins([uri]);
    const { runtimeSnapshot: second } = await f.port.prepare({ ...f.request, pluginSelections: [selection] });
    const { kernelCatalogSnapshotRef, extensionGenerationRef, selectedPlugins, instructions, tools, providerToolAliases, toolPromptContributions } = second;
    const toolView = { kernelCatalogSnapshotRef, extensionGenerationRef, selectedPlugins, instructions, tools, providerToolAliases, toolPromptContributions };
    if (failure === 'wrong-active-instance') toolView.selectedPlugins.plugins[0].pluginInstanceRef = 'instance:other';
    await journal.appendBatch([
      { type:'message.committed', sessionId, payload:{messageId:'message:task',role:'user',content:'Read the guide.'} },
      { type:'run.started', sessionId, runId, payload:{inputMessageId:'message:task',workspaceBindings:[],runtimeSnapshot:first} },
      { type:'run.tools.prepared', sessionId, runId, payload:{toolView} },
      { type:'run.waiting', sessionId, runId, payload:{reason:'approval',detail:'Waiting for the user.'} },
    ]);
    const before = await readEvents(journal, sessionId);
    const port = {
      async prepare(input) {
        assert.equal(input.restoreEnvironment, true);
        const active = input.restoreToolViewRef !== undefined;
        if (active) assert.equal(input.restoreToolViewRef, kernelCatalogSnapshotRef);
        f.useGeneration(active ? 'second' : 'first');
        f.usePlugins((active && failure !== 'missing-active' || !active && failure === 'unexpected-initial') ? [uri] : []);
        return f.port.prepare(input);
      }, release: input => f.port.release(input),
    };
    const actor = actorWith(journal, sessionId, { async *stream() { assert.fail('waiting recovery must not issue a Provider request'); } }, emptyKernel(), port, 'recover-skills');
    t.after(() => actor.dispose());
    await actor.recover();
    const lookups = f.requests.filter(r => r.restoreEnvironment);
    assert.deepEqual(lookups.map(r => r.pluginSelections.map(s => s.uri)), failure === 'unexpected-initial' ? [[]] : [[], [uri]]);
    const after = await readEvents(journal, sessionId);
    if (!failure) {
      assert.equal((await actor.snapshot()).run.status, 'waiting');
      assert.deepEqual(after, before); assert.deepEqual(f.releases, []);
    } else {
      assert.equal(after.at(-1).type, 'run.settled');
      assert.equal(after.at(-1).payload.error.code, failure === 'wrong-active-instance' ? 'run_runtime_recovery_identity_mismatch' : 'selected_plugin_snapshot_identity_mismatch');
      assert.deepEqual(f.releases.map(r => r.kernelCatalogSnapshotRef), [first.kernelCatalogSnapshotRef], 'only run finalization owns the release');
    }
  }
});

test('an invalid preparation envelope rolls back only an identifiable new runtime', async t => {
  const f = await httpPreparation(t);
  const { sessionId, runId } = f.request;
  f.useGeneration('original');
  for (const fields of [{ unexpected: true }, { tools: undefined }, { extensionGenerationRef: '' }]) {
    f.usePreparedFields(fields);
    await assert.rejects(f.port.prepare(f.request), /run_runtime_prepared_invalid/);
    assert.deepEqual(f.releases.splice(0), [{ sessionId, runId, kernelCatalogSnapshotRef: 'catalog:original' }]);
    await assert.rejects(f.port.prepare({ ...f.request, refreshPlugins: true }), /run_runtime_prepared_invalid/);
    assert.deepEqual(f.releases, []);
  }
  for (const fields of [{ schemaVersion: 'unknown' }, { type: 'unknown' }, { runId: 'other' },
    { sessionId: 'other' }, { kernelCatalogSnapshotRef: ' ' }]) {
    f.usePreparedFields(fields);
    await assert.rejects(f.port.prepare(f.request), /run_runtime_prepared_invalid/);
    assert.deepEqual(f.releases, []);
  }
  const cleanupError = new Error('release failed');
  f.port.release = async () => { throw cleanupError; };
  f.usePreparedFields({ tools: undefined });
  await assert.rejects(f.port.prepare(f.request), error => error instanceof AggregateError
    && error.message === 'run_runtime_prepare_rollback_failed' && error.errors.length === 2
    && error.errors[0].message === 'run_runtime_prepared_invalid' && error.errors[1] === cleanupError);
});

test('HTTP preparation rejects array values for runtime enums and rolls back each acquisition', async t => {
  const f = await httpPreparation(t);
  const { environment, provider } = runtimeSnapshot(f.request.runId);
  const cases = [
    [{ provider: { ...provider, apiSurface: ['responses'] } }, /provider_runtime_snapshot_invalid/],
    [{ provider: { ...provider, thinking: ['enabled'] } }, /provider_runtime_snapshot_invalid/],
    [{ tools: [{ ...four[0], possibleEffects: [['workspaceRead']] }] }, /kernel_tool_catalog_invalid/],
    [{ environment: { ...environment, executionTarget: { kind: ['wsl'] } } }, /session_environment_invalid/],
    [{ environment: { ...environment, shell: { ...environment.shell, tool: ['bash'] } } }, /session_environment_invalid/],
  ];
  for (const [fields, expected] of cases) {
    f.usePreparedFields(fields);
    await assert.rejects(f.port.prepare(f.request), expected);
  }
  assert.equal(f.releases.length, cases.length);
});

test('HTTP preparation preserves stable token calibration keys for the provider and reviewer', async t => {
  const fixture = await httpPreparation(t);
  fixture.useProvider({ inputTokenCalibrationKey: 'input-token-calibration:main' });
  fixture.useReviewer({ inputTokenCalibrationKey: 'input-token-calibration:reviewer' });
  const prepared = await fixture.port.prepare(fixture.request);
  const restored = JSON.parse(JSON.stringify(prepared.runtimeSnapshot));
  assert.equal(restored.provider.inputTokenCalibrationKey, 'input-token-calibration:main');
  assert.equal(restored.approvalReviewer.inputTokenCalibrationKey, 'input-token-calibration:reviewer');
  assertRuntimeContract('ProviderRuntimeSnapshot', restored.provider);
  assertRuntimeContract('ProviderRuntimeSnapshot', restored.approvalReviewer);
  assert.equal(fixture.releases.length, 0);
  for (const invalid of [null, '', 'invalid key', 'invalid\n', 42]) {
    assert.throws(() => assertRuntimeContract('ProviderRuntimeSnapshot', { ...restored.provider, inputTokenCalibrationKey: invalid }));
    fixture.useProvider({ inputTokenCalibrationKey: invalid });
    await assert.rejects(fixture.port.prepare(fixture.request), /provider_runtime_snapshot_invalid/);
  }
  assert.equal(fixture.releases.length, 5, 'invalid calibration metadata must release the prepared runtime');
});

test('an invalid model-activation reply cannot release the existing run or assert nothing executed', async t => {
  const fixture = await httpPreparation(t);
  await fixture.port.prepare(fixture.request);
  fixture.useProvider({ inputTokenCalibrationKey: 42 });
  await assert.rejects(fixture.port.prepare({ ...fixture.request, modelActivation: true }), error =>
    error.code === 'plugin_activation_outcome_unknown' && error.message.includes('provider_runtime_snapshot_invalid'));
  assert.deepEqual(fixture.releases, [], 'only run finalization can release the existing run and its siblings');
});

test('a corrupt same-run refresh or rebind must not release previously acquired resources', async t => {
  for (const mode of ['refresh', 'queued selection', 'rebind']) await t.test(mode, async t => {
    const f = await httpPreparation(t);
    const { runtimeSnapshot: runtime } = await f.port.prepare(f.request);
    // Model the Kernel lifetime of an already returned job handle. Only the real /release-run call can end it.
    const job = new AbortController(), release = f.port.release.bind(f.port);
    f.port.release = async input => { const receipt = await release(input); job.abort(); return receipt; };
    f.useProvider({ inputTokenCalibrationKey: 42 });
    const change = mode === 'rebind' ? { rebindHost: { commandId: 'command:rebind',
      expectedBinding: { hostInstanceId: 'host:a', windowLabel: 'first' }, hostBinding: { hostInstanceId: 'host:b', windowLabel: 'next' } } }
      : { refreshPlugins: mode === 'refresh' };
    await assert.rejects(f.port.prepare({ ...f.request, existingPresentation: { instructions: runtime.instructions }, ...change }), /provider_runtime_snapshot_invalid/);
    assert.equal(job.signal.aborted, false, 'a failed view change invalidated the existing job handle');
    assert.deepEqual(f.releases, []);
    await f.port.release({ sessionId: f.request.sessionId, runId: f.request.runId, kernelCatalogSnapshotRef: runtime.kernelCatalogSnapshotRef });
    assert.equal(job.signal.aborted, true);
    assert.equal(f.releases.length, 1);
  });
});

test('activation preserves a drained HTTP rejection independently of cancellation; malformed replies settle as unknown', async t => {
  for (const [label, envelope, cancel, expected] of [
    ['cancelled with rejection', { error: 'plugin_selection_unavailable', message: 'Plugin was disabled.' }, true, 'failed'],
    ['empty code', { error: '', message: 'Disabled.' }, false, 'indeterminate'],
    ['invalid code whitespace', { error: ' invalid ', message: 'Disabled.' }, false, 'indeterminate'],
    ['invalid error text', { error: 'plugin_selection_unavailable', message: 'stderr:\0broken' }, false, 'indeterminate'],
    ['cancelled with malformed reply', { error: 'bad', message: '\0' }, true, 'indeterminate'],
  ]) await t.test(label, { timeout: 6000 }, async t => {
    const sessionId = 'session:drained-rejection', journal = new InMemoryCommandJournal();
    await createSession(journal, sessionId);
    const entered = Promise.withResolvers(), answer = Promise.withResolvers();
    const tool = bound('plugin.search', 'localRead', {}, []);
    const base = fakeRunPreparation({ tools: [tool], contextWindowTokens: 32_000 });
    const http = new HttpRunPreparationPort({ apiBase: 'http://fixture', serviceToken: 'fixture', stableCoreInstructions: [],
      fetchImpl: async (_url, init) => { entered.resolve(JSON.parse(init.body)); await answer.promise;
        return Response.json({ ok: false, ...envelope }, { status: 400 }); } });
    let executions = 0; const requests = [];
    const actor = actorWith(journal, sessionId, { async *stream(request) {
      requests.push(request);
      if (requests.length === 1) {
        yield providerEvent(request.requestId, 'tool.call', { callId: 'native:plugin', name: 'plugin_activate', input: { pluginUris: ['plugin://example@local'] } });
        yield providerEvent(request.requestId, 'tool.call', { callId: 'native:peer', name: 'plugin_search', input: {} });
      } else yield providerEvent(request.requestId, 'text.delta', { text: 'Done.' });
      yield providerEvent(request.requestId, 'completed', {});
    } }, emptyKernel({ async execute(r) { executions++; return completedExecutionReply(r, { plugins: [] }); } }),
    { ...base.port, prepare: r => r.modelActivation ? http.prepare(r) : base.port.prepare(r) }, 'drain');
    t.after(async () => { answer.resolve(); await actor.dispose(); });
    await actor.submit(messageCommand(sessionId, 'cmd:batch', 'Use the existing tool and activate the plugin.'));
    const { runId } = await entered.promise;
    let cancellation;
    if (cancel) {
      cancellation = actor.submit({ type: 'run.cancel', schemaVersion: 'achbit.command.v3', sessionId, runId, commandId: 'cmd:cancel' });
      await waitUntil(async () => (await journal.readCommand(sessionId, 'cmd:cancel'))?.reply.status === 'accepted', 'cancellation accepted while the reply is pending');
    }
    answer.resolve(); await cancellation;
    const final = await waitForProjection(actor, p => ['completed', 'cancelled', 'failed', 'indeterminate'].includes(p.run?.status));
    assert.equal(final.run.status, cancel ? 'cancelled' : 'completed', JSON.stringify(final.terminalError));
    const events = await readEvents(journal, sessionId);
    const terminal = events.filter(e => e.type === 'session.plugins.failed');
    assert.deepEqual(terminal.map(e => e.payload.outcome), [expected]);
    const { error } = terminal[0].payload;
    assert.equal(isLocalAgentErrorValue(error), true, 'the diagnostic must be journalable');
    if (expected === 'failed') assert.deepEqual(error, { code: envelope.error, message: envelope.message });
    else assert.equal(error.code, 'plugin_activation_outcome_unknown');
    assert.equal(executions, 1); assert.equal(base.released.length, 1);
    assert.equal(events.filter(e => e.type === 'tool.completed').length, 1);
    assert.equal(events.some(e => e.type === 'session.plugins.activated'), false);
    assert.equal(requests.length, cancel ? 1 : 2);
    if (!cancel) assert.deepEqual(requests[1].messages.filter(m => m.role === 'tool').map(m => [m.providerCallId, m.toolOutcome]),
      [['native:plugin', expected], ['native:peer', 'completed']]);
  });
});

test('real HTTP run preparation accepts omitted, empty and PDF file capabilities for provider and reviewer', async t => {
  const fixture = await httpPreparation(t);
  for (const capability of [undefined, [], ['application/pdf']]) {
    const extra = capability === undefined ? {} : { fileInputMediaTypes: capability };
    fixture.useProvider(extra); fixture.useReviewer(extra);
    const prepared = await fixture.port.prepare(fixture.request);
    assert.deepEqual(prepared.runtimeSnapshot.provider.fileInputMediaTypes, capability ?? []);
    assert.deepEqual(prepared.runtimeSnapshot.approvalReviewer.fileInputMediaTypes, capability ?? []);
    assertRuntimeContract('ProviderRuntimeSnapshot', prepared.runtimeSnapshot.provider);
    assertRuntimeContract('ProviderRuntimeSnapshot', prepared.runtimeSnapshot.approvalReviewer);
  }
  assert.equal(fixture.requests.length, 3);
  assert.equal(fixture.releases.length, 0, 'valid capabilities must not trigger preparation rollback');
});

test('prepared product instructions survive snapshot replay and share the agent/summary prefix independently of tools', async t => {
  const registry = new SessionConfigurationRegistry(undefined, achbitProductComponents);
  for (const ids of [[], ['achbit.rich-replies']]) {
    const parts = registry.productInstructions({ productComponents: ids, tools: { plugins: false } });
    const fixture = await httpPreparation(t, parts);
    const { runtimeSnapshot } = await fixture.port.prepare(fixture.request);
    const runtime = JSON.parse(JSON.stringify(runtimeSnapshot));
    assert.deepEqual(runtime.instructions.filter(item => item.id === 'achbit.rich-replies'), parts);
    const input = { ...fixture.request, workspaceBindings: [], runtime, events: [], providerRequestId: 'request:main', responseConstraint: 'normal' };
    const main = await buildAgentProviderRequest(input);
    const summary = prepareContextCompaction({ ...input, requestEvent: {
      payload: { coveredThroughSequence: 0, providerRequestId: 'request:summary' },
    } });
    const rich = main.request.messages.some(message => message.content.includes('Mermaid'));
    assert.equal(rich, ids.length > 0);
    assert.deepEqual(main.request.tools, []);
    assert.deepEqual(summary.request.tools, main.request.tools);
    assert.deepEqual(summary.request.messages.slice(0, -1), main.request.messages);
    assert.equal(summary.request.responseConstraint, 'answerOnly');
  }
});

test('HTTP file capability errors remain strict and release the acquired run runtime', async t => {
  const fixture = await httpPreparation(t);
  for (const invalid of [
    { fileInputMediaTypes: 'application/pdf' },
    { fileInputMediaTypes: null },
    { fileInputMediaTypes: ['application/pdf', 'application/pdf'] },
    { fileInputMediaTypes: ['text/plain'] },
    { apiSurface: 'responses', fileInputMediaTypes: ['application/pdf'] },
  ]) {
    fixture.useProvider(invalid);
    await assert.rejects(fixture.port.prepare(fixture.request), /provider_runtime_snapshot_invalid/);
  }
  fixture.useProvider({ fileInputMediaTypes: [] });
  fixture.useReviewer({ fileInputMediaTypes: ['text/plain'] });
  await assert.rejects(fixture.port.prepare(fixture.request), /provider_runtime_snapshot_invalid/);
  assert.equal(fixture.releases.length, 6);
  assert.ok(fixture.releases.every(release => release.sessionId === fixture.request.sessionId
    && release.runId === fixture.request.runId && release.kernelCatalogSnapshotRef));
});

test('project instruction sources enter system context and replay unchanged until a new prepared snapshot changes them', async t => {
  const fixture = await httpPreparation(t);
  const initial = (await fixture.port.prepare(fixture.request)).runtimeSnapshot;
  for (const sources of [[], [{ path: '/project/AGENTS.md', text: '  \n' }]]) {
    fixture.useProjectInstructions(sources);
    assert.deepEqual((await fixture.port.prepare(fixture.request)).runtimeSnapshot.instructions, initial.instructions);
  }
  const sources = [{ path: '/project/AGENTS.md', text: 'Keep the project contract.\n' },
    { path: '/project/nested/AGENTS.md', text: 'Use the nested conventions.\n' }];
  fixture.useProjectInstructions(sources);
  const request = { ...fixture.request, workspaceBindingIds: ['workspace:project'] };
  const first = (await fixture.port.prepare(request)).runtimeSnapshot;
  const replay = JSON.parse(JSON.stringify(first));
  const contribution = replay.instructions.filter(item => item.id === 'achbit.project-instructions');
  assert.equal(contribution.length, 1);
  for (const source of sources) {
    assert.ok(contribution[0].text.includes(source.path));
    assert.ok(contribution[0].text.includes(source.text));
  }
  assert.deepEqual(fixture.requests.at(-1).workspaceBindingIds, request.workspaceBindingIds);
  assert.deepEqual(first.environment, initial.environment);
  assert.deepEqual(first.tools, initial.tools);
  const compose = async (runtime, runId = request.runId) => (await buildAgentProviderRequest({ ...request, runId, workspaceBindings: [],
    runtime, events: [], providerRequestId: 'request:project-instructions', responseConstraint: 'normal' })).request;
  const firstRequest = await compose(replay);
  assert.equal(firstRequest.messages.filter(message => message.role === 'system'
    && message.content.includes('Keep the project contract.')).length, 1);
  assert.ok(firstRequest.messages.filter(message => message.role !== 'system')
    .every(message => !message.content.includes('Keep the project contract.')));
  const same = (await fixture.port.prepare({ ...request, runId: 'run:same-project' })).runtimeSnapshot;
  assert.deepEqual((await compose(same, 'run:same-project')).messages, firstRequest.messages, 'new run identities do not alter the system prefix');
  fixture.useProjectInstructions([{ ...sources[0], text: 'The updated project contract.\n' }]);
  const changed = (await fixture.port.prepare({ ...request, runId: 'run:changed-project' })).runtimeSnapshot;
  assert.ok((await compose(changed, 'run:changed-project')).messages.some(message => message.role === 'system'
    && message.content.includes('The updated project contract.')));
  assert.deepEqual((await compose(replay)).messages, firstRequest.messages, 'recorded snapshots do not reread current sources');
  assert.deepEqual(replay.instructions, first.instructions);
});

for (const mode of ['full', 'minimal']) test(`HTTP user system prompt enters only the ${mode} working prefix once`, async t => {
  const fixture = await httpPreparation(t, [], mode === 'minimal');
  const { sessionId, runId } = fixture.request;
  const id = 'achbit.user-system-prompt', marker = 'global-only-marker', text = `  ${marker}\n按原文保留。\n`;
  fixture.useProjectInstructions([{ path: '/project/AGENTS.md', text: 'project-only-marker' }]);
  const prepare = async () => JSON.parse(JSON.stringify((await fixture.port.prepare(fixture.request)).runtimeSnapshot));
  const compose = runtime => buildAgentProviderRequest({ sessionId, runId, runtime, events: [], workspaceBindings: [],
    responseConstraint: 'normal', providerRequestId: 'request:user-prompt' });
  const baseline = await prepare();
  const empty = await compose(baseline);
  fixture.useUserSystemPrompt(text);
  const saved = await prepare();
  assertRuntimeContract('RunRuntimeSnapshot', saved);
  assert.equal(saved.mode, mode);
  assert.deepEqual(saved.instructions.filter(item => item.id === id), [{ id, text }]);
  const { request, receipt } = await compose(saved);
  assertRuntimeContract('ProviderRequest', request);
  const position = receipt.messages.findIndex(item => item.contributionId === `instruction:${id}`);
  assert.ok(position > 0 && position < request.messages.findIndex(message => message.content.includes('project-only-marker')));
  assert.deepEqual(request.messages[position], { role: 'system', content: text });
  assert.deepEqual(request.messages.toSpliced(position, 1), empty.request.messages, 'no other instruction replaced or duplicated');
  assert.deepEqual(request.tools, empty.request.tools);
  assert.deepEqual(saved.permissions, baseline.permissions);
  // Decision packets are built independently; the preference is not a user message or approval.
  const snapshot = { events: [], state: { ...emptySessionState(sessionId), run: { runId, workspaceBindings: [] } } };
  const approval = { runId, callId: 'call:review', preview: { effects: ['process'], logicalTargets: ['.'],
    operation: { toolName: 'bash', arguments: { command: 'pwd' } } } };
  const plan = { runId, planId: 'plan:review', revision: 1, title: 'Review', steps: [], mutationManifest: [], workspaceRequests: [] };
  for (const review of [prepareApprovalReview(snapshot, saved, approval, 'request:execution'), preparePlanReview(snapshot, saved, plan, 'request:plan')]) {
    assert.ok(review.request.messages.every(message => !message.content.includes(marker)));
  }
  for (const value of ['', ' \n']) {
    fixture.useUserSystemPrompt(value);
    assert.deepEqual((await compose(await prepare())).request.messages, empty.request.messages);
  }
  assert.deepEqual((await compose(saved)).request.messages, request.messages, 'replaying a captured snapshot does not consult live settings');
});

test('HTTP response style freezes only selected English lines and never changes tools or stored user instructions', async t => {
  const registry = new SessionConfigurationRegistry(undefined, achbitProductComponents);
  const recipe = registry.promptRecipe({}, false);
  const fixture = await httpPreparation(t, registry.productInstructions(recipe));
  const { sessionId, runId } = fixture.request;
  const id = 'achbit.response-style';
  assert.ok(!registry.productComponents().some(component => component.id === id));
  fixture.useUserSystemPrompt('Keep this user instruction.');
  fixture.useProjectInstructions([{ path: '/project/AGENTS.md', text: 'Keep this project instruction.' }]);
  const prepare = async (extra = {}) => (await fixture.port.prepare({ ...fixture.request, ...extra })).runtimeSnapshot;
  const compose = runtime => buildAgentProviderRequest({ sessionId, runId, runtime, events: [], workspaceBindings: [],
    responseConstraint: 'normal', providerRequestId: 'request:style', instructionProjectors: registry.instructionProjectors(recipe) });
  const baseline = await prepare();
  const empty = await compose(baseline);
  assert.ok(!baseline.instructions.some(item => item.id === id));
  assert.ok(!empty.receipt.messages.some(m => m.contributionId === 'instruction:' + id));
  fixture.useResponseStyle({ structure: 'more', emoji: 'less', tone: 'professional', enthusiasm: 'less', warmth: 'less' });
  const saved = await prepare();
  const text = [
    '<response_style>',
    '- Apply these preferences only to prose for the user. Follow explicit requests first. Preserve quotes, code, commands and errors verbatim.',
    '- Use precise language. Distinguish facts, inferences and recommendations.',
    '- Stay courteous and limit greetings and pleasantries.',
    '- Keep the tone measured. Limit exclamations and effusive praise.',
    '- Use emoji sparingly. Avoid decorative icons in headings and repeated checkmarks in lists or tables.',
    '- Group long answers under short headings. Use lists for parallel items and numbers for steps. Answer simple questions directly.',
    '</response_style>',
  ].join('\n');
  assertRuntimeContract('RunRuntimeSnapshot', JSON.parse(JSON.stringify(saved)));
  assert.deepEqual(saved.instructions.filter(item => item.id === id), [{ id, text }]);
  const { request, receipt } = await compose(saved);
  const position = receipt.messages.findIndex(item => item.contributionId === 'instruction:' + id);
  assert.ok(position > 0 && position < request.messages.findIndex(m => m.content.includes('Keep this user instruction.')));
  assert.deepEqual(request.messages[position], { role: 'system', content: text });
  assert.deepEqual(request.messages.toSpliced(position, 1), empty.request.messages);
  assert.deepEqual(request.tools, empty.request.tools);
  fixture.useResponseStyle({ emoji: 'off' });
  for (const operation of [{ refreshPlugins: true }, { restoreEnvironment: true }]) {
    const refreshed = await prepare({ ...operation, existingPresentation: saved });
    assert.deepEqual(refreshed.instructions, saved.instructions);
    assert.deepEqual((await prepare({ ...operation, existingPresentation: baseline })).instructions, baseline.instructions);
  }
  const next = await prepare({ runId: 'run:next' });
  assert.deepEqual(next.instructions.filter(item => item.id === id), [{ id, text: [
    '<response_style>', text.split('\n')[1], '- Omit added emoji and decorative icons unless requested.', '</response_style>',
  ].join('\n') }]);
  fixture.useResponseStyle(undefined);
  assert.deepEqual((await compose(await prepare())).request, empty.request);
});

test('response style requires the selected presentation owner and an eligible audience on each request', async t => {
  const registry = new SessionConfigurationRegistry(undefined, achbitProductComponents);
  const recipe = { productComponents: ['achbit.conversation-format'] };
  const fixture = await httpPreparation(t, registry.productInstructions(recipe));
  fixture.useResponseStyle({ visuals: 'more', detail: 'less', emphasis: 'less' });
  const { runtimeSnapshot: saved } = await fixture.port.prepare(fixture.request);
  const id = 'achbit.response-style';
  const planner = { collaborationRole: 'planner', projectAssignment: true };
  function check(expected, patch = {}, extra = {}) {
    const { request, receipt } = buildConversationProviderRequest({ ...fixture.request, runtime: { ...saved, ...patch },
      purpose: 'agent', responseConstraint: 'normal', providerRequestId: 'request:style', events: [], workspaceBindings: [],
      instructionProjectors: registry.instructionProjectors(recipe), ...extra });
    assert.equal(receipt.messages.filter(m => m.contributionId === 'instruction:' + id).length, Number(expected));
    assert.equal(request.messages.filter(m => m.content.includes('<response_style>')).length, Number(expected));
    return request;
  }
  check(true);
  for (const outputAudience of ['user', 'acceptance']) check(true, planner, { outputAudience });
  for (const outputAudience of ['progress', 'internal', undefined]) check(false, planner, { outputAudience });
  check(false, { collaborationRole: 'planner' });
  check(false, { ...planner, dutyReadOnly: true }, { outputAudience: 'user' });
  check(false, { ...planner, projectOpinion: true }, { outputAudience: 'acceptance' });
  check(false, { projectAssignment: true });
  check(false, { mode: 'minimal' });
  check(false, {}, { child: true });
  check(false, {}, { toolStage: { tools: [], webSearch: { owner: 'unavailable' }, intermediate: true } });
  const summary = check(false, {}, { purpose: 'contextCompaction', responseConstraint: 'answerOnly',
    summaryInstruction: 'Summarize.', replayConversationFormat: true });
  assert.ok(summary.messages.some(m => m.content.includes('<presentation>')));
  check(false, {}, { instructionProjectors: new Map() });
  check(false, { instructions: saved.instructions.filter(item => item.id !== 'achbit.conversation-format') });
  for (const [config, minimal] of [[{ productComponents: [] }, false], [recipe, true]]) {
    const excluded = await httpPreparation(t, registry.productInstructions(config), minimal);
    excluded.useResponseStyle({ emoji: 'less' });
    const { runtimeSnapshot } = await excluded.port.prepare(excluded.request);
    assert.ok(!runtimeSnapshot.instructions.some(item => item.id === id));
  }
});

test('invalid HTTP response style preferences release the prepared runtime', async t => {
  const fixture = await httpPreparation(t);
  const invalid = [null, [], 'direct', { emoji: 'default' }, { tone: 'less' }, { emoji: false }, { extra: 'direct' }];
  for (const value of invalid) {
    fixture.useResponseStyle(value);
    await assert.rejects(fixture.port.prepare(fixture.request), /run_runtime_response_style_invalid/);
  }
  assert.equal(fixture.releases.length, invalid.length);
});

test('invalid HTTP user system prompt preserves the decoder error and releases the acquired runtime', async t => {
  const fixture = await httpPreparation(t);
  for (const invalid of [null, 42, '界'.repeat(21_846)]) {
    fixture.useUserSystemPrompt(invalid);
    await assert.rejects(fixture.port.prepare(fixture.request), /run_runtime_user_system_prompt_invalid/);
  }
  assert.equal(fixture.releases.length, 3);
});

test('project scope guidance follows context mode, not the shared tool interface; refresh keeps recorded wording', async t => {
  const content = 'Use the nested configuration.';
  for (const minimal of [false, true]) {
    const fixture = await httpPreparation(t, [], minimal);
    fixture.useProjectInstructions([{ path: '/project/nested/AGENTS.md', text: content }]);
    const { runtimeSnapshot: runtime } = await fixture.port.prepare(fixture.request);
    assert.equal(runtime.coreToolInterface, 'shared');
    const project = runtime.instructions.find(item => item.id === 'achbit.project-instructions');
    assert.ok(project.text.includes(content));
    assert.equal(project.text.includes('More specific instructions take precedence'), !minimal);
    const captured = runtime.instructions.map(item => item === project ? { ...item, text: 'Previously captured project wording.' } : item);
    const { runtimeSnapshot: refreshed } = await fixture.port.prepare({ ...fixture.request, refreshPlugins: true,
      existingPresentation: { coreToolInterface: 'shared', codingTools: runtime.codingTools, instructions: captured } });
    assert.deepEqual(refreshed.instructions, captured);
  }
});

test('invalid project instruction wire entries reject and release the prepared runtime', async t => {
  const fixture = await httpPreparation(t);
  const invalid = [null, {}, [{ path: '/project/AGENTS.md' }], [{ path: '', text: 'Instructions' }],
    [{ path: '/project/AGENTS.md', text: 5 }], [{ path: '/project/AGENTS.md', text: 'Instructions', count: 1 }]];
  for (const sources of invalid) {
    fixture.useProjectInstructions(sources);
    await assert.rejects(fixture.port.prepare(fixture.request), /run_runtime_project_instructions_invalid/);
  }
  assert.equal(fixture.releases.length, invalid.length, 'invalid sources use the existing preparation rollback');
});

test('Minimal keeps the original model history across an effort change and still blocks a different account', async t => {
  const sessionId = 'session:minimal-effort';
  const journal = new InMemoryCommandJournal();
  await createSession(journal, sessionId);
  const fixture = await httpPreparation(t, [], true);
  fixture.useTools(four);
  const sends = [];
  const provider = { async *stream(request) {
    sends.push(request);
    yield providerEvent(request.requestId, 'text.delta', { text: 'Completed.' });
    yield providerEvent(request.requestId, 'completed', {});
  } };
  const service = new SessionService(journal, { async create() {
    return { composition: { kernel: emptyKernel(), runPreparation: fixture.port, provider, async dispose() {} } };
  } });
  t.after(() => service.dispose(true));
  const mode = await service.submit({ schemaVersion: 'achbit.command.v3', type: 'session.mode.set', commandId: 'minimal', sessionId, mode: 'minimal' });
  assert.equal(mode.status, 'accepted', JSON.stringify(mode));
  const previousKey = 'model-context:' + 'a'.repeat(64);
  const stableKey = 'model-context-v2:' + 'b'.repeat(64);
  for (const [index, effort] of ['medium', 'high', 'low'].entries()) {
    fixture.useProvider({ continuationKey: index ? stableKey : previousKey, reasoningEffort: effort, reasoningEffortOverride: effort });
    fixture.usePreparedFields(index === 1 ? { legacyContinuationKey: previousKey } : {});
    const command = { ...messageCommand(sessionId, 'command:' + effort, 'Request ' + effort), reasoningEffortOverride: effort };
    const reply = await service.submit(command);
    assert.equal(reply.status, 'accepted', JSON.stringify(reply));
    const state = await waitForProjection({snapshot: () => service.snapshot(sessionId)}, p => ['completed', 'failed', 'indeterminate'].includes(p.run?.status));
    assert.equal(state.run.status, 'completed', JSON.stringify(state.terminalError));
    assert.deepEqual(fixture.requests.at(-1).legacyModelContext, index === 1 ? {reasoningEffort: 'medium'} : undefined);
  }
  assert.deepEqual(sends.map(r => r.messages.filter(m => m.role === 'user').map(m => m.content)), [
    ['Request medium'], ['Request medium', 'Request high'], ['Request medium', 'Request high', 'Request low'],
  ]);
  const starts = (await readEvents(journal, sessionId)).filter(e => e.type === 'run.started');
  assert.deepEqual(starts.map(e => e.payload.runtimeSnapshot.provider.continuationKey), [previousKey, stableKey, stableKey]);
  assert.ok(starts.every(e => !e.payload.contextStart && !('legacyContinuationKey' in e.payload.runtimeSnapshot)));
  fixture.useProvider({ continuationKey: 'model-context-v2:' + 'c'.repeat(64), reasoningEffort: 'low', reasoningEffortOverride: 'low' });
  const switched = await service.submit(messageCommand(sessionId, 'different-account', 'Inspect.'));
  assert.equal(switched.error.code, 'model_handoff_reader_unavailable');
  assert.equal(sends.length, 3);
  assert.equal(fixture.releases.length, 4);
});
