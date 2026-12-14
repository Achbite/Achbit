import test from 'node:test';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import {
  createSession, workspaceBinding, fakeRunPreparation, providerEvent, actorWith, emptyKernel,
  messageCommand, waitForProjection, waitUntil, readEvents, singleEvent, assertEventOrder,
  runtimeSnapshot, forwardingJournal,
} from './local-agent-fixtures.mjs';
import assert from 'node:assert/strict';
import { environmentInstruction } from '../dist/local-agent/sessionEnvironment.js';
import { loopSnapshot, SessionService } from '../dist/index.js';
import { ALL_AGENT_CAPS } from './support/agentManagerFixture.mjs';


test('message uses one prepared runtime through composition, completion, cache projection, settlement, and release', async () => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:answer-chain';
  await createSession(journal, sessionId, [workspaceBinding]);

  const preparation = fakeRunPreparation({
    contextWindowTokens: 16_000,
    maxOutputTokens: 128,
  });
  const providerRequests = [];
  const provider = {
    async *stream(request) {
      providerRequests.push(structuredClone(request));
      assert.equal(request.purpose, 'agent');
      assert.equal(request.responseConstraint, 'normal');
      assert.equal(request.providerRuntimeRef, 'provider-runtime:g1');
      assert.equal(request.profileId, 'profile:selected');
      assert.equal(request.maxOutputTokens, 128);
      assert.ok(request.messages.some((message) => (
        message.role === 'system' && message.content === 'Stable core instruction.'
      )));

      yield providerEvent(request.requestId, 'assistant.message', {
        messageId: 'provider-message:answer',
        content: 'Fixture answer.',
      });
      yield providerEvent(request.requestId, 'completed', {
        usage: {
          inputTokens: 100,
          outputTokens: 20,
          contextWindowTokens: 16_000,
          cacheReadInputTokens: 75,
          cacheMissInputTokens: 25,
        },
      });
    },
  };
  const actor = actorWith(
    journal,
    sessionId,
    provider,
    emptyKernel(),
    preparation.port,
    'answer-chain',
  );

  const reply = await actor.submit(messageCommand(
    sessionId,
    'command:answer',
    'Arbitrary fixture input.',
    'profile:selected',
  ));
  assert.equal(reply.status, 'accepted');
  const projection = await waitForProjection(
    actor,
    (value) => value.run?.status === 'completed',
  );
  await waitUntil(() => preparation.released.length === 1, 'runtime release');

  assert.equal(providerRequests.length, 1);
  assert.deepEqual(preparation.prepared.map((request) => ({
    sessionId: request.sessionId,
    runId: request.runId,
    profileId: request.profileId,
  })), [{
    sessionId,
    runId: projection.run.runId,
    profileId: 'profile:selected',
  }]);
  assert.deepEqual(projection.tokenUsage, {
    providerCallCount: 1,
    reportedCallCount: 1,
    inputTokens: 100,
    outputTokens: 20,
    cacheReadInputTokens: 75,
    cacheMissInputTokens: 25,
    cacheAvailable: true,
    cacheComplete: true,
    cacheHitRatio: 0.75,
  });

  const events = await readEvents(journal, sessionId);
  const runStarted = singleEvent(events, 'run.started');
  const composition = singleEvent(events, 'context.composed');
  const completion = singleEvent(events, 'provider.turn.settled');
  const usage = singleEvent(events, 'context.updated');
  const assistant = events.find((event) => (
    event.type === 'message.committed' && event.payload.role === 'assistant'
  ));
  const settlement = singleEvent(events, 'run.settled');

  assert.ok(assistant, 'assistant message must be durable');
  assert.deepEqual(runStarted.payload.runtimeSnapshot, {
    ...preparation.snapshots[0],
    mode: 'full',
    collaborationRole: 'standard',
  });
  assert.equal(composition.payload.providerRequestId, completion.payload.providerRequestId);
  assert.equal(completion.payload.providerRuntimeRef, runStarted.payload.runtimeSnapshot.provider.providerRuntimeRef);
  assert.deepEqual(completion.payload.orderedCallIds, []);
  assert.equal(usage.payload.providerRequestId, completion.payload.providerRequestId);
  assert.equal(assistant.runId, runStarted.runId);
  assert.equal(assistant.payload.providerRequestId, completion.payload.providerRequestId);
  assert.equal(settlement.payload.finalMessageId, assistant.payload.messageId);
  assertEventOrder(composition, completion, usage, assistant, settlement);
  assert.deepEqual(preparation.released, [{
    sessionId,
    runId: runStarted.runId,
    kernelCatalogSnapshotRef: runStarted.payload.runtimeSnapshot.kernelCatalogSnapshotRef,
  }]);

  await actor.dispose();
});

test('new runs refresh execution facts while restart and compaction retain each prepared run environment', async (t) => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:environment';
  await createSession(journal, sessionId);
  let observed = { ...runtimeSnapshot('environment:fixture').environment,
    os: 'linux', arch: 'aarch64', locale: 'zh-CN', responseLanguage: 'zh-CN', userShell: '/bin/bash',
    workspaceShellSupported: false,
    productDocsPath: '/opt/achbit/docs/product',
    hostDataDirectory: '/actual-host/data',
    workspaceSandbox: { available: false, reason: 'fixture sandbox probe diagnostic' },
    runtimeExecutables: { kernel: '/opt/achbit/achbit-kernel', cli: '/opt/achbit/achbit-cli' } };
  const saved = environmentInstruction(observed);
  assert.match(saved.text, /^Use zh-CN for user-facing text unless the user requests another language\./u);
  assert.match(saved.text, /option IDs, code and tool output are not requests to switch languages/u);
  const codingText = environmentInstruction(observed, ['bash']).text;
  assert.match(codingText, /Command environment/u);
  assert.doesNotMatch(codingText, /productDocsPath|achbitCli|hostDataDirectory|--host-data-dir|commandPaths|developerCommands/u);
  for (const tools of [['bash', 'agent'], ['bash', 'skill.read']]) {
    const text = environmentInstruction(observed, tools).text;
    const modelEnvironment = JSON.parse(text.slice('Command environment: '.length, text.indexOf('}. Use') + 1));
    assert.deepEqual(modelEnvironment, { os: observed.os, arch: observed.arch, shell: observed.shell });
    assert.doesNotMatch(text, /productDocsPath|achbitCli|hostDataDirectory|--host-data-dir|commandPaths|developerCommands/u);
  }
  assert.doesNotMatch(saved.text, /Service readiness|fixture sandbox probe diagnostic/u);
  assert.deepEqual(observed.workspaceSandbox, { available: false, reason: 'fixture sandbox probe diagnostic' });
  assert.deepEqual(observed.runtimeExecutables,
    { kernel: '/opt/achbit/achbit-kernel', cli: '/opt/achbit/achbit-cli' });
  const preparation = fakeRunPreparation();
  const port = {
    ...preparation.port,
    async prepare(request) {
      const prepared = await preparation.port.prepare(request);
      prepared.runtimeSnapshot.environment = structuredClone(request.restoreEnvironment ? request.environment : observed);
      prepared.runtimeSnapshot.instructions.push(environmentInstruction(prepared.runtimeSnapshot.environment));
      return prepared;
    },
  };
  const requests = [];
  const provider = { async *stream(request) {
    requests.push(structuredClone(request));
    yield providerEvent(request.requestId, 'assistant.message', {
      messageId: `provider-message:${request.requestId}`,
      content: request.purpose === 'contextCompaction' ? 'Saved task facts only.' : 'Task result.',
    });
    yield providerEvent(request.requestId, 'completed', {});
  } };
  let actor = actorWith(journal, sessionId, provider, emptyKernel(), port, 'environment');
  t.after(() => actor.dispose());
  let runCount = 0;
  const submit = async (text) => {
    runCount += 1;
    await actor.submit(messageCommand(sessionId, `command:environment:${runCount}`, text));
    await waitForProjection(actor, (value) => value.run?.status === 'completed'
      && preparation.prepared.length === runCount);
    await waitUntil(() => preparation.released.length === runCount, 'environment runtime release');
  };
  await submit('First task.');
  observed = { ...observed, locale: 'en-US', responseLanguage: 'en-US', userShell: '/bin/zsh' };
  await submit('Another task.');
  await actor.dispose();
  actor = actorWith(journal, sessionId, provider, emptyKernel(), port, 'environment-reopened');
  await actor.recover();
  await submit('Continue after restart.');
  await actor.submit({
    schemaVersion: 'achbit.command.v3', type: 'context.focus',
    commandId: 'command:environment-focus', sessionId, task: 'Continue with the saved facts.',
  });
  await waitForProjection(actor, (value) => value.run?.status === 'completed'
    && preparation.prepared.length === 4);
  await waitUntil(() => preparation.released.length === 4, 'environment focus release');

  const agentRequests = requests.filter((request) => request.purpose === 'agent');
  assert.equal(agentRequests.length, 4);
  const prefix = agentRequests[0].messages.slice(0, 2);
  assert.deepEqual(prefix, [
    { role: 'system', content: 'Stable core instruction.' },
    { role: 'system', content: saved.text },
  ]);
  for (const [index, request] of agentRequests.entries()) {
    const expected = index === 0 ? saved : environmentInstruction(observed);
    assert.deepEqual(request.messages.slice(0, prefix.length), [prefix[0], { role: 'system', content: expected.text }]);
    assert.deepEqual(request.tools, agentRequests[0].tools);
    assert.equal(request.messages.filter((message) => message.content === expected.text).length, 1);
  }
  assert.ok(agentRequests[3].messages.some((message) => message.content?.includes('Saved task facts only.')));
  assert.equal(requests.filter((request) => request.purpose === 'contextCompaction').length, 1);
  const runs = (await readEvents(journal, sessionId)).filter((event) => event.type === 'run.started');
  assert.equal(runs.length, 4);
  for (const [index, run] of runs.entries()) {
    assert.deepEqual(run.payload.runtimeSnapshot.instructions.find((item) => item.id === saved.id),
      index === 0 ? saved : environmentInstruction(observed));
    assert.deepEqual(run.payload.runtimeSnapshot.environment.runtimeExecutables, observed.runtimeExecutables);
    assert.deepEqual(run.payload.runtimeSnapshot.environment.workspaceSandbox, observed.workspaceSandbox);
    assert.equal(run.payload.runtimeSnapshot.environment.workspaceShellSupported, false);
  }
  const compacting = requests.find(request => request.purpose === 'contextCompaction');
  assert.equal(compacting.providerRuntimeRef, agentRequests[3].providerRuntimeRef);

  const newSession = 'session:environment-new';
  await createSession(journal, newSession);
  const fresh = actorWith(journal, newSession, provider, emptyKernel(), port, 'environment-new');
  t.after(() => fresh.dispose());
  await fresh.submit(messageCommand(newSession, 'command:environment-new', 'A new conversation.'));
  await waitForProjection(fresh, (value) => value.run?.status === 'completed');
  assert.equal(requests.at(-1).messages[1].content, environmentInstruction(observed).text);
});

test('filesystem references retain logical metadata and bindings in Provider context', async () => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:filesystem-reference';
  const importedWorkspace = {
    workspaceId: 'workspace:attachment',
    displayName: 'report.pdf',
  };
  await createSession(journal, sessionId, [workspaceBinding]);
  const preparation = fakeRunPreparation();
  const providerRequests = [];
  const provider = {
    async *stream(request) {
      providerRequests.push(structuredClone(request));
      yield providerEvent(request.requestId, 'assistant.message', {
        messageId: 'provider-message:filesystem-reference',
        content: 'Reference received.',
      });
      yield providerEvent(request.requestId, 'completed', {});
    },
  };
  const actor = actorWith(
    journal,
    sessionId,
    provider,
    emptyKernel(),
    preparation.port,
    'filesystem-reference',
  );

  const command = messageCommand(
    sessionId,
    'command:filesystem-reference',
    'Inspect the attached PDF.',
  );
  command.filesystemReferences = [{
    referenceId: 'reference:pdf',
    workspaceId: importedWorkspace.workspaceId,
    logicalPath: 'report.pdf',
    displayName: importedWorkspace.displayName,
    kind: 'file',
    mediaType: 'application/pdf',
    byteLength: 123,
  }];
  const reply = await actor.submit(command);
  assert.equal(reply.status, 'accepted');
  const completed = await waitForProjection(actor, (value) => value.run?.status === 'completed');
  assert.equal(providerRequests.length, 1);
  const userMessage = providerRequests[0].messages.find((message) => message.role === 'user');
  assert.ok(userMessage);
  assert.match(userMessage.content, /"workspace":"workspace2"/u);
  assert.match(userMessage.content, /"path":"report\.pdf"/u);
  assert.match(userMessage.content, /"mediaType":"application\/pdf"/u);
  assert.doesNotMatch(userMessage.content, /workspace:attachment/u);
  assert.deepEqual(completed.messages[0].filesystemReferences, command.filesystemReferences);
  const events = await readEvents(journal, sessionId);
  assert.deepEqual(
    singleEvent(events, 'run.started').payload.workspaceBindings,
    [workspaceBinding],
  );
  const committed = events.find((event) => (
    event.type === 'message.committed' && event.payload.role === 'user'
  ));
  assert.deepEqual(committed.payload.filesystemReferences, command.filesystemReferences);
  const composition = singleEvent(events, 'context.composed');
  assert.deepEqual(
    composition.payload.messages
      .find((message) => message.filesystemReferences.length > 0)
      .filesystemReferences,
    [{ itemId: 'reference:pdf', label: 'report.pdf' }],
  );
  await actor.dispose();
});

for (const [field, label, identity, error] of [
  ['providerToolAliases', 'Provider aliases', 'alias-contract', /run_runtime_provider_tool_aliases_missing/u],
  ['toolPromptContributions', 'tool prompt contributions', 'tool-prompt-contract', /run_runtime_tool_prompt_contributions_missing/u],
]) {
  test(`the current RunRuntimeSnapshot contract rejects missing ${label} explicitly`, async () => {
    const journal = new InMemoryCommandJournal();
    const sessionId = `session:${identity}`, runId = `run:${identity}`, messageId = `message:${identity}`;
    await createSession(journal, sessionId, [workspaceBinding]);
    const runtime = runtimeSnapshot(runId);
    await journal.append({ type: 'message.committed', sessionId, payload: {
      messageId, role: 'user', content: 'Verify the current runtime snapshot contract.',
    } });
    await journal.append({ type: 'run.started', sessionId, runId, payload: {
      inputMessageId: messageId, workspaceBindings: [workspaceBinding], runtimeSnapshot: runtime,
    } });
    const events = await readEvents(journal, sessionId);
    delete events.find(event => event.type === 'run.started').payload.runtimeSnapshot[field];
    assert.throws(() => loopSnapshot(sessionId, events), error);
  });
}

test('archived completed runs stay readable without synthesizing execution capabilities', async (t) => {
  const sessionId = 'session:archived-capabilities', base = new InMemoryCommandJournal();
  await createSession(base, sessionId);
  const provider = { async *stream(request) {
    yield providerEvent(request.requestId, 'text.delta', { text: 'Recorded answer.' });
    yield providerEvent(request.requestId, 'completed', {});
  } };
  const seed = actorWith(base, sessionId, provider, emptyKernel(), fakeRunPreparation().port, 'archived-capabilities');
  t.after(() => seed.dispose());
  await seed.submit(messageCommand(sessionId, 'command:archived-run', 'Recorded question.'));
  const completed = await waitForProjection(seed, value => value.run?.status === 'completed');
  await seed.dispose();
  const journal = forwardingJournal(base, async function* (id, afterSequence) {
    for await (const event of base.read(id, afterSequence)) {
      if (event.type === 'run.started' && event.runId === completed.run.runId) delete event.payload.runtimeSnapshot.agentCapabilities;
      yield event;
    }
  });
  const archived = await readEvents(journal, sessionId);
  const preparation = fakeRunPreparation();
  const service = new SessionService(journal, { async create() { return { composition: {
    provider, kernel: emptyKernel(), runPreparation: preparation.port, async dispose() {},
  } }; } });
  t.after(() => service.dispose());
  assert.deepEqual((await service.statuses([sessionId]))[0].run, { runId: completed.run.runId, status: 'completed' });
  assert.deepEqual((await service.snapshot(sessionId)).messages, completed.messages);
  const archivedRuntime = loopSnapshot(sessionId, archived).state.runRuntimeSnapshots[completed.run.runId];
  assert.equal(Object.hasOwn(archivedRuntime, 'agentCapabilities'), false);
  assert.equal(preparation.prepared.length, 0, 'reading history must not prepare an execution runtime');
  const reply = await service.submit(messageCommand(sessionId, 'command:fresh-after-archive', 'A fresh task.'));
  assert.equal(reply.status, 'accepted');
  const fresh = await waitForProjection({ snapshot: () => service.snapshot(sessionId) },
    value => value.run?.status === 'completed' && value.run.runId !== completed.run.runId);
  assert.equal(preparation.prepared.length, 1);
  const after = await readEvents(journal, sessionId);
  assert.deepEqual(after.slice(0, archived.length), archived, 'reading and starting a fresh run must not rewrite archived facts');
  assert.deepEqual(after.find(event => event.type === 'run.started' && event.runId === fresh.run.runId).payload.runtimeSnapshot.agentCapabilities, ALL_AGENT_CAPS);
});

test('fresh runtime admission rejects missing execution capabilities and releases preparation', async (t) => {
  const sessionId = 'session:fresh-capabilities-missing', journal = new InMemoryCommandJournal();
  await createSession(journal, sessionId);
  const preparation = fakeRunPreparation(), originalPrepare = preparation.port.prepare;
  preparation.port.prepare = async request => {
    const result = await originalPrepare(request);
    delete result.runtimeSnapshot.agentCapabilities;
    return result;
  };
  const actor = actorWith(journal, sessionId, { async *stream() { throw new Error('invalid_runtime_reached_provider'); } },
    emptyKernel(), preparation.port, 'fresh-capabilities');
  t.after(() => actor.dispose());
  await assert.rejects(actor.submit(messageCommand(sessionId, 'command:fresh-invalid-capabilities', 'Start explicitly.')), /agent_capabilities_invalid/);
  assert.equal(preparation.released.length, 1);
  assert.equal((await readEvents(journal, sessionId)).some(event => event.type === 'run.started'), false);
});

test('archived active runs without execution capabilities cannot restore or delegate', async (t) => {
  const sessionId = 'session:active-capabilities-missing', runId = 'run:active-capabilities-missing';
  const base = new InMemoryCommandJournal();
  await createSession(base, sessionId);
  await base.append({ type: 'message.committed', sessionId, payload: { messageId: 'message:active-capabilities', role: 'user', content: 'Recorded task.' } });
  await base.append({ type: 'run.started', sessionId, runId, payload: {
    inputMessageId: 'message:active-capabilities', workspaceBindings: [], runtimeSnapshot: runtimeSnapshot(runId),
  } });
  const journal = forwardingJournal(base, async function* (id, afterSequence) {
    for await (const event of base.read(id, afterSequence)) {
      if (event.type === 'run.started') delete event.payload.runtimeSnapshot.agentCapabilities;
      yield event;
    }
  });
  const before = await readEvents(journal, sessionId), preparation = fakeRunPreparation();
  const actor = actorWith(journal, sessionId, { async *stream() { throw new Error('archived_runtime_reached_provider'); } },
    emptyKernel(), preparation.port, 'active-capabilities');
  t.after(() => actor.dispose());
  assert.equal((await actor.snapshot()).run.status, 'running');
  await assert.rejects(actor.agentCapabilities(runId), /agent_capabilities_invalid/);
  await assert.rejects(actor.recover(), /agent_capabilities_invalid/);
  assert.equal(preparation.prepared.length, 0);
  assert.deepEqual(await readEvents(journal, sessionId), before);
});
