import { messagesFromJournal } from '../dist/local-agent/contextComposer.js';
import { projectSessionHistory, projectTranscriptTurn } from '../dist/local-agent/reducer.js';
import test from 'node:test';
import assert from 'node:assert/strict';
import { setTimeout as delay } from 'node:timers/promises';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import { actorWith, createSession, fakeRunPreparation, emptyKernel, workspaceBinding,
  providerEvent, messageCommand, waitForProjection, completedExecutionReply, readEvents } from './local-agent-fixtures.mjs';

const processTool = { toolBindingRef: 'binding:process', name: 'process', description: 'Manage a command',
  origin: 'coreBuiltin',
  availability: 'callable', possibleEffects: ['process'],
  inputSchema: {type: 'object', required: ['action'], properties: {action: {type: 'string'}, input: {type: 'object'}}} };

for (const ending of ['completed', 'cancelled', 'watch-failed', 'conflicting-start', 'conflicting-tool']) test(`managed command: ${ending}`, async t => {
  const stop = ending !== 'completed';
  const watchFailure = ending === 'watch-failed';
  const conflict = ending === 'conflicting-start' ? { startedAt: '1' } : ending === 'conflicting-tool' ? { toolName: 'powershell' } : undefined;
  const journal = new InMemoryCommandJournal();
  const sessionId = `session:managed-${ending}`;
  await createSession(journal, sessionId, [workspaceBinding]);
  let job;
  let wake = () => {};
  let failWatch;
  const watchError = new Error('managed process feed disconnected');
  let calls = 0;
  let closed = false;
  const requests = [];
  const provider = { async *stream(request) {
    requests.push(request);
    if (++calls === 1) yield providerEvent(request.requestId, 'tool.call', {callId: 'process-start', name: 'process',
      input: {action: 'start', tool: 'bash', input: {command: 'build'}}});
    else yield providerEvent(request.requestId, 'text.delta', {text: calls === 2 ? 'Premature answer.' : 'Build result received.'});
    yield providerEvent(request.requestId, 'completed', {});
  }};
  const finish = status => {
    if (!job || job.status !== 'active') return;
    job = {...job, revision: job.revision + 1, status, completedAt: String(Date.now()),
      result: {exitCode: status === 'completed' ? 0 : null, durationMs: 20, timedOut: false},
      ...(status === 'cancelled' ? {error:{code:'tool_execution_cancelled',message:'Cancelled by run owner'}} : {})};
    wake();
  };
  const kernel = emptyKernel({
    async execute(request) {
      job = {jobId: 'job:one', sessionId, runId: request.runId, callId: request.callId, revision: 1,
        toolName: 'bash', command: 'build', targets: ['.'], status: 'active', startedAt: String(Date.now()),
        output: {stdout: 'building\n', stderr: '', stdoutBytes: 9, stderrBytes: 0, truncated: false}};
      wake();
      const reply = completedExecutionReply(request, {job});
      reply.record.preparedEffect.providerRef = 'achbit:processes';
      reply.record.preparedEffect.operation = 'bash';
      reply.record.preparedEffect.logicalTargets = ['.'];
      return reply;
    },
    async readProcesses(request, signal) {
      if (request.cancel) {
        closed = true;
        finish('cancelled');
        if (conflict) return [{ ...job, ...conflict }];
      }
      const changed = () => job && job.runId === request.runId && request.revisions?.[job.jobId] !== job.revision;
      if (request.waitMs && !changed()) {
        await new Promise((resolve, reject) => {
          const release = () => { if (wake === release) wake = () => {}; signal?.removeEventListener('abort', release); resolve(); };
          failWatch = () => { reject(watchError); release(); };
          wake = release; signal?.addEventListener('abort', release, {once:true});
          if (signal?.aborted) release();
        });
      }
      return changed() ? [structuredClone(job)] : [];
    },
  });
  const preparation = fakeRunPreparation({tools: [processTool], contextWindowTokens: 20000});
  const actor = actorWith(journal, sessionId, provider, kernel, preparation.port, `managed-${stop}`);
  t.after(async () => { finish('cancelled'); wake(); await actor.dispose(); });
  const message = messageCommand(sessionId, 'command:start', 'Build with a managed process.');
  await actor.submit(message);
  const active = await waitForProjection(actor, p => p.activities.some(a => a.tool?.process && a.status === 'active'));
  while (calls < 2) await delay(5);
  await delay(50);
  assert.equal(calls, 2, 'waiting for a process does not keep requesting the model');
  assert.equal((await actor.snapshot()).messages.some(m => m.content === 'Premature answer.'), true, 'valid generated text persists while the process still prevents settlement');
  assert.equal((await actor.snapshot()).run.status, 'running');
  if (watchFailure) failWatch();
  else if (stop) await actor.submit({schemaVersion:'achbit.command.v3', type:'run.cancel', commandId:'command:stop', sessionId, runId:active.run.runId});
  else finish('completed');
  if (conflict) {
    await waitForProjection(actor, p => ['releaseFailed', 'cancelled'].includes(p.run?.status));
    const events = await readEvents(journal, sessionId);
    assert.equal(closed, true);
    assert.equal(events.some(e => e.type === 'process.updated' && e.payload.job.status !== 'active'), false);
    assert.deepEqual(preparation.released, []);
    assert.equal(events.at(-1).type, 'run.runtime.release_failed');
    assert.equal(events.at(-1).payload.error.message, 'managed_process_event_invalid');
    return;
  }
  const final = await waitForProjection(actor, p => ['completed','cancelled','failed'].includes(p.run?.status));
  assert.equal(final.run.status, watchFailure ? 'failed' : ending);
  const activity = final.activities.find(a => a.tool?.process);
  assert.equal(activity.status, stop ? 'cancelled' : 'completed');
  assert.equal(activity.liveOutput, undefined);
  assert.equal(activity.tool.process.output.stdout, 'building\n');
  assert.equal(closed, true);
  if (!stop) {
    assert.equal(calls, 3);
    assert.deepEqual(requests[2].messages.slice(0, requests[1].messages.length), requests[1].messages,
      'a process update must append facts without rewriting the previous request');
    const updates = requests[2].messages.slice(requests[1].messages.length)
      .filter(m => m.role === 'user').map(m => JSON.parse(m.content));
    assert.ok(updates.some(m => m.process?.status === 'completed'));
    // Before explicit delivery receipts, the successful main turn and its frozen
    // composition were the two durable halves of the acknowledgement.
    const legacy = (await readEvents(journal, sessionId)).map(event => {
      if (event.type !== 'provider.turn.settled') return event;
      const { processResults, ...payload } = event.payload;
      return { ...event, payload };
    });
    const terminal = legacy.find(e => e.type === 'process.updated' && e.payload.job.status === 'completed');
    const carrier = `process-update:${terminal.eventId}`;
    const request = legacy.find(e => e.type === 'context.composed' && e.payload.messages.some(m => m.contributionId === carrier));
    assert.ok(request);
    const delivery = activities => activities.find(a => a.tool?.process)?.tool.process.delivery;
    assert.equal(delivery(projectSessionHistory(sessionId, legacy).activities), 'sent');
    const facts = await journal.readTranscriptFacts(sessionId);
    const legacyPage = { ...facts,
      events: facts.events.map(e => legacy.find(item => item.sequence === e.sequence)),
      compositions: facts.compositions.map(c => c.providerRequestId === request.payload.providerRequestId
        ? { ...c, processResultContributionIds: [carrier] } : c),
    };
    assert.equal(delivery(projectTranscriptTurn(sessionId, legacyPage).content.activities), 'sent');
    const headerOnly = { ...legacyPage, compositions: facts.compositions };
    assert.equal(delivery(projectTranscriptTurn(sessionId, headerOnly).content.activities), undefined,
      'a closed run without delivery evidence must not promise a future model turn');
    const checkpoint = { type: 'context.compacted', sessionId, runId: terminal.runId, sequence: legacy.at(-1).sequence + 1,
      payload: { compactionId: 'checkpoint:after-job', coveredThroughSequence: legacy.at(-1).sequence, summary: 'Worker finished.' } };
    assert.equal(messagesFromJournal([...legacy, checkpoint], terminal.runId, [workspaceBinding])
      .some(m => m.contributionId === carrier), false, 'compaction must not send an acknowledged legacy result again');
  }
  const updates = (await readEvents(journal,sessionId)).filter(e => e.type === 'process.updated');
  assert.equal(updates.filter(e => e.payload.job.status !== 'active').length,1);
  assert.equal(preparation.released.length,1);
  if (watchFailure) {
    const settled = (await readEvents(journal, sessionId)).find(e => e.type === 'run.settled');
    assert.equal(settled.payload.error.message, watchError.message);
    const reply = await actor.submit(messageCommand(sessionId, 'command:next', 'Continue after the failed run.'));
    assert.equal(reply.status, 'accepted');
    await waitForProjection(actor, p => p.run?.runId !== active.run.runId && p.run?.status === 'completed');
    assert.equal(preparation.released.length, 2);
  }
});

function activeJobReply(request) {
  const job = { jobId: 'job:question', sessionId: request.sessionId, runId: request.runId, callId: request.callId, revision: 1,
    toolName: 'bash', command: 'prepare', targets: ['.'], status: 'active', startedAt: String(Date.now()),
    output: { stdout: '', stderr: '', stdoutBytes: 0, stderrBytes: 0, truncated: false } };
  const reply = completedExecutionReply(request, { job });
  reply.record.preparedEffect.providerRef = 'achbit:processes';
  reply.record.preparedEffect.operation = 'bash';
  reply.record.preparedEffect.logicalTargets = ['.'];
  return { job, reply };
}

test('managed process feed failure during a question settles the run and accepts the next input', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:waiting-process-failure';
  await createSession(journal, sessionId, [workspaceBinding]);
  const watchError = new Error('waiting process feed disconnected');
  let failWatch, job, calls = 0, closures = 0;
  const preparation = fakeRunPreparation({ tools: [processTool], contextWindowTokens: 20000 });
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    if (++calls === 1) yield providerEvent(request.requestId, 'tool.call', { callId: 'process:start', name: 'process', input: { action: 'start', tool: 'bash', input: { command: 'prepare' } } });
    else if (calls === 2) yield providerEvent(request.requestId, 'tool.call', { callId: 'native:question', name: 'interaction_request',
      input: { kind: 'question', prompt: 'Choose the next action.', allowFreeform: true } });
    else yield providerEvent(request.requestId, 'text.delta', {text: 'Next run completed.'});
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel({ async execute(request) { const started = activeJobReply(request); job = started.job; return started.reply; },
    async readProcesses(request, signal) {
    if (request.cancel) { closures++; job = { ...job, revision: job.revision + 1, status: 'cancelled', completedAt: String(Date.now()), error: { code: 'tool_execution_cancelled', message: 'Cancelled' } }; }
    const changed = () => job && job.runId === request.runId && request.revisions?.[job.jobId] !== job.revision;
    if (request.waitMs && !changed() && !signal.aborted) await new Promise((resolve, reject) => {
      const stop = () => { signal.removeEventListener('abort', stop); resolve(); };
      signal.addEventListener('abort', stop, { once: true });
      failWatch = () => { reject(watchError); stop(); };
    });
    return changed() ? [structuredClone(job)] : [];
  } }), preparation.port, 'waiting-process-failure');
  t.after(() => actor.dispose());
  const message = messageCommand(sessionId, 'command:start', 'Ask before the next step.');
  await actor.submit(message);
  const waiting = await waitForProjection(actor, p => p.run?.status === 'waiting');
  failWatch();
  await waitForProjection(actor, p => p.run?.status === 'failed');
  assert.equal(closures, 1);
  assert.equal(preparation.released.length, 1);
  const settled = (await readEvents(journal, sessionId)).find(e => e.type === 'run.settled');
  assert.equal(settled.payload.error.message, watchError.message);
  assert.equal((await actor.submit(messageCommand(sessionId, 'command:next', 'Continue.'))).status, 'accepted');
  await waitForProjection(actor, p => p.run?.runId !== waiting.run.runId && p.run?.status === 'completed');
  assert.equal(preparation.released.length, 2);
});

test('Actor disposal releases its composition when managed process closure fails and preserves both errors', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:dispose-process-failure';
  await createSession(journal, sessionId, [workspaceBinding]);
  const closeError = new Error('Managed process closure failed.');
  const compositionError = new Error('Composition disposal failed.');
  let compositionDisposals = 0, disposed = false, job, calls = 0;
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    if (++calls === 1) yield providerEvent(request.requestId, 'tool.call', { callId: 'process:start', name: 'process', input: { action: 'start', tool: 'bash', input: { command: 'prepare' } } });
    else yield providerEvent(request.requestId, 'tool.call', { callId: 'native:question', name: 'interaction_request',
      input: { kind: 'question', prompt: 'Choose the next action.', allowFreeform: true } });
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel({ async execute(request) { const started = activeJobReply(request); job = started.job; return started.reply; },
    async readProcesses(request, signal) {
    if (request.cancel) throw closeError;
    const changed = () => job && request.revisions?.[job.jobId] !== job.revision;
    if (request.waitMs && !changed() && !signal.aborted) await new Promise(resolve => signal.addEventListener('abort', resolve, { once: true }));
    return changed() ? [structuredClone(job)] : [];
  } }), fakeRunPreparation({ tools: [processTool], contextWindowTokens: 20000 }).port,
  'dispose-process-failure', () => { compositionDisposals++; throw compositionError; });
  t.after(async () => { if (!disposed) await actor.dispose(); });
  const message = messageCommand(sessionId, 'command:start', 'Ask before the next step.');
  await actor.submit(message);
  await waitForProjection(actor, projection => projection.run?.status === 'waiting');
  disposed = true;
  await assert.rejects(actor.dispose(), error => {
    assert.ok(error instanceof AggregateError);
    assert.equal(error.message, 'session_actor_dispose_failed');
    assert.deepEqual(error.errors, [closeError, compositionError]);
    return true;
  });
  assert.equal(compositionDisposals, 1);
});


test('background progress stays in the journal and only terminal results enter ordinary model turns', () => {
  const events = [], sessionId = 'session:process-heartbeat', runId = 'run:process-heartbeat';
  const add = (type, payload) => events.push({ type, payload, sessionId, runId,
    eventId: `event:${events.length + 1}`, sequence: events.length + 1, occurredAt: '2026-10-26T00:00:00Z' });
  let job = { jobId: 'job:heartbeat', sessionId, runId, callId: 'call:heartbeat', revision: 1,
    toolName: 'bash', command: 'build', targets: ['.'], status: 'active', startedAt: '1',
    output: { stdout: '', stderr: '', stdoutBytes: 0, stderrBytes: 0, truncated: false } };
  const freeze = contributions => {
    const seen = new Set(events.filter(event => event.type === 'context.composed')
      .flatMap(event => event.payload.modelView.additions.map(value => value.contributionId)));
    add('context.composed', { purpose: 'agent', modelView: { throughSequence: events.length,
      additions: structuredClone(contributions.filter(value => !seen.has(value.contributionId))) } });
  };
  const render = () => messagesFromJournal(events, runId, []);
  add('process.updated', { job });
  const initial = render();
  assert.equal(initial.length, 0, 'an active snapshot is not an unsolicited model message');
  freeze(initial);
  job = { ...job, revision: 2 };
  add('process.updated', { job });
  assert.deepEqual(render(), initial, 'a heartbeat-only revision does not append a user message');
  freeze(render());
  job = { ...job, revision: 3, lastOutputAt: '2', output: { ...job.output, stdout: 'compiled 1 file', stdoutBytes: 15 } };
  add('process.updated', { job });
  const progress = render();
  assert.deepEqual(progress, initial, 'changed stdout is also omitted during independent work');
  freeze(progress);
  job = { ...job, revision: 4 };
  add('process.updated', { job });
  add('message.committed', { messageId: 'message:user', role: 'user', content: 'Please also report the compiler version.' });
  const withInput = render();
  assert.equal(withInput.length, 1, 'real user input remains present while the duplicate process update is omitted');
  assert.equal(withInput.at(-1).message.content, 'Please also report the compiler version.');
  freeze(withInput);
  job = { ...job, revision: 5, status: 'failed', completedAt: '3',
    error: { code: 'build_failed', message: 'Compiler exited with status 1.' }, result: { exitCode: 1, durationMs: 2000, timedOut: false } };
  add('process.updated', { job });
  const failed = render();
  assert.equal(failed.length, 2);
  assert.equal(JSON.parse(failed.at(-1).message.content).process.status, 'failed');
  assert.equal(JSON.parse(failed.at(-1).message.content).process.error.message, 'Compiler exited with status 1.');
  freeze(failed);
  add('process.updated', { job: { ...job, revision: 6 } });
  assert.deepEqual(render(), failed, 'a terminal heartbeat does not erase or repeat the failure');
  assert.equal(events.filter(event => event.type === 'process.updated').length, 6, 'all canonical heartbeat facts remain in the journal');
});

test('previously delivered active snapshots are retained in the frozen model view', () => {
  const message = {role:'user',content:JSON.stringify({type:'process.updated',process:{jobId:'old-job',status:'active',output:{stdout:'previously delivered'}}})};
  const previous = {contributionId:'process-update:old', contributionKind:'journalMessages', label:'Managed process update', sourceSequence:1,message};
  const events = [{type:'context.composed',runId:'run:legacy',sequence:2,payload:{purpose:'agent',modelView:{throughSequence:1,additions:[previous]}}}];
  assert.deepEqual(messagesFromJournal(events,'run:legacy',[]).map(c => c.message),[message]);
});

test('a terminal result that arrives before the next model request supersedes its pending wait review', () => {
  const sessionId = 'session:deadline', runId = 'run:deadline';
  const job = {jobId: 'job:deadline', sessionId, runId, callId: 'call:start', revision: 1,
    toolName: 'bash', command: 'build', targets: ['.'], status: 'active', startedAt: '1',
    output: {stdout: '', stderr: '', stdoutBytes: 0, stderrBytes: 0, truncated: false}};
  const fact = (sequence, type, payload) => ({sequence, eventId: `event:${sequence}`, sessionId, runId, type, payload});
  const events = [
    fact(1, 'process.updated', {job}),
    fact(2, 'process.wait.changed', {phase: 'review', waitId: 'wait:build', jobIds: [job.jobId],
      startedAt: 1, reviewAt: 120001, reviewed: true, afterSequence: 1}),
  ];
  const atReview = messagesFromJournal(events, runId, []);
  assert.deepEqual(JSON.parse(atReview[0].message.content), { jobs: [{ jobId: job.jobId, status: 'active' }] });
  const terminal = {job: {...job, revision: 2, status: 'completed', completedAt: '120002'}};
  const compose = facts => messagesFromJournal(facts, runId, []).map(item => Object.keys(JSON.parse(item.message.content))[0]);
  assert.deepEqual(compose([...events, fact(3, 'process.updated', terminal)]), ['process']);
  assert.deepEqual(compose([...events, fact(3, 'context.composed', {purpose: 'agent',
    modelView: {throughSequence: 2, additions: atReview}}), fact(4, 'process.updated', terminal)]),
  ['jobs', 'process'], 'a review already delivered remains part of model history');
});

test('a background Shell result keeps its recovery path when Session clips the visible tail', () => {
  const fullOutput = { stdout: { path: '/archive/job.stdout', bytes: 2100 } };
  const output = text => ({ stdout: text, stderr: '', stdoutBytes: text.length, stderrBytes: 0, truncated: false });
  const result = stdout => {
    const job = { jobId: 'job:tail', revision: 2, sessionId: 'session:tail', runId: 'run:tail', callId: 'call:tail',
      toolName: 'bash', command: 'build', status: 'completed', startedAt: '1', completedAt: '2', output: output(stdout),
      result: { command: 'build', exitCode: 0, truncated: false, fullOutput } };
    const event = { sequence: 1, eventId: 'event:one', sessionId: job.sessionId, runId: job.runId, type: 'process.updated', payload: { job } };
    return JSON.parse(messagesFromJournal([event], job.runId, [])[0].message.content).process;
  };
  const clipped = result('x'.repeat(2100));
  assert.equal(clipped.truncated, true);
  assert.equal(clipped.stdout.length, 2000);
  assert.deepEqual(clipped.fullOutput, fullOutput);
  assert.equal(result('done').fullOutput, undefined);
});
