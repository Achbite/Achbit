import focusAttachment from '../../../../contracts/agent-runtime/focus-attachment.txt?raw';
import { EventSourceParserStream } from 'eventsource-parser/stream';
import { pastedImageBytes, type PastedImageInput } from './pastedImage';
import { shouldUploadMessageText } from './pastedText';
import {
  type AgentRecipe,
  type AgentSettings,
  type CommandReply,
  type ConversationCatalog,
  type ConversationCatalogManagement,
  type ConversationCommand,
  type ConversationSessionStatus,
  type FilesystemReference,
  type PluginCatalogProjection,
  type SessionProjection,
  RUN_PROJECTION_STATUSES,
} from '@achbit/protocol';
import { getHostConnectionHeaders, getKernelApiBase } from './hostTarget';
import { nativeHostBinding } from './nativeBrowser';
import { isShellResultSummary } from './shellActivityCodec';
import { archivedMeasurements, deferredShells, HistoryDetail } from './desktopHistory';
import { decodeProjection } from './local-agent/projection';
import {
  decodeCommandReply,
  decodeCatalog,
  decodePluginCatalog,
  decodeCatalogManagement,
} from './local-agent/catalog';
import { isFilesystemReference } from './local-agent/messages';
import { isTodoList } from './local-agent/decisions';
import {
  isContextUsage,
  validWindowMeasurement,
  isContextComposition,
  contextPartitionsAreValid,
} from './local-agent/context';
import { isTokenUsage } from './local-agent/tokenUsage';
import { isDeliverable } from './local-agent/activities';
import {
  isNullable,
  isArrayOf,
  isExactRecord,
  isIdentifier,
  isStreamId,
  isNaturalNumber,
  isPositiveNaturalNumber,
  isRecord,
  isStringChoice,
} from './local-agent/shape';
import { validateTranscriptPage, decodeRevisionWindow } from './local-agent/readingWindow';

interface ApiEnvelope<T> {
  ok: boolean;
  data?: T | null;
  error?: string | null;
  message?: string | null;
}

const API_BASE = getKernelApiBase();

export interface ConversationResourceReadResult {
  workspaceId?: string | null;
  logicalPath: string;
  content: string;
  sizeBytes: number;
  fileSizeBytes: number;
  startLine: number;
  endLine: number;
  nextByte?: number;
  truncated?: boolean;
}

export async function createLocalAgentSession(
  input: {
    sessionId?: string;
    workspacePaths?: string[];
    projectId?: string;
    profileId?: string;
    recipe?: Pick<AgentRecipe, 'reasoningEffort'>;
    subagentSettings?: AgentSettings;
  },
  signal?: AbortSignal,
): Promise<SessionProjection> {
  const projection = await request<unknown>(
    `${API_BASE}/conversation/sessions`,
    {
      method: 'POST',
      body: JSON.stringify(input),
      signal,
    },
  );
  return decodeProjection(projection, input.sessionId);
}

export async function branchConversation(sessionId: string, messageId: string): Promise<SessionProjection> {
  const value = await request<unknown>(`${API_BASE}/conversation/sessions/${encodeURIComponent(sessionId)}/branch`, {
    method: 'POST', body: JSON.stringify({ messageId }),
  });
  const projection = decodeProjection(value);
  const origin = projection.messages.at(-1)?.branchOrigin;
  if (projection.sessionId === sessionId || !origin?.tip || origin.sessionId !== sessionId || origin.messageId !== messageId) {
    throw new Error('conversation_branch_mismatch');
  }
  return projection;
}

export async function getConversationCatalog(
  signal?: AbortSignal,
): Promise<ConversationCatalog> {
  return decodeCatalog(await request<unknown>(
    `${API_BASE}/conversation/catalog`,
    { signal },
  ));
}

/** Host catalog commits invalidate the view; status polling does not discover conversations. */
export async function watchConversationCatalog(signal: AbortSignal, changed: () => void): Promise<void> {
  const response = await fetch(`${API_BASE}/conversation/catalog/events`, { signal,
    headers: { ...getHostConnectionHeaders(), Accept: 'text/event-stream' } });
  if (!response.ok || !response.headers.get('content-type')?.startsWith('text/event-stream') || !response.body) {
    const detail = await response.text();
    let message = detail;
    try { const error = JSON.parse(detail) as ApiEnvelope<unknown>; message = error.message ?? error.error ?? detail; }
    catch { /* Keep the original transport error. */ }
    throw new Error(message || `conversation_catalog_watch_failed:HTTP ${response.status}`);
  }
  const reader = response.body.pipeThrough(new TextDecoderStream()).pipeThrough(new EventSourceParserStream()).getReader();
  try {
    while (!signal.aborted) {
      const result = await reader.read();
      if (result.done) throw new Error('conversation_catalog_watch_closed');
      if (result.value.event === 'ready' || result.value.event === 'change') changed();
    }
  } finally { await reader.cancel(); reader.releaseLock(); }
}

export async function getConversationStatuses(signal?: AbortSignal): Promise<ConversationSessionStatus[]> {
  const response = await conversationFetch(`${API_BASE}/conversation/statuses`, { signal });
  const value = await envelopeData<unknown>(response);
  if (!Array.isArray(value) || !value.every((item) => (
    isExactRecord(item, ['sessionId', 'revision', 'run'])
    && isIdentifier(item.sessionId)
    && Number.isSafeInteger(item.revision) && Number(item.revision) >= 1
    && (item.run === null || (
      isExactRecord(item.run, ['runId', 'status'], ['waitingReason'])
      && isIdentifier(item.run.runId)
      && RUN_PROJECTION_STATUSES.includes(item.run.status as never)
      && (item.run.waitingReason === undefined
        || isStringChoice(item.run.waitingReason, ['approval', 'userInput', 'plan']))
    ))
  ))) throw new Error('conversation_statuses_invalid');
  return value as ConversationSessionStatus[];
}

export async function getPluginCatalog(
  signal?: AbortSignal,
): Promise<PluginCatalogProjection> {
  return decodePluginCatalog(await request<unknown>(
    `${API_BASE}/conversation/plugins?mediaChoices=1&setupHints=1`,
    { signal },
  ));
}

export async function getConversationCatalogManagement(
  signal?: AbortSignal,
): Promise<ConversationCatalogManagement> {
  return decodeCatalogManagement(await request<unknown>(
    `${API_BASE}/conversation/catalog/manage`,
    { signal },
  ));
}

export async function createConversationProject(
  input: { title: string; workspacePaths?: string[] },
  signal?: AbortSignal,
): Promise<ConversationCatalog> {
  return decodeCatalog(await request<unknown>(
    `${API_BASE}/conversation/projects`,
    { method: 'POST', body: JSON.stringify(input), signal },
  ));
}

export async function updateConversationProject(
  projectId: string,
  input: { title?: string; workspacePaths?: string[] },
  signal?: AbortSignal,
): Promise<ConversationCatalog> {
  return decodeCatalog(await request<unknown>(
    `${API_BASE}/conversation/projects/${encodeURIComponent(projectId)}`,
    { method: 'PATCH', body: JSON.stringify(input), signal },
  ));
}

export async function deleteConversationProject(
  projectId: string,
  signal?: AbortSignal,
  allowHistorySharing = false,
): Promise<ConversationCatalog> {
  return decodeCatalog(await request<unknown>(
    `${API_BASE}/conversation/projects/${encodeURIComponent(projectId)}${allowHistorySharing ? '?allowHistorySharing=true' : ''}`,
    { method: 'DELETE', signal },
  ));
}

export async function updateConversationSession(
  sessionId: string,
  input: { title?: string; projectId?: string | null },
  signal?: AbortSignal,
): Promise<ConversationCatalog> {
  return decodeCatalog(await request<unknown>(
    `${API_BASE}/conversation/sessions/${encodeURIComponent(sessionId)}`,
    { method: 'PATCH', body: JSON.stringify(input), signal },
  ));
}

export async function deleteConversationSession(
  sessionId: string,
  signal?: AbortSignal,
  inactivePreview?: string,
  background?: 'sidebar' | 'retryCleanup',
): Promise<ConversationCatalog> {
  const id = encodeURIComponent(sessionId);
  const query = background === 'retryCleanup' ? '?background=true&retryCleanup=true'
    : background === 'sidebar' ? '?background=true' : '';
  // Older Hosts may ignore a query on ordinary deletion. Never retry the guarded request there.
  const url = inactivePreview === undefined
    ? `${API_BASE}/conversation/sessions/${id}${query}`
    : `${API_BASE}/conversation/storage/sessions/${id}/inactive?inactivePreview=${encodeURIComponent(inactivePreview)}`;
  return decodeCatalog(await request<unknown>(url, { method: 'DELETE', signal }));
}

export async function attachConversationDirectoryIndex(
  sessionId: string,
  path: string,
  signal?: AbortSignal,
): Promise<SessionProjection> {
  const projection = await request<unknown>(
    `${API_BASE}/conversation/sessions/${encodeURIComponent(sessionId)}/directory-indexes`,
    { method: 'POST', body: JSON.stringify({ path }), signal },
  );
  return decodeProjection(projection, sessionId);
}

export async function resolveConversationFilesystemReferences(
  sessionId: string,
  references: Array<{ path: string; kind: 'file' | 'directory' }>,
  signal?: AbortSignal,
): Promise<FilesystemReference[]> {
  const value = await request<unknown>(
    `${API_BASE}/conversation/sessions/${encodeURIComponent(sessionId)}/filesystem-references/resolve`,
    { method: 'POST', body: JSON.stringify({ references }), signal },
  );
  if (!isArrayOf(value, isFilesystemReference)) {
    throw new Error('conversation_filesystem_references_response_invalid');
  }
  return value as FilesystemReference[];
}

export async function detachConversationDirectoryIndex(
  sessionId: string,
  workspaceId: string,
  signal?: AbortSignal,
): Promise<SessionProjection> {
  const projection = await request<unknown>(
    `${API_BASE}/conversation/sessions/${encodeURIComponent(sessionId)}/directory-indexes/${encodeURIComponent(workspaceId)}`,
    { method: 'DELETE', signal },
  );
  return decodeProjection(projection, sessionId);
}

export async function uploadConversationPastedText(
  sessionId: string, inputId: string, text: string, signal?: AbortSignal,
): Promise<FilesystemReference> {
  const saved = await request<{ reference: unknown }>(
    `${API_BASE}/conversation/sessions/${encodeURIComponent(sessionId)}/input-resources/${encodeURIComponent(inputId)}`,
    { method: 'POST', body: text, headers: { 'Content-Type': 'text/plain; charset=utf-8' }, signal },
  );
  if (!isFilesystemReference(saved.reference)) throw new Error('conversation_input_resource_invalid');
  return saved.reference as FilesystemReference;
}

export async function uploadConversationPastedImage(
  sessionId: string, image: PastedImageInput, signal?: AbortSignal,
): Promise<FilesystemReference> {
  const saved = await request<{ reference: unknown }>(
    `${API_BASE}/conversation/sessions/${encodeURIComponent(sessionId)}/input-resources/${encodeURIComponent(image.inputId)}`,
    { method: 'POST', body: pastedImageBytes(image), headers: { 'Content-Type': image.mediaType }, signal },
  );
  if (!isFilesystemReference(saved.reference)) throw new Error('conversation_input_resource_invalid');
  return saved.reference as FilesystemReference;
}

export async function submitLocalAgentCommand(
  command: ConversationCommand,
  signal?: AbortSignal,
): Promise<CommandReply> {
  if (command.type === 'message.edit') {
    const hostBinding = await nativeHostBinding();
    if (hostBinding) command = { ...command, hostBinding };
  }
  if (command.type === 'message.submit' || command.type === 'context.focus') {
    if (command.type === 'context.focus' || !command.runId) {
      const hostBinding = await nativeHostBinding();
      if (hostBinding) command = { ...command, hostBinding };
    }
    const content = command.type === 'message.submit' ? command.text : command.task;
    if (shouldUploadMessageText(content, command.filesystemReferences?.length ?? 0)) {
      const reference = await uploadConversationPastedText(command.sessionId, command.commandId, content, signal);
      const filesystemReferences = [...(command.filesystemReferences ?? []), reference];
      command = command.type === 'message.submit' ? { ...command, text: '', filesystemReferences }
        : { ...command, task: focusAttachment.trimEnd(), filesystemReferences };
    }
  }
  const reply = await request<unknown>(
    `${API_BASE}/conversation/sessions/${encodeURIComponent(command.sessionId)}/commands`,
    {
      method: 'POST',
      body: JSON.stringify(command),
      signal,
    },
  );
  const decoded = decodeCommandReply(reply);
  if (decoded.commandId !== command.commandId || decoded.sessionId !== command.sessionId) throw new Error('conversation_command_reply_identity_mismatch');
  return decoded;
}

export async function getLocalAgentProjection(
  sessionId: string,
  signal?: AbortSignal,
): Promise<SessionProjection> {
  const projection = await request<unknown>(
    `${API_BASE}/conversation/sessions/${encodeURIComponent(sessionId)}/projection`,
    { signal },
  );
  return decodeProjection(projection, sessionId);
}

/** Negotiated history is used only by the desktop transcript. Public callers retain complete activities. */
export async function getDesktopSessionProjection(sessionId: string, signal?: AbortSignal): Promise<SessionProjection> {
  const base = `${API_BASE}/conversation/sessions/${encodeURIComponent(sessionId)}`;
  const value = await request<unknown>(`${base}/projection`, { signal,
    headers: { Accept: 'application/vnd.achbit.desktop-history.v1+json' } });
  if (!isRecord(value) || value.kind !== 'desktop.history.v1') return decodeProjection(value, sessionId);
  const raw = value.projection;
  if (!isRecord(raw) || raw.sessionId !== sessionId || !isNaturalNumber(raw.revision)
    || !Array.isArray(raw.activities) || !Array.isArray(value.deferredShells)) throw new Error('desktop_history_invalid');
  const activities = new Map(raw.activities.filter(isRecord).map(a => [a.activityId, a]));
  const fullProjection = new HistoryDetail(async (signal: AbortSignal) => {
    const full = await getLocalAgentProjection(sessionId, signal);
    return new Map(full.activities.map(activity => [activity.activityId, activity]));
  });
  for (const ref of value.deferredShells) {
    if (!isRecord(ref) || !isIdentifier(ref.activityId) || !isPositiveNaturalNumber(ref.sequence) || ref.sequence > raw.revision
      || !isShellResultSummary(ref.summary)) throw new Error('desktop_shell_reference_invalid');
    const a = activities.get(ref.activityId);
    if (!a || a.kind !== 'tool' || a.status !== 'completed' || !isNaturalNumber(a.sequence) || ref.sequence < a.sequence
      || !isIdentifier(a.callId) || !isIdentifier(a.runId) || !isRecord(a.tool) || !isIdentifier(a.tool.recordId)
      || !isRecord(a.tool.shell) || 'result' in a.tool.shell || deferredShells.has(a.tool.shell)
      || ref.summary.environment.executionScope !== a.tool.shell.executionScope
      || ref.summary.environment.terminal !== a.tool.shell.terminal) throw new Error('desktop_shell_reference_invalid');
    const identity = { sequence: ref.sequence, runId: a.runId, callId: a.callId, recordId: a.tool.recordId };
    let output: HistoryDetail<{ stdout: string; stderr: string }> | undefined;
    deferredShells.set(a.tool.shell, { summary: ref.summary, fullProjection,
      get output() {
        return output ??= new HistoryDetail(signal => readDesktopShellOutput(base, sessionId, identity, signal));
      },
    });
  }
  const projection = decodeProjection(raw, sessionId);
  const m = value.measurement;
  if (m !== null && (!isRecord(m) || !isRecord(m.usage) || !isContextUsage(m.usage)
    || !isNaturalNumber(m.usage.sequence) || m.usage.sequence > projection.revision
    || !isRecord(m.receipt) || !isPositiveNaturalNumber(m.receipt.sequence) || m.receipt.sequence >= m.usage.sequence
    || !Array.isArray(m.receipt.partitions) || !contextPartitionsAreValid(m.receipt.partitions)
    || m.receipt.partitions.some(p => p.tokenSource !== 'sessionEstimated')
    || m.receipt.partitions.reduce((sum, p) => sum + p.estimatedInputTokens, 0) !== m.usage.inputTokens)) {
    throw new Error('context_history_usage_mismatch');
  }
  archivedMeasurements.set(projection, m as import('@achbit/protocol').TranscriptOverview['measurement']);
  return projection;
}

async function readDesktopShellOutput(base: string, sessionId: string,
  identity: { sequence: number; runId: string; callId: string; recordId: string }, signal: AbortSignal) {
  const data = await request<unknown>(`${base}/shell-output/read`, { method: 'POST', body: JSON.stringify(identity), signal });
  if (!isRecord(data) || data.sessionId !== sessionId || data.sequence !== identity.sequence
    || data.runId !== identity.runId || data.callId !== identity.callId || data.recordId !== identity.recordId
    || typeof data.stdout !== 'string' || typeof data.stderr !== 'string') throw new Error('shell_output_response_invalid');
  return { stdout: data.stdout, stderr: data.stderr };
}

export interface ResolvedResource { path: string; kind: 'file' | 'directory'; binary?: boolean; privateSnapshot?: boolean }

export function checkedResourcePath(result: ResolvedResource, probe: boolean): ResolvedResource {
  if (!result || typeof result.path !== 'string' || !result.path || !['file', 'directory'].includes(result.kind)
    || (probe && result.kind === 'file' && typeof result.binary !== 'boolean')) throw new Error('conversation_resource_path_invalid');
  return result;
}

export async function resolveConversationResource(sessionId: string, workspaceId: string, logicalPath: string, probe = false): Promise<ResolvedResource> {
  const result = await request<ResolvedResource>(`${API_BASE}/conversation/sessions/${encodeURIComponent(sessionId)}/resources/read`, {
    method: 'POST', body: JSON.stringify({workspaceId, logicalPath, format:probe ? 'openPath' : 'path'}),
  });
  return checkedResourcePath(result, probe);
}

export async function readConversationArtifact(sessionId: string, artifactId: string, signal?: AbortSignal): Promise<Blob> {
  const response = await fetch(`${API_BASE}/conversation/sessions/${encodeURIComponent(sessionId)}/artifacts/${encodeURIComponent(artifactId)}/content`, {
    signal, headers: getHostConnectionHeaders(),
  });
  const blob = await response.blob();
  const immutable = response.headers.get('cache-control')?.split(',').some(directive => directive.trim().toLowerCase() === 'immutable');
  // The Host marks archived bytes immutable, even when a saved JSON report is itself an error envelope.
  if (response.ok && (immutable || blob.type.split(';', 1)[0] !== 'application/json')) return blob;
  const detail = await blob.text();
  let envelope: ApiEnvelope<never> | null = null;
  try { envelope = JSON.parse(detail); } catch { /* Non-JSON transport errors keep their original text. */ }
  if (envelope?.ok === false && typeof envelope.error === 'string') {
    throw new ConversationRequestError(envelope.error, envelope.message ?? envelope.error);
  }
  if (!response.ok) throw new Error(envelope?.message || envelope?.error || detail || `artifact_read_failed:HTTP ${response.status}`);
  return blob;
}

export async function readConversationImage(sessionId: string, workspaceId: string, logicalPath: string, signal?: AbortSignal): Promise<Blob> {
  const response = await fetch(`${API_BASE}/conversation/sessions/${encodeURIComponent(sessionId)}/resources/read`, {
    method: 'POST', signal,
    headers: { 'Content-Type': 'application/json', ...getHostConnectionHeaders() },
    body: JSON.stringify({ workspaceId, logicalPath, format: 'image' }),
  });
  if (!response.ok || !response.headers.get('content-type')?.startsWith('image/')) {
    const error = await response.json() as ApiEnvelope<never>;
    throw new Error(error.message ?? error.error ?? `conversation_image_read_failed:HTTP ${response.status}`);
  }
  return response.blob();
}

export class ConversationRequestError extends Error {
  constructor(public readonly code: string, message: string, public readonly status?: number) {
    super(message === code ? code : `${code}:${message}`);
    this.name = 'ConversationRequestError';
  }
}

export function isBinaryResourceReadError(error: unknown): boolean {
  return error instanceof ConversationRequestError && error.code === 'conversation_resource_read_failed'
    && /^conversation_resource_read_failed:unsupported_file_content: (binary_content|binary_extension)$/u.test(error.message);
}

export function isBinaryFileChange(error: unknown): boolean {
  return typeof error === 'object' && error !== null && 'code' in error
    && error.code === 'file_change_binary_content';
}

function conversationFetch(url: string, init: RequestInit) {
  return fetch(url, {
    ...init,
    headers: {
      ...(init.body === undefined ? {} : { 'Content-Type': 'application/json' }),
      ...getHostConnectionHeaders(),
      ...init.headers,
    },
  });
}

export async function request<T>(url: string, init: RequestInit): Promise<T> {
  return envelopeData<T>(await conversationFetch(url, init));
}

async function envelopeData<T>(response: Response): Promise<T> {
  let envelope: ApiEnvelope<T>;
  try {
    envelope = await response.json() as ApiEnvelope<T>;
  } catch {
    throw new ConversationRequestError('conversation_response_invalid', `HTTP ${response.status}`, response.status);
  }
  if (!response.ok || !envelope.ok || envelope.data === undefined || envelope.data === null) {
    throw new ConversationRequestError(
      envelope.error ?? 'conversation_request_failed', envelope.message ?? `HTTP ${response.status}`, response.status,
    );
  }
  return envelope.data;
}

export async function readConversation(sessionId: string, query: Omit<import('@achbit/protocol').ConversationReadQuery, 'sessionId'>, signal?: AbortSignal) {
  if (query.view === 'readingWindow') {
    const { throughSequence, anchorKey, limit = 12 } = query;
    if (!isPositiveNaturalNumber(throughSequence) || !Number.isInteger(limit) || limit < 1 || limit > 24
      || (anchorKey !== undefined && !isStreamId(anchorKey))) throw new Error('conversation_read_window_query_invalid');
    query = { ...query, limit };
  }
  const page = await request<import('@achbit/protocol').ConversationReadResult>(
    `${API_BASE}/conversation/sessions/${encodeURIComponent(sessionId)}/read`,
    { method: 'POST', body: JSON.stringify(query), signal },
  );
  if (!isRecord(page) || page.sessionId !== sessionId || page.view !== (query.view ?? 'summary')) {
    throw new Error('conversation_read_identity_mismatch');
  }
  if (query.view === 'transcript') validateTranscriptPage(sessionId, page);
  if (query.view === 'readingWindow') {
    signal?.throwIfAborted();
    page.readingWindow = decodeRevisionWindow(page, query.throughSequence!, query.anchorKey, query.limit!);
  }
  return page;
}

export async function readTranscriptOverview(id: string, signal: AbortSignal) {
  const result = await readConversation(id, { view: 'overview' }, signal);
  const o = result.overview;
  if (!o || o.sessionId !== id || o.revision !== result.revision || !isPositiveNaturalNumber(o.revision)
    || !isNullable(o.todoList, isTodoList) || !isArrayOf(o.deliverables, isDeliverable) || !isArrayOf(o.childDeliverables, isDeliverable)
    || !isArrayOf(o.memberIds, isIdentifier) || !isTokenUsage(o.totalTokenUsage)
    || o.measurement !== null && (!isContextUsage(o.measurement.usage) || !isPositiveNaturalNumber(o.measurement.receipt?.sequence)
      || !contextPartitionsAreValid(o.measurement.receipt.partitions))) throw new Error('conversation_overview_invalid');
  return o;
}

/** Read the last individually measured request, not the potentially multi-step last response total. */
export async function readMeasuredWindowHistory(projection: SessionProjection, rounds: SessionProjection['tokenUsageHistory'],
  afterSequence: number, signal: AbortSignal) {
  const { sessionId, revision } = projection;
  if (!rounds.length) return null;
  const eligibleRuns = new Set(rounds.map(round => round.runId));
  const floor = Math.max(afterSequence, rounds.at(-1)!.sequence);
  // Pages are bounded and ordered. The composition excerpt may be truncated; use only a decoded receipt.
  const hostedActivities = new Set(projection.activities.filter(a => a.kind === 'providerHosted').map(a => a.activityId));
  const hostedRequests = new Set(projection.timeline.flatMap(item => item.kind === 'toolGroup' && item.providerRequestId
    && item.activityIds.some(id => hostedActivities.has(id)) ? [item.providerRequestId] : []));
  // At run.started the last composition can still belong to the *previous* run. Include it.
  let before = (projection.contextCompositions.at(-1)?.sequence ?? revision) + 1;
  while (before > floor + 1) {
    const page = await readConversation(sessionId, { view: 'context', throughSequence: revision, before, limit: 10 }, signal);
    let cursor = before;
    if (page.revision !== revision || !Array.isArray(page.items)) throw new Error('context_history_page_invalid');
    for (const item of [...page.items].reverse()) {
      if (!isPositiveNaturalNumber(item.sequence) || item.sequence >= cursor) throw new Error('context_history_sequence_invalid');
      cursor = item.sequence;
      if (cursor <= floor) return null;
      if (item.type !== 'context.composed' || !isIdentifier(item.runId) || !eligibleRuns.has(item.runId) || item.usage === null) continue;
      if (!isIdentifier(item.providerRequestId)) throw new Error('context_history_request_invalid');
      if (hostedRequests.has(item.providerRequestId)) continue; // Avoid a full receipt read for known hosted turns.
      const receipt = projection.contextCompositions.find(r => r.providerRequestId === item.providerRequestId)
        ?? await request<unknown>(`${API_BASE}/conversation/sessions/${encodeURIComponent(sessionId)}/context-compositions/${encodeURIComponent(item.providerRequestId)}`, { signal });
      if (!isContextComposition(receipt) || receipt.providerRequestId !== item.providerRequestId
        || receipt.sequence !== item.sequence || receipt.runId !== item.runId) throw new Error('context_history_receipt_mismatch');
      // Session assigns token estimates only to individually measured receipts, never hosted aggregates.
      if (receipt.purpose !== 'agent' || receipt.partitions[0].tokenSource !== 'sessionEstimated') continue;
      if (!isRecord(item.usage) || item.usage.truncated !== false || typeof item.usage.content !== 'string') throw new Error('context_history_usage_invalid');
      const usage: unknown = JSON.parse(item.usage.content);
      if (!isRecord(usage) || !validWindowMeasurement(usage) || usage.providerRequestId !== receipt.providerRequestId
        || receipt.partitions.reduce((sum, part) => sum + part.estimatedInputTokens!, 0) !== usage.inputTokens) throw new Error('context_history_usage_mismatch');
      return { usage: { ...usage, runId: receipt.runId }, receipt: { sequence: receipt.sequence, partitions: receipt.partitions } };
    }
    if (page.nextBefore === null) return null;
    if (page.nextBefore !== cursor || cursor >= before) throw new Error('context_history_cursor_invalid');
    before = cursor;
  }
  return null;
}

export async function readFileChange(sessionId: string, recordId: string, index: number, signal?: AbortSignal) {
  const value = await request<unknown>(
    `${API_BASE}/conversation/sessions/${encodeURIComponent(sessionId)}/changes/read`,
    { method: 'POST', body: JSON.stringify({ recordId, index }), signal },
  );
  if (!isRecord(value) || typeof value.path !== 'string' || typeof value.workspaceId !== 'string'
    || ![value.before, value.after].every((side) => side === null || typeof side === 'string')
    || (value.before === null && value.after === null)) throw new Error('file_change_response_invalid');
  return value as { before: string | null; after: string | null; path: string; workspaceId: string };
}
