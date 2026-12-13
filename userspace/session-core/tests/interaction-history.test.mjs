import test from 'node:test';
import { messagesFromJournal } from '../dist/local-agent/contextComposer.js';
import assert from 'node:assert/strict';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import {
  createSession, fakeRunPreparation, providerEvent, actorWith, emptyKernel, messageCommand,
  waitForProjection, readEvents,
} from './local-agent-fixtures.mjs';
import { loopSnapshot } from '../dist/index.js';


test('a cancelled unanswered question replays one real terminal receipt before the next user input', () => {
  const runId = 'run:question', callId = 'call:question', providerCallId = 'provider:question';
  const event = (sequence, type, payload, extra = {}) => ({ type, sequence, runId, payload, ...extra });
  const journal = [
    event(1, 'interaction.requested', { interactionId: 'interaction:q', kind: 'question', mode: 'wait',
      prompt: 'Choose a file.', providerCallId, allowFreeform: true }, { callId }),
    event(2, 'provider.turn.settled', { providerRequestId: 'request:q', purpose: 'agent', outcome: 'completed',
      orderedCallIds: [callId], orderedOutputBlocks: [{ kind: 'toolCall', callId, providerCallId,
        toolName: 'interaction_request', item: { type: 'function_call', call_id: providerCallId, name: 'interaction_request', arguments: '{}' } }] }),
    event(3, 'run.settled', { outcome: 'cancelled' }),
    event(4, 'message.committed', { messageId: 'message:new', role: 'user', content: 'New request' }, { runId: 'run:new' }),
  ];
  const history = messagesFromJournal(journal, 'run:new', []);
  const expected = { interactionId: 'interaction:q', status: 'cancelled' };
  const check = items => {
    const i = items.findIndex(x => x.message.providerOutputBlocks?.some(b => b.callId === callId));
    assert.ok(i >= 0);
    assert.equal(items[i + 1].message.providerCallId, providerCallId);
    assert.deepEqual(JSON.parse(items[i + 1].message.content), expected);
    assert.equal(items[i + 2].message.content, 'New request');
    assert.equal(items.filter(x => x.message.toolCallId === callId).length, 1);
  };
  check(history);
  for (const items of [history, history.filter(x => x.message.role !== 'tool')]) {
    const fixed = { throughSequence: 4, contributions: new Map(items.map(x => [x.contributionId, x])) };
    check(messagesFromJournal(journal, 'run:new', [], journal, false, undefined, new Map(), fixed));
  }
  assert.ok(messagesFromJournal(journal.slice(0, 2), runId, []).every(x => x.message.role !== 'tool'));
});

test('internal Todo progress remains observable without inserting a user message between an interaction and its result', async () => {
  const sessionId = 'session:todo-user-boundary';
  const runId = 'run:todo-user-boundary';
  const events = [
    {
      schemaVersion: 'achbit.session-event.v5',
      eventId: 'event:1',
      sessionId,
      sequence: 1,
      occurredAt: '2026-09-02T00:00:00.000Z',
      type: 'message.committed',
      runId,
      payload: {
        messageId: 'message:initial',
        role: 'user',
        content: 'Initial request.',
      },
    },
    {
      schemaVersion: 'achbit.session-event.v5',
      eventId: 'event:2',
      sessionId,
      sequence: 2,
      occurredAt: '2026-09-02T00:00:01.000Z',
      type: 'todo.updated',
      runId,
      payload: {
        revision: 1,
        items: [{
          text: 'Execute the fixture step.',
          status: 'inProgress',
        }],
      },
    },
    {
      schemaVersion: 'achbit.session-event.v5',
      eventId: 'event:3',
      sessionId,
      sequence: 3,
      occurredAt: '2026-09-02T00:00:02.000Z',
      type: 'interaction.requested',
      runId,
      callId: 'call:interaction',
      payload: {
        interactionId: 'interaction:one',
        providerCallId: 'provider-call:interaction',
        kind: 'question',
        prompt: 'Choose one option.',
        allowFreeform: true,
      },
    },
    {
      schemaVersion: 'achbit.session-event.v5',
      eventId: 'event:4',
      sessionId,
      sequence: 4,
      occurredAt: '2026-09-02T00:00:03.000Z',
      type: 'provider.turn.settled',
      runId,
      payload: {
        providerRequestId: 'provider-request:interaction',
        purpose: 'agent',
        providerRuntimeRef: 'provider-runtime:test',
        outcome: 'completed',
        orderedCallIds: ['call:interaction'],
      },
    },
    {
      schemaVersion: 'achbit.session-event.v5',
      eventId: 'event:5',
      sessionId,
      sequence: 5,
      occurredAt: '2026-09-02T00:00:04.000Z',
      type: 'interaction.resolved',
      runId,
      payload: {
        interactionId: 'interaction:one',
        commandId: 'command:interaction',
        response: 'Option A',
      },
    },
    {
      schemaVersion: 'achbit.session-event.v5',
      eventId: 'event:6',
      sessionId,
      sequence: 6,
      occurredAt: '2026-09-02T00:00:05.000Z',
      type: 'message.committed',
      runId,
      payload: {
        messageId: 'message:interaction-response',
        role: 'user',
        content: 'Option A',
      },
    },
  ];

  const contributions = messagesFromJournal(events, runId, []);
  const resultIndex = contributions.findIndex((item) => (
    item.contributionId === 'interaction-result:interaction:one'
  ));
  const todoIndex = contributions.findIndex((item) => (
    item.contributionId === 'todo-state:event:2'
  ));
  const userIndex = contributions.findIndex((item) => (
    item.contributionId === 'message:message:interaction-response'
  ));
  assert.ok(resultIndex >= 0);
  assert.equal(todoIndex, -1, 'a journal progress update cannot impersonate user input');
  const { advanceTodoList } = await import('../dist/local-agent/todoState.js');
  assert.deepEqual(advanceTodoList(null, events[1]).items, events[1].payload.items);
  assert.deepEqual(contributions.filter(item => item.message.role === 'user').map(item => item.message.content),
    ['Initial request.', 'Option A']);
  assert.ok(userIndex > resultIndex, 'the later tagged user input must follow its tool result');
  assert.equal(contributions.at(-1)?.message.role, 'user');
});

test('an interaction response is inserted after its tool result and a stale second response is durable', async () => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:interaction-resume';
  await createSession(journal, sessionId);
  const preparation = fakeRunPreparation();
  const providerRequests = [];
  const provider = {
    async *stream(request) {
      providerRequests.push(structuredClone(request));
      if (providerRequests.length === 1) {
        const interactionDefinition = request.tools.find((candidate) => (
          candidate.inputSchema?.properties?.prompt !== undefined
          && candidate.inputSchema?.properties?.allowFreeform !== undefined
        ));
        assert.ok(interactionDefinition, 'interaction control must be available');
        yield providerEvent(request.requestId, 'tool.call', {
          callId: 'provider-call:interaction-resume',
          name: interactionDefinition.name,
          input: {
            kind: 'question',
            prompt: 'Which fixture option?',
            allowFreeform: true,
          },
        });
        yield providerEvent(request.requestId, 'completed', {});
        return;
      }

      assert.equal(providerRequests.length, 2);
      const callIndex = request.messages.findIndex((message) => (
        message.role === 'assistant' && (message.toolCalls?.length ?? 0) > 0
      ));
      const resultIndex = request.messages.findIndex((message) => message.role === 'tool');
      const responseIndex = request.messages.findLastIndex((message) => (
        message.role === 'user' && message.content === 'Use option A.'
      ));
      assert.ok(callIndex >= 0, 'the prior interaction call must remain in context');
      assert.ok(resultIndex > callIndex, 'the interaction result must follow its call');
      assert.ok(responseIndex > resultIndex, 'the tagged user response must follow the tool result');
      assert.equal(request.messages.at(-1)?.role, 'user');
      yield providerEvent(request.requestId, 'assistant.message', {
        messageId: 'provider-message:interaction-resume',
        content: 'Option A accepted.',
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
    'interaction-resume',
  );

  await actor.submit(messageCommand(
    sessionId,
    'command:interaction-start',
    'Ask for one fixture decision.',
  ));
  const waiting = await waitForProjection(actor, (value) => (
    value.run?.status === 'waiting' && value.pendingInteraction !== null
  ));
  const interaction = waiting.pendingInteraction;
  const accepted = await actor.submit({
    schemaVersion: 'achbit.command.v3',
    type: 'interaction.respond',
    commandId: 'command:interaction-accepted',
    sessionId,
    runId: waiting.run.runId,
    interactionId: interaction.interactionId,
    response: 'Use option A.',
  });
  assert.equal(accepted.status, 'accepted');
  const stale = await actor.submit({
    schemaVersion: 'achbit.command.v3',
    type: 'interaction.respond',
    commandId: 'command:interaction-stale',
    sessionId,
    runId: waiting.run.runId,
    interactionId: interaction.interactionId,
    response: 'Use option B.',
  });
  assert.equal(stale.status, 'rejected');
  assert.equal(stale.error?.code, 'interaction_not_pending');
  assert.equal(
    (await journal.readCommand(sessionId, 'command:interaction-stale'))?.reply.status,
    'rejected',
  );

  const completed = await waitForProjection(actor, (value) => value.run?.status === 'completed');
  assert.equal(completed.pendingInteraction, null);
  const events = await readEvents(journal, sessionId);
  assert.equal(events.filter((event) => event.type === 'interaction.resolved').length, 1);
  const answer = completed.messages.find((message) => message.content === 'Use option A.');
  assert.deepEqual(answer.replyToInteraction, { interactionId: interaction.interactionId, prompt: 'Which fixture option?' });
  assert.deepEqual(loopSnapshot(sessionId, events).state.messages.find((message) => message.messageId === answer.messageId).replyToInteraction,
    answer.replyToInteraction, 'journal replay preserves the exact question without GUI caching or inference');
  assert.equal(events.filter((event) => (
    event.type === 'message.committed' && event.payload.role === 'user'
  )).length, 2);
  await actor.dispose();
});
