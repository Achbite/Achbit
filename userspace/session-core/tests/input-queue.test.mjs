import test from 'node:test';
import { reduceSession, emptySessionState, projectSession } from '../dist/index.js';
import {
  runtimeSnapshot, createSession, workspaceBinding, fakeRunPreparation, emptyKernel,
  failedExecutionReply, actorWith, providerEvent, jsonMessagePayload, messageCommand, waitUntil,
  waitForProjection, readEvents, completedExecutionReply,
} from './local-agent-fixtures.mjs';
import assert from 'node:assert/strict';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';


test('browser authorization scope survives reducer snapshots and projection copies', () => {
  const sessionId = 'session:browser-scope';
  const event = { type: 'approval.requested', sessionId, runId: 'run:browser', callId: 'call:browser',
    eventId: 'event:browser', sequence: 3, occurredAt: '2026-09-16T00:00:00Z',
    payload: { approvalId: 'approval:browser', preview: {
      summary: 'Use the internal browser', effects: ['external'], logicalTargets: ['browser:preview-1'], authorizationScope: 'sessionBrowser',
    } },
  };
  const input = reduceSession(emptySessionState(sessionId), { ...event, type: 'message.committed', sequence: 1, eventId: 'event:input',
    payload: { messageId: 'message:input', role: 'user', content: 'Test the browser', filesystemReferences: [], pluginSelections: [] },
  });
  const running = reduceSession(input, { ...event, type: 'run.started', sequence: 2, eventId: 'event:start',
    payload: { inputMessageId: 'message:input', workspaceBindings: [], runtimeSnapshot: runtimeSnapshot('run:browser') },
  });
  const state = reduceSession(running, event);
  const projected = projectSession(state);
  assert.equal(projected.pendingApproval.preview.authorizationScope, 'sessionBrowser');
  projected.pendingApproval.preview.effects.push('network');
  assert.deepEqual(state.pendingApproval.preview.effects, ['external']);
  const resolved = reduceSession(state, { ...event, type: 'approval.resolved', sequence: 4, eventId: 'event:allow',
    payload: { approvalId: 'approval:browser', commandId: 'command:allow', authorityId: 'authority:browser', decision: 'allow' },
  });
  assert.equal(projectSession(resolved).pendingApproval, null);
  assert.equal(projectSession(resolved).activities.find((activity) => activity.kind === 'approval').status, 'completed');
  const denied = reduceSession(state, { ...event, type: 'approval.resolved', sequence: 4, eventId: 'event:deny',
    payload: { approvalId: 'approval:browser', commandId: 'command:deny', authorityId: 'authority:denied', decision: 'deny' },
  });
  assert.equal(projectSession(denied).activities.find((activity) => activity.kind === 'approval').status, 'denied');
  assert.equal(state.pendingApproval.preview.authorizationScope, 'sessionBrowser');
});

test('queued input joins the same run after complete tool results and keeps late input before settlement', async (t) => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:queued-turns';
  await createSession(journal, sessionId, [workspaceBinding]);
  const preparation = fakeRunPreparation({ tools: [{
    toolBindingRef: 'binding:queued-read', name: 'fs.read', description: 'Read a file.',
    inputSchema: { type: 'object', required: ['path'], properties: { path: { type: 'string' } } },
    possibleEffects: ['workspaceRead'], availability: 'callable', origin: 'coreBuiltin',
  }] });
  let releaseProvider, releaseTool, releaseAnswer;
  const providerReady = new Promise((resolve) => { releaseProvider = resolve; });
  const toolReady = new Promise((resolve) => { releaseTool = resolve; });
  const answerReady = new Promise((resolve) => { releaseAnswer = resolve; });
  const requests = [];
  let toolStarted = false;
  let cancellations = 0;
  const originalError = { code: 'file_not_found', message: 'The requested file is missing.' };
  const kernel = emptyKernel({
    async execute(request) {
      toolStarted = true;
      await toolReady;
      return failedExecutionReply(request, null, originalError);
    },
    async cancel() { cancellations += 1; throw new Error('queued_input_must_not_cancel'); },
  });
  const actor = actorWith(journal, sessionId, { async *stream(request, signal) {
    requests.push(structuredClone(request));
    if (requests.length === 1) {
      await providerReady;
      assert.equal(signal.aborted, false);
      yield providerEvent(request.requestId, 'tool.call', {
        callId: 'provider-call:queued-read', name: request.tools.find((tool) => tool.inputSchema.properties?.path).name,
        input: { workspace: 'primary', path: 'missing.txt' },
      });
    } else {
      if (requests.length === 2) {
        const toolIndex = request.messages.findIndex((message) => message.role === 'tool');
        const firstInput = request.messages.findIndex((message) => message.content === 'First supplement.');
        const secondInput = request.messages.findIndex((message) => message.content === 'Second supplement.');
        assert.ok(toolIndex >= 0 && firstInput > toolIndex && secondInput > firstInput);
        assert.deepEqual(jsonMessagePayload(request.messages[toolIndex]).error, originalError);
        await answerReady;
      } else {
        assert.equal(requests.length, 3);
        assert.equal(request.messages.at(-1).content, 'Last supplement.');
      }
      yield providerEvent(request.requestId, 'assistant.message', {
        messageId: `answer:${requests.length}`, content: `Answer ${requests.length}.`,
      });
    }
    yield providerEvent(request.requestId, 'completed', {});
  } }, kernel, preparation.port, 'queued-turns');
  t.after(async () => { releaseProvider(); releaseTool(); releaseAnswer(); await actor.dispose(); });
  await actor.submit(messageCommand(sessionId, 'command:queue-start', 'Read the file.'));
  await waitUntil(() => requests.length === 1, 'initial Provider turn');
  const runId = (await actor.snapshot()).run.runId;
  const first = messageCommand(sessionId, 'command:queue-first', 'First supplement.');
  assert.equal((await actor.submit(first)).status, 'accepted');
  assert.equal((await actor.submit(first)).status, 'replayed');
  releaseProvider();
  await waitUntil(() => toolStarted, 'executing tool');
  await actor.submit(messageCommand(sessionId, 'command:queue-second', 'Second supplement.'));
  const queued = await actor.snapshot();
  assert.deepEqual(queued.queuedInputs.map((input) => input.text), ['First supplement.', 'Second supplement.']);
  assert.equal(queued.messages.some((message) => message.content === first.text), false);
  const changedRuntime = await actor.submit({ ...messageCommand(sessionId, 'command:queue-model', 'Keep my draft.'), profileId: 'profile:other' });
  assert.equal(changedRuntime.status, 'rejected');
  assert.equal(changedRuntime.error.code, 'queued_input_runtime_change');
  releaseTool();
  await waitUntil(() => requests.length === 2, 'next Provider sees complete tool and queued input');
  await actor.submit(messageCommand(sessionId, 'command:queue-last', 'Last supplement.'));
  releaseAnswer();
  const completed = await waitForProjection(actor, (value) => value.run?.status === 'completed');
  assert.equal(completed.run.runId, runId);
  assert.deepEqual(completed.queuedInputs, []);
  assert.equal(preparation.prepared.length, 1);
  assert.equal(cancellations, 0);
  const tool = completed.activities.find((activity) => activity.kind === 'tool').tool;
  assert.deepEqual(tool.error, originalError);
  tool.error.message = 'Shell-local edit';
  assert.deepEqual((await actor.snapshot()).activities.find((activity) => activity.kind === 'tool').tool.error, originalError);
  const events = await readEvents(journal, sessionId);
  assert.equal(events.filter((event) => event.type === 'run.started').length, 1);
  assert.equal(events.filter((event) => event.type === 'input.queued').length, 3);
  // Every event can advance from a frozen prior state. Sharing historical facts
  // must never mutate an earlier replay result or leak through public projection.
  const freeze = (value) => {
    if (!value || typeof value !== 'object' || Object.isFrozen(value)) return;
    Object.values(value).forEach(freeze);
    Object.freeze(value);
  };
  let state = emptySessionState(sessionId);
  for (const event of events) { freeze(state); state = reduceSession(state, event); }
  assert.deepEqual(projectSession(state), await actor.snapshot());
});

test('request-boundary refresh retains the starting selection when another tool is queued', async (t) => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:selected-boundaries';
  await createSession(journal, sessionId, [workspaceBinding]);
  const preparation = fakeRunPreparation({ tools: [{
    toolBindingRef:'binding:selection-read',name:'fs.read',description:'Read a file.',
    inputSchema:{type:'object',required:['path'],properties:{path:{type:'string'}}},
    possibleEffects:['workspaceRead'],availability:'callable',origin:'coreBuiltin',
  }] });
  const first = {selectionId:'selection:first',uri:'plugin://first@local',label:'First'};
  const second = {selectionId:'selection:second',uri:'plugin://second@local',label:'Second'};
  let finishTool;
  const gate = new Promise(resolve=>{finishTool=resolve;});
  let toolStarted=false, requests=0;
  const kernel=emptyKernel({async execute(request){
    toolStarted=true;await gate;return completedExecutionReply(request,{content:'Read complete.'});
  }});
  const actor=actorWith(journal,sessionId,{async *stream(request){
    if(++requests===1) yield providerEvent(request.requestId,'tool.call',{
      callId:'provider-call:selection-read',name:request.tools.find(tool=>tool.inputSchema.properties?.path).name,
      input:{workspace:'primary',path:'README.md'},
    });
    else yield providerEvent(request.requestId,'assistant.message',{messageId:'answer:selection',content:'Done.'});
    yield providerEvent(request.requestId,'completed',{});
  }},kernel,preparation.port,'selected-boundaries');
  t.after(async()=>{finishTool();await actor.dispose();});
  await actor.submit({...messageCommand(sessionId,'command:selection-start','Read.'),pluginSelections:[first]});
  await waitUntil(()=>toolStarted,'tool executing');
  assert.deepEqual(preparation.prepared.at(-1).pluginSelections,[first]);
  await actor.submit({...messageCommand(sessionId,'command:selection-next','Use Second too.'),pluginSelections:[second]});
  finishTool();
  await waitForProjection(actor,value=>value.run?.status==='completed');
  assert.equal(requests,2);
  assert.deepEqual(preparation.prepared.at(-1).pluginSelections,[first,second]);
  assert.equal(preparation.prepared.at(-1).runId,preparation.prepared[0].runId);
});

test('waiting input stays separate from the decision and explicit cancel retains unconsumed text', async (t) => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:queued-decision';
  await createSession(journal, sessionId);
  const preparation = fakeRunPreparation();
  const requests = [];
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    requests.push(request);
    yield providerEvent(request.requestId, 'tool.call', {
      callId: `question:${requests.length}`, name: request.tools.find((tool) => tool.inputSchema.properties?.prompt).name,
      input: { kind: 'question', prompt: 'Which option?', allowFreeform: true },
    });
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel(), preparation.port, 'queued-decision');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:decision-start', 'Ask a question.'));
  const waiting = await waitForProjection(actor, (value) => value.pendingInteraction !== null);
  await actor.submit(messageCommand(sessionId, 'command:decision-supplement', 'Additional context.'));
  const pending = await actor.snapshot();
  assert.deepEqual(pending.pendingInteraction, waiting.pendingInteraction);
  assert.equal(pending.queuedInputs[0].status, 'queued');
  assert.equal(requests.length, 1);
  await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'interaction.respond',
    commandId: 'command:decision-response', sessionId, runId: waiting.run.runId,
    interactionId: waiting.pendingInteraction.interactionId, response: 'Option A.' });
  const nextWaiting = await waitForProjection(actor, (value) => value.pendingInteraction?.interactionId !== waiting.pendingInteraction.interactionId && value.pendingInteraction !== null);
  assert.equal(requests.length, 2);
  const messages = requests[1].messages;
  assert.ok(messages.findIndex((message) => message.role === 'tool') < messages.findIndex((message) => message.content === 'Additional context.'));
  assert.deepEqual(nextWaiting.queuedInputs, []);
  await actor.submit(messageCommand(sessionId, 'command:decision-cancelled-input', 'Do not lose this text.'));
  await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'run.cancel',
    commandId: 'command:decision-cancel', sessionId, runId: nextWaiting.run.runId });
  const cancelled = await actor.snapshot();
  assert.equal(cancelled.run.status, 'cancelled');
  assert.deepEqual(cancelled.queuedInputs.map(({ text, status }) => ({ text, status })), [{ text: 'Do not lose this text.', status: 'notApplied' }]);
  const events = await readEvents(journal, sessionId);
  assert.equal(events.some((event) => event.type === 'input.accepted' && event.payload.commandId === 'command:decision-cancelled-input'), false);
  assert.equal(requests.length, 2);
  const delayed = await actor.submit({ ...messageCommand(sessionId, 'command:late-after-cancel', 'Delayed queued input.'), runId: nextWaiting.run.runId });
  assert.equal(delayed.status, 'rejected');
  assert.equal(delayed.error.code, 'queued_input_run_unavailable');
  assert.equal((await actor.snapshot()).run.runId, nextWaiting.run.runId);
  await actor.submit(messageCommand(sessionId, 'command:decision-new-run', 'Start a separate task.'));
  const newRun = await waitForProjection(actor, (value) => value.pendingInteraction !== null);
  assert.notEqual(newRun.run.runId, nextWaiting.run.runId);
  assert.equal(requests[2].messages.some((message) => message.content === 'Do not lose this text.'), false);
  assert.equal(newRun.queuedInputs[0].status, 'notApplied');
  const { projectTranscriptFacts } = await import('../dist/local-agent/reducer.js');
  const tail = projectTranscriptFacts(sessionId, await journal.readTranscriptFacts(sessionId));
  assert.equal(tail.revision, newRun.revision);
  assert.deepEqual(tail.current.queuedInputs, newRun.queuedInputs);
  assert.equal(tail.current.run.runId, newRun.run.runId);
  const stale = await actor.submit({ ...messageCommand(sessionId, 'command:late-during-new-run', 'Stale queued input.'), runId: nextWaiting.run.runId });
  assert.equal(stale.status, 'rejected');
  assert.equal(stale.error.code, 'queued_input_run_unavailable');
  assert.equal((await actor.snapshot()).queuedInputs.length, 1);
  await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'run.cancel',
    commandId: 'command:decision-new-cancel', sessionId, runId: newRun.run.runId });
});
