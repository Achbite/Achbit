import focusAttachment from '../../../../contracts/agent-runtime/focus-attachment.txt?raw';
import { EventSourceParserStream } from 'eventsource-parser/stream';
import { pastedImageBytes, type PastedImageInput } from './pastedImage';
import { isLlmReasoningEffort } from '@achbit/protocol';
import { isHostShellReceipt, isProcessActivity, isSandboxDiagnostic } from '@achbit/protocol';
import { isShellAuthorizationScope } from '@achbit/protocol';
import { validatePermissionPatches } from '@achbit/protocol';
import { isErrorDiagnostics, isLocalAgentErrorValue } from '@achbit/protocol';
import { decodeAgentContext, decodeAgentRecipe, decodeAgentSettings, teamKeyPattern } from '@achbit/protocol';
import type {
  AssistantDraftBlockProjection,
  AgentRecipe,
  AgentSettings,
  CommandReply,
  ConversationCatalog,
  ConversationCatalogManagement,
  ConversationCommand,
  ConversationSessionStatus,
  ConversationReadingWindow,
  ProjectionMessage,
  ContextCompositionMessageBlock,
  ContextCompositionProjection,
  ContextUsageProjection,
  ContextCompositionTool,
  FilesystemReference,
  PluginCatalogProjection,
  SessionProjection,
  SessionMode,
} from '@achbit/protocol';
import {
  COMMAND_REPLY_VERSION,
  RUN_PROJECTION_STATUSES,
  SESSION_PROJECTION_VERSION,
} from '@achbit/protocol';
import { getHostConnectionHeaders, getKernelApiBase } from './hostTarget';
import { isShellActivityResult, isShellResultSummary } from './shellActivityCodec';
import { archivedMeasurements, deferredShells, HistoryDetail } from './desktopHistory';

interface ApiEnvelope<T> {
  ok: boolean;
  data?: T | null;
  error?: string | null;
  message?: string | null;
}

const API_BASE = getKernelApiBase();

const CONTEXT_TOOL_ORIGINS: Readonly<Record<ContextCompositionTool['origin'], true>> = {
  coreBuiltin: true,
  extension: true,
  sessionControl: true,
  providerHosted: true,
};

const CONTEXT_MESSAGE_BLOCK_KINDS: Readonly<
  Record<ContextCompositionMessageBlock['kind'], true>
> = {
  text: true,
  reasoning: true,
  toolCall: true,
  toolResult: true,
  hostedWebSearch: true,
};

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
        || ['approval', 'userInput', 'plan'].includes(String(item.run.waitingReason)))
    ))
  ))) throw new Error('conversation_statuses_invalid');
  return value as ConversationSessionStatus[];
}

export async function getPluginCatalog(
  signal?: AbortSignal,
): Promise<PluginCatalogProjection> {
  return decodePluginCatalog(await request<unknown>(
    `${API_BASE}/conversation/plugins`,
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
): Promise<ConversationCatalog> {
  const id = encodeURIComponent(sessionId);
  // Older Hosts may ignore a query on ordinary deletion. Never retry the guarded request there.
  const url = inactivePreview === undefined
    ? `${API_BASE}/conversation/sessions/${id}`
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
    const { nativeHostBinding } = await import('./nativeBrowser');
    const hostBinding = await nativeHostBinding();
    if (hostBinding) command = { ...command, hostBinding };
  }
  if (command.type === 'message.submit' || command.type === 'context.focus') {
    if (command.type === 'context.focus' || !command.runId) {
      const { nativeHostBinding } = await import('./nativeBrowser');
      const hostBinding = await nativeHostBinding();
      if (hostBinding) command = { ...command, hostBinding };
    }
    const content = command.type === 'message.submit' ? command.text : command.task;
    if (new TextEncoder().encode(content).byteLength > 32 * 1024) {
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

export interface ResolvedResource { path: string; kind: 'file' | 'directory'; binary?: boolean }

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

function decodeProjection(value: unknown, expectedSessionId?: string): SessionProjection {
  if (
    !isExactRecord(value, [
      'schemaVersion',
      'sessionId',
      'revision',
      'display',
      'modelSettings', 'permissionOverrides', 'effectivePermissions', 'shellAuthorizations',
      'workspaceBindings',
      'sessionDirectoryIndexes',
      'timeline',
      'messages',
      'queuedInputs',
      'narratives',
      'assistantDraft',
      'interactions',
      'pendingInteraction',
      'pendingApproval',
      'plans',
      'activePlanRef',
      'pendingPlan',
      'todoList',
      'contextUsage',
      'contextCompositions',
      'tokenUsage',
      'totalTokenUsage',
      'tokenUsageHistory',
      'run',
      'activities',
      'artifacts',
      'deliverables',
      'terminalError',
    ], ['mode', 'collaborationRole', 'contextHandoff', 'fileChangeRounds', 'providerAttempts', 'runTimings', 'failureSnapshot', 'recipe', 'agentContext', 'agentTasks', 'agentChildren', 'pendingAgentDecisions', 'pendingApprovals', 'subagentSettings'])
    || (value.collaborationRole !== undefined && !isCollaborationRole(value.collaborationRole))
    || (value.mode !== undefined && !isSessionMode(value.mode))
    || (value.contextHandoff !== undefined && !(isExactRecord(value.contextHandoff,
      ['runId', 'historyThroughSequence', 'previousProfileId', 'profileId', 'status'])
      && isIdentifier(value.contextHandoff.runId) && isPositiveNaturalNumber(value.contextHandoff.historyThroughSequence)
      && isIdentifier(value.contextHandoff.previousProfileId) && isIdentifier(value.contextHandoff.profileId)
      && ['reading', 'ready'].includes(String(value.contextHandoff.status))))
    || (value.subagentSettings !== undefined && !isAgentSettings(value.subagentSettings))
    || (value.recipe !== undefined && !isAgentRecipe(value.recipe))
    || (value.agentContext !== undefined && !isAgentContext(value.agentContext))
    || (value.agentTasks !== undefined && !isArrayOf(value.agentTasks, isAgentTask))
    || (value.agentChildren !== undefined && !isArrayOf(value.agentChildren, isAgentChild))
    || (value.pendingAgentDecisions !== undefined && !isArrayOf(value.pendingAgentDecisions, isPendingAgentDecision))
    || (value.providerAttempts !== undefined && !isArrayOf(value.providerAttempts, isProviderAttempt))
    || (value.runTimings !== undefined && !isArrayOf(value.runTimings, isRunTiming))
    || (value.failureSnapshot !== undefined && !isFailureSnapshot(value.failureSnapshot))
    || (value.fileChangeRounds !== undefined && !isArrayOf(value.fileChangeRounds, (round) => isRecord(round) && isIdentifier(round.runId) && isArrayOf(round.recordIds, isIdentifier)))
    || value.schemaVersion !== SESSION_PROJECTION_VERSION
    || !isIdentifier(value.sessionId)
    || !isNaturalNumber(value.revision)
    || !isSessionDisplay(value.display)
    || !isPermissionSettings(value.permissionOverrides)
    || !isNullable(value.effectivePermissions, isPermissionSettings)
    || !isArrayOf(value.shellAuthorizations, item => isExactRecord(item, ['authorityId', 'runId', 'scope', 'summary', 'context'])
      && isIdentifier(item.authorityId) && isIdentifier(item.runId) && isShellAuthorizationScope(item.scope)
      && isNonEmptyText(item.summary) && isRecord(item.context))
    || !isNullable(value.modelSettings, isModelSettings)
    || !isWorkspaceBindings(value.workspaceBindings)
    || !isWorkspaceBindings(value.sessionDirectoryIndexes)
    || !isArrayOf(value.timeline, isTimelineItem)
    || !isArrayOf(value.messages, isProjectionMessage)
    || !isArrayOf(value.queuedInputs, isQueuedInput)
    || !isArrayOf(value.narratives, isNarrative)
    || !isNullable(value.assistantDraft, isAssistantDraft)
    || !isArrayOf(value.interactions, isInteraction)
    || !isNullable(value.pendingInteraction, isInteraction)
    || !isNullable(value.pendingApproval, isApproval)
    || (value.pendingApprovals !== undefined && !isArrayOf(value.pendingApprovals, isApproval))
    || !isArrayOf(value.plans, isPlanProjection)
    || !isNullable(value.activePlanRef, isPlanReference)
    || !isNullable(value.pendingPlan, isPendingPlan)
    || !isNullable(value.todoList, isTodoList)
    || !isNullable(value.contextUsage, isContextUsage)
    || !isArrayOf(value.contextCompositions, isContextComposition)
    || !isTokenUsage(value.tokenUsage)
    || !isTokenUsage(value.totalTokenUsage)
    || !isTokenUsageHistory(value.tokenUsageHistory)
    || !isNullable(value.run, isRun)
    || !isArrayOf(value.activities, isActivity)
    || !isArrayOf(value.artifacts, isArtifact)
    || !isArrayOf(value.deliverables, isDeliverable)
    || !isNullable(value.terminalError, isLocalAgentError)
  ) {
    throw new Error('conversation_projection_invalid');
  }
  const plans = value.plans as Array<{planId: string; revision: number}>;
  const activePlanRef = value.activePlanRef as {planId: string; revision: number} | null;
  const pendingPlan = value.pendingPlan as {planId: string; revision: number} | null;
  const timeline = value.timeline as Array<Record<string, unknown>>;
  const projectionRevision = value.revision as number;
  const messages = value.messages;
  const narratives = value.narratives as Array<Record<string, unknown>>;
  const activities = value.activities as Array<Record<string, unknown>>;
  const planKeys = plans.map((plan) => planReferenceKey(plan));
  if (
    new Set(planKeys).size !== planKeys.length
    || (activePlanRef !== null
      && !planKeys.includes(planReferenceKey(activePlanRef)))
    || (pendingPlan !== null
      && !planKeys.includes(planReferenceKey(pendingPlan)))
    || timeline.some((item) => (item.sequence as number) > projectionRevision)
    || !timelineReferencesAreValid(timeline, messages, narratives, plans, activities)
  ) {
    throw new Error('conversation_projection_invalid');
  }
  if (expectedSessionId !== undefined && value.sessionId !== expectedSessionId) {
    throw new Error('session_projection_identity_mismatch');
  }
  return value as unknown as SessionProjection;
}

function isAgentCapabilities(value: unknown): boolean {
  return isExactRecord(value, ['messaging', 'continuation', 'delegation'])
    && (typeof value.messaging === 'boolean' || value.messaging === 'parent') && typeof value.continuation === 'boolean' && typeof value.delegation === 'boolean';
}

function isPendingAgentDecision(value: unknown): boolean {
  return isExactRecord(value, ['agentSessionId', 'displayName', 'runId', 'interactionIds'], ['plan', 'approval'])
    && isIdentifier(value.agentSessionId) && isNonEmptyText(value.displayName) && isIdentifier(value.runId)
    && isArrayOf(value.interactionIds, isIdentifier)
    && (value.plan === undefined || isPlanReference(value.plan))
    && (value.approval === undefined || isExactRecord(value.approval, ['approvalId', 'callId'])
      && isIdentifier(value.approval.approvalId) && isIdentifier(value.approval.callId))
    && (value.plan !== undefined || value.approval !== undefined || value.interactionIds.length > 0);
}

function isAgentContext(value: unknown): boolean {
  try {
    const context = decodeAgentContext(value);
    return [context.ownerSessionId, context.parentSessionId, context.parentRunId, context.parentCallId].every(isIdentifier);
  } catch { return false; }
}

function isAgentRecipe(value: unknown): boolean {
  try { decodeAgentRecipe(value); return true; } catch { return false; }
}

function isAgentTaskResult(value: unknown): boolean {
  return isExactRecord(value, ['outcome'], ['content', 'error', 'finalMessageId'])
    && (value.outcome === 'completed' || value.outcome === 'failed' || value.outcome === 'cancelled' || value.outcome === 'indeterminate')
    && (value.content === undefined || typeof value.content === 'string')
    && (value.error === undefined || isLocalAgentError(value.error))
    && (value.finalMessageId === undefined || isIdentifier(value.finalMessageId));
}

const teamKey = new RegExp(teamKeyPattern, 'u');
function isAgentTask(value: unknown): boolean {
  return isExactRecord(value, ['taskId', 'agentSessionId', 'capabilities', 'displayName', 'text', 'delivery', 'parentRunId', 'status'], ['childRunId', 'result', 'helperId'])
    && (value.helperId === undefined || (typeof value.helperId === 'string' && teamKey.test(value.helperId)))
    && isIdentifier(value.taskId) && isIdentifier(value.agentSessionId) && isAgentCapabilities(value.capabilities)
    && isNonEmptyText(value.displayName) && isNonEmptyText(value.text)
    && (value.delivery === 'wait' || value.delivery === 'async') && isIdentifier(value.parentRunId)
    && (value.childRunId === undefined || isIdentifier(value.childRunId))
    && (value.status === 'running' || value.status === 'completed' || value.status === 'failed' || value.status === 'cancelled' || value.status === 'indeterminate')
    && (value.result === undefined || isAgentTaskResult(value.result));
}

function isAgentChild(value: unknown): boolean {
  return isExactRecord(value, ['agentSessionId', 'displayName', 'capabilities', 'closed'])
    && isIdentifier(value.agentSessionId) && isNonEmptyText(value.displayName) && isAgentCapabilities(value.capabilities)
    && typeof value.closed === 'boolean';
}

function isTimelineItem(value: unknown): boolean {
  if (!isRecord(value) || !isIdentifier(value.timelineId) || !isPositiveNaturalNumber(value.sequence)) {
    return false;
  }
  switch (value.kind) {
    case 'message':
      return isExactRecord(
        value,
        ['kind', 'timelineId', 'sequence', 'messageId'],
        ['outputIndex', 'streamId'],
      )
        && isIdentifier(value.messageId)
        && (value.streamId === undefined || isStreamId(value.streamId))
        && (value.outputIndex === undefined || isNaturalNumber(value.outputIndex));
    case 'narrative':
      return isExactRecord(
        value,
        ['kind', 'timelineId', 'sequence', 'providerRequestId', 'narrativeId', 'streamId'],
        ['outputIndex'],
      )
        && isIdentifier(value.providerRequestId)
        && isIdentifier(value.narrativeId)
        && isStreamId(value.streamId)
        && (value.outputIndex === undefined || isNaturalNumber(value.outputIndex));
    case 'plan':
      return isExactRecord(value, [
        'kind', 'timelineId', 'sequence', 'providerRequestId', 'planId', 'revision',
      ])
        && isIdentifier(value.providerRequestId)
        && isIdentifier(value.planId)
        && isPositiveNaturalNumber(value.revision);
    case 'toolGroup':
      return isExactRecord(value, [
        'kind', 'timelineId', 'sequence', 'activityIds',
      ], ['providerRequestId'])
        && (value.providerRequestId === undefined || isIdentifier(value.providerRequestId))
        && Array.isArray(value.activityIds)
        && value.activityIds.length > 0
        && value.activityIds.every(isIdentifier);
    default:
      return false;
  }
}

function isQueuedInput(value: unknown): boolean {
  return isExactRecord(value, ['commandId', 'messageId', 'runId', 'text', 'filesystemReferences', 'pluginSelections', 'sequence', 'createdAt', 'status'], ['guidanceReferences','interactionId'])
    && (value.interactionId === undefined || isIdentifier(value.interactionId))
    && isIdentifier(value.commandId) && isIdentifier(value.messageId) && isIdentifier(value.runId)
    && typeof value.text === 'string'
    && isArrayOf(value.filesystemReferences, isFilesystemReference)
    && isArrayOf(value.pluginSelections, isPluginSelection)
    && isPositiveNaturalNumber(value.sequence) && isNonEmptyText(value.createdAt)
    && (value.status === 'queued' || value.status === 'notApplied');
}

function timelineReferencesAreValid(
  timeline: Array<Record<string, unknown>>,
  messages: ProjectionMessage[],
  narratives: Array<{ narrativeId?: unknown; providerRequestId?: unknown }>,
  plans: Array<{ planId: string; revision: number }>,
  activities: Array<{ activityId?: unknown; kind?: unknown }>,
): boolean {
  const messagesById = new Map(messages.map(message => [message.messageId, message]));
  const narrativesById = new Map(narratives.map(narrative => [narrative.narrativeId, narrative]));
  const plansByReference = new Set(plans.map(planReferenceKey));
  const activitiesById = new Map(activities.map(activity => [activity.activityId, activity]));
  const timelineIds = new Set<string>();
  const messageIds = new Set<string>();
  const narrativeIds = new Set<string>();
  const planRefs = new Set<string>();
  const activityIds = new Set<string>();
  const addUnique = (values: Set<string>, value: string): boolean => {
    if (values.has(value)) return false;
    values.add(value);
    return true;
  };
  const valid = timeline.every((item) => {
    const timelineId = item.timelineId as string;
    if (!addUnique(timelineIds, timelineId)) return false;
    switch (item.kind) {
      case 'message': {
        const messageId = item.messageId as string;
        const message = messagesById.get(messageId);
        return addUnique(messageIds, messageId) && Boolean(message)
          && ['user', 'assistant'].includes(String(message!.role))
          && (message!.role === 'assistant' ? isStreamId(item.streamId) : item.streamId === undefined);
      }
      case 'narrative': {
        const narrativeId = item.narrativeId as string;
        return addUnique(narrativeIds, narrativeId)
          && narrativesById.get(narrativeId)?.providerRequestId === item.providerRequestId;
      }
      case 'plan': {
        const reference = planReferenceKey({
          planId: item.planId as string,
          revision: item.revision as number,
        });
        return addUnique(planRefs, reference)
          && plansByReference.has(reference);
      }
      case 'toolGroup':
        return (item.activityIds as string[]).every((activityId) => {
          const activity = activitiesById.get(activityId);
          return addUnique(activityIds, activityId) && Boolean(activity)
            && ['tool', 'providerHosted', 'approval', 'interaction', 'agent'].includes(String(activity!.kind))
            && (item.providerRequestId !== undefined || activity!.kind === 'agent');
        });
      default:
        return false;
    }
  });
  return valid
    && messageIds.size === messages.filter((message) => (
      ['user', 'assistant'].includes(String(message.role))
    )).length
    && narrativeIds.size === narratives.length
    && planRefs.size === plans.length
    && activityIds.size === activities.filter((activity) => (
      ['tool', 'providerHosted', 'approval', 'interaction', 'agent'].includes(String(activity.kind))
    )).length;
}

function decodeCommandReply(value: unknown): CommandReply {
  if (
    !isRecord(value)
    || value.schemaVersion !== COMMAND_REPLY_VERSION
    || typeof value.commandId !== 'string'
    || typeof value.sessionId !== 'string'
    || !Number.isSafeInteger(value.revision)
    || !['accepted', 'replayed', 'rejected'].includes(String(value.status))
  ) {
    throw new Error('conversation_command_reply_invalid');
  }
  return value as unknown as CommandReply;
}

function decodeCatalog(value: unknown): ConversationCatalog {
  if (!isRecord(value) || !Array.isArray(value.projects) || !Array.isArray(value.sessions)) {
    throw new Error('conversation_catalog_invalid');
  }
  for (const project of value.projects) {
    if (
      !isRecord(project)
      || typeof project.id !== 'string'
      || typeof project.title !== 'string'
      || typeof project.createdAt !== 'string'
      || typeof project.updatedAt !== 'string'
      || !isWorkspaceBindings(project.workspaceBindings)
    ) throw new Error('conversation_catalog_invalid');
  }
  for (const session of value.sessions) {
    if (
      !isExactRecord(
        session,
        ['id', 'title', 'workspaceBindings', 'createdAt', 'updatedAt'],
        ['projectId', 'profileId'],
      )
      || typeof session.id !== 'string'
      || typeof session.title !== 'string'
      || typeof session.createdAt !== 'string'
      || typeof session.updatedAt !== 'string'
      || (session.projectId !== undefined && typeof session.projectId !== 'string')
      || (session.profileId !== undefined && typeof session.profileId !== 'string')
      || !isWorkspaceBindings(session.workspaceBindings)
    ) throw new Error('conversation_catalog_invalid');
  }
  return value as unknown as ConversationCatalog;
}

function decodePluginCatalog(value: unknown): PluginCatalogProjection {
  if (
    !isExactRecord(value, ['revision', 'plugins'])
    || !isIdentifier(value.revision)
    || !Array.isArray(value.plugins)
  ) throw new Error('plugin_catalog_invalid');
  const uris = new Set<string>();
  for (const plugin of value.plugins) {
    if (
      !isExactRecord(
        plugin,
        [
          'uri', 'displayName', 'shortDescription', 'activationMediaTypes',
          'enabled', 'available', 'source', 'category', 'contributionKind', 'discovery',
        ],
        ['iconRef', 'error', 'reference', 'management'],
      )
      || typeof plugin.uri !== 'string'
      || !/^plugin:\/\/[A-Za-z0-9][A-Za-z0-9._-]*@[A-Za-z0-9][A-Za-z0-9._-]*$/u.test(plugin.uri)
      || uris.has(plugin.uri)
      || !isNonEmptyText(plugin.displayName)
      || !isNonEmptyText(plugin.shortDescription)
      || (plugin.iconRef !== undefined && !isNonEmptyText(plugin.iconRef))
      || !isArrayOf(plugin.activationMediaTypes, isMediaType)
      || new Set(plugin.activationMediaTypes).size !== plugin.activationMediaTypes.length
      || !['builtin', 'mounted'].includes(String(plugin.source))
      || !['functional', 'reference'].includes(String(plugin.category))
      || !['skill', 'mcp', 'cli', 'host'].includes(String(plugin.contributionKind))
      || !['default', 'searchOnly'].includes(String(plugin.discovery))
      || (plugin.management !== undefined && (!isRecord(plugin.management) || !['plugins.disabled','plugins.sources','mcp.servers','skills.mounts'].includes(String(plugin.management.key)) || !isNonEmptyText(plugin.management.id)))
      || typeof plugin.enabled !== 'boolean'
      || typeof plugin.available !== 'boolean'
      || (plugin.error !== undefined && !isLocalAgentError(plugin.error))
    ) throw new Error('plugin_catalog_invalid');
    uris.add(plugin.uri);
  }
  return value as unknown as PluginCatalogProjection;
}

function decodeCatalogManagement(value: unknown): ConversationCatalogManagement {
  const catalog = decodeCatalog(value);
  if (!isRecord(value) || !Array.isArray(value.workspaces)) {
    throw new Error('conversation_catalog_management_invalid');
  }
  for (const workspace of value.workspaces) {
    if (
      !isRecord(workspace)
      || typeof workspace.workspaceId !== 'string'
      || typeof workspace.displayName !== 'string'
      || typeof workspace.canonicalRoot !== 'string'
      || typeof workspace.createdAt !== 'string'
    ) throw new Error('conversation_catalog_management_invalid');
  }
  return { ...catalog, workspaces: value.workspaces } as ConversationCatalogManagement;
}

function isWorkspaceBindings(value: unknown): boolean {
  return Array.isArray(value) && value.every((binding) => (
    isExactRecord(binding, ['workspaceId', 'displayName'])
    && isIdentifier(binding.workspaceId)
    && isNonEmptyText(binding.displayName)
  ));
}

function isSessionDisplay(value: unknown): boolean {
  return isExactRecord(value, ['creationTitle'])
    && typeof value.creationTitle === 'string';
}

function isProjectionMessage(value: unknown): value is ProjectionMessage {
  if (!isExactRecord(value, [
    'messageId', 'role', 'content', 'filesystemReferences',
    'pluginSelections', 'feedback', 'sequence', 'createdAt',
  ], ['branchOrigin', 'commandId', 'runId', 'providerRequestId', 'assignmentTaskId', 'publicationKind', 'replyToInteraction', 'guidanceReferences', 'sourceReferences', 'displayContent'])) return false;
  const hasRunId = value.runId !== undefined;
  const hasProviderRequestId = value.providerRequestId !== undefined;
  const origin = value.branchOrigin;
  return isIdentifier(value.messageId)
    && (origin === undefined || isExactRecord(origin, ['sessionId','sequence','messageId','tip'], ['question','choice'])
      && (origin.question === undefined || value.role === 'user' && isNonEmptyText(origin.question))
      && (origin.choice === undefined || !!origin.question && isNonEmptyText(origin.choice))
      && isIdentifier(origin.sessionId) && origin.messageId === value.messageId
      && typeof origin.sequence === 'number' && Number.isSafeInteger(origin.sequence) && origin.sequence > 1
      && typeof origin.tip === 'boolean' && (!origin.tip || value.role === 'assistant'))
    && (value.commandId === undefined || value.role === 'user' && isIdentifier(value.commandId))
    && (value.publicationKind === undefined || value.role === 'assistant' && (value.publicationKind === 'progress' || value.publicationKind === 'acceptance'))
    && (value.assignmentTaskId === undefined || value.role === 'user' && isIdentifier(value.assignmentTaskId))
    && (value.replyToInteraction === undefined || value.role === 'user'
      && isExactRecord(value.replyToInteraction, ['interactionId', 'prompt'])
      && isIdentifier(value.replyToInteraction.interactionId) && isNonEmptyText(value.replyToInteraction.prompt))
    && ['user', 'assistant', 'tool', 'system'].includes(String(value.role))
    && typeof value.content === 'string'
    && (value.displayContent === undefined || value.role === 'assistant' && typeof value.displayContent === 'string')
    && (value.sourceReferences === undefined || value.role === 'assistant' && isSourceReferences(value.sourceReferences))
    && isArrayOf(value.filesystemReferences, isFilesystemReference)
    && isArrayOf(value.pluginSelections, isPluginSelection)
    && (value.feedback === null || ['up', 'down'].includes(String(value.feedback)))
    && isNaturalNumber(value.sequence)
    && isNonEmptyText(value.createdAt)
    && (!hasRunId || isIdentifier(value.runId))
    && (!hasProviderRequestId || isIdentifier(value.providerRequestId))
    && (value.role === 'assistant'
      ? hasRunId && hasProviderRequestId
      : !hasProviderRequestId);
}

function isPluginSelection(value: unknown): boolean {
  return isExactRecord(value, ['selectionId', 'uri', 'label'])
    && isIdentifier(value.selectionId)
    && typeof value.uri === 'string'
    && /^plugin:\/\/[A-Za-z0-9][A-Za-z0-9._-]*@[A-Za-z0-9][A-Za-z0-9._-]*$/u.test(value.uri)
    && isNonEmptyText(value.label);
}

function isFilesystemReference(value: unknown): boolean {
  if (!isRecord(value)) return false;
  const common = ['referenceId', 'workspaceId', 'logicalPath', 'displayName', 'kind'];
  const keys = value.kind === 'file' ? [...common, 'mediaType', 'byteLength'] : common;
  if (!isExactRecord(value, keys, value.kind === 'file' ? ['source'] : [])) return false;
  if (value.source !== undefined && value.source !== 'pastedText') return false;
  const commonValid = isIdentifier(value.referenceId)
    && isIdentifier(value.workspaceId)
    && isNonEmptyText(value.logicalPath)
    && isNonEmptyText(value.displayName);
  if (!commonValid) return false;
  if (value.kind === 'directory') return value.logicalPath === '.';
  return value.kind === 'file'
    && value.logicalPath !== '.'
    && isMediaType(value.mediaType)
    && isNaturalNumber(value.byteLength);
}

function isMediaType(value: unknown): value is string {
  return typeof value === 'string'
    && /^[A-Za-z0-9!#$&^_.+-]+\/[A-Za-z0-9!#$&^_.+-]+$/u.test(value);
}

function isNarrative(value: unknown): boolean {
  return isExactRecord(value, [
    'narrativeId', 'runId', 'providerRequestId', 'content', 'sequence', 'createdAt',
  ], ['sourceReferences', 'displayContent'])
    && isIdentifier(value.narrativeId)
    && isIdentifier(value.runId)
    && isIdentifier(value.providerRequestId)
    && isNonEmptyText(value.content)
    && (value.displayContent === undefined || typeof value.displayContent === 'string')
    && (value.sourceReferences === undefined || isSourceReferences(value.sourceReferences))
    && isNaturalNumber(value.sequence)
    && isNonEmptyText(value.createdAt);
}

function isSourceReferences(value: unknown): boolean {
  return isExactRecord(value, ['citations', 'unresolved']) && typeof value.unresolved === 'boolean'
    && isArrayOf(value.citations, source => isExactRecord(source, ['url', 'title'])
      && isNonEmptyText(source.title) && typeof source.url === 'string' && /^https?:\/\//u.test(source.url));
}

function isAssistantDraft(value: unknown): boolean {
  if (!isExactRecord(
    value,
    ['runId', 'turnId', 'blocks'],
    ['activity', 'planPreview', 'providerAttemptId'],
  )
    || !isIdentifier(value.runId)
    || !isIdentifier(value.turnId)
    || value.providerAttemptId !== undefined && !isIdentifier(value.providerAttemptId)
    || !isArrayOf(value.blocks, isAssistantDraftBlock)
    || value.activity !== undefined && !isProviderActivity(value.activity)
    || value.planPreview !== undefined && !isPlanPreview(value.planPreview)
  ) return false;
  const streams = new Set<string>();
  const blockCount = value.blocks.length;
  let previousOutputIndex = -1;
  return value.blocks.every((block) => {
    if (block.outputIndex === undefined && blockCount !== 1) return false;
    if (block.outputIndex !== undefined) {
      if (block.outputIndex <= previousOutputIndex) return false;
      previousOutputIndex = block.outputIndex;
    }
    if (block.kind === 'providerHosted') return true;
    if (streams.has(block.streamId)) return false;
    streams.add(block.streamId);
    return true;
  });
}

function isPlanPreview(value: unknown): boolean {
  return isExactRecord(value, ['callIndex', 'providerCallId', 'title', 'summary', 'steps', 'truncated'], ['outputIndex'])
    && Number.isSafeInteger(value.callIndex) && Number(value.callIndex) >= 0
    && isIdentifier(value.providerCallId)
    && (value.outputIndex === undefined || Number.isSafeInteger(value.outputIndex) && Number(value.outputIndex) >= 0)
    && typeof value.title === 'string' && value.title.length <= 256
    && typeof value.summary === 'string' && value.summary.length <= 4096
    && isArrayOf(value.steps, (step) => typeof step === 'string' && step.length <= 256) && value.steps.length <= 12
    && typeof value.truncated === 'boolean';
}

function isProviderActivity(value: unknown): boolean {
  return isExactRecord(value, ['purpose', 'phase', 'startedAt'], ['lastContentAt'])
    && ['agent', 'contextCompaction', 'approvalReview'].includes(String(value.purpose))
    && ['waitingResponse', 'reasoning', 'awaitingOutput', 'generatingOutput'].includes(String(value.phase))
    && isNonEmptyText(value.startedAt) && Number.isFinite(Date.parse(value.startedAt))
    && (value.lastContentAt === undefined || isNonEmptyText(value.lastContentAt) && Number.isFinite(Date.parse(value.lastContentAt)));
}

function isAssistantDraftBlock(value: unknown): value is AssistantDraftBlockProjection {
  if (!isRecord(value)) return false;
  if (value.kind === 'narrative' || value.kind === 'finalMessage' || value.kind === 'message') {
    return isExactRecord(value, ['kind', 'content', 'streamId'], ['outputIndex', 'displayContent'])
      && typeof value.content === 'string' && value.content.length > 0
      && (value.displayContent === undefined || typeof value.displayContent === 'string')
      && isStreamId(value.streamId)
      && (value.outputIndex === undefined || isNaturalNumber(value.outputIndex));
  }
  return value.kind === 'providerHosted'
    && isExactRecord(value, [
      'outputIndex', 'kind', 'providerCallId', 'providerToolType', 'status',
    ], ['action'])
    && isIdentifier(value.providerCallId)
    && isNaturalNumber(value.outputIndex)
    && value.providerToolType === 'web_search'
    && (value.status === 'completed' || value.status === 'failed')
    && (value.action === undefined || isRecord(value.action));
}

function isInteraction(value: unknown): boolean {
  return isExactRecord(
    value,
    [
      'kind', 'prompt', 'allowFreeform', 'interactionId', 'runId', 'callId', 'sequence',
      'createdAt', 'status',
    ],
    ['options', 'mode', 'response'],
  )
    && ['pending', 'answered', 'closed'].includes(String(value.status))
    && (value.mode === undefined || ['wait', 'continue'].includes(String(value.mode)))
    && (value.response === undefined || isNonEmptyText(value.response))
    && ['question', 'confirmation'].includes(String(value.kind))
    && isNonEmptyText(value.prompt)
    && typeof value.allowFreeform === 'boolean'
    && isIdentifier(value.interactionId)
    && isIdentifier(value.runId)
    && isIdentifier(value.callId)
    && isNaturalNumber(value.sequence)
    && isNonEmptyText(value.createdAt)
    && (value.options === undefined || isArrayOf(value.options, isInteractionOption));
}

function isInteractionOption(value: unknown): boolean {
  return isExactRecord(value, ['id', 'label'], ['description'])
    && isIdentifier(value.id)
    && isNonEmptyText(value.label)
    && (value.description === undefined || isNonEmptyText(value.description));
}

function isApproval(value: unknown): boolean {
  return isExactRecord(
    value,
    ['approvalId', 'runId', 'callId', 'preview', 'sequence', 'createdAt'],
  )
    && isIdentifier(value.approvalId)
    && isIdentifier(value.runId)
    && isIdentifier(value.callId)
    && isEffectPreview(value.preview)
    && isNaturalNumber(value.sequence)
    && isNonEmptyText(value.createdAt);
}

function isEffectPreview(value: unknown): boolean {
  const effects = ['localRead', 'workspaceRead', 'workspaceMutation', 'process', 'network', 'external'];
  return isExactRecord(value, ['summary', 'effects', 'logicalTargets'], ['authorizationScope', 'authorizationContext', 'authorizationScopes', 'approvalReviewer', 'review', 'fileAccess', 'operation', 'reviewPolicy', 'revalidation'])
    && (value.operation === undefined || isExactRecord(value.operation, ['toolName', 'arguments'], ['workspaceRoot', 'executionScope'])
      && isNonEmptyText(value.operation.toolName) && isRecord(value.operation.arguments)
      && (value.operation.workspaceRoot === undefined || isNonEmptyText(value.operation.workspaceRoot))
      && (value.operation.executionScope === undefined || isNonEmptyText(value.operation.executionScope)))
    && (value.authorizationScope === undefined || value.authorizationScope === 'sessionBrowser' || isShellAuthorizationScope(value.authorizationScope))
    && (!isShellAuthorizationScope(value.authorizationScope) || isRecord(value.authorizationContext))
    && (value.fileAccess === undefined || (isRecord(value.fileAccess) && isArrayOf(value.fileAccess.read, isNonEmptyText) && isArrayOf(value.fileAccess.write, isNonEmptyText)))
    && (value.authorizationScopes === undefined || isArrayOf(value.authorizationScopes, scope => isShellAuthorizationScope(scope)))
    && (value.approvalReviewer === undefined || ['user', 'agent'].includes(String(value.approvalReviewer)))
    && (value.review === undefined || isApprovalReview(value.review))
    && (value.reviewPolicy === undefined || isRecord(value.reviewPolicy))
    && (value.revalidation === undefined || isExactRecord(value.revalidation, ['authorityId', 'reason'])
      && isNonEmptyText(value.revalidation.authorityId)
      && ['revoked', 'scopeChanged', 'reviewUnavailable'].includes(String(value.revalidation.reason)))
    && isNonEmptyText(value.summary)
    && Array.isArray(value.effects)
    && value.effects.every((effect) => effects.includes(String(effect)))
    && Array.isArray(value.logicalTargets)
    && value.logicalTargets.every(isNonEmptyText);
}

const PLAN_STATUSES = [
  'published',
  'revisionRequested',
  'confirmed',
  'superseded',
  'cancelled',
  'invalidated',
] as const;

const PLAN_FIELDS = [
  'planId',
  'revision',
  'title',
  'summary',
  'steps',
  'mutationManifest',
  'runId',
  'callId',
  'status',
  'sequence',
  'createdAt',
  'updatedAt',
] as const;

function isPlanProjection(value: unknown): value is Record<string, unknown> & {
  planId: string;
  revision: number;
} {
  return isExactRecord(value, PLAN_FIELDS, ['decisionId', 'confirmationSource', 'workspaceRequests', 'review'])
    && isPlanProjectionFields(value);
}

function isPendingPlan(value: unknown): boolean {
  return isExactRecord(value, [...PLAN_FIELDS, 'responseMode'], ['decisionId', 'confirmationSource', 'workspaceRequests', 'review'])
    && isPlanProjectionFields(value)
    && value.status === 'published'
    && value.responseMode === 'confirmReviseOrCancel';
}

function isPlanProjectionFields(value: Record<string, unknown>): boolean {
  if (value.review !== undefined && (!isExactRecord(value.review, ['providerRequestId', 'status'], ['decision', 'reason', 'error'])
    || !isIdentifier(value.review.providerRequestId) || !['reviewing', 'completed'].includes(String(value.review.status))
    || value.review.status === 'completed' && (!['allow', 'deny', 'ask'].includes(String(value.review.decision)) || !isNonEmptyText(value.review.reason))
    || value.review.error !== undefined && !isLocalAgentError(value.review.error))) return false;
  if (value.workspaceRequests !== undefined && (!Array.isArray(value.workspaceRequests) || !value.workspaceRequests.length
    || !value.workspaceRequests.every(request => isExactRecord(request, ['workspaceId', 'rootPath'])
      && isIdentifier(request.workspaceId) && isNonEmptyText(request.rootPath))
    || new Set(value.workspaceRequests.map(request => request.workspaceId)).size !== value.workspaceRequests.length)) return false;
  if (value.confirmationSource !== undefined && !['user', 'agent', 'parent', 'sessionWorkdir'].includes(String(value.confirmationSource))) return false;
  if (
    !isIdentifier(value.planId)
    || !isPositiveNaturalNumber(value.revision)
    || !isNonEmptyText(value.title)
    || !isNonEmptyText(value.summary)
    || !isIdentifier(value.runId)
    || !isIdentifier(value.callId)
    || !PLAN_STATUSES.includes(value.status as typeof PLAN_STATUSES[number])
    || !isNaturalNumber(value.sequence)
    || !isNonEmptyText(value.createdAt)
    || !isNonEmptyText(value.updatedAt)
    || (value.decisionId !== undefined && !isIdentifier(value.decisionId))
    || !isArrayOf(value.steps, isPlanStep)
    || value.steps.length < 1
    || !isArrayOf(value.mutationManifest, isPlanOperation)
  ) return false;
  return new Set(value.steps.map((step) => step.stepId)).size === value.steps.length;
}

function isPlanStep(value: unknown): value is Record<string, unknown> & { stepId: string } {
  return isExactRecord(value, ['stepId', 'title', 'details'], ['verification'])
    && isIdentifier(value.stepId)
    && isNonEmptyText(value.title)
    && isNonEmptyText(value.details)
    && (value.verification === undefined
      || (Array.isArray(value.verification) && value.verification.every(isNonEmptyText)));
}

function isPlanOperation(value: unknown): boolean {
  if (!isRecord(value) || !isIdentifier(value.workspaceId)) {
    return false;
  }
  if ((value.operation === 'bash' || value.operation === 'powershell')) {
    return isExactRecord(
      value,
      ['workspaceId', 'operation', 'writablePaths'],
      ['command', 'terminal'],
    )
      && (value.command === undefined || isNonEmptyText(value.command))
      && isArrayOf(value.writablePaths, (entry) => (
        isExactRecord(entry, ['path', 'kind']) && isNonEmptyText(entry.path) && ['file', 'directory'].includes(String(entry.kind))
      ))
      && (value.terminal === undefined || (
        isExactRecord(value.terminal, ['stdin'])
        && typeof value.terminal.stdin === 'string'
        && new TextEncoder().encode(value.terminal.stdin).byteLength <= 65_536
      ));
  }
  if (!isNonEmptyText(value.target)) return false;
  if (value.operation === 'fs.delete') {
    return isExactRecord(value, ['workspaceId', 'operation', 'target', 'targetKind'])
      && ['file', 'directoryTree'].includes(String(value.targetKind));
  }
  return isExactRecord(value, ['workspaceId', 'operation', 'target'], ['targetKind'])
    && (value.targetKind === undefined || ['file', 'directoryTree'].includes(String(value.targetKind)))
    && ['fs.write', 'fs.edit', 'document.render', 'browser.capture']
      .includes(String(value.operation));
}

function isPlanReference(value: unknown): value is { planId: string; revision: number } {
  return isExactRecord(value, ['planId', 'revision'])
    && isIdentifier(value.planId)
    && isPositiveNaturalNumber(value.revision);
}

function planReferenceKey(value: { planId: string; revision: number }): string {
  return `${value.planId}\u0000${value.revision}`;
}

function isTodoList(value: unknown): boolean {
  return isExactRecord(value, ['runId', 'revision', 'items', 'sequence', 'updatedAt'])
    && isIdentifier(value.runId)
    && isPositiveNaturalNumber(value.revision)
    && isPositiveNaturalNumber(value.sequence)
    && isNonEmptyText(value.updatedAt)
    && isArrayOf(value.items, isTodoItem);
}

function isTodoItem(value: unknown): boolean {
  return isExactRecord(value, ['text', 'status'])
    && isNonEmptyText(value.text)
    && typeof value.status === 'string'
    && ['pending', 'inProgress', 'completed', 'blocked'].includes(value.status);
}

function isContextUsage(value: unknown): boolean {
  if (!isExactRecord(
    value,
    [
      'providerRequestId',
      'providerRuntimeRef',
      'runId',
      'sequence',
      'updatedAt',
      'inputTokens',
      'outputTokens',
      'contextWindowTokens',
    ],
    ['cacheReadInputTokens', 'cacheMissInputTokens', 'reasoningOutputTokens'],
  )) return false;
  if (
    !isIdentifier(value.runId)
    || !isNaturalNumber(value.sequence)
    || !isNonEmptyText(value.updatedAt)
  ) return false;
  return validWindowMeasurement(value);
}

function validWindowMeasurement(value: Record<string, unknown>): value is Record<string, unknown> & Omit<ContextUsageProjection, 'runId' | 'sequence' | 'updatedAt'> {
  if (
    !isIdentifier(value.providerRequestId)
    || !isIdentifier(value.providerRuntimeRef)
    || !isNaturalNumber(value.inputTokens)
    || !isNaturalNumber(value.outputTokens)
    || (value.reasoningOutputTokens !== undefined && (!isNaturalNumber(value.reasoningOutputTokens)
      || value.reasoningOutputTokens > value.outputTokens))
    || !isPositiveNaturalNumber(value.contextWindowTokens)
    || value.inputTokens + value.outputTokens > value.contextWindowTokens
  ) return false;
  const hasRead = value.cacheReadInputTokens !== undefined;
  const hasMiss = value.cacheMissInputTokens !== undefined;
  return hasRead === hasMiss
    && (!hasRead || (
      isNaturalNumber(value.cacheReadInputTokens)
      && isNaturalNumber(value.cacheMissInputTokens)
      && value.cacheReadInputTokens + value.cacheMissInputTokens === value.inputTokens
    ));
}

function isContextComposition(value: unknown): value is ContextCompositionProjection {
  return isExactRecord(value, [
    'providerRequestId',
    'purpose',
    'responseConstraint',
    'dynamicInstructionBytes',
    'runId',
    'messages',
    'workspaceBindings',
    'tools',
    'partitions',
    'sequence',
    'createdAt',
  ], ['kernelCatalogSnapshotRef','outputAudience'])
    && (value.outputAudience===undefined || value.purpose==='agent' && (value.outputAudience==='internal' || value.outputAudience==='user' || value.outputAudience==='progress' || value.outputAudience==='acceptance'))
    && (value.kernelCatalogSnapshotRef === undefined || isIdentifier(value.kernelCatalogSnapshotRef))
    && isIdentifier(value.providerRequestId)
    && ['agent', 'contextCompaction', 'approvalReview'].includes(String(value.purpose))
    && ['normal', 'answerOnly'].includes(String(value.responseConstraint))
    && isNaturalNumber(value.dynamicInstructionBytes)
    && isIdentifier(value.runId)
    && isNaturalNumber(value.sequence)
    && isNonEmptyText(value.createdAt)
    && Array.isArray(value.messages)
    && value.messages.every((message, index) => isContextMessage(message, index))
    && isArrayOf(value.workspaceBindings, isContextItem)
    && isArrayOf(value.tools, isContextTool)
    && contextPartitionsAreValid(value.partitions);
}

const CONTEXT_PARTITION_ORDER = [
  'instructions',
  'sessionControls',
  'tools',
  'workspaceBindings',
  'contextProviders',
  'journalMessages',
  'filesystemReferences',
] as const;

function contextPartitionsAreValid(value: unknown): boolean {
  if (
    !Array.isArray(value)
    || value.length !== CONTEXT_PARTITION_ORDER.length
    || value.some((partition, index) => !isContextPartition(
      partition,
      CONTEXT_PARTITION_ORDER[index],
    ))
    || value.every((partition) => partition.requestShapeUnits === 0)
  ) return false;
  const first = value[0] as Record<string, unknown>;
  const hasEstimates = first.estimatedInputTokens !== undefined;
  return value.every((partition) => (
    (partition as Record<string, unknown>).estimatedInputTokens !== undefined
  ) === hasEstimates);
}

function isContextPartition(value: unknown, kind: string): boolean {
  if (!isExactRecord(
    value,
    ['kind', 'itemCount', 'requestShapeUnits'],
    ['estimatedInputTokens', 'tokenSource'],
  )) return false;
  const hasEstimate = value.estimatedInputTokens !== undefined;
  return value.kind === kind
    && isNaturalNumber(value.itemCount)
    && isNaturalNumber(value.requestShapeUnits)
    && (hasEstimate
      ? isNaturalNumber(value.estimatedInputTokens) && value.tokenSource === 'sessionEstimated'
      : value.tokenSource === undefined);
}

function isContextMessage(value: unknown, messageIndex: number): boolean {
  const kinds = [
    'instructions',
    'workspaceBindings',
    'sessionControls',
    'journalMessages',
    'contextProviders',
  ];
  return isExactRecord(value, [
    'messageIndex',
    'contributionId',
    'contributionKind',
    'label',
    'role',
    'blocks',
    'filesystemReferences',
  ])
    && value.messageIndex === messageIndex
    && isIdentifier(value.contributionId)
    && kinds.includes(String(value.contributionKind))
    && isNonEmptyText(value.label)
    && ['system', 'user', 'assistant', 'tool'].includes(String(value.role))
    && Array.isArray(value.blocks)
    && value.blocks.every((block, index) => isContextMessageBlock(block, index))
    && isArrayOf(value.filesystemReferences, isContextItem);
}

function isContextMessageBlock(value: unknown, blockIndex: number): boolean {
  if (!isRecord(value) || value.blockIndex !== blockIndex) return false;
  if (!Object.hasOwn(CONTEXT_MESSAGE_BLOCK_KINDS, String(value.kind))) return false;
  if (value.kind === 'text' || value.kind === 'reasoning') {
    return isExactRecord(value, ['blockIndex', 'kind']);
  }
  if (value.kind === 'toolCall') {
    return isExactRecord(value, ['blockIndex', 'kind', 'callId', 'toolName'])
      && isIdentifier(value.callId)
      && isNonEmptyText(value.toolName);
  }
  if (value.kind === 'toolResult') {
    return isExactRecord(value, ['blockIndex', 'kind', 'resultForCallId'])
      && isIdentifier(value.resultForCallId);
  }
  if (value.kind === 'hostedWebSearch') {
    return isExactRecord(value, ['blockIndex', 'kind', 'providerCallId'])
      && isIdentifier(value.providerCallId);
  }
  return false;
}

function isContextItem(value: unknown): boolean {
  return isExactRecord(value, ['itemId', 'label'])
    && isIdentifier(value.itemId)
    && isNonEmptyText(value.label);
}

function isContextTool(value: unknown): boolean {
  return isExactRecord(
    value,
    ['itemId', 'label', 'canonicalName', 'wireName', 'origin', 'availability'],
    ['pluginUri'],
  )
    && isIdentifier(value.itemId)
    && isNonEmptyText(value.label)
    && isNonEmptyText(value.canonicalName)
    && isNonEmptyText(value.wireName)
    && Object.hasOwn(CONTEXT_TOOL_ORIGINS, String(value.origin))
    && ['callable', 'blocked'].includes(String(value.availability))
    && (value.pluginUri === undefined
      || typeof value.pluginUri === 'string'
        && /^plugin:\/\/[A-Za-z0-9][A-Za-z0-9._-]*@[A-Za-z0-9][A-Za-z0-9._-]*$/u
          .test(value.pluginUri));
}

const TOKEN_USAGE_REQUIRED_FIELDS = [
  'providerCallCount',
  'reportedCallCount',
  'inputTokens',
  'outputTokens',
  'cacheReadInputTokens',
  'cacheMissInputTokens',
  'cacheAvailable',
  'cacheComplete',
  'cacheHitRatio',
] as const;
const TOKEN_USAGE_OPTIONAL_FIELDS = ['reasoningUsage'] as const;

function isTokenUsage(value: unknown): boolean {
  return isExactRecord(value, TOKEN_USAGE_REQUIRED_FIELDS, TOKEN_USAGE_OPTIONAL_FIELDS)
    && isTokenUsageFields(value);
}

function isTokenUsageHistory(value: unknown): boolean {
  if (!isArrayOf(value, isTokenUsageRound)) return false;
  return value.every((round, index) => index === 0 || value[index - 1].sequence >= round.sequence);
}

function isTokenUsageRound(value: unknown): value is Record<string, unknown> & { sequence: number } {
  return isExactRecord(value, [
    'runId',
    'inputMessageId',
    'title',
    'sequence',
    'startedAt',
    ...TOKEN_USAGE_REQUIRED_FIELDS,
  ], ['completedAt', 'outcome', ...TOKEN_USAGE_OPTIONAL_FIELDS])
    && isIdentifier(value.runId)
    && isIdentifier(value.inputMessageId)
    && isNonEmptyText(value.title)
    && isNaturalNumber(value.sequence)
    && isNonEmptyText(value.startedAt)
    && (value.completedAt === undefined || isNonEmptyText(value.completedAt))
    && (value.outcome === undefined
      || ['completed', 'failed', 'cancelled', 'indeterminate'].includes(String(value.outcome)))
    && isTokenUsageFields(value);
}

function isTokenUsageFields(value: Record<string, unknown>): boolean {
  if (!(isNaturalNumber(value.providerCallCount)
    && isNaturalNumber(value.reportedCallCount)
    && isNaturalNumber(value.inputTokens)
    && isNaturalNumber(value.outputTokens)
    && isNaturalNumber(value.cacheReadInputTokens)
    && isNaturalNumber(value.cacheMissInputTokens)
    && typeof value.cacheAvailable === 'boolean'
    && typeof value.cacheComplete === 'boolean'
    && isCacheHitRatio(value.cacheHitRatio)
    && value.reportedCallCount <= value.providerCallCount
    && Number.isSafeInteger(value.inputTokens + value.outputTokens)
    && Number.isSafeInteger(value.cacheReadInputTokens + value.cacheMissInputTokens)
    && value.cacheReadInputTokens + value.cacheMissInputTokens <= value.inputTokens)) {
    return false;
  }
  if (value.reasoningUsage !== undefined) {
    const reasoning = value.reasoningUsage;
    if (!(isExactRecord(reasoning, ['outputTokens', 'reportedCallCount', 'complete'])
      && isNaturalNumber(reasoning.outputTokens) && reasoning.outputTokens <= value.outputTokens
      && isPositiveNaturalNumber(reasoning.reportedCallCount) && reasoning.reportedCallCount <= value.providerCallCount
      && reasoning.complete === (reasoning.reportedCallCount === value.providerCallCount))) return false;
  }
  const expectedRatio = value.reportedCallCount > 0 && value.inputTokens > 0
    ? value.cacheReadInputTokens / value.inputTokens
    : null;
  return value.cacheAvailable === (value.reportedCallCount > 0)
    && value.cacheComplete === (
      value.providerCallCount > 0
      && value.reportedCallCount === value.providerCallCount
    )
    && (expectedRatio === null
      ? value.cacheHitRatio === null
      : typeof value.cacheHitRatio === 'number'
        && Math.abs(value.cacheHitRatio - expectedRatio) <= Number.EPSILON * 8);
}

function isCacheHitRatio(value: unknown): value is number | null {
  return value === null
    || (typeof value === 'number' && Number.isFinite(value) && value >= 0 && value <= 1);
}

function isRun(value: unknown): boolean {
  return isExactRecord(
    value,
    ['runId', 'profileId', 'workspaceBindings', 'status'],
    ['mode', 'collaborationRole', 'waitingReason', 'reasoningEffort', 'thinking', 'hostBinding', 'fileInputMediaTypes', 'continuation'],
  )
    && isIdentifier(value.runId)
    && (value.collaborationRole === undefined || isCollaborationRole(value.collaborationRole))
    && (value.mode === undefined || isSessionMode(value.mode))
    && (value.continuation === undefined || (isExactRecord(value.continuation, ['runId', 'providerRequestId', 'retryAt'])
      && isIdentifier(value.continuation.runId) && isIdentifier(value.continuation.providerRequestId)
      && isNaturalNumber(value.continuation.retryAt) && value.continuation.retryAt <= 8_640_000_000_000_000))
    && isIdentifier(value.profileId)
    && (value.fileInputMediaTypes === undefined || (isArrayOf(value.fileInputMediaTypes, item => item === 'application/pdf')
      && new Set(value.fileInputMediaTypes).size === value.fileInputMediaTypes.length))
    && (value.hostBinding === undefined || (isExactRecord(value.hostBinding, ['hostInstanceId', 'windowLabel'])
      && isIdentifier(value.hostBinding.hostInstanceId) && isIdentifier(value.hostBinding.windowLabel)))
    && (value.reasoningEffort === undefined || isReasoningEffort(value.reasoningEffort))
    && (value.thinking === undefined || ['enabled', 'disabled'].includes(String(value.thinking)))
    && isWorkspaceBindings(value.workspaceBindings)
    && RUN_PROJECTION_STATUSES.includes(
      value.status as typeof RUN_PROJECTION_STATUSES[number],
    )
    && (value.waitingReason === undefined
      || ['approval', 'userInput', 'plan'].includes(String(value.waitingReason)));
}

function isCollaborationRole(value: unknown): boolean {
  return value === 'standard' || value === 'planner';
}

function isSessionMode(value: unknown): value is SessionMode {
  return value === 'minimal' || value === 'full';
}

function isReasoningEffort(value: unknown): boolean {
  return isLlmReasoningEffort(value);
}

function isAgentSettings(value: unknown): boolean {
  try { decodeAgentSettings(value); return true; } catch { return false; }
}

function isModelSettings(value: unknown): boolean {
  return isExactRecord(value, ['profileId', 'reasoningEffortOverride']) && isIdentifier(value.profileId)
    && (value.reasoningEffortOverride === null || isReasoningEffort(value.reasoningEffortOverride));
}

function isApprovalReview(value: unknown): boolean {
  return isExactRecord(value, ['decision', 'reason'])
    && ['allow', 'deny', 'ask'].includes(String(value.decision)) && isNonEmptyText(value.reason);
}

function isActivity(value: unknown): boolean {
  return isExactRecord(
    value,
    ['activityId', 'kind', 'status', 'label', 'runId', 'sequence'],
    ['callId', 'tool', 'approvalReview', 'providerHosted', 'inputRejection', 'interruption', 'notExecuted', 'startedAt', 'liveOutput', 'agent'],
  )
    && isIdentifier(value.activityId)
    && ['run', 'tool', 'providerHosted', 'approval', 'plan', 'interaction', 'agent']
      .includes(String(value.kind))
    && ['active', 'requested', 'waiting', 'completed', 'denied', 'rejected', 'failed', 'cancelled', 'indeterminate']
      .includes(String(value.status))
    && isNonEmptyText(value.label)
    && isIdentifier(value.runId)
    && (value.callId === undefined || isIdentifier(value.callId))
    && isNaturalNumber(value.sequence)
    && (value.startedAt === undefined || value.kind === 'tool' && isNonEmptyText(value.startedAt)
      && /^\d+$/u.test(value.startedAt) && Number.isSafeInteger(Number(value.startedAt)))
    && (value.liveOutput === undefined || value.kind === 'tool' && value.status === 'active'
      && value.startedAt !== undefined && isLiveToolOutput(value.liveOutput))
    && (value.tool === undefined || isToolActivity(value.tool, String(value.status)))
    && (value.approvalReview === undefined || value.kind === 'approval' && isApprovalReview(value.approvalReview))
    && (value.providerHosted === undefined || isProviderHostedActivity(value.providerHosted))
    && (value.kind === 'tool'
      ? value.notExecuted !== undefined ? isNotExecuted(value.notExecuted) && value.tool === undefined
          && value.inputRejection === undefined && value.interruption === undefined
          && value.status === (value.notExecuted.reason === 'cancelled' ? 'cancelled' : 'rejected')
        : value.status === 'rejected' ? value.tool === undefined && isInputRejection(value.inputRejection)
        : value.status === 'requested' || value.status === 'active' && value.startedAt !== undefined || value.tool !== undefined
          || value.status === 'indeterminate' && isLocalAgentError(value.interruption)
      : value.tool === undefined)
    && (value.notExecuted === undefined || value.kind === 'tool')
    && (value.status === 'rejected' && value.kind === 'tool' && value.notExecuted === undefined) === (value.inputRejection !== undefined)
    && (value.interruption === undefined || value.kind === 'tool' && value.status === 'indeterminate' && value.tool === undefined && isLocalAgentError(value.interruption))
    && (value.kind === 'providerHosted') === (value.providerHosted !== undefined)
    && (value.kind === 'agent' ? isExactRecord(value.agent, ['agentSessionId', 'phase'], ['taskId'])
      && isIdentifier(value.agent.agentSessionId)
      && (value.agent.phase === 'updated' ? value.agent.taskId === undefined
        : ['started', 'completed'].includes(String(value.agent.phase)) && isIdentifier(value.agent.taskId)) : value.agent === undefined);
}

function isNotExecuted(value: unknown): value is { reason: 'cancelled' | 'dependencyFailed' | 'dependencyPending' | 'approvalRequired'; predecessorCallId?: string } {
  return isExactRecord(value, ['reason'], ['predecessorCallId'])
    && ['cancelled', 'dependencyFailed', 'dependencyPending', 'approvalRequired'].includes(String(value.reason))
    && (['dependencyFailed', 'dependencyPending'].includes(String(value.reason))
      ? isIdentifier(value.predecessorCallId) : value.predecessorCallId === undefined);
}

function isLiveToolOutput(value: unknown): boolean {
  return isExactRecord(value, ['stdout', 'stderr', 'stdoutBytes', 'stderrBytes', 'truncated'])
    && typeof value.stdout === 'string' && typeof value.stderr === 'string'
    && isNaturalNumber(value.stdoutBytes) && isNaturalNumber(value.stderrBytes)
    && typeof value.truncated === 'boolean';
}

function isInputRejection(value: unknown): boolean {
  return isExactRecord(value, ['code', 'message', 'issues'], ['diagnostics'])
    // A rejected argument's description can quote any JSON key, including NUL.
    // It is recorded prose, not an identifier or a new request to execute.
    && isNonEmptyText(value.code) && !value.code.includes('\0') && isNonEmptyText(value.message)
    && (value.diagnostics === undefined || isErrorDiagnostics(value.diagnostics))
    && Array.isArray(value.issues) && value.issues.length > 0
    && value.issues.every((issue) => isExactRecord(issue, ['path', 'rule', 'message'], ['expected'])
      && isNonEmptyText(issue.path) && isNonEmptyText(issue.rule) && isNonEmptyText(issue.message));
}

function isProviderHostedActivity(value: unknown): boolean {
  return isExactRecord(value, ['providerToolType', 'providerCallId'], ['action'])
    && value.providerToolType === 'web_search'
    && isIdentifier(value.providerCallId)
    && (value.action === undefined || isRecord(value.action));
}

function isFileChange(change: unknown): boolean {
  return isRecord(change)
    && isIdentifier(change.workspaceId) && isNonEmptyText(change.path)
    && ['create', 'modify', 'delete'].includes(String(change.kind))
    && [change.before, change.after].every((side) => isRecord(side) && typeof side.exists === 'boolean'
      && (!side.exists || typeof side.contentRef === 'string' || typeof side.error === 'string'));
}

function isToolActivity(value: unknown, activityStatus: string): boolean {
  return isExactRecord(value, ['operation', 'resources'], ['shell', 'shellIntents', 'process', 'fileChanges', 'computer', 'recordId', 'error', 'projectionError', 'historyReference'])
    && (value.historyReference === undefined || activityStatus === 'completed'
      && isExactRecord(value.historyReference, ['sessionId'], ['messageId'])
      && isIdentifier(value.historyReference.sessionId)
      && (value.historyReference.messageId === undefined || isIdentifier(value.historyReference.messageId)))
    && (value.error === undefined || isLocalAgentError(value.error))
    && (value.projectionError === undefined || isLocalAgentError(value.projectionError))
    && (value.shellIntents === undefined || isArrayOf(value.shellIntents, intent =>
      isExactRecord(intent, ['kind', 'targets'], ['query']) && (intent.kind === 'read' || intent.kind === 'search')
      && isArrayOf(intent.targets, target => typeof target === 'string')
      && (intent.kind === 'search' ? typeof intent.query === 'string' : intent.query === undefined)))
    && (value.recordId === undefined || isIdentifier(value.recordId))
    && isNonEmptyText(value.operation)
    && isArrayOf(value.resources, isActivityResource)
    && (value.fileChanges === undefined || isArrayOf(value.fileChanges, isFileChange))
    && (value.process === undefined || isProcessActivity(value.process))
    && (value.computer === undefined || isComputerActivity(value.computer))
    && (value.process !== undefined ? value.shell === undefined : (value.operation === 'bash' || value.operation === 'powershell')
      ? value.shell === undefined && value.projectionError !== undefined || isShellActivity(value.shell, activityStatus)
      : value.shell === undefined);
}

function isComputerActivity(value: unknown): boolean {
  return isExactRecord(value, ['action', 'input'], ['app', 'window', 'page', 'dispatched', 'observation', 'inputObservation', 'result'])
    && typeof value.action === 'string' && isRecord(value.input)
    && (value.app === undefined || typeof value.app === 'string')
    && ['window', 'page', 'result'].every(key => value[key] === undefined || isRecord(value[key]))
    && (value.dispatched === undefined || typeof value.dispatched === 'boolean')
    && (value.observation === undefined || isExactRecord(value.observation, ['artifactIds'], ['observationId', 'interface'])
      && isArrayOf(value.observation.artifactIds, isIdentifier)
      && (value.observation.observationId === undefined || isIdentifier(value.observation.observationId))
      && (value.observation.interface === undefined || isRecord(value.observation.interface)))
    && (value.inputObservation === undefined || isExactRecord(value.inputObservation, ['observationId', 'artifactIds'], ['element'])
      && isIdentifier(value.inputObservation.observationId) && isArrayOf(value.inputObservation.artifactIds, isIdentifier)
      && (value.inputObservation.element === undefined || isRecord(value.inputObservation.element)));
}

function isShellActivity(value: unknown, activityStatus: string): boolean {
  const resultValid = isRecord(value) && value.result !== undefined
    ? isShellActivityResult(value.result)
    : isRecord(value) && deferredShells.has(value);
  const resultMatchesShell = !isRecord(value) || value.result === undefined || (
    isRecord(value.result)
    && isRecord(value.result.environment)
    && value.result.environment.executionScope === value.executionScope
    && value.result.environment.terminal === value.terminal
  );
  return isExactRecord(value, ['command', 'cwd', 'executionScope', 'terminal'], ['result', 'sandbox', 'host'])
    && (value.host === undefined || value.executionScope === 'host' && isHostShellReceipt(value.host))
    && (value.sandbox === undefined || value.executionScope === 'workspace' && isSandboxDiagnostic(value.sandbox))
    && isNonEmptyText(value.command)
    && isNonEmptyText(value.cwd)
    && (value.executionScope === 'workspace' || value.executionScope === 'host')
    && typeof value.terminal === 'boolean'
    && resultMatchesShell
    && (activityStatus === 'completed'
      ? resultValid
      : activityStatus === 'failed' || activityStatus === 'indeterminate' || activityStatus === 'cancelled'
        ? value.result === undefined || resultValid
        : value.result === undefined);
}

function isActivityResource(value: unknown): boolean {
  return isExactRecord(value, ['kind', 'label'], ['workspaceId', 'logicalPath', 'uri'])
    && ['workspacePath', 'url', 'logicalTarget'].includes(String(value.kind))
    && isNonEmptyText(value.label)
    && (value.workspaceId === undefined || isIdentifier(value.workspaceId))
    && (value.logicalPath === undefined || isNonEmptyText(value.logicalPath))
    && (value.uri === undefined || isNonEmptyText(value.uri));
}

function isArtifact(value: unknown): boolean {
  return isExactRecord(value, ['artifactId', 'label', 'sessionId', 'runId', 'callId', 'recordId', 'contentType', 'contentMode', 'createdAt'], ['workspaceId', 'logicalPath', 'uri', 'sourcePage', 'modifiedAt', 'resourceKey'])
    && isIdentifier(value.artifactId)
    && isNonEmptyText(value.label)
    && ['sessionId', 'runId', 'callId', 'recordId'].every((key) => isIdentifier(value[key]))
    && isNonEmptyText(value.contentType)
    && (value.contentMode === 'fixed' || value.contentMode === 'live')
    && isNonEmptyText(value.createdAt)
    && (value.modifiedAt === undefined || isNonEmptyText(value.modifiedAt))
    && (value.resourceKey === undefined || isIdentifier(value.resourceKey))
    && (value.sourcePage === undefined || isRecord(value.sourcePage))
    && (value.workspaceId === undefined || isIdentifier(value.workspaceId))
    && (value.logicalPath === undefined || isNonEmptyText(value.logicalPath))
    && (value.uri === undefined || isNonEmptyText(value.uri));
}

function isDeliverable(value: unknown): boolean {
  if (!isRecord(value)) return false;
  const { deliveryId, presentationRunId, presentedAt, updatedAt, sequence, ...artifact } = value;
  return isArtifact(artifact) && isIdentifier(deliveryId) && isIdentifier(presentationRunId)
    && isNonEmptyText(presentedAt) && isNonEmptyText(updatedAt) && isPositiveNaturalNumber(sequence);
}

function isLocalAgentError(value: unknown): boolean {
  return isLocalAgentErrorValue(value);
}

function isNullable(value: unknown, predicate: (candidate: unknown) => boolean): boolean {
  return value === null || predicate(value);
}

function isArrayOf<T>(
  value: unknown,
  predicate: (candidate: unknown) => candidate is T,
): value is T[];
function isArrayOf(value: unknown, predicate: (candidate: unknown) => boolean): value is unknown[];
function isArrayOf(value: unknown, predicate: (candidate: unknown) => boolean): value is unknown[] {
  return Array.isArray(value) && value.every(predicate);
}

function isExactRecord(
  value: unknown,
  required: readonly string[],
  optional: readonly string[] = [],
): value is Record<string, unknown> {
  if (!isRecord(value)) return false;
  const keys = Object.keys(value);
  const allowed = new Set([...required, ...optional]);
  return required.every((key) => Object.hasOwn(value, key))
    && keys.every((key) => allowed.has(key));
}

function isIdentifier(value: unknown): value is string {
  return typeof value === 'string' && value.trim() === value && value.length > 0;
}

function isNonEmptyText(value: unknown): value is string {
  return typeof value === 'string' && value.trim().length > 0;
}

function isStreamId(value: unknown): value is string {
  return typeof value === 'string' && value.length > 0;
}

function isNaturalNumber(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0;
}

function isPositiveNaturalNumber(value: unknown): value is number {
  return isNaturalNumber(value) && value > 0;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === 'object' && !Array.isArray(value);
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

function validateTranscriptPage(sessionId: string, response: import('@achbit/protocol').ConversationReadResult) {
  const page = response.transcript;
  if (!page || page.sessionId !== sessionId || page.revision !== response.revision || !isPositiveNaturalNumber(page.start)
    || !isPositiveNaturalNumber(page.end) || page.start > page.end || page.end > page.revision
    || !(page.previous === null || isPositiveNaturalNumber(page.previous) && page.previous < page.start)
    || !(page.next === null || isPositiveNaturalNumber(page.next) && page.next === page.end + 1)
    || !isArrayOf(page.navigation, n => isRecord(n) && isIdentifier(n.key) && isPositiveNaturalNumber(n.sequence) && typeof n.label === 'string'))
    throw new Error('conversation_transcript_range_invalid');
  const c = page.content;
  if (!c || c.sessionId !== sessionId || c.revision !== page.revision || !isArrayOf(c.timeline,isTimelineItem)
    || !isArrayOf(c.messages,isProjectionMessage) || !isArrayOf(c.narratives,isNarrative) || !isArrayOf(c.activities,isActivity)
    || !isArrayOf(c.interactions,isInteraction) || !isArrayOf(c.plans,isPlanProjection) || !isArrayOf(c.artifacts,isArtifact)
    || !isWorkspaceBindings(c.workspaceBindings) || c.runTimings !== undefined && !isArrayOf(c.runTimings,isRunTiming)
    || c.fileChangeRounds !== undefined && !isArrayOf(c.fileChangeRounds,r => isRecord(r) && isIdentifier(r.runId) && isArrayOf(r.recordIds,isIdentifier)))
    throw new Error('conversation_transcript_content_invalid');
  if (!isArrayOf(page.fileChangeDetails, d => isRecord(d) && isIdentifier(d.runId) && isIdentifier(d.activityId)
    && isRecord(d.tool) && isIdentifier(d.tool.recordId) && isArrayOf(d.tool.fileChanges, isFileChange)))
    throw new Error('conversation_transcript_content_invalid');
  if (!timelineReferencesAreValid(c.timeline, c.messages, c.narratives, c.plans, c.activities)) throw new Error('conversation_transcript_content_invalid');
  const live = page.current;
  if (!live && page.next === null) throw new Error('conversation_transcript_run_invalid');
  if (live && (live.sessionId !== sessionId || live.revision !== page.revision || !isNullable(live.run,isRun)
    || !isNullable(live.modelSettings,isModelSettings) || !isNullable(live.terminalError,isLocalAgentError)
    || !isNullable(live.pendingPlan,isPendingPlan) || !isNullable(live.pendingApproval,isApproval)
    || !isNullable(live.pendingInteraction,isInteraction) || !isNullable(live.assistantDraft,isAssistantDraft)
    || !isArrayOf(live.queuedInputs,isQueuedInput))) throw new Error('conversation_transcript_run_invalid');
}

// Exact UTF-8 size of this plain JSON value, stopping at the negotiated bound. Do not
// stringify/clone an oversized body (including nested attachments) just to reject it.
function fitsReadingWindow(value: unknown): boolean {
  let left = 256 * 1024;
  const text = (s: string) => {
    left -= s.length + 2;
    for (let i = 0; left >= 0 && i < s.length; i++) {
      const c = s.charCodeAt(i);
      if (c < 32) left -= c === 8 || c === 9 || c === 10 || c === 12 || c === 13 ? 1 : 5;
      else if (c === 34 || c === 92 || c >= 128 && c < 2048) left--;
      else if (c >= 0xd800 && c <= 0xdfff) {
        const next = s.charCodeAt(i+1);
        if (c < 0xdc00 && next >= 0xdc00 && next <= 0xdfff) { left -= 2; i++; } else left -= 5;
      } else if (c >= 2048) left -= 2;
    }
  };
  const visit = (x: unknown) => {
    if (typeof x === 'string') return text(x);
    if (!x || typeof x !== 'object') { left -= String(x).length; return; }
    left -= 2; let first = true;
    for (const key in x) {
      if (left < 0) break;
      if (!first) left--; first = false;
      if (!Array.isArray(x)) { text(key); left--; }
      visit((x as Record<string, unknown>)[key]);
    }
  };
  visit(value); return left >= 0;
}

/** A new wire view, not the old journal excerpt. Decode every canonical message using the
 * same validator as /projection. Only the explicit discriminator denotes a normal fallback. */
function decodeRevisionWindow(data: unknown, throughSequence: number, anchorKey: string | undefined, limit: number): ConversationReadingWindow {
  if (!isExactRecord(data, ['sessionId', 'revision', 'view', 'items', 'nextBefore', 'readingWindow'])
    || !Array.isArray(data.items) || data.items.length || data.nextBefore !== null) throw new Error('conversation_read_window_invalid');
  if (data.revision !== throughSequence) throw new Error('conversation_read_window_revision_mismatch');
  const w = data.readingWindow;
  if (isExactRecord(w, ['kind']) && w.kind === 'requiresProjection') return { kind: 'requiresProjection' };
  if (!isExactRecord(w, ['kind', 'anchorKey', 'rows', 'navigation', 'startIndex', 'totalRows']) || w.kind !== 'ready'
    || !isStreamId(w.anchorKey) || !isNaturalNumber(w.startIndex) || !isPositiveNaturalNumber(w.totalRows)
    || !Array.isArray(w.rows) || !w.rows.length || w.rows.length > limit || w.totalRows > throughSequence || w.startIndex > w.totalRows - w.rows.length
    || !isExactRecord(w.navigation, ['keys', 'labels']) || !isArrayOf(w.navigation.keys, isStreamId)
    || !isArrayOf(w.navigation.labels, (x): x is string => typeof x === 'string') || w.navigation.keys.length !== w.navigation.labels.length
    || w.navigation.keys.length > Math.min(4096, w.totalRows) || new Set(w.navigation.keys).size !== w.navigation.keys.length) throw new Error('conversation_read_window_invalid');
  const keys = new Set<string>(), timelines = new Set<string>(), messages = new Set<string>();
  const rows: Extract<ConversationReadingWindow, { kind: 'ready' }>['rows'] = [];
  for (const r of w.rows) {
    if (!isExactRecord(r, ['key', 'timelineId', 'sequence', 'message'], ['streamId']) || !isStreamId(r.key) || !isIdentifier(r.timelineId)
      || !isPositiveNaturalNumber(r.sequence) || r.sequence > throughSequence || !isProjectionMessage(r.message)
      || r.message.sequence !== r.sequence || (r.message.role !== 'user' && r.message.role !== 'assistant') || r.message.replyToInteraction
      || (r.message.role === 'assistant' ? !isStreamId(r.streamId) || r.key !== r.streamId : r.streamId !== undefined || r.key !== r.message.messageId)
      || keys.has(r.key) || timelines.has(r.timelineId) || messages.has(r.message.messageId)) throw new Error('conversation_read_window_invalid');
    keys.add(r.key); timelines.add(r.timelineId); messages.add(r.message.messageId);
    rows.push({ key: r.key, timelineId: r.timelineId, sequence: r.sequence, ...(typeof r.streamId === 'string' ? { streamId: r.streamId } : {}), message: r.message });
  }
  if (!keys.has(w.anchorKey) || (anchorKey === undefined ? w.startIndex + rows.length !== w.totalRows || w.anchorKey !== rows.at(-1)!.key : w.anchorKey !== anchorKey)) throw new Error('conversation_read_window_anchor_mismatch');
  if (!fitsReadingWindow(data)) throw new Error('conversation_read_window_invalid');
  const nav = new Map(w.navigation.keys.map((key, i) => [key, i])); let previous = -1;
  for (const row of rows) {
    const index = nav.get(row.key);
    if (row.message.role === 'user') {
      if (index === undefined || index <= previous) throw new Error('conversation_read_window_invalid');
      previous = index;
    } else if (index !== undefined) throw new Error('conversation_read_window_invalid');
  }
  return { kind: 'ready', anchorKey: w.anchorKey, startIndex: w.startIndex, totalRows: w.totalRows, rows,
    navigation: { keys: w.navigation.keys, labels: w.navigation.labels } };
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

function isProviderAttempt(value: unknown): boolean {
  return isExactRecord(value, ['providerRequestId', 'providerAttemptId', 'attempt', 'purpose', 'phase', 'runId', 'updatedAt'], ['error', 'retryAt', 'timing'])
    && ['providerRequestId', 'providerAttemptId', 'runId'].every((key) => isIdentifier(value[key]))
    && Number.isInteger(value.attempt) && Number(value.attempt) >= 1
    && ['agent', 'contextCompaction', 'approvalReview'].includes(String(value.purpose))
    && ['started', 'completed', 'failed', 'retryWaiting'].includes(String(value.phase))
    && isNonEmptyText(value.updatedAt)
    && (value.timing === undefined || isProviderTiming(value.timing))
    && (['failed', 'retryWaiting'].includes(String(value.phase)) ? isLocalAgentError(value.error) : value.error === undefined)
    && (value.phase === 'retryWaiting' ? isNonEmptyText(value.retryAt) && Number.isFinite(Number(value.retryAt)) : value.retryAt === undefined);
}

function isDuration(value: unknown): boolean { return typeof value === 'number' && Number.isFinite(value) && value >= 0; }

function isRunTiming(value: unknown): boolean {
  return isExactRecord(value, ['runId', 'clockDomain', 'acceptedAt', 'coverage'], ['startedAt', 'firstResponseAt', 'firstResponseKind', 'firstResponseMs', 'firstTextAt', 'firstTextMs', 'settledAt', 'totalMs', 'responseElapsedMs'])
    && ['runId', 'clockDomain', 'acceptedAt'].every(key => isNonEmptyText(value[key]))
    && ['startedAt', 'firstResponseAt', 'firstTextAt', 'settledAt'].every(key => value[key] === undefined || isNonEmptyText(value[key]))
    && ['firstResponseMs', 'firstTextMs', 'totalMs', 'responseElapsedMs'].every(key => value[key] === undefined || isDuration(value[key]))
    && (value.firstResponseKind === undefined || ['text', 'tool'].includes(String(value.firstResponseKind)))
    && ['complete', 'partial'].includes(String(value.coverage));
}

function isProviderTiming(value: unknown): boolean {
  return isExactRecord(value, ['clockDomain', 'startedAt'], ['completedAt', 'durationMs', 'textSegments', 'firstContentAt', 'firstContentMs', 'firstContentKind', 'firstTextAt', 'firstTextMs'])
    && ['clockDomain', 'startedAt'].every(key => isNonEmptyText(value[key]))
    && ['completedAt', 'firstContentAt', 'firstTextAt'].every(key => value[key] === undefined || isNonEmptyText(value[key]))
    && ['durationMs', 'firstContentMs', 'firstTextMs'].every(key => value[key] === undefined || isDuration(value[key]))
    && (value.firstContentKind === undefined || ['text', 'tool', 'reasoning'].includes(String(value.firstContentKind)))
    && (value.textSegments === undefined || isArrayOf(value.textSegments, item => isExactRecord(item, ['outputItemId', 'startedAt', 'characters'], ['outputIndex', 'endedAt', 'durationMs', 'outcome'])
      && isIdentifier(item.outputItemId) && isNonEmptyText(item.startedAt) && isNaturalNumber(item.characters)
      && (item.outputIndex === undefined || isNaturalNumber(item.outputIndex))
      && (item.endedAt === undefined || isNonEmptyText(item.endedAt))
      && (item.durationMs === undefined || isDuration(item.durationMs))
      && (item.outcome === undefined || ['completed', 'interrupted'].includes(String(item.outcome)))));
}

function isFailureSnapshot(value: unknown): boolean {
  return isExactRecord(value, ['revision', 'phase', 'error', 'providerAttemptIds', 'toolRecordIds', 'pendingCallIds', 'queuedMessageIds', 'planRef'], ['providerRequestId', 'lastMessageId'])
    && isNaturalNumber(value.revision) && isNonEmptyText(value.phase) && isLocalAgentError(value.error)
    && ['providerAttemptIds', 'toolRecordIds', 'pendingCallIds', 'queuedMessageIds'].every((key) => isArrayOf(value[key], isIdentifier))
    && ['providerRequestId', 'lastMessageId'].every((key) => value[key] === undefined || isIdentifier(value[key]))
    && isNullable(value.planRef, isPlanReference);
}

function isPermissionSettings(value: unknown): boolean {
  try { validatePermissionPatches(value); return true; } catch { return false; }
}
