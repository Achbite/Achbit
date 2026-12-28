import assert from 'node:assert/strict';
import test from 'node:test';
import { continuingPluginSelection } from '../dist/local-agent/pluginActivation.js';
import { takeQueuedInputs } from '../dist/local-agent/actor/queuedInputs.js';
import { createProviderToolAliases } from '../dist/local-agent/providerToolCodec.js';
import { sessionControlToolDefinitions } from '../dist/index.js';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import {
  actorWith, createSession, emptyKernel, fakeRunPreparation, messageCommand,
  providerEvent, readEvents, waitForProjection, workspaceBinding,
} from './local-agent-fixtures.mjs';


test('ordinary reader links respect scope, local execution policy and official origins', async () => {
  const { linkedReaderUris } = await import('../dist/local-agent/pluginActivation.js');
  const text = '阅读 https://github.com/team/r/pull/12，见 [论文](https://arxiv.org/pdf/hep-th/9711200v3.pdf)。 https://github.com/team/r';
  assert.deepEqual(linkedReaderUris(text, {}), ['plugin://github@first-party', 'plugin://arxiv@first-party']);
  assert.deepEqual(linkedReaderUris('https://github.com.example.org/team/r https://github.com@other.org/team/r https://arxiv.org/nosuch/1706.03762', {}), []);
  for (const recipe of [{ tools: { plugins: false } }, { permissionPolicy: { id: 'workspace-only' } },
    { workspaceSandbox: { requireIsolatedProcesses: true } }]) assert.deepEqual(linkedReaderUris(text, recipe), []);
});

test('activated plugins survive completed Loops and journal reload, merge explicit selection, and withdraw when disabled', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:plugin-continuity';
  await createSession(journal, sessionId, [workspaceBinding]);
  const browser = 'plugin://browser@local', notes = 'plugin://notes@local';
  const enabled = new Set([browser, notes]);
  const discovery = { toolBindingRef: 'binding:discovery', name: 'plugin.search', description: 'Discover plugins.',
    origin: 'coreBuiltin', availability: 'callable', possibleEffects: ['localRead'], inputSchema: { type: 'object', properties: {} } };
  const preparation = fakeRunPreparation({ tools: [discovery], contextWindowTokens: 100000 });
  const port = { ...preparation.port, async prepare(request) {
    const prepared = await preparation.port.prepare({ ...request,
      inheritedPluginSelections: request.inheritedPluginSelections?.filter(selection => enabled.has(selection.uri)),
    });
    const runtime = prepared.runtimeSnapshot;
    runtime.kernelCatalogSnapshotRef = `catalog:${request.runId}:${runtime.selectedPlugins.plugins.length}`;
    for (const plugin of runtime.selectedPlugins.plugins) {
      const name = plugin.uri === browser ? 'browser.observe' : 'notes.read';
      runtime.tools.push({ ...discovery, toolBindingRef: `${runtime.kernelCatalogSnapshotRef}:${name}`,
        name, description: name, origin: 'extension', pluginUri: plugin.uri });
    }
    runtime.providerToolAliases = createProviderToolAliases([...runtime.tools.map(tool => tool.name),
      ...sessionControlToolDefinitions().map(tool => tool.name)], request.previousProviderToolAliases);
    return prepared;
  } };
  const requests = [];
  const provider = { async *stream(request) {
    const step = requests.length;
    assert.ok(step < 5);
    if (step > 0) {
      assert.deepEqual(request.messages.slice(0, requests.at(-1).messages.length), requests.at(-1).messages);
      assert.equal(request.tools.some(tool => tool.name === 'browser_observe'), step < 4);
      assert.equal(request.tools.some(tool => tool.name === 'notes_read'), step >= 3);
    }
    if (step === 2) assert.deepEqual(request.tools, requests[1].tools, 'the next Loop keeps the complete tool declarations');
    requests.push(structuredClone(request));
    if (step === 0) yield providerEvent(request.requestId, 'tool.call', {
      callId: 'native:activate', name: 'plugin_activate', input: { pluginUris: [browser] },
    });
    else yield providerEvent(request.requestId, 'text.delta', { text: 'Done.' });
    yield providerEvent(request.requestId, 'completed', {});
  } };
  let actor = actorWith(journal, sessionId, provider, emptyKernel(), port, 'continuity-first');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:first', 'Activate the browser capability.'));
  await waitForProjection(actor, state => state.run?.status === 'completed');
  assert.equal(preparation.released.length, 1);
  await actor.dispose();
  actor = actorWith(journal, sessionId, provider, emptyKernel(), port, 'continuity-reloaded');

  await actor.submit(messageCommand(sessionId, 'command:second', 'Continue the same conversation.'));
  await waitForProjection(actor, state => state.run?.status === 'completed' && requests.length === 3);
  await actor.submit({ ...messageCommand(sessionId, 'command:third', 'Also use notes.'),
    pluginSelections: [{ selectionId: 'selection:notes', uri: notes, label: 'Notes' }] });
  await waitForProjection(actor, state => state.run?.status === 'completed' && requests.length === 4);
  enabled.delete(browser);
  await actor.submit(messageCommand(sessionId, 'command:fourth', 'Continue after disabling the browser.'));
  await waitForProjection(actor, state => state.run?.status === 'completed' && requests.length === 5);

  const events = await readEvents(journal, sessionId);
  const starts = events.filter(event => event.type === 'run.started');
  assert.equal(starts.length, 4);
  const selected = starts.map(event => event.payload.runtimeSnapshot.selectedPlugins.plugins.map(plugin => plugin.uri).sort());
  assert.deepEqual(selected, [[], [browser], [browser, notes], [notes]]);
  const secondInput = events.find(event => event.type === 'input.accepted' && event.payload.commandId === 'command:second');
  assert.equal(secondInput.payload.pluginSelections, undefined, 'inherited activation must not be rewritten as an explicit user selection');
  assert.equal(preparation.released.length, 4, 'every Loop still releases its own runtime');
  assert.equal(new Set(preparation.released.map(release => release.runId)).size, 4);
  assert.notEqual(starts[1].payload.runtimeSnapshot.tools.find(tool => tool.name === 'browser.observe').toolBindingRef,
    starts[2].payload.runtimeSnapshot.tools.find(tool => tool.name === 'browser.observe').toolBindingRef);
});

for (const withdrawn of [
  { selectionId: 'selection:pdf', uri: 'plugin://pdf@first-party', label: 'PDF Reader' },
  { selectionId: 'selection:documents', uri: 'plugin://documents@builtin', label: 'Documents' },
]) test(withdrawn.label + ': queued mentions allow a withdrawn first-party plugin but preserve explicit choices and historical MCP identity', async () => {
  const sessionId = 'session:queue', runId = 'run:queue';
  const scout = { selectionId: 'selection:old', uri: 'plugin://scout@mcp', label: 'Scout' };
  const current = { ...scout, selectionId: 'selection:current', label: 'scout' };
  const notes = { selectionId: 'selection:notes', uri: 'plugin://notes@local', label: 'Notes' };
  const preparation = fakeRunPreparation().port;
  const { runtimeSnapshot } = await preparation.prepare({ runId, pluginSelections: [withdrawn, scout] });
  runtimeSnapshot.selectedPlugins.plugins[1].capabilityRefs = ['mcp-server:Scout'];
  const events = [
    { type: 'input.accepted', payload: { messageId: 'message:first', pluginSelections: [withdrawn, scout] } },
    { type: 'run.started', runId, payload: { inputMessageId: 'message:first' } },
  ];
  const applied = [], requests = [];
  async function accept(pluginSelections) {
    const queuedInputs = [{ runId, commandId: 'command:next', messageId: 'message:next',
      text: 'Use these tools.', pluginSelections, filesystemReferences: [] }];
    const state = { mode: 'full', run: { runId, status: 'running', workspaceBindings: [workspaceBinding] },
      runRuntimeSnapshots: { [runId]: runtimeSnapshot }, runToolViews: {}, queuedInputs,
      workspaceBindings: [workspaceBinding], creationWorkspaceBindings: [workspaceBinding] };
    return takeQueuedInputs({
      sessionId, withWrite: action => action(), loadSnapshot: async () => ({ events, state }),
      appendEvents: async batch => applied.push(...batch),
      async prepareRun(request) {
        requests.push(request);
        if (request.pluginSelections.some(item => item.uri === withdrawn.uri)) throw new Error('plugin_selection_disabled');
        const prepared = await preparation.prepare({ ...request,
          inheritedPluginSelections: request.inheritedPluginSelections.filter(item => item.uri !== withdrawn.uri) });
        prepared.runtimeSnapshot.kernelCatalogSnapshotRef = 'catalog:updated';
        return prepared;
      },
    }, runId, new AbortController().signal);
  }
  await accept([notes, current]);
  assert.equal(requests[0].refreshPlugins, false);
  assert.deepEqual(requests[0].pluginSelections, [notes, current]);
  assert.deepEqual(requests[0].inheritedPluginSelections, [withdrawn, { ...scout, previousMcpRegistration: 'Scout' }]);
  assert.deepEqual(applied.map(e => e.type), ['run.tools.prepared', 'input.accepted', 'message.committed']);
  assert.deepEqual(applied[2].payload.pluginSelections, [notes, current]);
  assert.equal(applied[0].payload.toolView.selectedPlugins.plugins.some(p => p.uri === withdrawn.uri), false);
  const selectedAgain = { ...withdrawn, selectionId: 'selection:again' };
  await assert.rejects(accept([selectedAgain]), /plugin_selection_disabled/);
  assert.deepEqual(requests[1].pluginSelections, [selectedAgain]);
  assert.deepEqual(requests[1].inheritedPluginSelections, [{ ...scout, previousMcpRegistration: 'Scout' }]);
  assert.equal(applied.length, 3, 'a failed explicit selection must not consume the input');
});

test('historical MCP selection requires exactly one original registration capability', () => {
  const uri = 'plugin://scout@mcp';
  const selection = { selectionId: 'sel:old', uri, label: 'Scout' };
  const restore = capabilityRefs => continuingPluginSelection({ uri, capabilityRefs }, selection);
  assert.deepEqual(restore(['mcp-server:Scout']), [{ ...selection, previousMcpRegistration: 'Scout' }]);
  assert.deepEqual(restore([]), []);
  assert.deepEqual(restore(['mcp-server:']), []);
  assert.deepEqual(restore(['mcp-server:Scout', 'mcp-server:scout']), []);
});
