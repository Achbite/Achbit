import {
  providerEvent, fakeRunPreparation, emptyKernel, recordedSubagentSettings, readEvents,
  workspaceBinding, waitUntil,
} from '../local-agent-fixtures.mjs';
import { InMemoryCommandJournal } from './memoryJournal.mjs';
import { SessionService } from '../../dist/index.js';
import assert from 'node:assert/strict';


export const terminal = new Set(['completed', 'failed', 'cancelled', 'indeterminate']);
export const textOf = request => JSON.stringify(request.messages);
export const occurrences = (text, value) => text.split(value).length - 1;
export const call = (request, callId, name, input) => providerEvent(request.requestId, 'tool.call', { callId, name, input });
export const done = request => providerEvent(request.requestId, 'completed', {});
export const answer = (request, text) => providerEvent(request.requestId, 'text.delta', { text });
export const subagentSettingsCommand = (sessionId, commandId, settings) => ({
  schemaVersion: 'achbit.command.v3', type: 'session.subagent-settings.set', sessionId, commandId, settings,
});

export function manualPlanService(t, ownerId, stream, options = {}) {
  return serviceFixture(t, ownerId, stream, {
    ...options,
    preparation: { ...options.preparation, permissions: { 'agent.permissions.workspaceMutation': 'plan' } },
  });
}

export async function serviceFixture(t, ownerId, stream, options = {}) {
  const journal = options.journal ?? new InMemoryCommandJournal();
  const requests = new Map(), preparations = new Map(), disposed = new Map(), releases = new Map();
  let service, defaultReads = 0;
  const settings = { enabled: true, profileId: '', reasoningEffort: '', maxConcurrent: 4,
    maxCallsPerRun: 16, maxMembersPerSession: 4, allowMemberAnalysis: true, allowFullConfiguration: false, presets: '[]', ...options.settings };
  service = new SessionService(journal, { async create({ sessionId, promptContributions }) {
    const preparation = fakeRunPreparation({ contextWindowTokens: 100_000, ...options.preparation });
    return { composition: {
      kernel: options.kernel?.({ sessionId, journal }) ?? emptyKernel(),
      ...(options.capabilities ? { capabilities: options.capabilities } : {}),
      ...(options.runner ? { runner: options.runner } : {}),
      runPreparation: { ...preparation.port, async release(input) {
        await options.beforeRelease?.(input);
        const receipt = await preparation.port.release(input);
        releases.set(sessionId, (releases.get(sessionId) ?? 0) + 1);
        return receipt;
      }, async prepare(input) {
        const prepared = await preparation.port.prepare(input);
        if (options.extraInstructions) prepared.runtimeSnapshot.instructions.push(...promptContributions, ...options.extraInstructions);
        prepared.runtimeSnapshot.subagentSettings = await recordedSubagentSettings(journal, sessionId, input.runId);
        prepared.runtimeSnapshot.agentToolsEnabled = true;
        const creation = (await readEvents(journal, sessionId))[0];
        if (creation.payload.agentContext) prepared.runtimeSnapshot.agentCapabilities = creation.payload.agentContext.capabilities;
        const inputs = preparations.get(sessionId) ?? [];
        inputs.push(structuredClone(input));
        preparations.set(sessionId, inputs);
        return prepared;
      } },
      provider: { async *stream(request, signal) {
        const history = requests.get(sessionId) ?? [];
        history.push(structuredClone(request));
        requests.set(sessionId, history);
        yield* stream({ sessionId, request, signal, service, journal, turn: history.length });
      } },
      async dispose() { disposed.set(sessionId, (disposed.get(sessionId) ?? 0) + 1); },
    } };
  } }, {
    ...(options.collaboration ? { collaboration: options.collaboration } : {}),
    async settings() { defaultReads++; return structuredClone(settings); },
    async models() { return options.models ? options.models() : [
      { profileId: 'profile:default', name: 'Default', model: 'fixture-model', parameters: { adapterId: 'openai', kind: 'responses', providerFlavor: null, contextWindowTokens: 100000, maxOutputTokens: 4096, imageInput: false, temperature: null, hostedWebSearch: null }, reasoningEfforts: ['low', 'medium', 'high'] },
      { profileId: 'profile:chosen', name: 'Chosen model', model: 'chosen-model', parameters: { adapterId: 'openai', kind: 'responses', providerFlavor: null, contextWindowTokens: 100000, maxOutputTokens: 4096, imageInput: false, temperature: null, hostedWebSearch: null }, reasoningEfforts: ['high'] },
    ]; },
    async createSession(input) { await options.beforeCreate?.(input); return service.createSession(input); },
  }, options.configurations, options.loops);
  t.after(() => service.dispose());
  if (!options.reopen) await service.createSession({ sessionId: ownerId, displayTitle: 'Wake owner', workspaceBindings: [workspaceBinding], ...(options.recipe ? { recipe: options.recipe } : {}) });
  return { journal, service, requests, preparations, disposed, releases, settings, get defaultReads() { return defaultReads; } };
}

export async function completed(service, sessionId) {
  await waitUntil(async () => terminal.has((await service.snapshot(sessionId)).run?.status), 'completed Agent task');
  const projection = await service.snapshot(sessionId);
  assert.equal(projection.run.status, 'completed', JSON.stringify(projection.terminalError));
  return projection;
}

export const writePlan = {
  title: 'Write the report', summary: 'Store the confirmed report.',
  steps: [{ stepId: 'report', title: 'Write report', details: 'Write report.txt.' }],
  mutationManifest: [{ workspace: 'primary', operation: 'fs.write', target: 'report.txt' }],
};

export async function copyCommittedJournal(histories) {
  // A crash leaves exactly the already committed facts. Copy that boundary before
  // disposing the old process fixture, whose orderly shutdown has separate facts.
  const journal = new InMemoryCommandJournal();
  for (const events of histories) {
    const creation = events[0];
    assert.equal(creation.type, 'session.created');
    await journal.createSession({ sessionId: creation.sessionId, ...structuredClone(creation.payload) });
    await journal.appendBatch(events.slice(1).map(event => {
      const { schemaVersion: _schema, eventId: _eventId, sequence: _sequence, occurredAt: _time, ...fact } = event;
      return structuredClone(fact);
    }));
  }
  return journal;
}

export function acceptedWait(events, action) {
  const event = events.findLast(item => ['session.control.completed', 'agent.control.completed'].includes(item.type)
    && item.payload.operation.action === action && item.payload.result.wait);
  if (!event) return undefined;
  const settled = events.some(item => item.type === 'provider.turn.settled' && item.sequence > event.sequence
    && item.payload.orderedCallIds?.includes(event.callId));
  return settled ? event : undefined;
}
