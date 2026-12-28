import assert from 'node:assert/strict';
import test from 'node:test';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import { SessionService } from '../dist/local-agent/service.js';
import { actorWith, runtimeSnapshot, fakeRunPreparation, createSession, readEvents, emptyKernel, completedExecutionReply } from './local-agent-fixtures.mjs';

async function appendStartedRun(journal, sessionId, runId, tools) {
  const runtime = runtimeSnapshot(runId, { tools });
  await journal.append({ type: 'message.committed', sessionId,
    payload: { messageId: 'message:original', role: 'user', content: 'Original task' } });
  await journal.append({ type: 'run.started', sessionId, runId,
    payload: { inputMessageId: 'message:original', workspaceBindings: [], runtimeSnapshot: runtime } });
  return runtime;
}

async function finishingRun(journal, sessionId, runId, beforeFinish) {
  await createSession(journal, sessionId);
  const runtime = await appendStartedRun(journal, sessionId, runId);
  await beforeFinish?.();
  const settlement = { outcome: 'failed', error: { code: 'original_failure', message: 'Keep this error' } };
  await journal.append({ type: 'run.finishing', sessionId, runId, payload: settlement });
  return { runtime, settlement };
}

const noProvider = { async *stream() { assert.fail('Finishing must not call the Provider'); } };

test('recover a historical failure-only run through its original release owner, without restoring execution', async t => {
  const journal=new InMemoryCommandJournal(), sessionId='session:fault-only', runId='run:fault-only';
  await createSession(journal,sessionId);
  const runtime=await appendStartedRun(journal,sessionId,runId);
  const before=await readEvents(journal,sessionId), error={code:'kernel_unresponsive', message:'No control reply'};
  await journal.append({type:'run.failure.recorded',sessionId,runId,payload:{revision:before.at(-1).sequence,phase:'control',error,
    providerAttemptIds:[],toolRecordIds:[],pendingCallIds:[],queuedMessageIds:[],planRef:null}});
  let releases=0;
  const actor=actorWith(journal,sessionId,noProvider,emptyKernel(),{
    async prepare(){assert.fail('A recorded failure is not permission to restore an executor');},
    async release(req){
      assert.deepEqual(req,{sessionId,runId,kernelCatalogSnapshotRef:runtime.kernelCatalogSnapshotRef});
      if(++releases===1)throw Error('release transport unavailable');
      return {kernelCatalogSnapshotRef:req.kernelCatalogSnapshotRef,alreadyReleased:false};
    },
  },'fault-only');
  t.after(()=>actor.dispose());
  await actor.recover();
  assert.equal((await actor.snapshot()).run.status,'releaseFailed');
  assert.ok(!(await readEvents(journal,sessionId)).some(e=>e.type==='run.settled'));
  await actor.submit({schemaVersion:'achbit.command.v3',type:'run.cancel',sessionId,runId,commandId:'command:retry-cleanup'});
  const events=await readEvents(journal,sessionId);
  assert.deepEqual(events.filter(e=>['run.failure.recorded','run.finishing','run.runtime.release_failed','run.runtime.released','run.settled'].includes(e.type)).map(e=>e.type),
    ['run.failure.recorded','run.finishing','run.runtime.release_failed','run.runtime.released','run.settled']);
  assert.deepEqual(events.at(-1).payload,{outcome:'failed',error});
  assert.equal(releases,2);
});

async function recordReleaseFailure(journal, sessionId, runId, runtime) {
  const error = { code: 'previous_release_failed', message: 'Previous Host lost its binding' };
  await journal.append({ type: 'run.runtime.release_failed', sessionId, runId, payload: {
    runRuntimeSnapshotRef: runtime.runRuntimeSnapshotRef, extensionGenerationRef: runtime.extensionGenerationRef,
    kernelCatalogSnapshotRef: runtime.kernelCatalogSnapshotRef, providerRuntimeRef: runtime.provider.providerRuntimeRef, error,
  } });
  return error;
}

async function interruptedProcessWait(t, { changeEvidence, changeStart, otherJob, changeLive, lookupFailure } = {}) {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:process-wait', runId = 'run:process-wait';
  await createSession(journal, sessionId);
  const tool = { toolBindingRef: 'binding:process', name: 'process', description: 'Manage a command',
    origin: 'coreBuiltin', availability: 'callable', possibleEffects: ['process'], inputSchema: { type: 'object' } };
  const runtime = await appendStartedRun(journal, sessionId, runId, [tool]);
  const append = (type, payload, callId) => journal.append({ type, sessionId, runId, payload, ...(callId && { callId }) });
  async function request(input, output, name = input.action) {
    const callId = 'call:' + name, attemptId = 'attempt:' + name, providerRequestId = 'request:' + name;
    await append('context.composed', { providerRequestId, purpose: 'agent', responseConstraint: 'normal',
      dynamicInstructionBytes: 0, messages: [], workspaceBindings: [], tools: [], modelView: { throughSequence: 3, additions: [] },
      partitions: ['instructions', 'sessionControls', 'tools', 'workspaceBindings', 'contextProviders', 'journalMessages', 'filesystemReferences']
        .map(kind => ({ kind, itemCount: kind === 'instructions' ? 1 : 0, requestShapeUnits: kind === 'instructions' ? 24 : 0 })) });
    await append('tool.requested', { providerCallId: callId, attemptId, toolName: tool.name, input }, callId);
    await append('provider.turn.settled', { providerRequestId, purpose: 'agent', outcome: 'completed',
      providerRuntimeRef: runtime.provider.providerRuntimeRef, orderedCallIds: [callId] });
    const { record } = completedExecutionReply({ ...runtime, sessionId, runId, callId, attemptId,
      toolBindingRef: tool.toolBindingRef, toolName: tool.name, input }, output);
    record.preparedEffect.providerRef = 'achbit:processes';
    return record;
  }
  const active = { sessionId, runId, jobId: 'job:command', callId: 'call:start', attemptId: 'attempt:start',
    revision: 1, status: 'active', startedAt: '100', toolName: 'bash', command: 'build', targets: ['.'],
    output: { stdout: '', stderr: '', stdoutBytes: 0, stderrBytes: 0, truncated: false } };
  const start = await request({ action: 'start', tool: 'bash', input: { command: 'build' } }, { job: active });
  Object.assign(start.preparedEffect, { operation: 'bash', processExecutionScope: 'host' });
  changeStart?.(start);
  await append('tool.completed', { record: start }, active.callId);
  const final = { ...active, revision: 5, status: 'completed', completedAt: '200',
    result: { executionScope: 'host', exitCode: 0, timedOut: false, durationMs: 100,
      details: { host: { v: 1, commandOutcome: 'exited', processReaped: true, outputArchived: true, tempCleanup: 'removed' } } } };
  const revisions = { [active.jobId]: 3 }, live = [];
  if (otherJob) {
    const job = { ...active, jobId: 'job:other', callId: 'call:other', attemptId: 'attempt:other' };
    const record = await request(start.input, { job }, 'other');
    Object.assign(record.preparedEffect, { operation: 'bash', processExecutionScope: 'host' });
    await append('tool.completed', { record }, job.callId);
    revisions[job.jobId] = job.revision;
    live.push({ ...job, status: 'completed', revision: 2, result: final.result, completedAt: '180' });
    changeLive?.(live[0]);
  }
  const wait = await request({ action: 'wait', jobId: active.jobId, waitSeconds: 8 },
    { job: final, wait: { jobId: active.jobId, timeoutSeconds: 8 } });
  await append('process.updated', { job: { ...active, revision: 3 } }, active.callId);
  const settlement = { outcome: 'failed', error: { code: 'tool_cancel_cleanup_failed', message: 'Control deadline expired' } };
  await append('run.finishing', settlement);
  await recordReleaseFailure(journal, sessionId, runId, runtime);
  changeEvidence?.({ wait, final, host: final.result.details.host });
  let waitReads = 0;
  const releases = [];
  const kernel = emptyKernel({
    async readProcesses(input) {
      assert.deepEqual(input, { sessionId, runId, cancel: true, revisions });
      return live;
    },
    async readRecord(callId) {
      assert.equal(callId, wait.callId);
      if (++waitReads > 1 || lookupFailure) throw new Error('wait_record_unavailable');
      return structuredClone(wait);
    },
  });
  const actor = actorWith(journal, sessionId, noProvider, kernel, {
    async prepare() { assert.fail('Cold cleanup cannot reconstruct the executor'); },
    async release(request) {
      releases.push(request);
      assert.deepEqual((await readEvents(journal, sessionId)).at(-1).payload.job, final);
      return { kernelCatalogSnapshotRef: request.kernelCatalogSnapshotRef, alreadyReleased: false, recoveredAfterRestart: true };
    },
  }, 'cold-wait');
  t.after(() => actor.dispose());
  await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'run.cancel', sessionId, runId, commandId: 'command:cleanup' });
  const events = await readEvents(journal, sessionId);
  return { events, releases, settlement, wait, final, live, waitReads };
}

test('cold stop journals the lost process terminal from a matching Kernel wait receipt before release', async t => {
  const { events, releases, settlement, wait, final, waitReads } = await interruptedProcessWait(t);
  assert.deepEqual(events.slice(-4).map(event => event.type), ['process.updated', 'run.runtime.released', 'tool.completed', 'run.settled']);
  assert.equal(releases.length, 1);
  assert.equal(waitReads, 1);
  assert.equal(events.at(-4).callId, final.callId);
  assert.deepEqual(events.at(-4).payload.job, final);
  assert.equal(events.at(-3).payload.recoveredAfterRestart, true);
  assert.deepEqual(events.at(-2).payload.record, wait);
  assert.deepEqual(events.at(-1).payload, settlement);
});

test('cold stop rejects unrelated waits, stale jobs and missing physical cleanup evidence', async t => {
  for (const change of [
    ({ wait }) => { wait.sessionId = 'session:other'; },
    ({ wait }) => { wait.attemptId = 'attempt:other'; },
    ({ wait }) => { wait.input.jobId = 'job:other'; },
    ({ wait }) => { wait.preparedEffect.toolBindingRef = 'binding:other'; },
    ({ wait }) => { wait.preparedEffect.origin = 'extension'; },
    ({ wait }) => { wait.output.wait.jobId = 'job:other'; },
    ({ final }) => { final.sessionId = 'session:other'; },
    ({ final }) => { final.runId = 'run:other'; },
    ({ final }) => { final.jobId = 'job:other'; },
    ({ final }) => { final.callId = 'call:other'; },
    ({ final }) => { final.attemptId = 'attempt:other'; },
    ({ final }) => { final.startedAt = '101'; },
    ({ final }) => { final.revision = 3; },
    ({ final }) => { final.result.executionScope = 'workspace'; },
    ({ host }) => { host.v = 2; },
    ({ host }) => { delete host.processReaped; },
    ({ host }) => { delete host.outputArchived; },
    ({ host }) => { host.tempCleanup = 'failed'; },
  ]) {
    const { events, releases } = await interruptedProcessWait(t, { changeEvidence: change });
    assert.deepEqual(releases, [], String(change));
    assert.equal(events.at(-1).type, 'run.runtime.release_failed', String(change));
    assert.equal(events.filter(e => e.type === 'process.updated').length, 1, String(change));
    assert.ok(!events.some(e => e.type === 'run.runtime.released' || e.type === 'run.settled'), String(change));
  }
});

test('cold stop needs the matching host launch as well as the terminal wait', async t => {
  for (const change of [
    start => { start.preparedEffect.processExecutionScope = 'workspace'; },
    start => { start.preparedEffect.providerRef = 'provider:other'; },
    start => { start.kernelCatalogSnapshotRef = 'kernel-catalog:other'; },
    start => { start.output.job = { ...start.output.job, attemptId: 'attempt:other' }; },
  ]) {
    const { events, releases } = await interruptedProcessWait(t, { changeStart: change });
    assert.deepEqual(releases, [], String(change));
    assert.equal(events.at(-1).type, 'run.runtime.release_failed', String(change));
    assert.equal(events.filter(e => e.type === 'process.updated').length, 1, String(change));
  }
});

test('cold stop refuses live terminals with conflicting execution identity', async t => {
  for (const conflict of [{ sessionId: 'session:other' }, { runId: 'run:other' }, { startedAt: '101' }, { toolName: 'other' }]) {
    const { events, releases, final } = await interruptedProcessWait(t, {
      otherJob: true, changeLive: job => Object.assign(job, conflict),
    });
    const terminals = events.filter(e => e.type === 'process.updated' && e.payload.job.status !== 'active');
    assert.deepEqual(terminals.map(e => e.payload.job), [final]);
    assert.deepEqual(releases, []);
    assert.equal(events.at(-1).type, 'run.runtime.release_failed');
  }
});

test('cold stop preserves live terminals before a missing job lookup even if the lookup fails', async t => {
  for (const lookupFailure of [true, false]) {
    const { events, releases, settlement, final, live } = await interruptedProcessWait(t, { otherJob: true, lookupFailure });
    const terminals = events.filter(e => e.type === 'process.updated' && e.payload.job.status !== 'active');
    assert.deepEqual(terminals.map(e => e.payload.job), lookupFailure ? live : [...live, final]);
    if (lookupFailure) {
      assert.equal(events.at(-1).type, 'run.runtime.release_failed');
      assert.equal(events.at(-1).payload.error.message, 'wait_record_unavailable');
      assert.deepEqual(releases, []);
      assert.ok(!events.some(e => e.type === 'run.runtime.released' || e.type === 'run.settled'));
    } else {
      assert.equal(releases.length, 1);
      assert.equal(events.at(-1).type, 'run.settled');
      assert.deepEqual(events.at(-1).payload, settlement);
    }
  }
});

for (const status of ['running', 'waiting', 'releasing']) {
  test(`explicitly deleting an interrupted ${status} run checks its current owners without recovery`, async t => {
    const journal = new InMemoryCommandJournal(), sessionId = 'session:interrupted', runId = 'run:interrupted';
    await createSession(journal, sessionId);
    await appendStartedRun(journal, sessionId, runId);
    if (status === 'waiting') await journal.append({ type: 'run.waiting', sessionId, runId, payload: { reason: 'userInput' } });
    if (status === 'releasing') await journal.append({ type: 'run.finishing', sessionId, runId, payload: {
      outcome: 'failed', error: { code: 'original_failure', message: 'Keep this error' },
    } });
    const history = await readEvents(journal, sessionId);
    const service = new SessionService(journal, { async create() { assert.fail('Viewing or deleting history must not open an Actor'); } });
    t.after(() => service.dispose());
    if (status !== 'running') assert.equal((await service.desktopSnapshot(sessionId)).projection.run.status, status);
    const remove = journal.deleteSession.bind(journal);
    journal.deleteSession = async id => {
      assert.deepEqual(await readEvents(journal, id), history);
      await remove(id);
    };
    const checked = [];
    journal.assertSessionsDeletable = async ids => { checked.push([...ids]); };
    assert.deepEqual(await service.deleteSession(sessionId), { deletedSessionIds: [sessionId] });
    assert.deepEqual(checked, [[sessionId]]);
    await assert.rejects(readEvents(journal, sessionId), /session_not_found/);
  });
}

test('deleting failed cleanup history does not recover the run or fabricate settlement', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:delete-release-failed', runId = 'run:delete-release-failed';
  const { runtime } = await finishingRun(journal, sessionId, runId);
  const service = new SessionService(journal, { async create() { assert.fail('Delete must not open an Actor'); } });
  t.after(() => service.dispose());
  const ownerError = new Error('This Host still owns the releasing run');
  journal.assertSessionsDeletable = async () => { throw ownerError; };
  await assert.rejects(service.deleteSession(sessionId), error => error === ownerError, 'releasing remains protected while owned');
  journal.assertSessionsDeletable = async () => {};
  const error = await recordReleaseFailure(journal, sessionId, runId, runtime);
  const history = await readEvents(journal, sessionId);
  assert.deepEqual(history.at(-1).payload.error, error);
  assert.equal(history.some(e => e.type === 'run.runtime.released' || e.type === 'run.settled'), false);
  const remove = journal.deleteSession.bind(journal);
  journal.deleteSession = async id => {
    assert.deepEqual(await readEvents(journal, id), history, 'admitting deletion must not rewrite history');
    await remove(id);
  };
  assert.deepEqual(await service.deleteSession(sessionId), { deletedSessionIds: [sessionId] });
  await assert.rejects(readEvents(journal, sessionId), /session_not_found/);
});

test('family deletion keeps every archive while the current Host retains a failed release', async t => {
  const journal = new InMemoryCommandJournal(), parent = 'session:retained-parent', child = 'session:idle-child', runId = 'run:retained';
  const capabilities = { messaging: false, continuation: false, delegation: false };
  const { runtime } = await finishingRun(journal, parent, runId, async () => {
    await journal.createSession({ sessionId: child, displayTitle: 'Child', workspaceBindings: [], agentContext: {
      ownerSessionId: parent, parentSessionId: parent, parentRunId: runId, parentCallId: 'call:spawn', capabilities,
    } });
    await journal.append({ type: 'agent.task.created', sessionId: parent, runId, callId: 'call:spawn', payload: {
      taskId: 'task:child', agentSessionId: child, capabilities, createsAgent: true, displayName: 'Child', text: 'A task', delivery: 'async',
    } });
    await journal.append({ type: 'agent.task.completed', sessionId: parent, runId, payload: {
      taskId: 'task:child', result: { outcome: 'failed', error: { code: 'start_failed', message: 'Child did not start' } },
    } });
  });
  await recordReleaseFailure(journal, parent, runId, runtime);
  const before = await Promise.all([child, parent].map(id => readEvents(journal, id)));
  const ownerError = new Error('This Host still holds the parent run');
  journal.assertSessionsDeletable = async ids => { assert.deepEqual(ids, [child, parent]); throw ownerError; };
  const service = new SessionService(journal, { async create() { assert.fail('Checking an owner must not recover an Actor'); } });
  t.after(() => service.dispose());
  await assert.rejects(service.deleteSession(parent), error => error === ownerError);
  assert.deepEqual(await Promise.all([child, parent].map(id => readEvents(journal, id))), before);
  journal.assertSessionsDeletable = async () => {}; // Same historical facts; no owner remains on the Host.
  assert.deepEqual(await service.deleteSession(parent), { deletedSessionIds: [child, parent] });
});

test('an opening child recovering its cleanup protects every archive in its family', async t => {
  const journal = new InMemoryCommandJournal(), parent = 'session:archive-parent', child = 'session:busy-child';
  const capabilities = { messaging: false, continuation: false, delegation: false };
  await finishingRun(journal, parent, 'run:parent', async () => {
    await journal.createSession({ sessionId: child, displayTitle: 'Child', workspaceBindings: [], agentContext: {
      ownerSessionId: parent, parentSessionId: parent, parentRunId: 'run:parent', parentCallId: 'call:spawn', capabilities,
    } });
    await journal.append({ type: 'agent.task.created', sessionId: parent, runId: 'run:parent', callId: 'call:spawn',
      payload: { taskId: 'task:child', agentSessionId: child, capabilities, createsAgent: true, displayName: 'Child', text: 'Task', delivery: 'async' } });
  });
  await appendStartedRun(journal, child, 'run:child');
  await journal.append({ type: 'run.finishing', sessionId: child, runId: 'run:child', payload: { outcome: 'cancelled' } });
  const before = await Promise.all([parent, child].map(id => readEvents(journal, id)));
  let enter, release;
  const entered = new Promise(resolve => { enter = resolve; }), gate = new Promise(resolve => { release = resolve; });
  const service = new SessionService(journal, { async create() { return { composition: {
    provider: noProvider, kernel: emptyKernel(), async dispose() {}, runPreparation: {
      async prepare() { assert.fail('Cleanup must not prepare a run'); },
      async release() { enter(); await gate; throw new Error('fixture_release_failed'); },
    },
  } }; } });
  t.after(async () => { release(); await service.dispose(); });
  const opening = service.submit({ schemaVersion: 'achbit.command.v3', type: 'session.mode.set', commandId: 'command:open', sessionId: child, mode: 'full' });
  const settled = assert.rejects(opening, /agent_session_requires_managed_task/);
  await entered;
  await assert.rejects(service.deleteSession(parent), { message: `session_delete_active_run:${child}` });
  assert.deepEqual(await Promise.all([parent, child].map(id => readEvents(journal, id))), before);
  release();
  await settled;
  assert.deepEqual(await service.deleteSession(parent), { deletedSessionIds: [child, parent] });
});

test('deletion refuses an in-flight cleanup retry even while the journal still says releaseFailed', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:delete-recovery', runId = 'run:delete-recovery';
  const { runtime } = await finishingRun(journal, sessionId, runId);
  await recordReleaseFailure(journal, sessionId, runId, runtime);
  let attempts = 0, enter, unblock;
  let entered, gate;
  function hold() {
    entered = new Promise(resolve => { enter = resolve; });
    gate = new Promise(resolve => { unblock = resolve; });
  }
  const service = new SessionService(journal, { async create() { return { composition: {
    provider: noProvider, kernel: emptyKernel(), async dispose() {}, runPreparation: {
      async prepare() { assert.fail('Recovery must not restore the executor'); },
      async release() { attempts++; enter(); await gate; throw new Error('retry failed'); },
    },
  } }; } });
  t.after(async () => { unblock(); await service.dispose(); });
  const checkBusy = async () => {
    await entered;
    const attemptsAtEntry = attempts;
    const history = await readEvents(journal, sessionId);
    await assert.rejects(service.deleteSession(sessionId), { message: `session_delete_active_run:${sessionId}` });
    assert.deepEqual(await readEvents(journal, sessionId), history);
    assert.equal(attempts, attemptsAtEntry);
    unblock();
  };
  hold();
  // Opening this Actor explicitly retries the historical release; deleting must not join or interrupt it.
  const open = service.submit({ schemaVersion: 'achbit.command.v3', type: 'session.mode.set', commandId: 'command:open', sessionId, mode: 'full' });
  await checkBusy();
  await open;
  hold();
  const retry = service.submit({ schemaVersion: 'achbit.command.v3', type: 'run.cancel', commandId: 'command:retry', sessionId, runId });
  await checkBusy();
  await retry;
  assert.deepEqual((await service.snapshot(sessionId)).run, {
    runId, status: 'releaseFailed', mode: 'full', workspaceBindings: [], profileId: runtime.provider.profileId,
  });
  assert.deepEqual(await service.deleteSession(sessionId), { deletedSessionIds: [sessionId] });
  assert.equal(attempts, 2, 'only the explicit opening and cancel retried');
});

test('release receipt survives a failed settlement write and recovery keeps the original failure', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:release-write', runId = 'run:release-write';
  const { settlement } = await finishingRun(journal, sessionId, runId);
  const preparation = fakeRunPreparation();
  const append = journal.append.bind(journal), appendBatch = journal.appendBatch.bind(journal);
  const failure = new Error('fixture_settlement_write_failed');
  journal.append = async event => { if (event.type === 'run.settled') throw failure; return append(event); };
  journal.appendBatch = async events => { if (events.some(event => event.type === 'run.settled')) throw failure; return appendBatch(events); };
  const actor = actorWith(journal, sessionId, noProvider, emptyKernel(), preparation.port, 'release-write');
  t.after(() => actor.dispose());
  await assert.rejects(actor.recover(), error => error === failure);
  let events = await readEvents(journal, sessionId);
  assert.equal(events.filter(event => event.type === 'run.runtime.released').length, 1);
  assert.equal(events.filter(event => event.type === 'run.settled').length, 0);
  assert.equal(preparation.released.length, 1);
  await actor.dispose();
  journal.append = append;
  journal.appendBatch = appendBatch;
  const restored = actorWith(journal, sessionId, noProvider, emptyKernel(), {
    ...preparation.port, async release() { assert.fail('A durable release must not release again'); },
  }, 'restored');
  t.after(() => restored.dispose());
  await restored.recover();
  events = await readEvents(journal, sessionId);
  assert.equal(events.filter(event => event.type === 'run.runtime.released').length, 1);
  assert.deepEqual(events.find(event => event.type === 'run.settled').payload, settlement);
  assert.equal((await restored.snapshot()).run.status, 'failed');
});

test('cancel retries failed finalization without restoring a tool executor or changing its outcome', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:cancel-release', runId = 'run:cancel-release';
  const { runtime, settlement } = await finishingRun(journal, sessionId, runId);
  await recordReleaseFailure(journal, sessionId, runId, runtime);
  let releases = 0, enter, finish;
  const entered = new Promise(resolve => { enter = resolve; });
  const gate = new Promise(resolve => { finish = resolve; });
  const actor = actorWith(journal, sessionId, noProvider, emptyKernel(), {
    async prepare() { assert.fail('Finishing must not reconstruct a tool executor'); },
    async release(request) { releases++; enter(); await gate; return { kernelCatalogSnapshotRef: request.kernelCatalogSnapshotRef,
      alreadyReleased: false, recoveredAfterRestart: true }; },
  }, 'cancel-release');
  t.after(async () => { finish(); await actor.dispose(); });
  assert.deepEqual(await actor.activity(), { active: false, keepAwake: false });
  const pending = actor.submit({ schemaVersion: 'achbit.command.v3', type: 'run.cancel',
    commandId: 'command:finish', sessionId, runId });
  await entered;
  assert.deepEqual(await actor.activity(), { active: true, keepAwake: true }, 'a real cleanup retry is work');
  finish();
  const reply = await pending;
  assert.equal(reply.status, 'accepted');
  assert.equal(releases, 1);
  const events = await readEvents(journal, sessionId);
  assert.deepEqual(events.find(event => event.type === 'run.settled').payload, settlement);
  assert.equal(events.find(event => event.type === 'run.runtime.released').payload.recoveredAfterRestart, true);
  assert.equal(events.filter(event => event.type === 'run.runtime.release_failed').length, 1);
  assert.equal((await actor.snapshot()).run.status, 'failed');
});

for (const status of ['running', 'releasing', 'releaseFailed']) {
  test(`cold stop admits cancellation before ordinary recovery of a ${status} run`, async t => {
    const journal = new InMemoryCommandJournal(), sessionId = 'session:cold-stop', runId = 'run:cold-stop';
    const preparation = fakeRunPreparation();
    const expected = { outcome: 'failed', error: { code: 'original_failure', message: 'Keep this error' } };
    if (status === 'running') {
      await createSession(journal, sessionId);
      await appendStartedRun(journal, sessionId, runId);
    } else {
      const { runtime } = await finishingRun(journal, sessionId, runId);
      if (status === 'releaseFailed') await recordReleaseFailure(journal, sessionId, runId, runtime);
    }
    const cmd = { schemaVersion: 'achbit.command.v3', type: 'run.cancel', commandId: 'command:cold-stop', sessionId, runId };
    let providerCalls = 0;
    const service = new SessionService(journal, { async create() { return { composition: {
      provider: { async *stream() { providerCalls++; throw new Error('unexpected_provider_call'); } },
      kernel: emptyKernel(), runPreparation: preparation.port, async dispose() {},
    } }; } });
    t.after(() => service.dispose());
    const reply = await service.submit(cmd);
    assert.equal(reply.status, 'accepted', JSON.stringify(reply));
    assert.equal(preparation.prepared.length, 0, 'stopping does not restore the executor');
    assert.equal(preparation.released.length, 1);
    assert.equal(providerCalls, 0);
    assert.deepEqual((await readEvents(journal, sessionId)).findLast(event => event.type === 'run.settled')?.payload,
      status === 'running' ? { outcome: 'cancelled' } : expected);
    assert.equal((await service.submit(cmd)).status, 'replayed');
    assert.equal(preparation.released.length, 1);
  });
}

test('cold stop validates the target, serializes concurrent commands and protects in-flight cleanup', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:cold-stop-order', runId = 'run:current';
  await createSession(journal, sessionId);
  await appendStartedRun(journal, sessionId, runId);
  const preparation = fakeRunPreparation();
  let entered, release;
  const cleaning = new Promise(resolve => { entered = resolve; }), gate = new Promise(resolve => { release = resolve; });
  const service = new SessionService(journal, { async create() { return { composition: {
    provider: noProvider, kernel: emptyKernel(), async dispose() {},
    runPreparation: { ...preparation.port, async release(input) {
      entered(); await gate; return preparation.port.release(input);
    } },
  } }; } });
  t.after(async () => { release(); await service.dispose(); });
  const stop = { schemaVersion: 'achbit.command.v3', type: 'run.cancel', commandId: 'command:stop', sessionId, runId };
  const wrong = { ...stop, runId: 'run:other', commandId: 'command:wrong' };
  assert.equal((await service.submit(wrong)).error.code, 'run_not_current');
  assert.equal((await service.submit({ ...stop, commandId: wrong.commandId })).error.code, 'command_id_conflict');
  assert.equal((await service.snapshot(sessionId)).run.status, 'running');
  assert.equal(preparation.prepared.length, 0);
  assert.equal(preparation.released.length, 0);
  const stopping = service.submit(stop);
  await cleaning;
  const repeated = service.submit(stop);
  const mode = { schemaVersion: 'achbit.command.v3', type: 'session.mode.set', sessionId, commandId: 'command:mode', mode: 'minimal' };
  const queued = service.submit(mode);
  await assert.rejects(service.deleteSession(sessionId), { message: `session_delete_active_run:${sessionId}` });
  assert.equal(await journal.readCommand(sessionId, mode.commandId), null);
  release();
  const [first, replay, after] = await Promise.all([stopping, repeated, queued]);
  assert.deepEqual([first.status, replay.status, after.status], ['accepted', 'replayed', 'accepted']);
  assert.equal(preparation.prepared.length, 0);
  assert.equal(preparation.released.length, 1);
});

for (const retry of [false, true]) {
  test(retry ? 'cold family stop can retry failed child cleanup and collect the result'
    : 'cold family stop drains its failed child lease before shutdown', async t => {
    const journal = new InMemoryCommandJournal(), parent = 'session:family-stop', child = 'session:family-stop-child';
    const parentRun = 'run:parent', childRun = 'run:child';
    const capabilities = { messaging: false, continuation: false, delegation: false };
    const { settlement } = await finishingRun(journal, parent, parentRun, async () => {
      await journal.createSession({ sessionId: child, displayTitle: 'Child', workspaceBindings: [], agentContext: {
        ownerSessionId: parent, parentSessionId: parent, parentRunId: parentRun, parentCallId: 'call:spawn', capabilities,
      } });
      await journal.append({ type: 'agent.task.created', sessionId: parent, runId: parentRun, callId: 'call:spawn',
        payload: { taskId: 'task:child', agentSessionId: child, capabilities, createsAgent: true, displayName: 'Child', text: 'Task', delivery: 'async' } });
      await appendStartedRun(journal, child, childRun);
      await journal.append({ type: 'agent.task.started', sessionId: parent, runId: parentRun,
        payload: { taskId: 'task:child', childRunId: childRun } });
    });
    const preparation = fakeRunPreparation(), attempts = [];
    const service = new SessionService(journal, { async create() { return { composition: {
      provider: noProvider, kernel: emptyKernel(), async dispose() {},
      runPreparation: { ...preparation.port, async release(input) {
        attempts.push(input.sessionId);
        if (input.sessionId === child && attempts.filter(id => id === child).length === 1) throw new Error('fixture_child_busy');
        return preparation.port.release(input);
      } },
    } }; } }, {});
    t.after(() => service.dispose());
    const stop = { schemaVersion: 'achbit.command.v3', type: 'run.cancel', commandId: 'command:stop', sessionId: parent, runId: parentRun };
    assert.equal((await service.submit(stop)).status, 'accepted');
    const beforeRetry = await Promise.all([child, parent].map(id => readEvents(journal, id)));
    for (const history of beforeRetry) {
      assert.equal(history.filter(event => event.type === 'run.runtime.release_failed').length, 1);
      assert.equal(history.some(event => event.type === 'run.settled'), false);
    }
    assert.match(JSON.stringify(beforeRetry[0].at(-1).payload.error), /fixture_child_busy/);
    assert.equal((await service.submit(stop)).status, 'replayed');
    assert.equal(attempts.length, 2, 'replaying the admission must not retry either release');
    assert.deepEqual(await service.activity(), { active: false, keepAwake: false });
    if (!retry) {
      await service.dispose();
      assert.deepEqual(await service.activity(), { active: false, keepAwake: false });
      return;
    }
    assert.equal((await service.submit({ ...stop, commandId: 'command:retry' })).status, 'accepted');
    const [childHistory, parentHistory] = await Promise.all([child, parent].map(id => readEvents(journal, id)));
    assert.deepEqual(childHistory.at(-1).payload, { outcome: 'cancelled' });
    assert.deepEqual(parentHistory.at(-1).payload, settlement);
    assert.equal(parentHistory.filter(event => event.type === 'agent.task.completed').length, 1);
    assert.equal(preparation.prepared.length, 0);
    assert.deepEqual(attempts.toSorted(), [child, child, parent, parent].toSorted());
  });
}

test('cold stop preserves both command and Actor disposal errors', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:two-failures', runId = 'run:two-failures';
  await createSession(journal, sessionId);
  await appendStartedRun(journal, sessionId, runId);
  const commandError = new Error('stop_journal_read_failed'), disposeError = new Error('composition_dispose_failed');
  journal.readCommand = async () => { throw commandError; };
  const service = new SessionService(journal, { async create() { return { composition: {
    provider: noProvider, kernel: emptyKernel(), runPreparation: fakeRunPreparation().port,
    async dispose() { throw disposeError; },
  } }; } });
  t.after(() => service.dispose());
  const cmd = { schemaVersion: 'achbit.command.v3', type: 'run.cancel', commandId: 'command:stop', sessionId, runId };
  const contains = (error, expected) => error === expected
    || error instanceof AggregateError && error.errors.some(part => contains(part, expected));
  await assert.rejects(service.submit(cmd), error => contains(error, commandError) && contains(error, disposeError));
});

test('deletion registers exclusive review sessions and their own children before removing any archive', async t => {
  const journal = new InMemoryCommandJournal();
  const root = 'session:project-center', opinion = 'session:exclusive-opinion', nested = 'session:opinion-child';
  await createSession(journal, root);
  const capabilities = { messaging: false, continuation: false, delegation: false };
  await finishingRun(journal, opinion, 'run:review', async () => {
    await journal.createSession({ sessionId: nested, displayTitle: 'Review assistant', workspaceBindings: [],
      agentContext: { ownerSessionId: opinion, parentSessionId: opinion, parentRunId: 'run:review', parentCallId: 'call:nested', capabilities } });
    await journal.append({ type: 'agent.task.created', sessionId: opinion, runId: 'run:review', callId: 'call:nested',
      payload: { taskId: 'task:nested', agentSessionId: nested, capabilities, createsAgent: true, displayName: 'Review assistant', text: 'Review', delivery: 'async' } });
  });
  const service = new SessionService(journal, { async create() { assert.fail('Deletion must not restore execution'); } });
  t.after(() => service.dispose());
  let busy = true;
  const checks = [];
  journal.prepareFamilyDeletion = async (requestedRoot, ids) => {
    assert.equal(requestedRoot, root);
    checks.push([...ids]);
    if (!ids.includes(opinion)) return [opinion];
    if (busy) throw new Error('session_delete_active_run');
    return [];
  };
  await assert.rejects(service.deleteSession(root, { trackCleanup: true }), /session_delete_active_run/);
  for (const id of [root, opinion, nested]) assert.ok((await readEvents(journal, id)).length);
  busy = false;
  assert.deepEqual(await service.deleteSession(root, { trackCleanup: true }), { deletedSessionIds: [nested, opinion, root] });
  assert.deepEqual(checks, [[root], [nested, opinion, root], [root], [nested, opinion, root]]);
});

test('a lost physical release reply requires confirmation and preserves the original failure', async t => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:release-reply', runId = 'run:release-reply';
  const { runtime, settlement } = await finishingRun(journal, sessionId, runId);
  const requests = [];
  let physicalReleases = 0;
  const actor = actorWith(journal, sessionId, noProvider, emptyKernel(), {
    async prepare() { assert.fail('cleanup must not recreate a runtime'); },
    async release(request) {
      requests.push(request);
      if (!physicalReleases) {
        physicalReleases++;
        throw new Error('release_reply_lost');
      }
      return { kernelCatalogSnapshotRef: request.kernelCatalogSnapshotRef, alreadyReleased: true };
    },
  }, 'release-reply');
  t.after(() => actor.dispose());
  const cancel = { schemaVersion: 'achbit.command.v3', type: 'run.cancel', sessionId, runId, commandId: 'command:stop' };
  assert.equal((await actor.submit(cancel)).status, 'accepted');
  assert.equal((await actor.submit(cancel)).status, 'replayed');
  assert.equal((await actor.snapshot()).run.status, 'releaseFailed');
  assert.equal(requests.length, 1);
  const failed = await readEvents(journal, sessionId);
  assert.equal(failed.at(-1).type, 'run.runtime.release_failed');
  assert.equal(failed.at(-1).payload.error.message, 'release_reply_lost');
  assert.equal(failed.some(event => ['run.runtime.released', 'run.settled'].includes(event.type)), false);

  await actor.submit({ ...cancel, commandId: 'command:confirm-release' });
  const owner = { sessionId, runId, kernelCatalogSnapshotRef: runtime.kernelCatalogSnapshotRef };
  assert.deepEqual(requests, [owner, owner]);
  assert.equal(physicalReleases, 1);
  const confirmed = await readEvents(journal, sessionId);
  assert.deepEqual(confirmed.filter(event => event.type === 'run.runtime.released').map(event => event.payload.alreadyReleased), [true]);
  assert.deepEqual(confirmed.filter(event => event.type === 'run.settled').map(event => event.payload), [settlement]);
});
