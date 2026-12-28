import assert from 'node:assert/strict';
import test from 'node:test';
import { SessionActor } from '../dist/index.js';
import { AgentLoopRegistry } from '../dist/local-agent/loopRegistry.js';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import { fakeRunPreparation, createSession, workspaceBinding, emptyKernel, completedExecutionReply,
  failedExecutionReply, providerEvent, messageCommand, waitForProjection, waitUntil } from './local-agent-fixtures.mjs';

const search = { name: 'plugin.search', toolBindingRef: 'binding:search', origin: 'coreBuiltin', availability: 'callable',
  description: 'Find plugins', possibleEffects: ['localRead'],
  inputSchema: { type: 'object', properties: { query: { type: 'string' }, limit: { type: 'integer' } } } };

for (const mode of ['success', 'failure', 'paged', 'other origin', 'ordered']) {
  test(`parallel discovery retains independent calls and waits only for an identical core search (${mode})`, async t => {
    const journal = new InMemoryCommandJournal(), sessionId = 'session:search-order';
    await createSession(journal, sessionId, [workspaceBinding]);
    const calls = [], requests = [], first = Promise.withResolvers();
    const descriptor = mode === 'other origin' ? { ...search, origin: 'extension', pluginUri: 'plugin://search@local' } : search;
    const actor = new SessionActor(sessionId, journal, {
      runner: new AgentLoopRegistry().create({ id: 'standard', parameters: { toolExecution: mode === 'ordered' ? 'ordered' : 'parallel' } }),
      runPreparation: fakeRunPreparation({ tools: [descriptor] }).port,
      kernel: emptyKernel({ async execute(request) {
        calls.push(request);
        if (calls.length === 1) {
          await first.promise;
          if (mode === 'failure') return failedExecutionReply(request, {}, { code: 'fixture_failed', message: 'Failed.' });
        }
        const reply = completedExecutionReply(request, { plugins: [], total: 0 });
        reply.record.preparedEffect.origin = descriptor.origin;
        return reply;
      } }),
      provider: { async *stream(request) {
        requests.push(request);
        if (requests.length === 1) {
          for (const [index, query] of ['ledger', 'ledger', 'other'].entries()) {
            yield providerEvent(request.requestId, 'tool.call', { callId: 'native:' + index, name: request.tools.find(t => t.name.includes('search')).name,
              input: { query, ...(mode === 'paged' ? { limit: 1 } : {}) } });
          }
        } else yield providerEvent(request.requestId, 'assistant.message', { messageId: 'answer:done', content: 'Done.' });
        yield providerEvent(request.requestId, 'completed', {});
      } }, async dispose() {},
    });
    t.after(() => { first.resolve(); return actor.dispose(); });
    await actor.submit({ ...messageCommand(sessionId, 'command:search-order', 'Find both capabilities.'),
      ...(descriptor.pluginUri ? { pluginSelections: [{ uri: descriptor.pluginUri, label: 'Search', selectionId: 'selection:search' }] } : {}) });
    if (mode === 'ordered') await waitUntil(() => calls.length === 1, 'first ordered call');
    else await waitUntil(() => calls.some(c => c.input.query === 'other'), 'different query should run in parallel');
    const before = calls.map(c => c.input.query);
    first.resolve();
    const state = await waitForProjection(actor, p => ['completed', 'failed'].includes(p.run?.status));
    assert.equal(state.run.status, 'completed');
    assert.deepEqual(before, mode === 'ordered' ? ['ledger'] : mode === 'paged' || mode === 'other origin' ? ['ledger', 'ledger', 'other'] : ['ledger', 'other']);
    assert.equal(new Set(calls.map(c => c.callId)).size, 3);
    const [original, repeat] = calls.filter(c => c.input.query === 'ledger');
    assert.equal(original.sameBatchReadOf, undefined);
    assert.equal(calls.find(c => c.input.query === 'other').sameBatchReadOf, undefined);
    assert.equal(repeat.sameBatchReadOf, mode === 'paged' || mode === 'other origin' ? undefined : original.callId);
    assert.equal(requests[1].messages.filter(m => m.role === 'tool').length, 3);
  });
}
