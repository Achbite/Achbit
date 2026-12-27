import type {
  SessionProjection, WorkspaceBindingDisplay, RunRuntimeSnapshot, PreparedRequestToolView,
  SessionEvent, RunSettlement, ActivityProjection, ManagedProcessSnapshot, ArtifactProjection,
  DeliverableProjection, ProviderNativeReplay, ProviderOutputBlock, ProviderToolCallInput,
  TranscriptComposition, ContextCompositionReceipt,
} from '@achbit/protocol';
import { deliveryRef } from '../processDelivery.js';


export interface SessionState {
  mode: NonNullable<SessionProjection['mode']>;
  collaborationRole: NonNullable<SessionProjection['collaborationRole']>;
  contextHandoff?: SessionProjection['contextHandoff'];
  subagentSettings?: SessionProjection['subagentSettings'];
  recipe?: SessionProjection['recipe'];
  agentContext?: SessionProjection['agentContext'];
  agentTasks: NonNullable<SessionProjection['agentTasks']>;
  agentChildren: NonNullable<SessionProjection['agentChildren']>;
  runTimings: Record<string, NonNullable<SessionProjection['runTimings']>[number]>;
  providerAttempts: Record<string, NonNullable<SessionProjection['providerAttempts']>[number]>;
  failureSnapshots: Record<string, NonNullable<SessionProjection['failureSnapshot']>>;
  permissionOverrides: SessionProjection['permissionOverrides'];
  publishedPermissions?: NonNullable<SessionProjection['effectivePermissions']>;
  shellAuthorizations: SessionProjection['shellAuthorizations'];
  modelSettings: SessionProjection['modelSettings'];
  sessionId: string;
  revision: number;
  display: SessionProjection['display'];
  creationWorkspaceBindings: WorkspaceBindingDisplay[];
  sessionDirectoryIndexes: WorkspaceBindingDisplay[];
  workspaceBindings: WorkspaceBindingDisplay[];
  messages: SessionProjection['messages'];
  queuedInputs: SessionProjection['queuedInputs'];
  acceptedInputs: Record<string, { messageId: string; replyToInteraction?: { interactionId: string; prompt: string } }>;
  narratives: SessionProjection['narratives'];
  interactions: SessionProjection['interactions'];
  pendingApprovals: NonNullable<SessionProjection['pendingApprovals']>;
  pendingApproval: SessionProjection['pendingApproval'];
  plans: SessionProjection['plans'];
  activePlanRef: SessionProjection['activePlanRef'];
  pendingPlan: SessionProjection['pendingPlan'];
  todoList: SessionProjection['todoList'];
  contextUsage: SessionProjection['contextUsage'];
  inputCalibrationBeforeSearch: SessionProjection['contextUsage'];
  contextCompositions: SessionProjection['contextCompositions'];
  tokenUsage: SessionProjection['tokenUsage'];
  tokenUsageHistory: Record<string, SessionProjection['tokenUsageHistory'][number]>;
  runRuntimeSnapshots: Record<string, RunRuntimeSnapshot>;
  runToolViews: Record<string, PreparedRequestToolView>;
  pendingPluginActivation?: Extract<SessionEvent, { type: 'session.plugins.requested' }>['payload']
    & { runId: string; callId: string; phase: 'requested' | 'preparing' };
  pendingRunSettlements: Record<string, RunSettlement>;
  runRuntimeReleases: Record<
    string,
    Extract<SessionEvent, { type: 'run.runtime.released' }>['payload']
  >;
  providerTurns: Record<string, ProviderTurnState>;
  providerUsageRequestIds: Record<string, true>;
  providerCallFacts: Record<string, ProviderCallFactState>;
  run: SessionProjection['run'];
  activities: Record<string, ActivityProjection>;
  processes: Record<string, ManagedProcessSnapshot>;
  /** A query can carry a terminal revision before the independent feed publishes it. */
  processDeliveries: Record<string, string>;
  processResultCarriers: Record<string, { job: ReturnType<typeof deliveryRef>; sequence: number }>;
  /** Presentation of the journal's current wait, not a second scheduling barrier. */
  processWait?: { runId: string; jobIds: string[] };
  artifacts: Record<string, ArtifactProjection>;
  deliverables: Record<string, DeliverableProjection>;
  terminalError: SessionProjection['terminalError'];
}

export interface ProviderTurnState {
  outputAudience?: 'user'|'internal'|'progress'|'acceptance';
  runId: string;
  providerRequestId: string;
  purpose: 'agent' | 'contextCompaction' | 'approvalReview';
  providerRuntimeRef: string;
  outcome: 'completed' | 'failed' | 'cancelled' | 'indeterminate';
  orderedCallIds?: string[];
  providerReplay?: ProviderNativeReplay;
  reasoningContent?: string;
  reasoningSignature?: string;
  hostedWebSearchCalls?: Record<string, unknown>[];
  orderedOutputBlocks?: ProviderOutputBlock[];
  toolCallInputs?: ProviderToolCallInput[];
  error?: { code: string; message: string };
  sequence: number;
}

export interface ProviderCallFactState {
  runId: string;
  providerCallId: string;
  toolName: string;
  sequence: number;
}

export function emptySessionState(sessionId: string): SessionState {
  return {
    agentTasks: [], agentChildren: [],
    runTimings: {}, providerAttempts: {}, failureSnapshots: {},
    permissionOverrides: {}, shellAuthorizations: [],
    modelSettings: null,
    mode: 'full',
    collaborationRole: 'standard',
    sessionId,
    revision: 0,
    display: { creationTitle: '' },
    creationWorkspaceBindings: [],
    sessionDirectoryIndexes: [],
    workspaceBindings: [],
    messages: [],
    queuedInputs: [],
    acceptedInputs: {},
    narratives: [],
    interactions: [],
    pendingApprovals: [],
    pendingApproval: null,
    plans: [],
    activePlanRef: null,
    pendingPlan: null,
    todoList: null,
    contextUsage: null,
    inputCalibrationBeforeSearch: null,
    contextCompositions: [],
    tokenUsage: {
      providerCallCount: 0,
      reportedCallCount: 0,
      inputTokens: 0,
      outputTokens: 0,
      cacheReadInputTokens: 0,
      cacheMissInputTokens: 0,
      cacheAvailable: false,
      cacheComplete: false,
      cacheHitRatio: null,
    },
    tokenUsageHistory: {},
    runRuntimeSnapshots: {},
    runToolViews: {},
    pendingRunSettlements: {},
    runRuntimeReleases: {},
    providerTurns: {},
    providerUsageRequestIds: {},
    providerCallFacts: {},
    run: null,
    activities: {},
    processes: {},
    processDeliveries: {},
    processResultCarriers: {},
    artifacts: {},
    deliverables: {},
    terminalError: null,
  };
}

type WritableRecordKey = 'activities' | 'providerAttempts' | 'providerCallFacts' | 'providerTurns'
  | 'providerUsageRequestIds' | 'processes' | 'processDeliveries' | 'processResultCarriers' | 'artifacts' | 'tokenUsageHistory'
  | 'runTimings' | 'runRuntimeSnapshots' | 'runRuntimeReleases';
// Ownership lasts for one synchronous reducer call. It is neither a history cache
// nor a property of the returned state. Public reductions copy each touched map
// once; a private replay can reuse maps because no intermediate state escapes.
export const recordOwnership = new WeakMap<SessionState, Set<WritableRecordKey> | 'exclusive'>();
export function writableRecord<Key extends WritableRecordKey>(state: SessionState, key: Key): SessionState[Key] {
  const ownership = recordOwnership.get(state);
  if (ownership !== 'exclusive' && !ownership?.has(key)) {
    state[key] = { ...state[key] };
    ownership?.add(key);
  }
  return state[key];
}

// These indexes live only for one ordered replay. They select the same facts as
// incremental reduction without repeatedly scanning all earlier requests/calls.
export interface ArchivedReadingFacts {
  measurement: import('@achbit/protocol').TranscriptOverview['measurement'];
  shellCompletions: Map<string, number>;
}

export interface ReplayIndexes {
  reading?: ArchivedReadingFacts;
  transcriptCompositions?: ReadonlyMap<string, TranscriptComposition>;
  borrowReceiptMessages: boolean;
  compositions: Map<string, number>;
  attempts: Map<string, Map<string, SessionState['providerAttempts'][string]>>;
  calls: [string, ProviderCallFactState][];
}

export function compositionIndex(state: SessionState, requestId: string, replay?: ReplayIndexes): number {
  return replay ? replay.compositions.get(requestId) ?? -1
    : state.contextCompositions.findIndex(item => item.providerRequestId === requestId);
}

export function cloneRun(run: NonNullable<SessionProjection['run']>): NonNullable<SessionProjection['run']> {
  return {
    ...run,
    ...(run.fileInputMediaTypes ? { fileInputMediaTypes: [...run.fileInputMediaTypes] } : {}),
    ...(run.hostBinding ? { hostBinding: { ...run.hostBinding } } : {}),
    workspaceBindings: run.workspaceBindings.map((binding) => ({ ...binding })),
  };
}

export function cloneRunRuntimeSnapshot(snapshot: RunRuntimeSnapshot): RunRuntimeSnapshot {
  const storedAliases = (snapshot as unknown as { providerToolAliases?: unknown })
    .providerToolAliases;
  const storedToolPromptContributions = (
    snapshot as unknown as { toolPromptContributions?: unknown }
  ).toolPromptContributions;
  if (!Array.isArray(storedAliases)) {
    throw new Error('run_runtime_provider_tool_aliases_missing');
  }
  if (!Array.isArray(storedToolPromptContributions)) {
    throw new Error('run_runtime_tool_prompt_contributions_missing');
  }
  const providerToolAliases = (storedAliases as RunRuntimeSnapshot['providerToolAliases'])
    .map((alias) => ({ ...alias }));
  const toolPromptContributions = (
    storedToolPromptContributions as RunRuntimeSnapshot['toolPromptContributions']
  ).map((contribution) => ({
    ...contribution,
    usageGuidelines: [...contribution.usageGuidelines],
  }));
  return {
    ...snapshot,
    ...(snapshot.toolSelection ? { toolSelection: structuredClone(snapshot.toolSelection) } : {}),
    ...(snapshot.agentCapabilities !== undefined ? { agentCapabilities: structuredClone(snapshot.agentCapabilities) } : {}),
    environment: structuredClone(snapshot.environment),
    provider: { ...snapshot.provider,
      ...(snapshot.provider.fileInputMediaTypes ? { fileInputMediaTypes: [...snapshot.provider.fileInputMediaTypes] } : {}) },
    ...(snapshot.approvalReviewer ? { approvalReviewer: { ...snapshot.approvalReviewer,
      ...(snapshot.approvalReviewer.fileInputMediaTypes ? { fileInputMediaTypes: [...snapshot.approvalReviewer.fileInputMediaTypes] } : {}) } } : {}),
    ...(snapshot.approvalReviewerError ? { approvalReviewerError: structuredClone(snapshot.approvalReviewerError) } : {}),
    webSearch: { ...snapshot.webSearch },
    instructions: snapshot.instructions.map((instruction) => ({ ...instruction })),
    tools: snapshot.tools.map((tool) => ({
      ...tool,
      inputSchema: structuredClone(tool.inputSchema),
      possibleEffects: [...tool.possibleEffects],
    })),
    toolPromptContributions,
    providerToolAliases,
    selectedPlugins: {
      catalogRevision: snapshot.selectedPlugins.catalogRevision,
      plugins: snapshot.selectedPlugins.plugins.map((plugin) => ({
        ...plugin,
        capabilityRefs: [...plugin.capabilityRefs],
      })),
    },
  };
}

export function requiredRunRuntimeSnapshot(state: SessionState, runId: string): RunRuntimeSnapshot {
  const snapshot = state.runRuntimeSnapshots[runId];
  if (!snapshot) throw new Error('run_runtime_snapshot_missing');
  return snapshot;
}

export function requiredProviderTurn(
  state: SessionState,
  runId: string,
  providerRequestId: string,
  purpose?: ProviderTurnState['purpose'],
): ProviderTurnState {
  const turn = state.providerTurns[providerRequestId];
  if (
    !turn
    || turn.outcome !== 'completed'
    || turn.runId !== runId
    || purpose !== undefined && turn.purpose !== purpose
  ) {
    throw new Error('provider_turn_completion_missing');
  }
  return turn;
}

export function cloneApproval(
  approval: SessionProjection['pendingApproval'],
): SessionProjection['pendingApproval'] {
  if (!approval) return null;
  return {
    ...approval,
    preview: {
      ...approval.preview,
      summary: approval.preview.summary,
      effects: [...approval.preview.effects],
      logicalTargets: [...approval.preview.logicalTargets],
    },
  };
}

export function sameRunSettlement(left: RunSettlement, right: RunSettlement): boolean {
  if (left.outcome !== right.outcome) return false;
  if (left.outcome === 'completed' && right.outcome === 'completed') {
    return left.finalMessageId === right.finalMessageId;
  }
  if (
    (left.outcome === 'failed' || left.outcome === 'indeterminate')
    && (right.outcome === 'failed' || right.outcome === 'indeterminate')
  ) {
    return left.error.code === right.error.code && left.error.message === right.error.message;
  }
  return left.outcome === 'cancelled' && right.outcome === 'cancelled' && left.reassess === right.reassess;
}

export function cloneTodoList(todoList: SessionProjection['todoList']): SessionProjection['todoList'] {
  if (!todoList) return null;
  return {
    ...todoList,
    items: todoList.items.map((item) => ({ ...item })),
  };
}

export function assertCurrentRun(state: SessionState, runId: string, code: string): void {
  if (!state.run || state.run.runId !== runId) throw new Error(code);
}

export function recordProviderCallFact(
  state: SessionState,
  callId: string,
  runId: string,
  providerCallId: string,
  toolName: string,
  sequence: number,
): void {
  if (state.providerCallFacts[callId] !== undefined) throw new Error('provider_call_fact_duplicate');
  writableRecord(state, 'providerCallFacts')[callId] = { runId, providerCallId, toolName, sequence };
}

/** The working agent remains blocked on the gate. Its independently owned review
 * can run on that same call after an inherited policy replaces the original gate. */
export function assertProviderRun(state: SessionState, runId: string, purpose: ContextCompositionReceipt['purpose'] | undefined, code: string): void {
  if (purpose === 'approvalReview' && state.run?.runId === runId && state.run.status === 'waiting'
    && state.run.waitingReason === 'approval' && state.pendingApprovals.some(item => item.runId === runId && item.preview.approvalReviewer === 'agent')) return;
  assertRunningRun(state, runId, code);
}

export function assertRunningRun(state: SessionState, runId: string, code: string): void {
  if (!state.run || state.run.runId !== runId || state.run.status !== 'running') {
    throw new Error(code);
  }
}

export function settleActivity(
  state: SessionState,
  activityId: string,
  status: ActivityProjection['status'],
): void {
  const activity = state.activities[activityId];
  if (!activity) throw new Error(`activity_source_missing:${activityId}`);
  writableRecord(state, 'activities')[activityId] = { ...activity, status };
}

/** A request preview is not an execution receipt. These terminal facts replace
 * it instead of inheriting details from requested/active tool presentation. */
export function settleUnrecordedTool(
  state: SessionState,
  callId: string,
  status: 'rejected' | 'cancelled' | 'indeterminate',
  detail: Pick<ActivityProjection, 'inputRejection' | 'notExecuted' | 'interruption'>,
): void {
  const id = toolActivityId(callId);
  const activity = state.activities[id];
  if (!activity || activity.kind !== 'tool') throw new Error(`activity_source_missing:${id}`);
  const approval = state.pendingApprovals.find(item => item.callId === callId);
  if (approval) settleActivity(state, approvalActivityId(approval.approvalId), 'cancelled');
  state.pendingApprovals = state.pendingApprovals.filter(item => item.callId !== callId);
  writableRecord(state, 'activities')[id] = {
    activityId: activity.activityId, kind: 'tool', status, label: activity.label,
    runId: activity.runId, callId, sequence: activity.sequence,
    ...(activity.startedAt === undefined ? {} : { startedAt: activity.startedAt }),
    ...detail,
  };
}

export function runActivityId(runId: string): string { return `run:${runId}`; }
export function toolActivityId(callId: string): string { return `tool:${callId}`; }
export function pluginActivationActivityId(callId: string): string { return `plugin-activation:${callId}`; }
export function approvalActivityId(approvalId: string): string { return `approval:${approvalId}`; }
export function interactionActivityId(interactionId: string): string { return `interaction:${interactionId}`; }
export function planActivityId(planId: string, revision: number): string {
  return `plan:${planId}:${revision}`;
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === 'object' && !Array.isArray(value);
}

export function isNaturalSafeInteger(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0;
}
