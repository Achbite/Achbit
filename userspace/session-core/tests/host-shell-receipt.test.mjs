import assert from 'node:assert/strict';
import test from 'node:test';
import { isHostShellReceipt, isManagedProcessSnapshot, isProcessActivity, readHostShellReceipt } from '@achbit/protocol';
import { assertRuntimeContract } from './support/runtimeContract.mjs';
import { processResult, toolResultContent } from '../dist/local-agent/modelToolResult.js';
import { emptySessionState, reduceSession } from '../dist/local-agent/reducer.js';

const sessionId = 'session:test', runId = 'run:test', callId = 'call:test', attemptId = 'attempt:test';
const source = { toolName: 'powershell', status: 'failed', errorCode: 'shell_cleanup_failed', attemptId };
function legacy(exitCode, code) {
  return { stage: 'execution', details: { executionResult: { invocationId: attemptId,
    outcome: code ? 'failed' : 'completed', ...(code ? {error: {code, message:'private-inner'}} : {}),
    output: { executionScope: 'host', success: !code, exitCode, durationMs: 17, timedOut: false, stdout: 'saved',
      stderr: '', environment: { executionScope: 'host', shell: 'private-path' }, fullOutput: { private: true } } } } };
}
for (const [code, primary, outcome] of [[0, null, 'exited'], [1, 'powershell_exit_nonzero', 'exited'], [null, 'tool_execution_cancelled', 'cancelled']]) {
  test(`the same immutable legacy receipt reaches foreground, managed queries, wake and GUI (${code}, ${outcome})`, () => {
    const result = legacy(code, primary), original = structuredClone(result);
    const job = { ...source, callId, attemptId, sessionId, runId, jobId: 'job:test', revision: 2, targets: [], command: 'fixture',
      startedAt: '1', completedAt: '2', output: {stdout:'',stderr:'',stdoutBytes:0,stderrBytes:0,truncated:false},
      result, error: {code:source.errorCode, message:'private-cleanup-path'} };
    const record = { ...job, input: {}, preparedEffect: {origin:'coreBuiltin', canonicalInvocation: {arguments: {executionScope:'host'}}}, outcome:'failed', output:result };
    const wanted = readHostShellReceipt(source, result);
    assertRuntimeContract('HostShellReceipt', wanted);
    assert.equal(wanted.commandOutcome, outcome); assert.equal(wanted.exitCode, code); assert.equal(wanted.tempCleanup, 'failed');
    for (const projection of [JSON.parse(toolResultContent(record, undefined, new Map(), true)),
      ...['start','notification','requested'].map(view => processResult(job, view))]) {
      const {jobId, status, error, ...facts} = projection;
      assert.deepEqual(facts, wanted); assert.equal(status, 'failed'); assert.deepEqual(error, {code:source.errorCode});
      assert.doesNotMatch(JSON.stringify(projection), /private|fullOutput|executionResult/);
    }
    const base = {sessionId,runId,callId,eventId:'event:test',occurredAt:'1'};
    let state = reduceSession(emptySessionState(sessionId), { ...base,sequence:1,type:'tool.requested', payload:{providerCallId:'p',attemptId,toolName:'powershell',input:{command:'fixture'}} });
    state = reduceSession(state,{ ...base,sequence:2,type:'process.updated',payload:{job} });
    assert.equal(state.activities[`tool:${callId}`].tool.projectionError, undefined);
    assert.deepEqual(state.activities[`tool:${callId}`].tool.process.host, wanted); assert.deepEqual(result, original);
  });
}
test('managed process and delivery states require scalar values', () => {
  const job = { sessionId, runId, callId, jobId: 'job:test', command: 'fixture', toolName: 'bash',
    revision: 2, targets: [], status: 'completed', startedAt: '1', completedAt: '2',
    output: { stdout: '', stderr: '', stdoutBytes: 0, stderrBytes: 0, truncated: false } };
  assert.ok(isManagedProcessSnapshot(job));
  assert.equal(isManagedProcessSnapshot({ ...job, status: ['completed'] }), false);
  assert.ok(isProcessActivity({ ...job, delivery: 'pending' }));
  assert.equal(isProcessActivity({ ...job, delivery: ['pending'] }), false);
});

test('shell receipts validate command outcomes and nested legacy error fields without coercion', () => {
  const receipt = { executionScope: 'host', commandOutcome: 'cancelled', tempCleanup: 'removed' };
  assert.ok(isHostShellReceipt(receipt));
  assert.equal(isHostShellReceipt({ ...receipt, commandOutcome: ['cancelled'] }), false);
  const invalid = legacy(1, 'powershell_exit_nonzero');
  invalid.details.executionResult.outcome = ['failed'];
  assert.equal(readHostShellReceipt(source, invalid), undefined);
  assert.equal(readHostShellReceipt(source, legacy(1, ['powershell_exit_nonzero'])), undefined);
});

test('unconfirmed, mismatched and active receipts cannot be promoted to an exit', () => {
  for (const patch of [{toolName:'container'},{scope:'workspace'},{attemptId:'other'},{status:'active'},{errorCode:'unrelated'}])
    assert.equal(readHostShellReceipt({...source,...patch},legacy(0)), undefined);
  for (const invalid of ['0',false,null]) assert.equal(readHostShellReceipt(source,legacy(invalid)), undefined);
  const wrong = legacy(0); wrong.details.executionResult.output.executionScope = 'workspace'; assert.equal(readHostShellReceipt(source,wrong),undefined);
  const v2 = {executionScope:'host',details:{host:{v:2,tempCleanup:'failed',commandOutcome:'exited'}},exitCode:0};
  assert.equal(readHostShellReceipt(source,v2),undefined);
});
