import test from 'node:test';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import {
  createSession, fakeRunPreparation, actorWith, providerEvent, emptyKernel, waitForProjection,
  readEvents, singleEvent, messageCommand, waitUntil, assertSuccessfulCompactionOrder,
} from './local-agent-fixtures.mjs';
import assert from 'node:assert/strict';


test('explicit /focus and same-runtime pressure compact only after a successful summary turn', async () => {
  await verifyExplicitFocusCompaction();
  await verifyPressureCompaction();
});

test('compaction rejects invalid output without executing tools or retrying and preserves completion state', async (t) => {
  for (const [name, output, completion, code, outcome = 'failed'] of [
    ['empty', [], {}, 'context_compaction_empty'],
    ['mismatch', [
      ['text.delta', { text: 'Streamed summary.' }],
      ['assistant.message', { messageId: 'summary:mismatch', content: 'Different summary.' }],
    ], {}, 'provider_message_mismatch'],
    ['usage', [], { usage: { inputTokens: -1 } }, 'provider_usage_invalid'],
    ['tool-call', [
      ['tool.call', { callId: 'provider:summary-tool', name: 'fs_read', input: { path: 'fixture.txt' } }],
    ], {}, 'context_compaction_tool_call_invalid', 'indeterminate'],
    ['native-tool-call', [
      ['output.item.completed', { outputIndex: 0, item: { type: 'function_call',
        id: 'fc_summary', call_id: 'summary-tool', name: 'fs_read', arguments: '{"path":"fixture.txt"}' } }],
    ], {}, 'context_compaction_tool_call_invalid', 'indeterminate'],
  ]) await t.test(name, async (t) => {
    const journal = new InMemoryCommandJournal(), sessionId = `session:completed-compaction-${name}`;
    await createSession(journal, sessionId);
    const preparation = fakeRunPreparation();
    let sends = 0;
    const actor = actorWith(journal, sessionId, { async *stream(request) {
      sends++;
      assert.equal(request.purpose, 'contextCompaction');
      for (const [type, data] of output) yield providerEvent(request.requestId, type, data);
      yield providerEvent(request.requestId, 'completed', completion);
    } }, emptyKernel(), preparation.port, `completed-compaction-${name}`);
    t.after(() => actor.dispose());
    await actor.submit({ schemaVersion: 'achbit.command.v3', type: 'context.focus',
      sessionId, commandId: 'command:focus', task: 'Summarize the known facts.' });
    const result = await waitForProjection(actor, value => ['failed', 'indeterminate'].includes(value.run?.status));
    assert.equal(result.run.status, outcome);
    if (outcome === 'failed') assert.equal(result.terminalError.code, code);
    else {
      assert.equal(result.terminalError.code, 'provider_turn_outcome_unknown');
      assert.match(result.terminalError.message, new RegExp(code));
    }
    assert.equal(sends, 1);
    assert.equal(preparation.released.length, 1);
    const events = await readEvents(journal, sessionId);
    assert.equal(singleEvent(events, 'provider.turn.settled').payload.outcome, outcome);
    const attempt = events.find(event => event.type === 'provider.attempt.updated' && event.payload.phase === 'failed');
    assert.equal(attempt.payload.error.code, code);
    assert.equal(events.some(event => event.type === 'context.compacted'), false);
    assert.equal(events.some(event => event.type === 'tool.requested' || event.type === 'tool.completed'), false);
  });
});

async function verifyExplicitFocusCompaction() {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:focus-chain';
  await createSession(journal, sessionId);
  const preparation = fakeRunPreparation({
    contextWindowTokens: 2_000,
    maxOutputTokens: 120,
    apiSurface: 'responses',
    hostedWebSearch: 'web_search',
    webSearch: { owner: 'providerHosted', providerToolType: 'web_search' },
  });
  const requests = [];
  let agentTurn = 0;
  const provider = {
    async *stream(request) {
      requests.push(structuredClone(request));
      if (request.purpose === 'contextCompaction') {
        assert.equal(request.responseConstraint, 'answerOnly');
        assert.equal(request.maxOutputTokens, 120);
        assert.deepEqual(request.tools, requests[0].tools);
        assert.deepEqual(request.hostedTools, requests[0].hostedTools);
        assert.equal(request.hostedTools.length, 1, 'focus retains the supplied hosted definition under answerOnly');
        assert.deepEqual(request.messages.slice(0, requests[0].messages.length), requests[0].messages,
          'summary must preserve the preceding conversation prefix');
        assert.equal(request.messages.at(-1).role, 'user');
        assert.match(request.messages.at(-1).content, /^Write a concise Markdown handoff for continuing the user's task/);
        assert.match(request.messages.at(-1).content, /response language and preserve any explicit language request for the next turn/);
        assert.match(request.messages.at(-1).content, /Focus the handoff on existing evidence relevant to:\nPreserve the selected facts\.$/);
        yield providerEvent(request.requestId, 'assistant.message', {
          messageId: 'provider-message:focus-summary',
          content: 'Durable focus summary.',
        });
        yield providerEvent(request.requestId, 'completed', {});
        return;
      }
      agentTurn += 1;
      yield providerEvent(request.requestId, 'assistant.message', {
        messageId: `provider-message:focus-agent:${agentTurn}`,
        content: `Agent fixture result ${agentTurn}.`,
      });
      yield providerEvent(request.requestId, 'completed', agentTurn === 1
        ? {
            usage: {
              inputTokens: 100,
              outputTokens: 10,
              contextWindowTokens: 2_000,
            },
          }
        : {});
    },
  };
  const actor = actorWith(
    journal,
    sessionId,
    provider,
    emptyKernel(),
    preparation.port,
    'focus-chain',
  );

  await actor.submit(messageCommand(sessionId, 'command:focus-seed', 'Seed context.'));
  await waitForProjection(actor, (value) => value.run?.status === 'completed');
  await waitUntil(() => preparation.released.length === 1, 'focus seed release');
  await actor.submit({
    schemaVersion: 'achbit.command.v3',
    type: 'context.focus',
    commandId: 'command:focus',
    sessionId,
    task: 'Preserve the selected facts.',
  });
  await waitForProjection(actor, (value) => (
    value.run?.status === 'completed' && preparation.prepared.length === 2
  ));
  await waitUntil(() => preparation.released.length === 2, 'focus run release');

  assert.deepEqual(requests.map((request) => request.purpose), [
    'agent',
    'contextCompaction',
    'agent',
  ]);
  const events = await readEvents(journal, sessionId);
  const focusRequest = events.find((event) => (
    event.type === 'context.compaction.requested' && event.payload.trigger === 'userFocus'
  ));
  assert.ok(focusRequest, 'explicit /focus must create a compaction request');
  assert.equal(focusRequest.payload.focus, 'Preserve the selected facts.');
  assert.equal(focusRequest.payload.commandId, 'command:focus');
  const focusInput = events.find((event) => (
    event.type === 'input.accepted' && event.payload.commandId === 'command:focus'
  ));
  assert.equal(focusInput?.payload.text, 'Preserve the selected facts.');
  assertSuccessfulCompactionOrder(events, focusRequest, 'Durable focus summary.');

  await actor.dispose();
}

async function verifyPressureCompaction() {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:pressure-chain';
  await createSession(journal, sessionId);
  const preparation = fakeRunPreparation({
    contextWindowTokens: 2_000,
    maxOutputTokens: 200,
  });
  const requests = [];
  let agentTurn = 0;
  const provider = {
    async *stream(request) {
      requests.push(structuredClone(request));
      assert.equal(request.providerRuntimeRef, 'provider-runtime:g1');
      assert.equal(request.maxOutputTokens, 200);
      if (request.purpose === 'contextCompaction') {
        yield providerEvent(request.requestId, 'assistant.message', {
          messageId: 'provider-message:pressure-summary',
          content: 'Durable pressure summary.',
        });
        yield providerEvent(request.requestId, 'completed', {});
        return;
      }
      agentTurn += 1;
      yield providerEvent(request.requestId, 'assistant.message', {
        messageId: `provider-message:pressure-agent:${agentTurn}`,
        content: `Pressure fixture result ${agentTurn}.`,
      });
      yield providerEvent(request.requestId, 'completed', agentTurn === 1
        ? {
            usage: {
              inputTokens: 1_850,
              outputTokens: 20,
              contextWindowTokens: 2_000,
            },
          }
        : {});
    },
  };
  const actor = actorWith(
    journal,
    sessionId,
    provider,
    emptyKernel(),
    preparation.port,
    'pressure-chain',
  );

  await actor.submit(messageCommand(sessionId, 'command:pressure-seed', 'Seed pressure facts.'));
  await waitForProjection(actor, (value) => value.run?.status === 'completed');
  await waitUntil(() => preparation.released.length === 1, 'pressure seed release');
  await actor.submit(messageCommand(sessionId, 'command:pressure-next', 'Continue with another turn.'));
  await waitForProjection(actor, (value) => (
    value.run?.status === 'completed' && preparation.prepared.length === 2
  ));
  await waitUntil(() => preparation.released.length === 2, 'pressure run release');

  assert.deepEqual(requests.map((request) => request.purpose), [
    'agent',
    'contextCompaction',
    'agent',
  ]);
  const runtime = preparation.snapshots[1].provider;
  assert.ok(1_850 + runtime.maxOutputTokens >= runtime.contextWindowTokens);
  const events = await readEvents(journal, sessionId);
  const pressureRequest = events.find((event) => (
    event.type === 'context.compaction.requested' && event.payload.trigger === 'pressure'
  ));
  assert.ok(pressureRequest, 'same-runtime usage plus full output reserve must request compaction');
  assertSuccessfulCompactionOrder(events, pressureRequest, 'Durable pressure summary.');

  await actor.dispose();
}
