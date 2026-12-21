import assert from 'node:assert/strict';
import test from 'node:test';
import { isSandboxDiagnostic, sandboxDiagnosticFromOutput, windowsProgramReport } from '@achbit/protocol';
import { processResult, toolResultContent } from '../dist/local-agent/modelToolResult.js';

const trace = { v: 1, selectedBackend: 'windows-lpac', actualBackend: 'windows-lpac', phase: 'run',
  operation: 'wait', commandStarted: 'unknown', networkGranted: false, processReaped: true, tempCleanup: 'removed' };

test('MXC preserves the MSYS startup report and rejects mixed or malformed probe facts', () => {
  const mxcProbe = { tier: 'base-container', denyPaths: true, enumeratePaths: false, hostLoopbackIngress: false, nativeCapture: true };
  const sandbox = { ...trace, selectedBackend: 'windows-mxc', actualBackend: 'windows-mxc', mxcProbe, reasonCode: 'windows_msys_init_reported' };
  const diagnostic = sandboxDiagnosticFromOutput({ details: { sandbox } });
  assert.deepEqual(diagnostic, sandbox);
  assert.equal(windowsProgramReport(diagnostic), sandbox.reasonCode);
  assert.equal(isSandboxDiagnostic({ ...trace, mxcProbe }), false);
  assert.equal(isSandboxDiagnostic({ ...sandbox, actualBackend: 'windows-lpac' }), false);
  assert.equal(isSandboxDiagnostic({ ...sandbox, mxcProbe: { ...mxcProbe, extra: true } }), false);
  assert.equal(isSandboxDiagnostic({ ...sandbox, mxcProbe: { ...mxcProbe, denyPaths: 1 } }), false);
});

for (const [toolName, report, exitCode] of [['powershell','windows_git_cwd_reported',128],['powershell','windows_git_tag_lock_reported',128],['bash','windows_msys_init_reported',-1073741502]]) {
  test(`${report}: preserve the original exit and error, do not reinterpret stderr`, () => {
    const sandbox = { ...trace, reasonCode: report };
    const native = { exitCode, stderr: 'original diagnostic output', durationMs: 7, timedOut: false, details: { sandbox } };
    const error = { code: `${toolName}_exit_nonzero`, message: 'original nonzero exit' };
    assert.equal(isSandboxDiagnostic(sandbox), true); assert.equal(windowsProgramReport(sandboxDiagnosticFromOutput(native)), report);
    const record = { toolName, input: {}, output: native, error, outcome: 'failed', preparedEffect: { origin:'coreBuiltin' } };
    const projected = JSON.parse(toolResultContent(record, undefined, new Map()));
    assert.equal(projected.result.exitCode, exitCode); assert.deepEqual(projected.result.details.sandbox, sandbox);
    assert.equal(projected.error.code, error.code);
    const job = { jobId:'job:windows', toolName, status:'failed', result:native, error,
      output:{ stdout:'', stderr:native.stderr, stdoutBytes:0, stderrBytes:native.stderr.length, truncated:false } };
    for (const view of ['requested', 'notification']) {
      const managed = processResult(job, view); assert.equal(managed.exitCode, exitCode); assert.deepEqual(managed.details.sandbox, sandbox);
      assert.equal(managed.error.code, error.code); assert.equal(managed.stderr, native.stderr);
    }
  });
}

test('only the new, corroborated Kernel reasons are rendered; never reclassify old stderr or non-run errors', () => {
  for (const extra of [{}, {reasonCode:'powershell_exit_nonzero'}, {reasonCode:'workspace_shell_write_scope_protected'},
    ...[{phase:'launch'},{phase:'policy'},{operation:'spawn'},{commandStarted:'no'},{processReaped:false},
      {selectedBackend:'other'},{actualBackend:undefined},{actualBackend:'sandbox-exec'}].map(patch => ({ reasonCode:'windows_msys_init_reported', ...patch }))]) {
    assert.equal(windowsProgramReport({ ...trace, ...extra }), undefined);
  }
  const misleading = { exitCode:128, stderr:'fatal: Unable to read current working directory: Permission denied' };
  assert.equal(windowsProgramReport(sandboxDiagnosticFromOutput(misleading)),undefined);
  assert.equal(windowsProgramReport(sandboxDiagnosticFromOutput({ ...misleading, details:{ sandbox:{...trace,v:9,reasonCode:'windows_git_cwd_reported'} } })),undefined);
});
