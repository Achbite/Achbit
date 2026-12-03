import assert from 'node:assert/strict';
import test from 'node:test';
import { sandboxDiagnosticFromOutput, sandboxProgramReport, windowsProgramReport } from '@achbit/protocol';
import { processResult, toolResultContent } from '../dist/local-agent/modelToolResult.js';

const sandbox = { v: 1, selectedBackend: 'sandbox-exec', actualBackend: 'sandbox-exec', phase: 'run', operation: 'wait',
  commandStarted: 'unknown', networkGranted: false, processReaped: true, tempCleanup: 'removed', reasonCode: 'macos_git_tag_lock_reported' };
const error = { code: 'bash_exit_nonzero', message: 'original exit 128' };
const stderr = 'original Git stderr\n';
const result = { stderr, exitCode: 128, details: { sandbox } };
const source = { toolName: 'bash', status: 'failed', errorCode: error.code };

function assertRecovery(text) {
  assert.match(text, /Operation not permitted/);
  assert.match(text, /macOS workspace shell has no tag-write grant/);
  assert.match(text, /manually.+Host.+if.+policy/s);
  assert.match(text, /[Dd]o not retry automatically/);
}

test('the foreground and managed model views retain the Mac report alongside the unchanged Git result', () => {
  const record = { toolName: 'bash', input: {}, preparedEffect: { origin: 'coreBuiltin' }, outcome: 'failed', error, output: result };
  for (const coding of [false, true]) {
    const projected = JSON.parse(toolResultContent(record, undefined, new Map(), coding));
    const { recovery, ...facts } = projected.result;
    assert.deepEqual({ ...projected, result: facts }, { result, error });
    assertRecovery(recovery);
  }
  const job = { jobId: 'job:tag', toolName: 'bash', status: 'failed', result, error,
    output: { stdout: '', stderr, stdoutBytes: 0, stderrBytes: Buffer.byteLength(stderr), truncated: false } };
  for (const view of ['requested', 'notification']) {
    const { recovery, ...facts } = processResult(job, view);
    assert.deepEqual(facts, { jobId: job.jobId, status: 'failed', ...result, error });
    assertRecovery(recovery);
  }
});

test('an ordinary nonzero exit does not suggest Host access, and a conflicting primary failure cannot authorize that hint', () => {
  const generic = { ...result, details: { sandbox: { ...sandbox, reasonCode: 'bash_exit_nonzero' } } };
  for (const [output, primary] of [[generic, error], [result, { code: 'tool_execution_cancelled', message: 'cancelled' }]]) {
    const record = { toolName: 'bash', input: {}, preparedEffect: { origin: 'coreBuiltin' }, outcome: 'failed', output, error: primary };
    assert.deepEqual(JSON.parse(toolResultContent(record, undefined, new Map())), { result: output, error: primary });
  }
});

test('only a matching version and observed backend can explain a program report', () => {
  const report = trace => sandboxProgramReport(trace, source, result.exitCode);
  assert.equal(report(sandboxDiagnosticFromOutput(result)), sandbox.reasonCode);
  assert.equal(windowsProgramReport(sandbox), undefined);
  for (const patch of [{ v: 2 }, { reasonCode: 'bash_exit_nonzero' }, { reasonCode: 'windows_git_tag_lock_reported' },
    { selectedBackend: 'windows-lpac' }, { actualBackend: undefined }, { actualBackend: 'windows-lpac' },
    { phase: 'launch' }, { operation: 'spawn' }, { commandStarted: 'no' }, { processReaped: false }]) {
    assert.equal(report(sandboxDiagnosticFromOutput({ details: { sandbox: { ...sandbox, ...patch } } })), undefined);
  }
  const windows = { ...sandbox, selectedBackend: 'windows-lpac', actualBackend: 'windows-lpac' };
  assert.equal(report(windows), undefined);
  for (const reasonCode of ['windows_git_cwd_reported', 'windows_git_tag_lock_reported', 'windows_msys_init_reported']) {
    assert.equal(report({ ...windows, reasonCode }), reasonCode);
  }
});
