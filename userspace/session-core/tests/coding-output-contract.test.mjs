import assert from 'node:assert/strict';
import test from 'node:test';
import { setupBarriers } from '../dist/local-agent/pluginSetup.js';
import { codingToolView } from '../dist/local-agent/codingTools.js';
import { processResult, toolResultContent } from '../dist/local-agent/modelToolResult.js';
import { createProviderToolAliases, createProviderToolCodec, decodeProviderToolInput, encodeProviderMessage } from '../dist/local-agent/providerToolCodec.js';

const startByte = { type: 'integer', minimum: 0, maximum: Number.MAX_SAFE_INTEGER };
const read = { name: 'fs.read', origin: 'coreBuiltin', availability: 'callable', description: 'Read files or directories.',
  possibleEffects: ['workspaceRead'], inputSchema: { type: 'object', additionalProperties: false, required: ['path'],
    properties: { path: { type: 'string' }, startLine: { type: 'integer', minimum: 1 }, maxLines: { type: 'integer', minimum: 1 }, startByte } } };
const readOnly = createProviderToolCodec(codingToolView([read]), [], createProviderToolAliases([read.name], [], true),
  [{ workspaceId: 'workspace:source', displayName: 'Source' }], undefined, true);
const render = (toolName, output, input = {}, error) => toolResultContent({ toolName, input, output,
  preparedEffect: { origin: 'coreBuiltin', operation: toolName }, outcome: error ? 'failed' : 'completed', error,
}, undefined, readOnly.workspaceHandleById, true);

test('read-only coding exposes the bounded Kernel byte cursor without adding another tool', () => {
  assert.deepEqual(readOnly.definitions.map(tool => tool.name), ['read']);
  const { properties } = readOnly.definitions[0].inputSchema;
  assert.deepEqual(Object.keys(properties).sort(), ['limit', 'offset', 'path', 'startByte', 'workspace']);
  const { description, ...constraints } = properties.startByte;
  assert.deepEqual(constraints, startByte);
  assert.match(description, /nextByte/u);
});

test('a classified PDF read failure points only to a callable reader or discovery alias', () => {
  const error = { code: 'tool_execution_failed', message: 'invalid command: unsupported_file_content: binary_extension' };
  const record = { toolName: 'fs.read', outcome: 'failed', input: { path: 'report.pdf' }, preparedEffect: { origin: 'coreBuiltin' },
    output: { stage: 'read', details: { mediaType: 'application/pdf', reason: 'binary_extension' } }, error };
  const search = { canonicalName: 'plugin.search', wireName: 'find_plugins', availability: 'callable', origin: 'coreBuiltin' };
  const pdf = { canonicalName: 'pdf.read', wireName: 'extract_pages', availability: 'callable', origin: 'extension', pluginUri: 'plugin://pdf@first-party' };
  for (const coding of [false, true]) {
    const show = (tools, change = {}) => JSON.parse(toolResultContent({ ...record, ...change }, undefined, readOnly.workspaceHandleById,
      coding, undefined, { tool: readOnly.definitions[0], handles: readOnly.workspaceHandleById, tools }));
    const projected = show([search]);
    assert.deepEqual(projected.error, error);
    assert.match(projected.result.recovery, /find_plugins.*"pdf"/);
    assert.match(show([search, pdf]).result.recovery, /extract_pages/);
    const completed = (toolName, other) => ({ type: 'tool.completed', runId: 'run',
      payload: { record: { toolName, preparedEffect: { providerRef: 'achbit:product', origin: 'coreBuiltin', operation: toolName },
        outcome: 'completed', authority: { source: 'policy' }, ...other } } });
    const registrationId = 'native:example';
    const discovery = completed('plugin.search', { output: { details: { setup: { registrationId, uri: pdf.pluginUri } } } });
    const after = (source, tools, decision) => {
      const outcome = decision === 'allow' ? 'failed' : 'denied';
      const blocked = completed('plugin.install', { input: { registrationId }, authority: { source: 'user', decision }, outcome });
      return JSON.parse(toolResultContent(record, undefined, readOnly.workspaceHandleById, coding, undefined,
        { tool: readOnly.definitions[0], handles: readOnly.workspaceHandleById, tools,
          setupBarriers: setupBarriers([source, blocked], 'run') })).result.recovery;
    };
    assert.match(after(discovery, [search], 'deny'), /user declined/i);
    assert.match(after(discovery, [search], 'allow'), /did not return a success receipt/i);
    assert.match(after(discovery, [search, pdf], 'allow'), /extract_pages/);
    const other = structuredClone(discovery);
    other.payload.record.output.details.setup.uri = 'plugin://other@local';
    assert.match(after(other, [search], 'deny'), /find_plugins/);
    const forged = structuredClone(discovery);
    forged.payload.record.preparedEffect.origin = 'extension';
    assert.match(after(forged, [search], 'deny'), /find_plugins/);
    assert.equal(show([{ ...search, availability: 'blocked' }]).result.recovery, undefined);
    assert.equal(show([{ ...search, origin: 'extension' }]).result.recovery, undefined);
    assert.equal(show([]).result.recovery, undefined);
    assert.equal(show([search], { error: { code: 'permission_denied', message: 'denied' } }).result.recovery, undefined);
    assert.equal(show([search], { output: { stage: 'read', details: { reason: 'binary_content' } } }).result.recovery, undefined);
    const details = { recovery: 'Ask the user to enable PDF Reader.' };
    assert.deepEqual(show([search], { toolName: 'plugin.search', outcome: 'completed', error: undefined,
      output: { plugins: [], total: 0, details, revision: 'hidden' } }), { plugins: [], total: 0, details });
  }
  assert.equal(record.output.recovery, undefined);
});

test('discovery advertises setup only when this request can use it, even without a file reader', () => {
  const plugin = { name: 'Reader', uri: 'plugin://reader@first-party' };
  const activation = { canonicalName: 'plugin.activate', availability: 'callable', origin: 'sessionControl' };
  const install = { canonicalName: 'plugin.install', availability: 'callable', origin: 'coreBuiltin' };
  const available = { plugins: [], total: 0 };
  const manual = { setup: plugin, recovery: 'Use plugin management.' };
  const direct = { setup: { ...plugin, tool: 'plugin.install' }, recovery: 'Use the approval card.' };
  for (const coding of [false, true]) {
    const show = (tools, details) => JSON.parse(toolResultContent({
      toolName: 'plugin.search', input: {}, outcome: 'completed', preparedEffect: { origin: 'coreBuiltin' },
      output: { ...available, details },
    }, undefined, readOnly.workspaceHandleById, coding, undefined, { handles: readOnly.workspaceHandleById, tools }));
    const restricted = { ...available, unavailablePlugin: plugin };
    assert.deepEqual(show([], manual), restricted);
    assert.deepEqual(show([install], direct), restricted);
    assert.deepEqual(show([activation], direct), restricted);
    assert.deepEqual(show([activation, { ...install, origin: 'extension' }], direct), restricted);
    assert.deepEqual(show([activation], manual), { ...available, details: manual });
    assert.deepEqual(show([activation, install], direct), { ...available, details: direct });
  }
});

test('coding read resumes from the returned UTF-8 byte cursor and reconstructs both long lines exactly', () => {
  const path = 'records.txt', window = 50 * 1024;
  // First window stops two bytes before the limit so as not to split the next emoji.
  // The next window crosses a newline, but ends halfway through the following line.
  const first = '界'.repeat(17066), middle = '🙂\n' + '字'.repeat(17065), last = '尾🙂\r\n';
  const pages = new Map([[0, { content: first, startLine: 1, truncated: true, byteTruncated: true, nextByte: 51198 }],
    [51198, { content: middle, startLine: 1, truncated: true, byteTruncated: true, nextByte: 102398 }],
    [102398, { content: last, startLine: 2, truncated: false, byteTruncated: false }]]);
  let input = { path, workspace: 'primary' }, recovered = '';
  for (let page = 0; page < pages.size; page++) {
    const kernel = decodeProviderToolInput(readOnly, read.name, input);
    assert.deepEqual(kernel, { path, workspaceId: 'workspace:source', maxBytes: window, ...(page ? { startByte: input.startByte } : {}) });
    const replay = encodeProviderMessage({ role: 'assistant', content: '', toolCalls: [{ name: read.name, callId: `page:${page}`, input: kernel }] }, readOnly);
    assert.deepEqual(replay.toolCalls[0].input, input);
    const receipt = pages.get(kernel.startByte ?? 0);
    assert.ok(receipt, 'the returned byte cursor must address the next UTF-8 window');
    const body = render(read.name, receipt, kernel);
    if (!receipt.truncated) { recovered += body; break; }
    const { content, nextByte } = JSON.parse(body);
    assert.equal(nextByte, receipt.nextByte);
    recovered += content;
    input = { path, workspace: 'primary', startByte: nextByte };
  }
  assert.ok(Buffer.from(recovered).equals(Buffer.from(first + middle + last)), 'no byte may be omitted or duplicated');
});

test('coding line and directory pagination still use the returned one-based offset', () => {
  for (const [result, text] of [[{ content: 'first\n', nextByte: 6 }, 'first\n'], [{ entries: [{ name: 'sub', kind: 'directory' }] }, 'sub/']]) {
    assert.equal(render(read.name, { ...result, truncated: true, nextStartLine: 2 }), `${text}\n\n[Output truncated. Use offset=2 to continue.]`);
  }
});

test('coding shell preserves separate pipes, errors and exit codes without implying cross-stream order', () => {
  const stdout = 'first\n[stderr]\nlast', stderr = 'one\n[stdout]\ntwo\n';
  const fullOutput = { stdout: { path: '/archive/out', bytes: 80000 }, stderr: { path: '/archive/err', bytes: 80000 } };
  for (const shell of ['bash', 'powershell']) {
    const error = { code: `${shell}_exit_nonzero`, message: 'The command failed.' };
    const result = { stdout, stderr, exitCode: 7, truncated: true, fullOutput };
    const outputRecovery = { stdout: { omittedBytes: 80000 - Buffer.byteLength(stdout) }, stderr: { omittedBytes: 80000 - Buffer.byteLength(stderr) } };
    assert.deepEqual(JSON.parse(render(shell, { ...result, terminal: false }, {}, error)), { error, result: { ...result, outputRecovery } });
    assert.deepEqual(JSON.parse(render(shell, { stdout: '', stderr, exitCode: 0, terminal: false })), { stderr, exitCode: 0 });
  }
});

test('truncated results provide only callable, same-source reads without changing raw output', () => {
  const reader = { tool: readOnly.definitions[0], handles: readOnly.workspaceHandleById };
  const path = '/archive/run/stdout.log';
  const out = { stdout: '尾🙂', stderr: 'warning', exitCode: 7, truncated: true,
    fullOutput: { stdout: { path, bytes: 67146 }, stderr: { path: '/archive/run/stderr.log', bytes: 7 } } };
  const call = { toolName: 'powershell', input: {}, output: out, outcome: 'failed',
    error: { code: 'powershell_exit_nonzero', message: 'exit 7' }, preparedEffect: { origin: 'coreBuiltin' } };
  for (const coding of [true, false]) {
    const show = (surface, record = call) => JSON.parse(toolResultContent(record, undefined, reader.handles, coding, undefined, surface));
    const { result, error } = show(reader); assert.deepEqual(error, call.error);
    assert.equal(result.stdout, out.stdout); assert.equal(result.stderr, out.stderr);
    assert.deepEqual(result.outputRecovery, { stdout: { omittedBytes: 67139, read: { tool: 'read', input: { path, startByte: 0 } } } });
    assert.deepEqual(decodeProviderToolInput(readOnly, 'fs.read', result.outputRecovery.stdout.read.input),
      { path, startByte: 0, workspaceId: 'workspace:source', maxBytes: 51200 });
    assert.equal(show(null).result.outputRecovery.stdout.read, undefined);
    assert.match(show(null).result.outputRecovery.stdout.reason, /No file reader/);
    assert.equal(show(reader, { ...call, outcome: 'cancelled', error: undefined }).status, 'cancelled');
    const missing = show(reader, { ...call, output: { stdout: 'tail', truncated: true } }).result;
    assert.deepEqual(missing.outputRecovery, { reason: 'No full output archive was reported.' });
    const binary = show(reader, { ...call, output: { ...out, stdout: '\uFFFD', previewBytes: { stdout: 1 },
      fullOutput: { stdout: { path, bytes: 200, textReadError: 'invalid UTF-8' } } } }).result;
    assert.deepEqual(binary.outputRecovery.stdout, { omittedBytes: 199, reason: 'invalid UTF-8' });
    const page = show(reader, { toolName: 'fs.read', outcome: 'completed', input: { path: 'user-input.txt', workspaceId: 'workspace:source' },
      preparedEffect: { origin: 'coreBuiltin' }, output: { content: 'part', truncated: true, nextByte: 4 } });
    assert.deepEqual(page.continueWith, { tool: 'read', input: { path: 'user-input.txt', workspace: 'primary', startByte: 4 } });
  }
  const text = 'x🙂' + 'a'.repeat(1999);
  const job = { jobId: 'job:1', status: 'completed', toolName: 'bash', result: { exitCode: 0, fullOutput: { stdout: { path, bytes: Buffer.byteLength(text) } } },
    output: { stdout: text, stderr: '', stdoutBytes: Buffer.byteLength(text), stderrBytes: 0, truncated: false } };
  const wake = processResult(job, 'notification', reader);
  assert.equal(wake.stdout, 'a'.repeat(1999));
  assert.deepEqual(wake.outputRecovery, { stdout: { omittedBytes: 5, read: { tool: 'read', input: { path, startByte: 0 } } } });
});

test('native sandbox evidence survives default, coding and managed results without inventing a process exit', () => {
  const sandbox = { v: 1, selectedBackend: 'windows-lpac', actualBackend: 'windows-lpac', phase: 'policy', operation: 'writeScope', commandStarted: 'no', networkGranted: false, reasonCode: 'workspace_shell_write_scope_protected', tempCleanup: 'removed' };
  const error = { code: sandbox.reasonCode, message: 'Narrow the authorized output directory.' };
  const output = { stage: 'execution', details: { sandbox, protectedPath: '/private/host/path' } };
  for (const coding of [false, true]) {
    const projected = JSON.parse(toolResultContent({ toolName: 'powershell', input: {}, output, error,
      outcome: 'failed', preparedEffect: { origin: 'coreBuiltin' } }, undefined, new Map(), coding));
    assert.deepEqual(projected.result, { stage: 'execution', details: { sandbox } });
  }
  const settled = { ...sandbox, phase: 'run', operation: 'wait', commandStarted: 'unknown', reasonCode: 'powershell_exit_nonzero', processReaped: true };
  assert.deepEqual(JSON.parse(render('powershell', { stdout: 'partial', exitCode: 7, details: { sandbox: settled } }, {}, error)).result,
    { stdout: 'partial', exitCode: 7, details: { sandbox: settled } });
  const job = { jobId: 'job:1', toolName: 'powershell', status: 'failed', result: output, error,
    output: { stdout: '', stderr: '', stdoutBytes: 0, stderrBytes: 0, truncated: false } };
  assert.deepEqual(processResult(job, 'notification'), { jobId: 'job:1', status: 'failed', stage: 'execution', details: { sandbox }, error });
});

test('coding shell leaves plain stdout and the single ordered PTY stream verbatim', () => {
  for (const terminal of [false, true]) {
    const stdout = ' first\r\nsecond\n';
    assert.equal(render('bash', { terminal, stdout, stderr: '', exitCode: 0 }), stdout);
  }
  assert.equal(render('bash', { stdout: '', stderr: '', exitCode: 0 }), '(no output)');
});
