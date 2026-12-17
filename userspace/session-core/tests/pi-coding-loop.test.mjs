import test from 'node:test';
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { posix } from 'node:path';
import { SessionActor, loopSnapshot, projectSession } from '../dist/index.js';
import { SessionConfigurationRegistry } from '../dist/local-agent/sessionConfiguration.js';
import { AgentLoopRegistry } from '../dist/local-agent/loopRegistry.js';
import { corePromptInstructions } from '../dist/local-agent/coreInstructions.js';
import { codingToolInstruction } from '../dist/local-agent/codingTools.js';
import { productDocumentation } from '../dist/local-agent/productInstructions.js';
import { buildAgentProviderRequest } from '../dist/local-agent/contextComposer.js';
import { readConversation } from '../dist/local-agent/conversationRead.js';
import { toolResultContent } from '../dist/local-agent/modelToolResult.js';
import { createProviderToolAliases, decodeProviderToolInput } from '../dist/local-agent/providerToolCodec.js';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import { assertRuntimeContract } from './support/runtimeContract.mjs';
import { fakeRunPreparation, runtimeSnapshot, createSession, workspaceBinding, emptyKernel, completedExecutionReply,
  failedExecutionReply, providerEvent, messageCommand, waitForProjection, waitUntil, readEvents } from './local-agent-fixtures.mjs';

const tools = ['fs.read', 'bash', 'fs.edit', 'fs.write'].map(name => ({
  name, toolBindingRef: `binding:${name}`, origin: 'coreBuiltin', availability: 'callable', description: name,
  possibleEffects: [name === 'fs.read' ? 'workspaceRead' : name === 'bash' ? 'process' : 'workspaceMutation'],
  inputSchema: { type: 'object', additionalProperties: false, required: name === 'bash' ? ['command'] : ['path'], properties: {
    path: { type: 'string' }, command: { type: 'string' }, content: { type: 'string' }, edits: { type: 'array' },
    startLine: { type: 'integer', minimum: 1 }, maxLines: { type: 'integer', minimum: 1, maximum: 5000 }, timeout: { type: 'integer', minimum: 1 },
  } },
}));
const permissions = { 'agent.permissions.workspaceMutation': 'allow', 'agent.permissions.engineeringDecisions': 'delegate',
  'agent.permissions.shell': 'allow', 'agent.permissions.shellAccess': 'full' };
function coding(runtime) {
  runtime.codingTools = true;
  runtime.instructions = corePromptInstructions(false);
  runtime.toolSelection = { kernel: tools.map(tool => tool.name), controls: [], plugins: false };
  runtime.providerToolAliases = createProviderToolAliases(tools.map(tool => tool.name), [], true);
  return runtime;
}
const gate = () => { let resolve; const promise = new Promise(done => { resolve = done; }); return { promise, resolve }; };
async function setup(t, name, provider, kernel = emptyKernel(), codingContext = true,
  { bindings = [workspaceBinding], input = 'Inspect and update the files.' } = {}) {
  const journal = new InMemoryCommandJournal(), sessionId = `session:pi-${name}`;
  await createSession(journal, sessionId, bindings);
  const preparation = fakeRunPreparation({ tools, permissions, contextWindowTokens: 32000 });
  const capabilities = await new SessionConfigurationRegistry().create({ context: { id: 'coding' }, controls: { id: 'none' }, compaction: { id: 'none' } });
  const requests = [];
  const actor = new SessionActor(sessionId, journal, { capabilities,
    runner: new AgentLoopRegistry().create({ id: 'standard', parameters: { toolExecution: 'parallel' } }),
    runPreparation: { ...preparation.port, async prepare(input) {
      const result = await preparation.port.prepare(input);
      coding(result.runtimeSnapshot);
      if (!codingContext) {
        delete result.runtimeSnapshot.codingTools;
        result.runtimeSnapshot.providerToolAliases = createProviderToolAliases(tools.map(tool => tool.name));
      }
      return result;
    } }, kernel, provider: { async *stream(request, signal) {
      assertRuntimeContract('ProviderRequest', request);
      requests.push(request);
      yield* provider(request, requests.length, signal);
    } }, async dispose() {} });
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, `command:${name}`, input));
  return { actor, journal, sessionId, requests, preparation };
}
const terminal = projection => ['completed', 'failed', 'cancelled'].includes(projection.run?.status);
const answer = request => providerEvent(request.requestId, 'assistant.message', { messageId: `answer:${request.requestId}`, content: 'Done.' });

test('a control name absent from this request has no batch authority over a valid file read', async t => {
  const effects = [];
  const { actor, requests } = await setup(t, 'absent-control', async function* (request, turn) {
    if (turn === 1) {
      assert.ok(!request.tools.some(tool => tool.name === 'session'));
      yield providerEvent(request.requestId, 'tool.call', { callId: 'unbound', name: 'session', input: { action: 'wait' } });
      yield providerEvent(request.requestId, 'tool.call', { callId: 'bound', name: 'read', input: { path: 'notes.txt' } });
    } else yield answer(request);
    yield providerEvent(request.requestId, 'completed', {});
  }, emptyKernel({ async execute(request) { effects.push(request.input.path); return completedExecutionReply(request, { content: 'readable' }); } }));
  const projection = await waitForProjection(actor, terminal);
  assert.equal(projection.run.status, 'completed');
  assert.deepEqual(effects, ['notes.txt']);
  const replies = requests[1].messages.filter(message => message.role === 'tool');
  assert.match(replies.find(item => item.providerCallId === 'unbound').content, /not available/u);
  assert.equal(replies.find(item => item.providerCallId === 'bound').content, 'readable');
});

test('coding prompt uses PI section order and actual declarations without product or environment leakage', async () => {
  const runtime = coding(runtimeSnapshot('run:pi-prompt', { tools, permissions, contextWindowTokens: 32000 }));
  runtime.environment.productDocsPath = '/bundle/docs/product';
  runtime.instructions.push(...productDocumentation(runtime.environment, false));
  runtime.environment.primaryWorkspaceDirectory = { workspaceId: workspaceBinding.workspaceId, path: '/project' };
  runtime.instructions.push({ id: 'achbit.reply-format', text: '<response>Full product format</response>' },
    { id: 'achbit.session-environment', text: '<environment>Full environment</environment>' },
    { id: 'achbit.project-instructions', text: 'Project-specific instructions and guidelines:\n\n<project_instructions path="/project/AGENTS.md">\nKeep the user files.\n</project_instructions>' });
  const { request, receipt } = await buildAgentProviderRequest({ runtime, sessionId: 'session:prompt', runId: 'run:pi-prompt', events: [],
    workspaceBindings: [workspaceBinding], directoryBindings: [workspaceBinding], providerRequestId: 'request:prompt', responseConstraint: 'normal' });
  assert.equal('codingContext' in request, false, 'context strategy must not select Provider wire policy');
  assert.deepEqual(request.tools.map(tool => tool.name), ['read', 'bash', 'edit', 'write']);
  const sections = request.messages.filter(message => message.role === 'system');
  const text = sections.map(message => message.content).join('\n');
  assert.match(sections[0].content, /^You are a coding assistant running inside Achbit/u);
  assert.deepEqual([...text.matchAll(/^<(tools|rules|docs|project_context|skills|cwd)>/gmu)].map(match => match[1]),
    ['tools', 'rules', 'docs', 'project_context', 'cwd']);
  assert.equal(sections.at(-1).content, '<cwd>\n/project\n</cwd>');
  assert.match(text, /- read: Read file or directory contents/u);
  assert.match(text, /- bash: .*reading multiple files/u);
  assert.doesNotMatch(text, /instead of (?:cat|sed)|prefer (?:the )?(?:read|shell) tool/iu);
  assert.doesNotMatch(sections.map(message => message.content).join('\n'), /PI_\*|inside pi|Full product|Full environment|outputs table|plan_publish/u);
  assert.match(request.tools[0].description, /50 KiB.*offset\/limit/u);
  assert.equal(request.tools[0].inputSchema.properties.limit.maximum, 5000, 'declared Kernel limits are not widened');
  assert.ok(receipt.messages.every(message => message.contributionId));
});

for (const mode of ['minimal', 'full']) test(`attachments supplement the default working directory (${mode})`, async () => {
  const runId = 'run:addresses', sessionId = 'session:addresses';
  const runtime = runtimeSnapshot(runId, { tools, permissions });
  runtime.coreToolInterface = 'shared';
  if (mode === 'minimal') runtime.codingTools = true;
  const scratch = { workspaceId: 'scratch', displayName: 'Host-managed directory' };
  const repo = { workspaceId: 'reference', displayName: 'Reference repo' };
  runtime.environment.sessionWorkdirId = scratch.workspaceId;
  runtime.environment.primaryWorkspaceDirectory = { workspaceId: workspaceBinding.workspaceId, path: '/default/project' };
  const file = { workspaceId: 'file-only', displayName: 'notes.txt' };
  const bindings = [workspaceBinding, scratch, repo];
  const references = [{ ...repo, referenceId: 'ref:dir', kind: 'directory', logicalPath: '.' },
    { ...file, referenceId: 'ref:file', kind: 'file', logicalPath: 'notes.txt', mediaType: 'text/plain', byteLength: 5 }];
  const events = [{ type: 'run.started', sequence: 1, runId, sessionId,
    payload: { inputMessageId: 'initial', runtimeSnapshot: runtime, workspaceBindings: bindings.slice(0, 2) } },
    { type: 'message.committed', sequence: 2, runId, sessionId,
      payload: { messageId: 'addition', role: 'user', content: 'Use these for comparison.', filesystemReferences: references } }];
  const { request } = await buildAgentProviderRequest({ sessionId, runId, runtime, events, workspaceBindings: [...bindings, file],
    directoryBindings: bindings, providerRequestId: 'req:addresses', responseConstraint: 'normal' });
  const text = request.messages.map(m => m.content).join('\n');
  assert.ok(text.includes('<cwd>\n/default/project\n</cwd>'));
  assert.doesNotMatch(text, /Host-managed directory|attached project|every project call/iu);
  assert.match(text, /"handle":"workspace2".*Writable session.*preview drafts.*session.*deleted/iu);
  assert.doesNotMatch(text, /"handle":"primary","displayName":"(?:Session|Writable session)/u);
  const supplied = request.messages.find(m => m.role === 'user').content;
  assert.match(supplied, /do not change the (?:default )?working directory/iu);
  assert.match(supplied, /"workspace":"workspace3","path":"\."/u);
  assert.match(supplied, /"workspace":"workspace4","path":"notes\.txt"/u);
  assert.match(request.tools.find(t => t.inputSchema.properties?.workspace).inputSchema.properties.workspace.description,
    /default working directory.*primary|primary.*default working directory/iu);
});

test('two same-name pastes keep their addresses on addition, replay and compaction of the original input', async () => {
  const runId = 'run:pastes', sessionId = 'session:pastes', runtime = runtimeSnapshot(runId, { tools, permissions });
  runtime.coreToolInterface = 'shared'; runtime.toolSelection = { controls: [], plugins: false };
  runtime.providerToolAliases = createProviderToolAliases(tools.map(t => t.name), [], 'shared');
  const path = 'user-input.txt';
  const refs = ['A','B'].map(key => ({ referenceId: `ref:${key}`, workspaceId: `paste:${key}`, logicalPath: path,
    displayName: path, kind: 'file', mediaType: 'text/plain', byteLength: 10, source: 'pastedText' }));
  const bindings = refs.map(ref => ({ workspaceId: ref.workspaceId, displayName: path }));
  const message = (sequence, id, ref) => ({ type: 'message.committed', sessionId, runId, sequence,
    payload: { role: 'user', messageId: id, content: '', filesystemReferences: [ref] } });
  const initial = [message(1, 'initial', refs[0]), { type: 'run.started', sessionId, runId, sequence: 2,
    payload: { inputMessageId: 'initial', workspaceBindings: [workspaceBinding, bindings[0]], runtimeSnapshot: runtime } }];
  const request = async (events, files) => buildAgentProviderRequest({ events, sessionId, runId, runtime,
    workspaceBindings: [workspaceBinding, ...files], directoryBindings: [workspaceBinding], providerRequestId: 'req:' + events.length, responseConstraint: 'normal' });
  const address = (view, label) => {
    const source = view.request.messages.find(m => m.role === 'user' && m.content.includes(`"referenceId":"ref:${label}"`));
    assert.ok(source); assert.doesNotMatch(source.content, /paste:[AB]/);
    const [{ workspace, path: name }] = JSON.parse(source.content.split('User-attached resources.\n').at(-1));
    assert.equal(name, path); assert.deepEqual(decodeProviderToolInput(view.toolCodec, 'fs.read', { path: name, workspace }), { path, workspaceId: `paste:${label}` });
    return workspace;
  };
  const first = await request(initial, bindings.slice(0, 1)); assert.equal(address(first, 'A'), 'workspace2');
  const events = [...initial, { type: 'context.composed', sessionId, runId, sequence: 3, payload: first.receipt }, message(4, 'addition', refs[1])];
  const second = await request(events, bindings); assert.equal(address(second, 'B'), 'workspace3');
  assert.equal(address(second, 'A'), 'workspace2');
  const compact = await request([...events, { type: 'context.composed', sessionId, runId, sequence: 5, payload: second.receipt },
    { type: 'context.compacted', sessionId, runId, sequence: 6, payload: { compactionId: 'compact', coveredThroughSequence: 4, summary: 'Older material summarized.' } }], bindings);
  assert.equal(address(compact, 'A'), 'workspace2');
});

for (const mode of ['coding', 'full']) test(`file path guidance and original NotFound reach the model in ${mode} context`, async t => {
  const path = 'assets/missing.tres', error = { code: 'fs_read_metadata_failed', message: 'Cannot inspect assets/missing.tres' };
  const output = { stage: 'metadata', details: { path, ioKind: 'NotFound', osCode: 2 } };
  const preset = 'assets/preset.tres', content = 'script = "res://scripts/live.cs"';
  const reads = [];
  const { actor, requests } = await setup(t, `missing-path-${mode}`, async function* (request, turn) {
    if (turn === 1) {
      const reader = request.tools.find(tool => tool.inputSchema.properties?.offset || tool.inputSchema.properties?.startLine);
      yield providerEvent(request.requestId, 'tool.call', { callId: 'read-missing', name: reader.name, input: { path } });
      yield providerEvent(request.requestId, 'tool.call', { callId: 'read-preset', name: reader.name, input: { path: preset } });
    } else yield answer(request);
    yield providerEvent(request.requestId, 'completed', {});
  }, emptyKernel({ async execute(request) {
    reads.push(request.input.path);
    return request.input.path === preset ? completedExecutionReply(request, { content, path: preset })
      : failedExecutionReply(request, output, error);
  } }), mode === 'coding');
  const projection = await waitForProjection(actor, terminal);
  assert.equal(projection.run.status, 'completed', JSON.stringify(projection.terminalError));
  assert.deepEqual(reads.sort(), [path, preset].sort());
  const replies = requests[1].messages.filter(message => message.role === 'tool');
  assert.deepEqual(replies.map(message => message.providerCallId), ['read-missing', 'read-preset']);
  assert.equal(replies[1].content, content);
  const miss = JSON.parse(replies[0].content);
  const { workspace, recovery, ...facts } = miss.result;
  assert.deepEqual({ error: miss.error, result: facts }, { error, result: output });
  assert.equal(workspace, 'primary'); assert.match(recovery, /source reference or listing/);
  const instructions = requests[0].messages.filter(message => message.role === 'system').map(message => message.content).join('\n');
  const directRead = instructions.indexOf('Read paths observed');
  assert.ok(directRead >= 0 && instructions.indexOf('For unknown paths') > directRead);
  assert.doesNotMatch(instructions, /res:\/\//u, 'the generic system prefix does not preload an engine-specific example');
  assert.match(replies[1].content, /res:\/\/scripts\/live\.cs/u, 'a project-root URI supplied by the file remains in the actual tool result');
  for (const guidance of [/project-root references.*from the project root; file-relative paths from the referring file/iu, /symbol.*search/iu, /same.name/iu, /NotFound.*verified path/iu]) assert.match(instructions, guidance);
});

test('lookup routes use actual callable readers; a shell-only task still gets the same evidence rule', () => {
  const candidates = [...tools, { ...tools.find(tool => tool.name === 'bash'), name: 'powershell', toolBindingRef: 'binding:powershell' }];
  const aliases = new Map([['fs.read', 'inspect_items'], ['bash', 'run_commands'], ['powershell', 'query_ps'], ['fs.edit', 'edit_file']]);
  const prompt = keys => codingToolInstruction(candidates.filter(tool => keys.includes(tool.name)), aliases)?.text ?? '';
  for (const available of [['fs.read'], ['bash'], ['powershell'], ['fs.read', 'bash'], ['fs.read', 'powershell']]) {
    const text = prompt(available);
    assert.match(text, /directly/u);
    assert.match(text, /next batch.*same workspace/u);
    assert.match(text, /repository name/u);
    const rules = text.slice(text.indexOf('<rules>'));
    for (const name of ['fs.read', 'bash', 'powershell']) {
      const alias = aliases.get(name);
      assert.equal(text.includes(alias), available.includes(name));
      assert.equal(rules.split(alias).length - 1, Number(available.includes(name)), `${alias} must occur once per callable route, not just in <tools>`);
    }
    assert.equal((text.match(/next batch/gu) ?? []).length, 1);
  }
  assert.doesNotMatch(prompt(['fs.edit']), /next batch|inspect_items|run_commands|query_ps/u);
});

for (const mode of ['coding', 'full']) test(`an exact reference, a directory listing and its dependent read preserve workspace provenance (${mode})`, async t => {
  const root = { workspaceId: 'workspace:source', displayName: 'Example Repository' };
  const index = 'manual/index.txt', directory = 'manual/parts', leaf = `${randomUUID()}.md`;
  const trace = [], reader = mode === 'coding' ? 'read' : 'fs_read';
  const { actor } = await setup(t, `lookup-${mode}`, async function* (request, turn) {
    const calls = request.messages.flatMap(message => message.toolCalls ?? []);
    // Successful aggregate call history retains the Provider's original JSON arguments.
    const ref = calls.length ? JSON.parse(calls.at(-1).input) : undefined;
    const result = id => request.messages.find(message => message.role === 'tool' && message.providerCallId === id)?.content;
    let input;
    if (turn === 1) {
      // This supplied address can be read without a speculative search or a repository-name prefix.
      input = { workspace: 'workspace2', path: index };
    } else if (turn === 2) {
      input = { workspace: ref.workspace, path: posix.join(posix.dirname(ref.path), result('lookup:1')) };
    } else if (turn === 3) {
      const listing = result('lookup:2');
      const entry = mode === 'coding' ? listing.trim() : JSON.parse(listing).entries[0].name;
      input = { workspace: ref.workspace, path: posix.join(ref.path, entry) };
    } else {
      assert.equal(result('lookup:3'), 'matched source');
      yield answer(request);
    }
    if (input) yield providerEvent(request.requestId, 'tool.call', { callId: `lookup:${turn}`, name: reader, input });
    yield providerEvent(request.requestId, 'completed', {});
  }, emptyKernel({ async execute(request) {
    const { workspaceId, path } = request.input;
    trace.push([workspaceId, path]);
    assert.equal(workspaceId, root.workspaceId);
    const output = path === index ? { content: 'parts' } : path === directory ? { entries: [{ name: leaf, kind: 'file' }] }
      : path === `${directory}/${leaf}` ? { content: 'matched source' } : assert.fail(`unobserved path: ${path}`);
    return completedExecutionReply(request, output);
  } }), mode === 'coding', { bindings: [workspaceBinding, root], input: `In workspace2 read ${index}, then the entry in the directory it references.` });
  const projection = await waitForProjection(actor, terminal);
  assert.equal(projection.run.status, 'completed', JSON.stringify(projection.terminalError));
  assert.deepEqual(trace, [index, directory, `${directory}/${leaf}`].map(path => [root.workspaceId, path]));
});

test('file NotFound projects only the original addressable relative lookup, in both coding and full results', () => {
  const handles = new Map([['id:first', 'primary'], ['id:source', 'workspace2']]);
  const name = 'same-name/record.md';
  const render = ({ path = name, id = 'id:source', target = path, stage = 'metadata', ioKind = 'NotFound', code = 'fs_read_metadata_failed' }, coding) => {
    const error = { code, message: `Cannot inspect ${path}` }, output = { stage, details: { path, ioKind, osCode: ioKind === 'NotFound' ? 2 : 13 } };
    const record = { toolName: 'fs.read', input: { workspaceId: id, path }, outcome: 'failed', error, output,
      preparedEffect: { origin: 'coreBuiltin', operation: 'fs.read', workspaceId: id, logicalTargets: [target] } };
    const before = structuredClone(record);
    const body = JSON.parse(toolResultContent(record, undefined, handles, coding));
    assert.deepEqual(record, before, 'a presentation is not an edit to the Kernel record');
    assert.deepEqual(body.error, error);
    assert.deepEqual(body.result.details, output.details);
    assert.equal(body.result.stage, stage);
    return { body, output };
  };
  for (const coding of [true, false]) {
    const { body } = render({}, coding);
    assert.equal(body.result.workspace, 'workspace2');
    assert.match(body.result.recovery, /source reference or listing/);
    assert.doesNotMatch(JSON.stringify(body), /id:source|primary/, 'no internal ID or guessed alternate workspace');
    for (const example of [{ path: '/outside/item' }, { path: 'C:/outside/item' }, { id: 'id:not-exposed' },
      { target: 'different/path' }, { ioKind: 'PermissionDenied' }, { code: 'tool_effect_denied' }, { stage: 'read' }]) {
      const { body, output } = render(example, coding);
      assert.deepEqual(body.result, output, 'do not offer root correction for inaccessible, absolute or unsupported evidence');
    }
  }
});

test('PI batch overlaps more than four reads and mutations, and a failed same-file predecessor does not skip its successor', async t => {
  const hold = gate(), reads = [], writes = [];
  t.after(() => hold.resolve());
  const { actor, journal, sessionId, requests } = await setup(t, 'parallel', async function* (request, turn) {
    if (turn === 1) {
      for (let i = 0; i < 5; i++) yield providerEvent(request.requestId, 'tool.call', { callId: `read:${i}`, name: 'read', input: { path: `file-${i}` } });
      for (const content of ['first', 'second']) yield providerEvent(request.requestId, 'tool.call', { callId: `write:${content}`, name: 'write', input: { path: 'same', content } });
    } else yield answer(request);
    yield providerEvent(request.requestId, 'completed', {});
  }, emptyKernel({ async execute(request) {
    if (request.toolName === 'fs.read') { reads.push(request.input.path); await hold.promise; }
    else {
      writes.push(request.input.content);
      if (request.input.content === 'first') return failedExecutionReply(request, {}, { code: 'fixture_write_failed', message: 'Original write failure' });
      assert.deepEqual(writes, ['first', 'second']);
    }
    return completedExecutionReply(request, { content: request.input.path, saved: true });
  } }));
  await waitUntil(() => reads.length === 5 && writes.length === 2, 'all reads and both same-file mutations before reads finish');
  assert.equal(requests.length, 1);
  hold.resolve();
  const projection = await waitForProjection(actor, terminal);
  assert.equal(projection.run.status, 'completed');
  const results = requests[1].messages.filter(message => message.role === 'tool');
  assert.deepEqual(results.map(message => message.providerCallId), ['read:0', 'read:1', 'read:2', 'read:3', 'read:4', 'write:first', 'write:second']);
  assert.match(results[5].content, /Original write failure/);
  const events = await readEvents(journal, sessionId);
  assert.equal(events.filter(event => event.type === 'tool.not-executed').length, 0);
  assert.deepEqual(projectSession(loopSnapshot(sessionId, events).state), projection);
});

test('truncated raw calls are rejected without effects, preserve a failed attempt, and continue with complete calls', async t => {
  let effects = 0;
  const raw = '{"path":"out","content":"unfinished';
  const { actor, journal, sessionId, requests, preparation } = await setup(t, 'truncated', async function* (request, turn) {
    if (turn === 1) {
      yield providerEvent(request.requestId, 'tool.call.delta', { callIndex: 0, callId: 'partial:write', name: 'write', argumentsDelta: raw });
      yield providerEvent(request.requestId, 'tool.call', { callId: 'complete:read', name: 'read', input: { path: 'input' } });
      yield providerEvent(request.requestId, 'failed', { code: 'provider_output_truncated', message: 'max_output_tokens' });
      return;
    }
    if (turn === 2) {
      assert.equal(effects, 0);
      const previous = request.messages.find(message => message.toolCalls?.some(call => call.providerCallId === 'partial:write'));
      assert.equal(previous.toolCalls[0].input, raw, 'never salvage or normalize partial input');
      const rejected = request.messages.filter(message => message.role === 'tool');
      assert.deepEqual(rejected.map(message => message.providerCallId), ['partial:write', 'complete:read']);
      assert.ok(rejected.every(message => /not executed.*output token limit/u.test(message.content)));
      yield providerEvent(request.requestId, 'tool.call', { callId: 'retry:write', name: 'write', input: { path: 'out', content: 'complete' } });
    } else yield answer(request);
    yield providerEvent(request.requestId, 'completed', {});
  }, emptyKernel({ async execute(request) { effects++; assert.equal(request.input.content, 'complete'); return completedExecutionReply(request, { saved: true }); } }));
  const projection = await waitForProjection(actor, terminal);
  assert.equal(projection.run.status, 'completed', JSON.stringify(projection.terminalError));
  assert.equal(effects, 1); assert.equal(requests.length, 3);
  const events = await readEvents(journal, sessionId);
  const failure = events.find(event => event.type === 'provider.turn.settled' && event.payload.outcome === 'failed');
  assert.equal(failure.payload.error.code, 'provider_output_truncated');
  assert.equal(failure.payload.toolCallInputs.length, 2);
  assert.ok(failure.payload.toolCallInputs.every(call => call.error));
  assertRuntimeContract('ProviderTurnSettledPayload', failure.payload);
  const rejectedGroup = projection.timeline.find(item => item.kind === 'toolGroup'
    && item.providerRequestId === failure.payload.providerRequestId);
  assert.deepEqual(rejectedGroup?.activityIds, failure.payload.toolCallInputs.map(call => `tool:${call.callId}`),
    'failed truncated turns retain their rejected calls in the shared timeline');
  for (const view of ['summary', 'tools']) {
    const history = await readConversation(journal, { sessionId, view });
    const rejected = history.items.find(item => item.providerRequestId === failure.payload.providerRequestId);
    assert.ok(rejected, `${view} retains failed truncated-call evidence`);
    assert.equal(rejected.providerOutcome, 'failed');
    assert.equal(rejected.rejectedCallCount, 2);
    assert.equal(rejected.rejectedCalls.truncated, false);
    assert.deepEqual(JSON.parse(rejected.rejectedCalls.content), failure.payload.toolCallInputs.map(call => ({
      ...call, outcome: 'rejected', executed: false,
    })), 'history retains raw arguments and original rejection errors without inventing execution records');
  }
  assert.equal(events.filter(event => event.type === 'tool.requested').length, 1);
  assert.equal(projection.providerAttempts.filter(attempt => attempt.phase === 'failed').length, 1);
  assert.equal(projection.activities.filter(activity => activity.status === 'rejected').length, 2);
  assert.equal(preparation.released.length, 1);
  assert.deepEqual(projectSession(loopSnapshot(sessionId, events).state), projection);
});

for (const mode of ['text-only', 'full-context', 'other-failure']) test(`${mode} failure does not acquire truncated-call continuation`, async t => {
  const { actor, requests } = await setup(t, mode, async function* (request) {
    if (mode !== 'text-only') yield providerEvent(request.requestId, 'tool.call.delta', { callIndex: 0, callId: 'incomplete', name: 'write', argumentsDelta: '{' });
    yield providerEvent(request.requestId, 'failed', { code: mode === 'other-failure' ? 'provider_response_failed' : 'provider_output_truncated', message: 'Original upstream error' });
  }, emptyKernel(), mode !== 'full-context');
  const projection = await waitForProjection(actor, terminal);
  assert.equal(projection.run.status, 'failed');
  assert.equal(projection.terminalError.message, 'Original upstream error');
  assert.equal(requests.length, 1);
});

test('PI parallel cancellation drains all admitted calls and does not execute a queued same-file successor', async t => {
  const running = new Map(), cancelled = [], all = gate();
  t.after(() => all.resolve());
  const { actor, journal, sessionId } = await setup(t, 'cancel', async function* (request) {
    for (let i = 0; i < 5; i++) yield providerEvent(request.requestId, 'tool.call', { callId: `c:${i}`, name: 'write', input: { path: `p${i}`, content: 'first' } });
    yield providerEvent(request.requestId, 'tool.call', { callId: 'successor', name: 'write', input: { path: 'p0', content: 'later' } });
    yield providerEvent(request.requestId, 'completed', {});
  }, emptyKernel({ async execute(request) { const hold = gate(); running.set(request.callId, { request, hold }); return hold.promise; },
    async cancel(callId, attemptId) {
      cancelled.push(callId); if (cancelled.length === 5) all.resolve(); await all.promise;
      const { request, hold } = running.get(callId), reply = completedExecutionReply(request, {});
      reply.status = reply.record.outcome = 'cancelled'; delete reply.record.output; hold.resolve(reply);
      return { schemaVersion: 'achbit.kernel-reply', type: 'tool.cancelled', requestId: 'cancel', callId, attemptId, status: 'cancelled', record: reply.record };
    } }));
  await waitUntil(() => running.size === 5, 'five owned calls');
  const { run } = await actor.snapshot();
  await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'run.cancel', commandId: 'cancel:pi', sessionId, runId: run.runId });
  assert.equal((await waitForProjection(actor, terminal)).run.status, 'cancelled');
  assert.equal(running.size, 5); assert.equal(new Set(cancelled).size, 5);
  const events = await readEvents(journal, sessionId);
  assert.equal(events.filter(event => event.type === 'tool.not-executed' && event.payload.reason === 'cancelled').length, 1);
});
