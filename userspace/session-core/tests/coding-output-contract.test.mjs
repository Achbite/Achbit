import assert from 'node:assert/strict';
import test from 'node:test';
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
