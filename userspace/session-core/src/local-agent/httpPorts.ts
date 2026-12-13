import { permissionSettings, decodeAgentCapabilities, decodeAgentSettings, decodeAgentModelParameters, decodeContextManagementSettings, isLlmReasoningEffort } from '@achbit/protocol';
import { validLogicalPath } from './workspaceBindings.js';
import { isManagedProcessSnapshot, type ManagedProcessSnapshot, type ProcessReadRequest } from '@achbit/protocol';
import { isLocalAgentErrorValue, decodeProviderNativeReplay } from '@achbit/protocol';
import type {
  JsonObject,
  AgentHostPort,
  AgentModel,
  AgentSettings,
  AgentContext,
  SessionProjection,
  CommandJournalPort,
  RunLifecycleCursor,
  RunLifecycleRead,
  CommandReply,
  ConversationCommand,
  KernelPort,
  PrepareRunRuntimeRequest,
  PreparedRunRuntime,
  PreparedToolDescriptor,
  PreparedToolPromptContribution,
  ProviderRuntimeSnapshot,
  NewSessionEvent,
  ProviderEvent,
  ProviderPort,
  ProviderRequest,
  ReleaseRunRuntimeRequest,
  ReleaseRunRuntimeResult,
  RetireToolViewsRequest,
  RunPreparationPort,
  RunRuntimeSnapshot,
  SelectedPluginSnapshot,
  SessionCreationInput,
  SessionEvent,
  StoredCommand,
  ToolCancelReply,
  FileCallPreparationRequest,
  FileCallPreparationReply,
  ToolExecutionRecord,
  ToolExecutionReply,
  ToolExecutionRequest,
  ToolExecutionProgress,
} from '@achbit/protocol';
import {
  decodeAgentToolSelection,
  KERNEL_REPLY_VERSION,
  LOCAL_AGENT_PROTOCOL_VERSION,
} from '@achbit/protocol';
import { createProviderToolAliases, aliasesForNewCoreInterface } from './providerToolCodec.js';
import { LoopFailure, errorFact } from './loopFailure.js';
import { readJournalSequence, READING_FACTS_V1, type JournalPermissions, type JournalPublication } from './journalSequence.js';
import { checkCompleteHistory, projectionEventBatch } from './conversationRead.js';
import { postLocalStream } from './localHttpStream.js';
import { sessionControlToolDefinitions } from './sessionControls.js';
import { decodeSessionEnvironment } from './sessionEnvironment.js';
import { USER_SYSTEM_PROMPT_ID } from './coreInstructions.js';
import type { ProductEnvironmentInstructions } from './sessionConfiguration.js';
import {
  decodeRunPluginConfig,
  runtimeInstructions,
  type InstructionContribution,
} from './skillPlugins.js';
import {
  decodeToolPromptProviderSnapshots,
  prepareToolPromptContributions,
} from './toolPromptContributions.js';

interface HttpPortOptions {
  apiBase: string;
  serviceToken: string;
  fetchImpl?: typeof fetch;
  /** Overrides the deadline for short control RPCs, never for the executing tool stream. */
  controlTimeoutMs?: number;
}

/** A decoded error envelope, distinct from losing or failing to decode the reply. */
class RemoteRejection extends LoopFailure {}

class LocalAgentHttpPort {
  readonly apiBase: string;
  readonly serviceToken: string;
  readonly fetchImpl: typeof fetch;
  readonly #streamFetch?: typeof fetch;
  readonly #controlTimeoutMs: number;

  constructor(options: HttpPortOptions) {
    this.apiBase = options.apiBase.replace(/\/+$/u, '');
    this.serviceToken = options.serviceToken;
    this.fetchImpl = options.fetchImpl ?? fetch;
    this.#streamFetch = options.fetchImpl;
    this.#controlTimeoutMs = options.controlTimeoutMs ?? 15_000;
    if (!Number.isSafeInteger(this.#controlTimeoutMs) || this.#controlTimeoutMs < 1 || this.#controlTimeoutMs > 120_000) throw new Error('invalid_kernel_control_timeout');
  }

  protected postStream(path: string, value: unknown, signal: AbortSignal): Promise<Response> {
    const url = `${this.apiBase}${path}`;
    const headers = { 'x-achbit-session-service-token': this.serviceToken, 'content-type': 'application/json' };
    const body = JSON.stringify(value);
    return this.#streamFetch
      ? this.#streamFetch(url, { method: 'POST', headers, body, signal })
      : postLocalStream(url, headers, body, signal);
  }

  protected async request(path: string, init: RequestInit = {}): Promise<Response> {
    try {
      return await this.fetchImpl(`${this.apiBase}${path}`, {
        ...init,
        headers: {
          'x-achbit-session-service-token': this.serviceToken,
          ...(init.body === undefined ? {} : { 'content-type': 'application/json' }),
          ...init.headers,
        },
      });
    } catch (error) {
      throw new LoopFailure('local_agent_transport_failed',
        `${init.method ?? 'GET'} ${path} headers: ${transportErrorMessage(error)}`);
    }
  }

  async json<T>(path: string, init: RequestInit = {}): Promise<T> {
    return this.decodeJson(await this.request(path, init), path, init.method);
  }

  protected async control<T>(path: string, init: RequestInit = {}, waitMs = 0): Promise<T> {
    const timeout = AbortSignal.timeout(this.#controlTimeoutMs + Math.max(0, Math.min(30_000, waitMs)));
    const signal = init.signal ? AbortSignal.any([init.signal, timeout]) : timeout;
    try { return await this.json<T>(path, { ...init, signal }); }
    catch (error) {
      if (!timeout.aborted || init.signal?.aborted) throw error;
      // A quick independent Host identity probe distinguishes a stalled control RPC
      // from no response on either route. Do not issue a second mutating request.
      let reachable = false;
      try {
        const response = await this.request('/api/host/identity', { signal: AbortSignal.timeout(Math.min(1500, this.#controlTimeoutMs)) });
        reachable = true; await response.body?.cancel();
      } catch { /* Both deadlines are bounded; lack of a reply is not proof of a crash. */ }
      const code = reachable ? 'kernel_control_timeout' : 'kernel_unresponsive';
      throw new LoopFailure(code, `${init.method ?? 'GET'} ${path}: ${reachable ? 'control deadline expired; Host answered the identity probe' : 'control and Host identity probe did not respond'}.`,
        { source:'kernelTransport', phase:'control', category:'timeout', retryable:true, isTimeout:true, causes:[] });
    }
  }

  protected async decodeJson<T>(response: Response, path: string, method = 'GET'): Promise<T> {
    let envelope: unknown;
    try {
      envelope = await response.json();
    } catch (error) {
      throw new LoopFailure('local_agent_http_json_invalid',
        `${method} ${path} body (HTTP ${response.status}): ${transportErrorMessage(error)}`);
    }
    if (!isRecord(envelope) || typeof envelope.ok !== 'boolean') {
      throw new Error('local_agent_http_envelope_invalid');
    }
    if (!response.ok || !envelope.ok) {
      const code = typeof envelope.error === 'string' ? envelope.error : 'local_agent_http_failed';
      const message = typeof envelope.message === 'string' ? envelope.message : code;
      if (!envelope.ok && typeof envelope.error === 'string') {
        if (code !== code.trim() || !isLocalAgentErrorValue({ code, message })
          || envelope.message !== undefined && typeof envelope.message !== 'string') {
          throw new LoopFailure('local_agent_http_error_invalid', `${method} ${path} returned a malformed error (HTTP ${response.status}).`);
        }
        throw new RemoteRejection(code, message);
      }
      throw new LoopFailure(code, message);
    }
    return envelope.data as T;
  }
}

function transportErrorMessage(error: unknown): string {
  const messages: string[] = [];
  const seen = new Set<unknown>();
  while (error !== undefined && !seen.has(error)) {
    seen.add(error);
    if (!(error instanceof Error)) { messages.push(String(error)); break; }
    messages.push(`${'code' in error ? `${String(error.code)}: ` : ''}${error.message}`);
    error = error.cause;
  }
  return messages.join('; cause ');
}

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
    return await this.json(
      `/api/local-agent/journal/sessions/${encodeURIComponent(sessionId)}/run-lifecycle?after=${afterSequence}`,
    );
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

export class HttpAgentHostPort extends LocalAgentHttpPort implements AgentHostPort {
  collaboration(action: string, args: JsonObject, signal?: AbortSignal): Promise<JsonObject> {
    return this.json('/api/local-agent/collaboration', { method: 'POST', body: JSON.stringify({ action, ...args }), signal });
  }

  async settings(): Promise<AgentSettings> {
    return decodeAgentSettings(await this.json('/api/local-agent/agents/settings'));
  }

  async models(): Promise<readonly AgentModel[]> {
    const value: unknown = await this.json('/api/local-agent/agents/models');
    if (!Array.isArray(value)) throw new Error('agent_models_invalid');
    return value.map(model => {
      if (!isExactRecord(model, ['profileId', 'name', 'model', 'reasoningEfforts', 'parameters'], ['reasoningEffort', 'thinking'])
        || ![model.profileId, model.name, model.model].every(isNonEmptyText)
        || !Array.isArray(model.reasoningEfforts) || !model.reasoningEfforts.every(isLlmReasoningEffort)
        || model.reasoningEffort !== undefined && !isLlmReasoningEffort(model.reasoningEffort)
        || model.thinking !== undefined && model.thinking !== 'enabled' && model.thinking !== 'disabled') {
        throw new Error('agent_models_invalid');
      }
      return { profileId: model.profileId as string, name: model.name as string, model: model.model as string,
        parameters: decodeAgentModelParameters(model.parameters),
        reasoningEfforts: [...model.reasoningEfforts],
        ...(model.reasoningEffort !== undefined ? { reasoningEffort: model.reasoningEffort } : {}),
        ...(model.thinking !== undefined ? { thinking: model.thinking } : {}) };
    });
  }

  async createSession(input: SessionCreationInput & { profileId: string; agentContext: AgentContext }): Promise<SessionProjection> {
    const value = await this.json<SessionProjection>('/api/local-agent/agents/sessions', { method: 'POST', body: JSON.stringify(input) });
    if (value.sessionId !== input.sessionId || value.agentContext?.parentCallId !== input.agentContext.parentCallId) throw new Error('agent_session_identity_mismatch');
    return value;
  }
}

export class HttpKernelPort extends LocalAgentHttpPort implements KernelPort {
  async prepareFileCalls(request: FileCallPreparationRequest): Promise<FileCallPreparationReply> {
    const value = await this.control<FileCallPreparationReply>('/api/local-agent/kernel/prepare', {
      method: 'POST', body: JSON.stringify(request),
    });
    if (!Array.isArray(value.calls) || value.calls.length !== request.requests.length
      || value.calls.some((call, index) => call.callId !== request.requests[index]?.callId
        || !Array.isArray(call.conflictsWith) || call.conflictsWith.some(id => typeof id !== 'string'))) {
      throw new Error('kernel_file_preparation_reply_invalid');
    }
    return value;
  }

  async planAdmission(request: Parameters<KernelPort['planAdmission']>[0]): ReturnType<KernelPort['planAdmission']> {
    const result = await this.json<Awaited<ReturnType<KernelPort['planAdmission']>>>('/api/local-agent/plans/admission', {
      method: 'POST', body: JSON.stringify(request),
    });
    if (!['agent', 'parent', 'user', 'review', 'sessionWorkdir'].includes(result.source) || !Array.isArray(result.authorities)
      || result.source === 'parent' && !result.authorities.length
      || (result.source === 'sessionWorkdir' || result.source === 'review') && result.authorities.length
      || result.workspaceRequests !== undefined && (result.source !== 'user' || !Array.isArray(result.workspaceRequests)
        || !result.workspaceRequests.length || result.workspaceRequests.some(request => !isRecord(request)
          || typeof request.workspaceId !== 'string' || !request.workspaceId || typeof request.rootPath !== 'string' || !request.rootPath))) throw new Error('plan_admission_invalid');
    return result;
  }
  async readProcesses(request: ProcessReadRequest, signal?: AbortSignal): Promise<ManagedProcessSnapshot[]> {
    const value: unknown = await this.control('/api/local-agent/kernel/processes', {
      method: 'POST', body: JSON.stringify(request), signal,
    }, request.waitMs);
    if (!isRecord(value) || !Array.isArray(value.jobs) || !value.jobs.every(isManagedProcessSnapshot)
      || value.jobs.some(job => job.sessionId !== request.sessionId || job.runId !== request.runId)) {
      throw new Error('managed_process_snapshot_invalid');
    }
    return value.jobs;
  }

  async execute(request: ToolExecutionRequest, onProgress?: (progress: ToolExecutionProgress) => Promise<void>): Promise<ToolExecutionReply> {
    const controller = new AbortController();
    const response = await this.postStream('/api/local-agent/kernel/execute', request, controller.signal);
    if (!response.ok || !response.headers.get('content-type')?.includes('application/x-ndjson')) {
      const envelope = await response.json() as { error?: string; message?: string };
      throw new Error(`${envelope.error ?? 'kernel_execution_http_failed'}:${envelope.message ?? response.status}`);
    }
    if (!response.body) throw new Error('kernel_execution_stream_missing');
    const reader = response.body.getReader();
    const decoder = new TextDecoder();
    let pending = '';
    try {
      while (true) {
        const { value, done } = await reader.read();
        pending += decoder.decode(value, { stream: !done });
        let newline: number;
        while ((newline = pending.indexOf('\n')) >= 0) {
          const line = pending.slice(0, newline); pending = pending.slice(newline + 1);
          if (!line.trim()) continue;
          const frame: unknown = JSON.parse(line);
          if (!isRecord(frame)) throw new Error('kernel_execution_frame_invalid');
          if (frame.type === 'error') throw new Error(`${frame.code}:${frame.message}`);
          if (frame.type === 'reply') {
            const reply = frame.reply as ToolExecutionReply;
            if (!reply || reply.callId !== request.callId || reply.requestId !== request.requestId) throw new Error('kernel_execution_reply_identity_invalid');
            return reply;
          }
          if (frame.type !== 'progress' || frame.callId !== request.callId || frame.attemptId !== request.attemptId || !isRecord(frame.progress)) {
            throw new Error('kernel_execution_progress_identity_invalid');
          }
          const progress = frame.progress;
          if (progress.type === 'started') {
            if (typeof progress.startedAt !== 'string' || !/^\d+$/u.test(progress.startedAt)) throw new Error('kernel_execution_started_invalid');
          } else if (progress.type !== 'output' || !['stdout', 'stderr'].includes(String(progress.stream))
            || !Number.isSafeInteger(progress.offset) || Number(progress.offset) < 0 || !Array.isArray(progress.bytes)
            || !progress.bytes.every((byte) => Number.isInteger(byte) && byte >= 0 && byte <= 255)) {
            throw new Error('kernel_execution_output_invalid');
          }
          await onProgress?.(progress as unknown as ToolExecutionProgress);
        }
        if (done) throw new Error('kernel_execution_reply_missing');
      }
    } finally {
      await reader.cancel().catch(() => undefined);
      reader.releaseLock();
      controller.abort();
    }
  }

  async cancel(callId: string, attemptId: string): Promise<ToolCancelReply> {
    return await this.control('/api/local-agent/kernel/cancel', {
      method: 'POST',
      body: JSON.stringify({ callId, attemptId }),
    });
  }

  async readRecord(callId: string): Promise<ToolExecutionRecord | null> {
    return await this.control(
      `/api/local-agent/kernel/records/${encodeURIComponent(callId)}`,
    );
  }
}

function decodePreparedToolDescriptors(value: unknown): readonly PreparedToolDescriptor[] {
  if (!Array.isArray(value)) throw new Error('kernel_tool_catalog_invalid');
  const seenNames = new Set<string>();
  const seenBindings = new Set<string>();
  return Object.freeze(value.map((candidate): PreparedToolDescriptor => {
    const fields = [
      'toolBindingRef',
      'name',
      'description',
      'inputSchema',
      'possibleEffects',
      'availability',
      'origin',
    ];
    if (isRecord(candidate) && Object.hasOwn(candidate, 'pluginUri')) fields.push('pluginUri');
    if (isRecord(candidate) && Object.hasOwn(candidate, 'availabilityReason')) fields.push('availabilityReason');
    if (isRecord(candidate) && Object.hasOwn(candidate, 'runtimeStatus')) fields.push('runtimeStatus');
    if (
      !isExactRecord(candidate, fields)
      || !isNonEmptyText(candidate.toolBindingRef)
      || !isNonEmptyText(candidate.name)
      || !/^[A-Za-z0-9_.-]+$/u.test(candidate.name)
      || !isNonEmptyText(candidate.description)
      || !isRecord(candidate.inputSchema)
      || !Array.isArray(candidate.possibleEffects)
      || candidate.possibleEffects.some((effect) => ![
        'localRead',
        'workspaceRead',
        'workspaceMutation',
        'process',
        'network',
        'external',
      ].includes(String(effect)))
      || new Set(candidate.possibleEffects.map(String)).size !== candidate.possibleEffects.length
      || candidate.availability !== 'callable' && candidate.availability !== 'blocked'
      || candidate.availabilityReason !== undefined && (candidate.availability !== 'blocked'
        || !isExactRecord(candidate.availabilityReason, ['code', 'message'])
        || !isNonEmptyText(candidate.availabilityReason.code) || !isNonEmptyText(candidate.availabilityReason.message))
      || candidate.runtimeStatus !== undefined && !isRecord(candidate.runtimeStatus)
      || candidate.origin !== 'coreBuiltin' && candidate.origin !== 'extension'
      || (candidate.origin === 'coreBuiltin' && candidate.pluginUri !== undefined)
      || (candidate.origin === 'extension'
        && (!isNonEmptyText(candidate.pluginUri)
          || !/^plugin:\/\/[^@\s]+@[^@\s]+$/u.test(candidate.pluginUri)))
      || seenNames.has(candidate.name)
      || seenBindings.has(candidate.toolBindingRef)
    ) throw new Error('kernel_tool_catalog_invalid');
    seenNames.add(candidate.name);
    seenBindings.add(candidate.toolBindingRef);
    return Object.freeze({
      toolBindingRef: candidate.toolBindingRef,
      name: candidate.name,
      description: candidate.description,
      inputSchema: structuredClone(candidate.inputSchema),
      possibleEffects: [...candidate.possibleEffects] as PreparedToolDescriptor['possibleEffects'],
      availability: candidate.availability,
      ...(candidate.availabilityReason ? { availabilityReason: structuredClone(candidate.availabilityReason) as PreparedToolDescriptor['availabilityReason'] } : {}),
      ...(candidate.runtimeStatus ? { runtimeStatus: structuredClone(candidate.runtimeStatus) } : {}),
      origin: candidate.origin,
      ...(candidate.origin === 'extension'
        ? { pluginUri: candidate.pluginUri as PreparedToolDescriptor['pluginUri'] }
        : {}),
    });
  }).sort((left, right) => left.name.localeCompare(right.name, 'en')));
}

export class HttpProviderPort extends LocalAgentHttpPort implements ProviderPort {
  async *stream(
    request: ProviderRequest,
    signal: AbortSignal,
  ): AsyncIterable<ProviderEvent> {
    yield* this.providerStream('/api/local-agent/provider/stream', request, request.requestId, signal, request.providerAttemptId);
  }

  streamEvidence(ticket: JsonObject, signal: AbortSignal): AsyncIterable<ProviderEvent> {
    const body = { projectId: ticket.projectId, approvalId: ticket.id, token: ticket.token };
    return this.providerStream('/api/local-agent/evidence-review/stream', body, 'evidence-review-' + ticket.id, signal);
  }

  private async *providerStream(path: string, body: unknown, requestId: string, signal: AbortSignal, attemptId?: string): AsyncIterable<ProviderEvent> {
    try {
      const response = await this.postStream(path, body, signal);
      if (!response.ok || !response.body) {
        await response.body?.cancel();
        throw new Error(`provider_http_failed:${response.status}`);
      }
      if (!(response.headers.get('content-type') ?? '').startsWith('text/event-stream')) {
        await response.body.cancel();
        throw new LoopFailure('provider_content_type_invalid', 'Provider 本地流响应 Content-Type 无效。');
      }
      yield* decodeProviderEvents(response.body, requestId, signal, attemptId);
    } catch (error) {
      if (signal.aborted && (error === signal.reason
        || error instanceof Error && error.name === 'AbortError' && error.cause === signal.reason)) throw signal.reason;
      if (error instanceof LoopFailure) throw error;
      const fact = errorFact(error);
      if (error instanceof AggregateError && error.errors[0] instanceof LoopFailure) throw new LoopFailure(fact.code, fact.message, fact.diagnostics);
      throw new LoopFailure('provider_stream_failed', transportErrorMessage(error), {
        source: 'sessionTransport', phase: 'localStream', category: 'transport', retryable: false,
        causes: fact.diagnostics?.causes ?? [{ message: fact.message }],
        ...(fact.diagnostics?.secondary ? { secondary: fact.diagnostics.secondary } : {}),
      });
    }
  }
}

interface HttpRunPreparationPortOptions extends HttpPortOptions {
  codingTools?: boolean;
  stableCoreInstructions: readonly InstructionContribution[];
  promptContributions?: readonly InstructionContribution[];
  environmentInstructions?: ProductEnvironmentInstructions;
}

export class HttpRunPreparationPort extends LocalAgentHttpPort implements RunPreparationPort {
  readonly #instructions: readonly InstructionContribution[];
  readonly #environmentInstructions?: ProductEnvironmentInstructions;
  readonly #codingTools: boolean;

  constructor(options: HttpRunPreparationPortOptions) {
    super(options);
    this.#codingTools = options.codingTools === true;
    this.#environmentInstructions = options.environmentInstructions;
    this.#instructions = Object.freeze([...options.stableCoreInstructions, ...(options.promptContributions ?? [])]
      .map((instruction) => Object.freeze({ ...instruction })));
  }

  async prepare(request: PrepareRunRuntimeRequest): Promise<PreparedRunRuntime> {
    try { return await this.prepareView(request); }
    catch (cause) {
      if (!request.modelActivation || cause instanceof RemoteRejection) throw cause;
      const error = errorFact(cause);
      const detail = isLocalAgentErrorValue(error) ? error : undefined;
      throw new LoopFailure('plugin_activation_outcome_unknown', 'No conclusive plugin preparation receipt; do not automatically retry.'
        + (detail ? ` ${detail.code}: ${detail.message}` : ''), detail?.diagnostics);
    }
  }

  private async prepareView(request: PrepareRunRuntimeRequest): Promise<PreparedRunRuntime> {
    const { previousProviderToolAliases, existingPresentation, ...kernelRequest } = request;
    const shared = !existingPresentation || existingPresentation.coreToolInterface === 'shared';
    const coding = existingPresentation ? existingPresentation.codingTools === true : this.#codingTools;
    const path = '/api/local-agent/runtime/prepare-run';
    const init = {
      method: 'POST',
      body: JSON.stringify(kernelRequest),
    };
    // Restore only looks up an existing binding. Preparation may start MCP servers
    // and acquire resources; retain its reply so its original owner can release them.
    const value = request.restoreEnvironment ? await this.control(path, init) : await this.json(path, init);
    if (!isExactRecord(value, [
      'schemaVersion',
      'type',
      'sessionId',
      'runId',
      'provider',
      'webSearch',
      'extensionGenerationRef',
      'kernelCatalogSnapshotRef',
      'tools',
      'toolPromptProviders',
      'pluginConfig',
      'selectedPlugins',
      'environment',
      'agentCapabilities',
      'contextManagement',
    ], ['approvalReviewer', 'approvalReviewerError', 'agentToolsEnabled', 'toolSelection', 'projectInstructions', 'userSystemPrompt', 'collaborationRole', 'mode', 'subagentSettings', 'skillReferences'])) throw new Error('run_runtime_prepared_invalid');
    if (
      value.schemaVersion !== LOCAL_AGENT_PROTOCOL_VERSION
      || value.type !== 'run.runtime.prepared'
      || value.sessionId !== request.sessionId
      || value.runId !== request.runId
      || !isNonEmptyText(value.extensionGenerationRef)
      || !isNonEmptyText(value.kernelCatalogSnapshotRef)
    ) throw new Error('run_runtime_prepared_invalid');
    const releaseRequest = {
      sessionId: request.sessionId,
      runId: request.runId,
      kernelCatalogSnapshotRef: value.kernelCatalogSnapshotRef,
    };
    try {
      if (value.collaborationRole !== undefined && value.collaborationRole !== 'planner' && value.collaborationRole !== 'standard') throw new Error('session_role_invalid');
      if (value.mode !== undefined && value.mode !== 'minimal' && value.mode !== 'full') throw new Error('session_mode_invalid');
      const agentCapabilities = decodeAgentCapabilities(value.agentCapabilities);
      const subagentSettings = value.subagentSettings === undefined ? undefined : decodeAgentSettings(value.subagentSettings);
      if (value.agentToolsEnabled === true && !subagentSettings) throw new Error('agent_settings_missing');
      const toolSelection = value.toolSelection === undefined ? undefined : decodeAgentToolSelection(value.toolSelection);
      if (value.agentToolsEnabled !== undefined && typeof value.agentToolsEnabled !== 'boolean') throw new Error('agent_runtime_capabilities_invalid');
      const provider = decodeProviderRuntime(value.provider);
      const approvalReviewer = value.approvalReviewer === undefined
        ? undefined : decodeProviderRuntime(value.approvalReviewer);
      const approvalReviewerError = value.approvalReviewerError;
      if (approvalReviewerError !== undefined
        && (approvalReviewer !== undefined || !isLocalAgentErrorValue(approvalReviewerError))) {
        throw new Error('run_runtime_approval_reviewer_error_invalid');
      }
      if (provider.reasoningEffortOverride !== request.reasoningEffortOverride) {
        throw new Error('run_runtime_reasoning_override_mismatch');
      }
      const pluginConfig = decodeRunPluginConfig(value.pluginConfig);
      if (pluginConfig.extensionGenerationRef !== value.extensionGenerationRef) {
        throw new Error('run_runtime_extension_identity_mismatch');
      }
      if (request.profileId !== undefined && provider.profileId !== request.profileId) {
        throw new Error('run_runtime_profile_identity_mismatch');
      }
      const tools = [...decodePreparedToolDescriptors(value.tools)];
      const webSearch = decodeWebSearchBinding(value.webSearch, provider, tools);
      const selectedPlugins = decodeSelectedPluginSnapshot(
        value.selectedPlugins,
        value.extensionGenerationRef,
        request,
      );
      const toolPromptProviders = decodeToolPromptProviderSnapshots(value.toolPromptProviders);
      const toolPromptContributions = prepareToolPromptContributions(
        toolPromptProviders,
        tools,
        selectedPlugins,
      );
      const providerToolAliases = createProviderToolAliases([
        ...tools
          .filter((tool) => tool.availability === 'callable')
          .map((tool) => tool.name),
        ...(toolSelection?.controls ?? sessionControlToolDefinitions().map(tool => tool.name)),
      ], existingPresentation ? previousProviderToolAliases : aliasesForNewCoreInterface(previousProviderToolAliases),
        shared ? 'shared' : coding);
      const { data: environment } = decodeSessionEnvironment(value.environment);
      const userPrompt = userSystemPromptContribution(value.userSystemPrompt);
      // Validate Kernel sources on every response. Only a new run composes their wording.
      const project = projectInstructionContributions(value.projectInstructions, coding);
      const instructions = existingPresentation?.instructions
        ?? [...this.#instructions, ...userPrompt, ...(this.#environmentInstructions?.(environment) ?? []), ...project];
      return {
        runtimeSnapshot: Object.freeze({
          ...(value.collaborationRole ? { collaborationRole: value.collaborationRole } : {}),
          ...(value.mode ? { mode: value.mode as 'minimal' | 'full' } : {}),
          ...(shared ? { coreToolInterface: 'shared' as const } : {}),
          ...(coding ? { codingTools: true as const } : {}),
          contextManagement: decodeContextManagementSettings(value.contextManagement),
          ...(subagentSettings ? { subagentSettings } : {}),
          agentCapabilities,
          ...(toolSelection ? { toolSelection } : {}),
          ...(value.agentToolsEnabled === true ? { agentToolsEnabled: true } : {}),
          runRuntimeSnapshotRef: `run-runtime:${request.sessionId}:${request.runId}`,
          extensionGenerationRef: value.extensionGenerationRef,
          kernelCatalogSnapshotRef: value.kernelCatalogSnapshotRef,
          provider,
          ...(approvalReviewer ? { approvalReviewer } : {}),
          ...(approvalReviewerError ? { approvalReviewerError: structuredClone(approvalReviewerError) } : {}),
          webSearch,
          environment,
          permissions: pluginConfig.permissions,
          instructions: [...runtimeInstructions(instructions)],
          tools,
          toolPromptContributions: toolPromptContributions as PreparedToolPromptContribution[],
          providerToolAliases,
          selectedPlugins,
          ...(value.skillReferences === undefined ? {} : { skillReferences: decodeSkillReferences(value.skillReferences) }),
        }),
      };
    } catch (error) {
      // Only initial acquisition owns whole-run rollback. A captured presentation or an
      // explicit same-run operation borrows resources that still serve other calls and jobs.
      if (existingPresentation || request.restoreEnvironment || request.modelActivation
        || request.rebindHost || request.refreshPlugins !== undefined) throw error;
      try {
        await this.release(releaseRequest);
      } catch (releaseError) {
        throw new AggregateError([error, releaseError], 'run_runtime_prepare_rollback_failed');
      }
      throw error;
    }
  }

  async retireToolViews(request: RetireToolViewsRequest): Promise<void> {
    const value = await this.json('/api/local-agent/runtime/retire-tool-views', {
      method: 'POST', body: JSON.stringify(request),
    });
    if (!isExactRecord(value, ['sessionId', 'runId', 'keepKernelCatalogSnapshotRef'])
      || value.sessionId !== request.sessionId || value.runId !== request.runId
      || value.keepKernelCatalogSnapshotRef !== request.keepKernelCatalogSnapshotRef) {
      throw new Error('tool_views_retired_invalid');
    }
  }

  async release(request: ReleaseRunRuntimeRequest): Promise<ReleaseRunRuntimeResult> {
    const released = decodeRunRuntimeReleased(await this.control('/api/local-agent/runtime/release-run', {
      method: 'POST',
      body: JSON.stringify(request),
    }), request);
    return Object.freeze({
      kernelCatalogSnapshotRef: released.kernelCatalogSnapshotRef,
      alreadyReleased: released.alreadyReleased,
      ...(released.recoveredAfterRestart ? { recoveredAfterRestart: true as const } : {}),
    });
  }
}

function userSystemPromptContribution(value: unknown): InstructionContribution[] {
  if (value === undefined) return [];
  if (typeof value !== 'string' || Buffer.byteLength(value) > 64 * 1024) throw new Error('run_runtime_user_system_prompt_invalid');
  return value.trim() ? [{ id: USER_SYSTEM_PROMPT_ID, text: value }] : [];
}

function projectInstructionContributions(value: unknown, coding = false): InstructionContribution[] {
  if (value === undefined) return [];
  if (!Array.isArray(value)) throw new Error('run_runtime_project_instructions_invalid');
  const sources = value.map(source => {
    if (!isExactRecord(source, ['path', 'text']) || !isNonEmptyText(source.path)
      || typeof source.text !== 'string') throw new Error('run_runtime_project_instructions_invalid');
    return { path: source.path, text: source.text };
  }).filter(source => source.text.trim().length > 0);
  if (sources.length === 0) return [];
  return [{
    id: 'achbit.project-instructions',
    text: ['Project-specific instructions and guidelines:',
      ...(!coding ? ['Project instructions apply to the directory containing each file and its descendants. '
        + 'More specific instructions take precedence within their scope.'] : []),
      ...sources.map(source => `<project_instructions path=${JSON.stringify(source.path)}>\n${source.text}\n</project_instructions>`),
    ].join('\n\n'),
  }];
}

function decodeProviderRuntime(value: unknown): ProviderRuntimeSnapshot {
  if (
    !isExactRecord(value, [
      'providerRuntimeRef',
      'profileId',
      'contextWindowTokens',
      'maxOutputTokens',
      'apiSurface',
      'hostedWebSearch',
    ], ['reasoningEffort', 'reasoningEffortOverride', 'thinking', 'fileInputMediaTypes', 'inputTokenCalibrationKey', 'continuationKey', 'model'])
    || value.model !== undefined && !isNonEmptyText(value.model)
    || !isNonEmptyText(value.providerRuntimeRef)
    || value.inputTokenCalibrationKey !== undefined && (typeof value.inputTokenCalibrationKey !== 'string'
      || value.inputTokenCalibrationKey.length < 1 || value.inputTokenCalibrationKey.length > 128
      || /[^!-~]/u.test(value.inputTokenCalibrationKey))
    || value.continuationKey !== undefined && (typeof value.continuationKey !== 'string'
      || value.continuationKey.length < 1 || value.continuationKey.length > 128 || /[^!-~]/u.test(value.continuationKey))
    || !isNonEmptyText(value.profileId)
    || !isPositiveSafeInteger(value.contextWindowTokens)
    || !isPositiveSafeInteger(value.maxOutputTokens)
    || value.maxOutputTokens >= value.contextWindowTokens
    || !['chatCompletions', 'responses', 'anthropicMessages', 'ollamaChat']
      .includes(String(value.apiSurface))
    || value.hostedWebSearch !== 'none' && value.hostedWebSearch !== 'web_search'
    || value.hostedWebSearch === 'web_search' && value.apiSurface !== 'responses'
    || value.fileInputMediaTypes !== undefined && (!Array.isArray(value.fileInputMediaTypes)
      || value.fileInputMediaTypes.some(type => type !== 'application/pdf')
      || new Set(value.fileInputMediaTypes).size !== value.fileInputMediaTypes.length
      || value.fileInputMediaTypes.length > 0 && value.apiSurface !== 'chatCompletions')
    || [value.reasoningEffort, value.reasoningEffortOverride].some((effort) => effort !== undefined && !isLlmReasoningEffort(effort))
    || value.thinking !== undefined && !['enabled', 'disabled'].includes(String(value.thinking))
    || value.reasoningEffortOverride !== undefined && (value.reasoningEffort !== value.reasoningEffortOverride || value.thinking === 'disabled')
  ) throw new Error('provider_runtime_snapshot_invalid');
  return Object.freeze({
    providerRuntimeRef: value.providerRuntimeRef,
    ...(typeof value.model === 'string' ? {model:value.model} : {}),
    ...(value.inputTokenCalibrationKey !== undefined ? { inputTokenCalibrationKey: value.inputTokenCalibrationKey as string } : {}),
    ...(value.continuationKey !== undefined ? { continuationKey: value.continuationKey as string } : {}),
    profileId: value.profileId,
    fileInputMediaTypes: [...((value.fileInputMediaTypes ?? []) as string[])],
    contextWindowTokens: value.contextWindowTokens,
    maxOutputTokens: value.maxOutputTokens,
    apiSurface: value.apiSurface as ProviderRuntimeSnapshot['apiSurface'],
    hostedWebSearch: value.hostedWebSearch as ProviderRuntimeSnapshot['hostedWebSearch'],
    ...(value.reasoningEffort ? { reasoningEffort: value.reasoningEffort as ProviderRuntimeSnapshot['reasoningEffort'] } : {}),
    ...(value.reasoningEffortOverride ? { reasoningEffortOverride: value.reasoningEffortOverride as ProviderRuntimeSnapshot['reasoningEffortOverride'] } : {}),
    ...(value.thinking ? { thinking: value.thinking as ProviderRuntimeSnapshot['thinking'] } : {}),
  });
}

function decodeWebSearchBinding(
  value: unknown,
  provider: ProviderRuntimeSnapshot,
  tools: readonly PreparedToolDescriptor[],
): RunRuntimeSnapshot['webSearch'] {
  const kernelSearchCallable = tools.some((tool) => (
    tool.name === 'web.search' && tool.availability === 'callable'
  ));
  if (
    isExactRecord(value, ['owner', 'providerToolType'])
    && value.owner === 'providerHosted'
    && value.providerToolType === 'web_search'
    && provider.apiSurface === 'responses'
    && provider.hostedWebSearch === 'web_search'
    && !kernelSearchCallable
  ) return Object.freeze({ owner: 'providerHosted', providerToolType: 'web_search' });
  if (
    isExactRecord(value, ['owner', 'toolName'])
    && value.owner === 'kernelAdapter'
    && value.toolName === 'web.search'
    && kernelSearchCallable
  ) return Object.freeze({ owner: 'kernelAdapter', toolName: 'web.search' });
  if (
    isExactRecord(value, ['owner'])
    && value.owner === 'unavailable'
    && !kernelSearchCallable
  ) return Object.freeze({ owner: 'unavailable' });
  throw new Error('run_runtime_web_search_binding_invalid');
}

function decodeSkillReferences(value: unknown): import('@achbit/protocol').SkillReference[] {
  if (!Array.isArray(value)) throw new Error('skill_references_invalid');
  const seen = new Set<string>();
  return value.map(item => {
    if (!isExactRecord(item, ['uri','displayName','shortDescription'], ['workspaceId','path'])
      || !isNonEmptyText(item.uri) || !/^plugin:\/\/[\w.-]+@[\w.-]+$/u.test(item.uri) || seen.has(item.uri)
      || !isNonEmptyText(item.displayName) || !isNonEmptyText(item.shortDescription)
      || (item.workspaceId === undefined) !== (item.path === undefined)
      || item.path !== undefined && (!isNonEmptyText(item.workspaceId) || !isNonEmptyText(item.path) || !validLogicalPath(item.path))) throw new Error('skill_reference_invalid');
    seen.add(item.uri);
    return {uri:item.uri, displayName:item.displayName, shortDescription:item.shortDescription,
      ...(isNonEmptyText(item.workspaceId) && isNonEmptyText(item.path) ? {workspaceId:item.workspaceId,path:item.path} : {})};
  });
}

function decodeSelectedPluginSnapshot(
  value: unknown,
  extensionGenerationRef: string,
  request: PrepareRunRuntimeRequest,
): SelectedPluginSnapshot {
  if (
    !isExactRecord(value, ['catalogRevision', 'plugins'])
    || !isNonEmptyText(value.catalogRevision)
    || !Array.isArray(value.plugins)
  ) throw new Error('selected_plugin_snapshot_invalid');
  const seen = new Set<string>();
  const plugins = value.plugins.map((plugin) => {
    if (
      !isExactRecord(plugin, [
        'uri',
        'pluginArtifactRef',
        'pluginInstanceRef',
        'extensionGenerationRef',
        'capabilityRefs',
      ], ['skillEntryPath'])
      || plugin.skillEntryPath !== undefined && !isNonEmptyText(plugin.skillEntryPath)
      || typeof plugin.uri !== 'string'
      || !/^plugin:\/\/[A-Za-z0-9][A-Za-z0-9._-]*@[A-Za-z0-9][A-Za-z0-9._-]*$/u.test(plugin.uri)
      || seen.has(plugin.uri)
      || !isNonEmptyText(plugin.pluginArtifactRef)
      || !isNonEmptyText(plugin.pluginInstanceRef)
      || plugin.extensionGenerationRef !== extensionGenerationRef
      || !Array.isArray(plugin.capabilityRefs)
      || plugin.capabilityRefs.some((capability) => !isNonEmptyText(capability))
    ) throw new Error('selected_plugin_snapshot_invalid');
    seen.add(plugin.uri);
    return {
      uri: plugin.uri as SelectedPluginSnapshot['plugins'][number]['uri'],
      pluginArtifactRef: plugin.pluginArtifactRef,
      pluginInstanceRef: plugin.pluginInstanceRef,
      extensionGenerationRef,
      capabilityRefs: [...plugin.capabilityRefs] as string[],
      ...(plugin.skillEntryPath === undefined ? {} : { skillEntryPath: plugin.skillEntryPath }),
    };
  });
  const requested = request.pluginSelections ?? [];
  const admitted = [...requested, ...(request.inheritedPluginSelections ?? [])];
  const matches = (selection: (typeof admitted)[number], plugin: (typeof plugins)[number]) =>
    selection.previousMcpRegistration === undefined ? selection.uri === plugin.uri
      : plugin.uri.endsWith('@mcp') && plugin.capabilityRefs.filter(ref => ref.startsWith('mcp-server:')).length === 1
        && plugin.capabilityRefs.includes(`mcp-server:${selection.previousMcpRegistration}`);
  if (
    (admitted.length > 0 || request.restoreEnvironment)
    && (
      (!request.refreshPlugins && requested.some(selection => !plugins.some(plugin => matches(selection, plugin))))
      || plugins.some(plugin => !admitted.some(selection => matches(selection, plugin)))
    )
  ) throw new Error('selected_plugin_snapshot_identity_mismatch');
  return {
    catalogRevision: value.catalogRevision,
    plugins,
  };
}

function decodeRunRuntimeReleased(
  value: unknown,
  request: ReleaseRunRuntimeRequest,
): ReleaseRunRuntimeResult {
  if (
    !isExactRecord(value, [
      'schemaVersion',
      'type',
      'sessionId',
      'runId',
      'kernelCatalogSnapshotRef',
      'released',
      'alreadyReleased',
    ], ['recoveredAfterRestart'])
    || value.schemaVersion !== KERNEL_REPLY_VERSION
    || value.type !== 'tool.catalog.released'
    || value.sessionId !== request.sessionId
    || value.runId !== request.runId
    || value.kernelCatalogSnapshotRef !== request.kernelCatalogSnapshotRef
    || value.released !== true
    || typeof value.alreadyReleased !== 'boolean'
    || (value.recoveredAfterRestart !== undefined && value.recoveredAfterRestart !== true)
  ) throw new Error('kernel_tool_catalog_released_invalid');
  return Object.freeze({
    kernelCatalogSnapshotRef: request.kernelCatalogSnapshotRef,
    alreadyReleased: value.alreadyReleased,
    ...(value.recoveredAfterRestart ? { recoveredAfterRestart: true as const } : {}),
  });
}

async function* decodeProviderEvents(
  body: ReadableStream<Uint8Array>,
  requestId: string,
  signal: AbortSignal,
  attemptId?: string,
): AsyncIterable<ProviderEvent> {
  const reader = body.getReader();
  const decoder = new TextDecoder('utf-8', { fatal: true });
  let buffer = '';
  let exhausted = false;
  let primaryFailure: unknown;
  try {
    while (true) {
      if (signal.aborted) throw signal.reason ?? new Error('provider_cancelled');
      const chunk = await reader.read();
      if (chunk.done) {
        exhausted = true;
        buffer += decoder.decode();
        if (buffer.trim()) throw new LoopFailure('provider_sse_truncated', 'Provider SSE 帧未完整结束。');
        return;
      }
      buffer += decoder.decode(chunk.value, { stream: true });
      while (true) {
        const boundary = buffer.search(/\r?\n\r?\n/u);
        if (boundary < 0) break;
        const frame = buffer.slice(0, boundary);
        const match = buffer.slice(boundary).match(/^\r?\n\r?\n/u);
        buffer = buffer.slice(boundary + (match?.[0].length ?? 2));
        if (!frame.trim()) continue;
        const event = decodeProviderFrame(frame);
        if (event.requestId !== requestId) throw new LoopFailure('provider_request_identity_mismatch', 'Provider 请求身份不一致。');
        if (attemptId && event.providerAttemptId !== attemptId && !(event.type === 'failed' && event.providerAttemptId === undefined)) throw new LoopFailure('provider_attempt_identity_mismatch', 'Provider 尝试身份不一致。');
        yield event;
      }
    }
  } catch (error) { primaryFailure = error; throw error; }
  finally {
    try { if (!exhausted) await reader.cancel(); }
    catch (cleanupError) {
      if (cleanupError === primaryFailure) throw primaryFailure;
      if (primaryFailure !== undefined) throw new AggregateError([primaryFailure, cleanupError], errorFact(primaryFailure).message);
      throw cleanupError;
    } finally { reader.releaseLock(); }
  }
}

function decodeProviderFrame(frame: string): ProviderEvent {
  const data = frame
    .split(/\r?\n/u)
    .filter((line) => line.startsWith('data:'))
    .map((line) => line.slice(5).trimStart())
    .join('\n');
  if (!data) throw new LoopFailure('provider_sse_data_missing', 'Provider SSE 帧缺少 data。');
  let value: unknown;
  try { value = JSON.parse(data); } catch { throw new LoopFailure('provider_event_json_invalid', 'Provider SSE data 不是有效的 JSON。'); }
  if (!isExactRecord(value, ['schemaVersion', 'requestId', 'type', 'data'], ['providerAttemptId'])) {
    throw new LoopFailure('provider_event_invalid', 'Provider 事件字段不符合协议。');
  }
  if (
    value.schemaVersion !== 'achbit.provider-event'
    || !isNonEmptyText(value.requestId)
    || !isRecord(value.data)
  ) throw new LoopFailure('provider_event_invalid', 'Provider 事件字段不符合协议。');
  switch (value.type) {
    case 'tool.call.delta': {
      const fields = ['callIndex', 'callId', 'name', 'argumentsDelta'];
      if (Object.hasOwn(value.data, 'outputIndex')) fields.push('outputIndex');
      if (!isExactRecord(value.data, fields)
        || !Number.isSafeInteger(value.data.callIndex) || Number(value.data.callIndex) < 0
        || !isNonEmptyText(value.data.callId) || !isNonEmptyText(value.data.name)
        || typeof value.data.argumentsDelta !== 'string'
        || value.data.outputIndex !== undefined && (!Number.isSafeInteger(value.data.outputIndex) || Number(value.data.outputIndex) < 0)) {
        throw new LoopFailure('provider_event_invalid', 'Provider 事件字段不符合协议。');
      }
      break;
    }
    case 'text.delta':
    case 'reasoning.delta':
      {
        const fields = ['text'];
        if (Object.hasOwn(value.data, 'outputIndex')) fields.push('outputIndex');
        if (value.type === 'reasoning.delta' && Object.hasOwn(value.data, 'kind')) {
          if (!['text', 'summary'].includes(String(value.data.kind))) throw new LoopFailure('provider_event_invalid', 'Provider 事件字段不符合协议。');
          fields.push('kind');
        }
        if (
          !isExactRecord(value.data, fields)
          || typeof value.data.text !== 'string'
          || value.data.outputIndex !== undefined
            && (!Number.isSafeInteger(value.data.outputIndex) || Number(value.data.outputIndex) < 0)
        ) {
          throw new LoopFailure('provider_event_invalid', 'Provider 事件字段不符合协议。');
        }
      }
      break;
    case 'output.item.completed':
      if (
        !isExactRecord(value.data, ['outputIndex', 'item'])
        || !Number.isSafeInteger(value.data.outputIndex)
        || Number(value.data.outputIndex) < 0
        || !isRecord(value.data.item)
        || !['message', 'reasoning', 'function_call', 'web_search_call']
          .includes(String(value.data.item.type))
      ) throw new LoopFailure('provider_event_invalid', 'Provider 事件字段不符合协议。');
      break;
    case 'assistant.message':
      {
        const fields = ['messageId', 'content'];
        if (Object.hasOwn(value.data, 'reasoningContent')) fields.push('reasoningContent');
        if (Object.hasOwn(value.data, 'reasoningSignature')) fields.push('reasoningSignature');
        if (Object.hasOwn(value.data, 'providerReplay')) {
          fields.push('providerReplay');
          decodeProviderNativeReplay(value.data.providerReplay);
        }
      if (
        !isExactRecord(value.data, fields)
        || !isNonEmptyText(value.data.messageId)
        || typeof value.data.content !== 'string'
        || value.data.reasoningContent !== undefined
          && !isNonEmptyText(value.data.reasoningContent)
        || value.data.reasoningSignature !== undefined
          && !isNonEmptyText(value.data.reasoningSignature)
        || value.data.reasoningSignature !== undefined
          && (value.data.reasoningContent === undefined || value.data.providerReplay !== undefined)
      ) throw new LoopFailure('provider_event_invalid', 'Provider 事件字段不符合协议。');
      break;
      }
    case 'tool.call':
      if (
        !(isExactRecord(value.data, ['callId', 'name', 'input'], ['thoughtSignature']) && isRecord(value.data.input)
          || isExactRecord(value.data, ['callId', 'name', 'arguments'], ['thoughtSignature']) && typeof value.data.arguments === 'string')
        || !isNonEmptyText(value.data.callId)
        || value.data.thoughtSignature !== undefined && !isNonEmptyText(value.data.thoughtSignature)
        || !isNonEmptyText(value.data.name)
      ) throw new LoopFailure('provider_event_invalid', 'Provider 事件字段不符合协议。');
      break;
    case 'hosted.web-search.completed':
      if (
        !isExactRecord(value.data, ['item'])
        || !isRecord(value.data.item)
        || value.data.item.type !== 'web_search_call'
        || !isNonEmptyText(value.data.item.id)
        || value.data.item.status !== 'completed'
          && value.data.item.status !== 'failed'
        || value.data.item.action !== undefined && !isRecord(value.data.item.action)
      ) throw new LoopFailure('provider_event_invalid', 'Provider 事件字段不符合协议。');
      break;
    case 'completed':
      break;
    case 'failed':
      if (
        !isLocalAgentErrorValue(value.data)
        || !isNonEmptyText(value.data.code)
        || !isNonEmptyText(value.data.message)
      ) throw new LoopFailure('provider_event_invalid', 'Provider 事件字段不符合协议。');
      break;
    default:
      throw new LoopFailure('provider_event_invalid', 'Provider 事件字段不符合协议。');
  }
  return value as unknown as ProviderEvent;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === 'object' && !Array.isArray(value);
}

function isExactRecord(value: unknown, keys: readonly string[], optional: readonly string[] = []): value is Record<string, unknown> {
  return isRecord(value)
    && keys.every((key) => Object.hasOwn(value, key))
    && Object.keys(value).every((key) => keys.includes(key) || optional.includes(key));
}

function isNonEmptyText(value: unknown): value is string {
  return typeof value === 'string' && Boolean(value.trim());
}

function isPositiveSafeInteger(value: unknown): value is number {
  return Number.isSafeInteger(value) && Number(value) > 0;
}
