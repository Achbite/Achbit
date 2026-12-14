import { LocalAgentHttpPort, RemoteRejection } from './transport.js';
import {
  type CommandJournalPort, type RunRuntimeSnapshot, permissionSettings, type SessionCreationInput,
  type SessionEvent, type NewSessionEvent, type RunLifecycleCursor, type RunLifecycleRead,
  type StoredCommand, type ConversationCommand, type CommandReply,
} from '@achbit/protocol';
import { type JournalPublication, type JournalPermissions, READING_FACTS_V1, readJournalSequence } from '../journalSequence.js';
import { projectionEventBatch, checkCompleteHistory } from '../conversationRead.js';


export class HttpCommandJournal extends LocalAgentHttpPort implements CommandJournalPort {
  readonly #permissions = new Map<string, { revision: number; settings: RunRuntimeSnapshot['permissions'] }>();
  readonly #permissionListeners = new Map<string, Set<(settings: RunRuntimeSnapshot['permissions']) => void>>();

  subscribePermissions(sessionId: string, publish: (settings: RunRuntimeSnapshot['permissions']) => void): () => void {
    const listeners = this.#permissionListeners.get(sessionId) ?? new Set();
    this.#permissionListeners.set(sessionId, listeners);
    listeners.add(publish);
    const current = this.#permissions.get(sessionId);
    if (current) publish(current.settings);
    return () => { listeners.delete(publish); if (!listeners.size) this.#permissionListeners.delete(sessionId); };
  }

  async historyVersion(): Promise<string | undefined> {
    const path = '/api/local-agent/journal/history-version';
    const response = await this.request(path);
    if (response.status === 404) { // Older hosts have no version capability.
      await response.body?.cancel();
      return undefined;
    }
    const version = await this.decodeJson<unknown>(response, path);
    if (typeof version !== 'string' || !version) throw new Error('session_history_version_invalid');
    return version;
  }

  private async publication<T>(path: string, init: RequestInit = {}): Promise<T> {
    const result = await this.json<JournalPublication<T>>(path, init);
    this.publishPermissions(result.permissions);
    return result.value;
  }

  private publishPermissions(permissions: JournalPermissions): void {
    for (const [id, view] of Object.entries(permissions)) {
      if ((this.#permissions.get(id)?.revision ?? -1) >= view.revision) continue;
      const settings = permissionSettings(view.settings);
      this.#permissions.set(id, { revision: view.revision, settings });
      for (const publish of this.#permissionListeners.get(id) ?? []) publish(settings);
    }
  }

  async createSession(input: SessionCreationInput): Promise<SessionEvent> {
    return await this.json('/api/local-agent/journal/sessions', {
      method: 'POST',
      body: JSON.stringify(input),
    });
  }

  async assertSessionsDeletable(sessionIds: readonly string[]): Promise<void> {
    const checked = await this.json('/api/local-agent/journal/check-deletion', {
      method: 'POST', body: JSON.stringify(sessionIds),
    });
    if (checked !== true) throw new Error('session_delete_check_invalid');
  }

  async prepareFamilyDeletion(rootSessionId: string, sessionIds: readonly string[], inactivePreview?: string): Promise<string[]> {
    const result = await this.json('/api/local-agent/journal/check-deletion', {
      method: 'POST', body: JSON.stringify({ rootSessionId, sessionIds, inactivePreview }),
    });
    if (!Array.isArray(result) || result.some(id => typeof id !== 'string' || !id)) {
      throw new Error('session_delete_check_invalid');
    }
    return result as string[];
  }

  async deleteSession(sessionId: string): Promise<void> {
    await this.publication(`/api/local-agent/journal/sessions/${encodeURIComponent(sessionId)}`, {
      method: 'DELETE',
    });
    this.#permissions.delete(sessionId);
  }

  async append(event: NewSessionEvent): Promise<SessionEvent> {
    return await this.publication('/api/local-agent/journal/events', {
      method: 'POST',
      body: JSON.stringify(event),
    });
  }

  async appendBatch(events: readonly NewSessionEvent[]): Promise<SessionEvent[]> {
    return await this.publication('/api/local-agent/journal/events/batch', {
      method: 'POST',
      body: JSON.stringify({ events }),
    });
  }

  async *read(sessionId: string, afterSequence = 0): AsyncIterable<SessionEvent> {
    yield* await this.eventBatch(sessionId, afterSequence, false);
  }

  [projectionEventBatch](sessionId: string, independentlyOwned = false): Promise<SessionEvent[]> {
    return this.eventBatch(sessionId, 0, true, independentlyOwned);
  }

  private async eventBatch(sessionId: string, afterSequence: number, projectionOnly: boolean, independentlyOwned = false): Promise<SessionEvent[]> {
    const path = `/api/local-agent/journal/sessions/${encodeURIComponent(sessionId)}/events?after=${afterSequence}`;
    const accept = projectionOnly ? `${READING_FACTS_V1}, application/json-seq` : 'application/json-seq';
    const response = await this.request(path, { headers: { accept } });
    const media = response.headers.get('content-type')?.split(';', 1)[0].trim();
    const result = projectionOnly && response.ok && media === READING_FACTS_V1
      ? await readJournalSequence(response.body, true, sessionId, independentlyOwned)
      : await this.decodeEvents(response, path, projectionOnly && !independentlyOwned);
    if (projectionOnly) checkCompleteHistory(result.value, sessionId);
    this.publishPermissions(result.permissions);
    return result.value;
  }

  async readMessageHistory(sessionId: string): Promise<{ revision: number; events: SessionEvent[] } | undefined> {
    const path = `/api/local-agent/journal/sessions/${encodeURIComponent(sessionId)}/message-history`;
    const response = await this.request(path, { headers: { accept: 'application/json-seq' } });
    if (response.status === 404) {
      await response.body?.cancel();
      return undefined;
    }
    const result = await this.decodeEvents(response, path);
    if (!Number.isSafeInteger(result.revision) || result.revision === undefined || result.revision < 1) throw new Error('message_history_revision_missing');
    // Older sparse readers omitted audience facts. A missing fact on those Hosts
    // cannot distinguish a private answer from an ordinary historical answer.
    if (response.headers.get('x-achbit-message-audience') !== '1'
      && result.value.some(event => event.type === 'narrative.committed'
        || event.type === 'message.committed' && event.payload.role === 'assistant')) return undefined;
    this.publishPermissions(result.permissions);
    return { revision: result.revision, events: result.value };
  }

  private async decodeEvents(response: Response, path: string, projectionOnly = false): Promise<JournalPublication<SessionEvent[]>> {
    const sequence = response.headers.get('content-type')?.split(';', 1)[0].trim() === 'application/json-seq';
    return response.ok && sequence ? await readJournalSequence(response.body, projectionOnly)
      : await this.decodeJson<JournalPublication<SessionEvent[]>>(response, path);
  }

  async readRunLifecycles(cursors: readonly RunLifecycleCursor[]): Promise<RunLifecycleRead[] | undefined> {
    const path = '/api/local-agent/journal/run-lifecycles';
    const response = await this.request(path, { method: 'POST', body: JSON.stringify({ cursors }) });
    if (response.status === 404) {
      await response.body?.cancel();
      return undefined;
    }
    return this.decodeJson<RunLifecycleRead[]>(response, path, 'POST');
  }

  async readRunLifecycle(sessionId: string, afterSequence = 0): Promise<RunLifecycleRead> {
    const previous = this.#permissions.get(sessionId);
    try {
      return await this.json(
        `/api/local-agent/journal/sessions/${encodeURIComponent(sessionId)}/run-lifecycle?after=${afterSequence}`,
      );
    } catch (error) {
      // A deletion can commit without delivering its response. Leave a newer
      // publication intact if this read completed after the ID was recreated.
      if (error instanceof RemoteRejection && error.code === 'session_not_found'
        && this.#permissions.get(sessionId) === previous) this.#permissions.delete(sessionId);
      throw error;
    }
  }

  async readOverviewFacts(sessionId: string): ReturnType<import('@achbit/protocol').JournalPort['readOverviewFacts']> {
    return this.json(`/api/local-agent/journal/sessions/${encodeURIComponent(sessionId)}/overview`);
  }

  async readRunInput(sessionId: string, startSequence: number): ReturnType<import('@achbit/protocol').JournalPort['readRunInput']> {
    return this.json(`/api/local-agent/journal/sessions/${encodeURIComponent(sessionId)}/overview?runInput=${startSequence}`);
  }

  async readWindowPartitions(sessionId: string, usageSequence: number): ReturnType<import('@achbit/protocol').JournalPort['readWindowPartitions']> {
    return this.json(`/api/local-agent/journal/sessions/${encodeURIComponent(sessionId)}/overview?measurement=${usageSequence}`);
  }

  async readTranscriptFacts(sessionId: string, around?: number, knownTip?: string): Promise<import('@achbit/protocol').TranscriptFacts | null> {
    const query = new URLSearchParams();
    if (around !== undefined) query.set('around', String(around));
    if (knownTip !== undefined) query.set('knownTip', knownTip);
    const path = `/api/local-agent/journal/sessions/${encodeURIComponent(sessionId)}/transcript?${query}`;
    const response = await this.request(path);
    return response.status === 204 ? null : this.decodeJson(response, path);
  }

  async readAgentLifecycle(sessionId: string): Promise<import('@achbit/protocol').AgentLifecycleRead> {
    return this.json(`/api/local-agent/journal/sessions/${encodeURIComponent(sessionId)}/agent-lifecycle`);
  }

  async readProviderUsage(sessionId: string): Promise<import('@achbit/protocol').ProviderUsageRead> {
    return this.json(`/api/local-agent/journal/sessions/${encodeURIComponent(sessionId)}/provider-usage`);
  }

  async readResources(sessionId: string, recordIds: readonly string[] = []): Promise<import('@achbit/protocol').ResourceJournalRead> {
    return this.json(`/api/local-agent/journal/sessions/${encodeURIComponent(sessionId)}/resources`, {
      method: 'POST', body: JSON.stringify({ recordIds }),
    });
  }

  async readCommand(sessionId: string, commandId: string): Promise<StoredCommand | null> {
    return await this.json(
      `/api/local-agent/journal/sessions/${encodeURIComponent(sessionId)}/commands/${encodeURIComponent(commandId)}`,
    );
  }

  async commitCommand(
    command: ConversationCommand,
    events: readonly NewSessionEvent[],
    reply: Omit<CommandReply, 'revision'>,
  ): Promise<{ reply: CommandReply; events: SessionEvent[] }> {
    return await this.publication('/api/local-agent/journal/commands', {
      method: 'POST',
      body: JSON.stringify({ command, events, reply }),
    });
  }
}
