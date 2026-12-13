import { historyReference } from './historyReference.js';
import { selectTranscriptPage, type TimelineGroup } from './transcriptPage.js';
import type { TranscriptComposition, TranscriptContent, TranscriptFacts, TranscriptPage, TranscriptRun } from '@achbit/protocol';
import { isHandoffRead } from './modelContext.js';
import { hasHostedSearchSteps } from './contextBudget.js';
import { shellCommandIntents } from './shellIntent.js';
import { isAgentLifetimeEvent, reduceAgentLifetime, type AgentLifetime } from './agentLifecycle.js';
import { readHostShellReceipt, sandboxDiagnosticFromOutput, isManagedProcessSnapshot, providerRuntimeForPurpose, decodeProviderNativeReplay } from '@achbit/protocol';
import { advanceDeliverables, compareDeliverables } from './deliverables.js';
import { advanceTodoList } from './todoState.js';
import { deliveryKey, deliveryRef, selectedProcessResults, terminalProcessSource } from './processDelivery.js';
import { providerTextStreamId } from './streamIdentity.js';
import { activeConversationEvents, activeSessionEvents } from './conversationHistory.js';
import { reduceWorkspaceBindings, resolvedFileAuthorization, authorizationsAfterSettlement } from './resourceProjection.js';
import { computerRequest, projectComputerActivity } from './computerActivity.js';
import { projectRunLifecycleEvent, reduceRunLifecycle } from './runLifecycle.js';
import { projectDraftSourceContent, projectSourceContent } from './sourceReferences.js';
import type {
  ActivityProjection,
  ContextCompositionReceipt,
  ManagedProcessSnapshot,
  AssistantDraftProjection,
  ArtifactProjection,
  DeliverableProjection,
  JsonObject,
  PendingPlanProjection,
  PlanProjection,
  ProviderOutputBlock,
  ProviderToolCallInput,
  ProviderNativeReplay,
  RunSettlement,
  RunProjection,
  RunRuntimeSnapshot,
  PreparedRequestToolView,
  SessionEvent,
  SessionProjection,
  ShellExecutionEnvironmentProjection,
  ToolExecutionRecord,
  WorkspaceBindingDisplay,
} from '@achbit/protocol';
import {
  SESSION_CONTROL_INTERACTION_REQUEST,
  SESSION_CONTROL_PLAN_PUBLISH,
  SESSION_CONTROL_PLUGIN_ACTIVATE,
  SESSION_CONTROL_AGENT,
  SESSION_CONTROL_SESSION,
  SESSION_PROJECTION_VERSION, permissionSettings, validatePermissionPatches, isLocalAgentErrorValue,
} from '@achbit/protocol';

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
    display: { creationTitle: '新对话' },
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
const recordOwnership = new WeakMap<SessionState, Set<WritableRecordKey> | 'exclusive'>();
function writableRecord<Key extends WritableRecordKey>(state: SessionState, key: Key): SessionState[Key] {
  const ownership = recordOwnership.get(state);
  if (ownership !== 'exclusive' && !ownership?.has(key)) {
    state[key] = { ...state[key] };
    ownership?.add(key);
  }
  return state[key];
}

export function reduceSession(previous: SessionState, event: SessionEvent): SessionState {
  return reduceSessionEvent(previous, event);
}

// These indexes live only for one ordered replay. They select the same facts as
// incremental reduction without repeatedly scanning all earlier requests/calls.
export interface ArchivedReadingFacts {
  measurement: import('@achbit/protocol').TranscriptOverview['measurement'];
  shellCompletions: Map<string, number>;
}

interface ReplayIndexes {
  reading?: ArchivedReadingFacts;
  transcriptCompositions?: ReadonlyMap<string, TranscriptComposition>;
  borrowReceiptMessages: boolean;
  compositions: Map<string, number>;
  attempts: Map<string, Map<string, SessionState['providerAttempts'][string]>>;
  calls: [string, ProviderCallFactState][];
}

function compositionIndex(state: SessionState, requestId: string, replay?: ReplayIndexes): number {
  return replay ? replay.compositions.get(requestId) ?? -1
    : state.contextCompositions.findIndex(item => item.providerRequestId === requestId);
}

function reduceSessionEvent(previous: SessionState, event: SessionEvent, replay?: ReplayIndexes, readPlanOnly = false): SessionState {
  if (event.sessionId !== previous.sessionId) throw new Error('session_event_identity_mismatch');
  if (event.sequence !== previous.revision + 1) throw new Error('session_event_sequence_gap');

  const next: SessionState = { ...previous, revision: event.sequence };
  recordOwnership.set(next, replay ? 'exclusive' : new Set());
  const terminalSource = terminalProcessSource(event);
  if (terminalSource) writableRecord(next, 'processResultCarriers')[terminalSource.id] = {
    job: deliveryRef(terminalSource.job), sequence: terminalSource.sequence,
  };
  const lifecycleEvent = readPlanOnly ? null : projectRunLifecycleEvent(event);
  const lifecycle = lifecycleEvent ? reduceRunLifecycle({
    run: previous.run ? { runId: previous.run.runId, status: previous.run.status,
      ...(previous.run.waitingReason ? { waitingReason: previous.run.waitingReason } : {}) } : null,
    pendingInteractions: previous.interactions.filter(item => item.status === 'pending'),
    pendingPlan: previous.pendingPlan,
    pendingApprovals: previous.pendingApprovals,
    pendingApproval: previous.pendingApproval,
  }, lifecycleEvent) : null;

  switch (event.type) {
    case 'provider.attempt.updated': {
      assertProviderRun(next, event.runId, event.payload.purpose, 'provider_attempt_run_not_active');
      const fact = event.payload;
      const previousAttempt = next.providerAttempts[fact.providerAttemptId];
      const related = replay ? [...(replay.attempts.get(fact.providerRequestId)?.values() ?? [])]
        : Object.values(next.providerAttempts).filter((item) => item.providerRequestId === fact.providerRequestId);
      const composition = replay?.transcriptCompositions?.get(fact.providerRequestId)
        ?? next.contextCompositions[compositionIndex(next, fact.providerRequestId, replay)];
      if (!composition || composition.runId !== event.runId || composition.purpose !== fact.purpose) throw new Error('provider_attempt_composition_missing');
      if (fact.phase === 'started') {
        if (previousAttempt || fact.attempt !== related.length + 1
          || related.some((item) => !['retryWaiting'].includes(item.phase))) throw new Error('provider_attempt_start_invalid');
      } else if (!previousAttempt || previousAttempt.runId !== event.runId || previousAttempt.providerRequestId !== fact.providerRequestId
        || previousAttempt.attempt !== fact.attempt
        || (fact.phase === 'retryWaiting' ? previousAttempt.phase !== 'failed' : previousAttempt.phase !== 'started')) throw new Error('provider_attempt_transition_invalid');
      writableRecord(next, 'providerAttempts')[fact.providerAttemptId] = { ...structuredClone(fact), runId: event.runId, updatedAt: event.occurredAt };
      if (replay) {
        const attempts = replay.attempts.get(fact.providerRequestId) ?? new Map();
        attempts.set(fact.providerAttemptId, next.providerAttempts[fact.providerAttemptId]);
        replay.attempts.set(fact.providerRequestId, attempts);
      }
      break;
    }
    case 'run.timing.updated':
      assertCurrentRun(next, event.runId, 'run_timing_run_mismatch');
      // Same own data property as a computed object-literal key, including unusual IDs.
      Object.defineProperty(writableRecord(next, 'runTimings'), event.runId, {
        value: { ...structuredClone(event.payload), runId: event.runId }, enumerable: true, writable: true, configurable: true,
      });
      break;
    case 'run.failure.recorded':
      assertCurrentRun(next, event.runId, 'failure_snapshot_run_mismatch');
      if (event.payload.revision > previous.revision) throw new Error('failure_snapshot_revision_invalid');
      next.failureSnapshots = { ...next.failureSnapshots, [event.runId]: structuredClone(event.payload) };
      break;
    case 'input.queued':
      assertCurrentRun(next, event.runId, 'queued_input_run_not_current');
      if (!['running', 'waiting'].includes(next.run!.status)) throw new Error('queued_input_run_not_active');
      if (next.queuedInputs.some((input) => input.messageId === event.payload.messageId)) {
        throw new Error('queued_input_duplicate');
      }
      next.queuedInputs = [...next.queuedInputs, queuedInput(event, 'queued')];
      break;
    case 'run.host.rebound': {
      const binding = next.run?.hostBinding;
      if (next.run?.runId !== event.runId || next.run.status !== 'waiting'
        || binding?.hostInstanceId !== event.payload.previousBinding.hostInstanceId
        || binding?.windowLabel !== event.payload.previousBinding.windowLabel) throw new Error('host_rebind_state_invalid');
      next.run = { ...next.run, hostBinding: { ...event.payload.hostBinding } };
      next.runToolViews = { ...next.runToolViews, [event.runId]: structuredClone(event.payload.toolView) };
      break;
    }
    case 'run.tools.prepared':
      assertRunningRun(next, event.runId, 'run_tool_view_run_not_active');
      next.runToolViews = { ...next.runToolViews, [event.runId]: structuredClone(event.payload.toolView) };
      break;
    case 'input.accepted': {
      next.acceptedInputs = { ...next.acceptedInputs };
      const queued = next.queuedInputs.find(item => item.commandId === event.payload.commandId);
      const interaction = queued?.interactionId ? next.interactions.find(item => item.interactionId === queued.interactionId) : undefined;
      if (queued?.interactionId && (!interaction || interaction.status !== 'answered')) throw new Error('queued_interaction_response_missing');
      next.acceptedInputs[event.payload.commandId] = { messageId: event.payload.messageId,
        ...(interaction ? { replyToInteraction: { interactionId: interaction.interactionId, prompt: interaction.prompt } } : {}) };
      break;
    }
    case 'session.permissions.updated':
      validatePermissionPatches(event.payload.patches);
      next.permissionOverrides = { ...next.permissionOverrides, ...event.payload.patches };
      break;
    case 'approval.revoked':
      next.shellAuthorizations = next.shellAuthorizations.filter(grant => grant.authorityId !== event.payload.authorityId);
      break;
    case 'approval.reviewed': {
      const pending = next.pendingApprovals.find(item => item.approvalId === event.payload.approvalId && item.callId === event.callId);
      if (!pending) throw new Error('approval_review_request_missing');
      const review = { decision: event.payload.decision, reason: event.payload.reason };
      const activityId = approvalActivityId(event.payload.approvalId);
      const activity = next.activities[activityId];
      // A first malformed reply gets one format correction. Keep its diagnostic on the
      // activity; only the final verdict belongs in the pending decision shown to people.
      if (pending.preview.reviewPolicy?.subject === 'subagentCapacity' || event.payload.error?.code !== 'approval_review_invalid' || activity.approvalReview) {
        next.pendingApprovals = next.pendingApprovals.map(item => item.approvalId === event.payload.approvalId
          ? { ...item, preview: { ...item.preview, review } } : item);
      }
      writableRecord(next, 'activities')[activityId] = { ...activity, approvalReview: review };
      break;
    }
    case 'session.collaboration.updated':
      next.collaborationRole = event.payload.role;
      break;
    case 'session.mode.updated':
      next.mode = event.payload.mode;
      break;
    case 'session.model-settings.updated':
      next.modelSettings = { ...event.payload.settings };
      break;
    case 'session.subagent-settings.updated':
      next.subagentSettings = structuredClone(event.payload.settings);
      break;
    case 'session.created':
      if (event.payload.subagentSettings) next.subagentSettings = structuredClone(event.payload.subagentSettings);
      if (event.payload.recipe) next.recipe = structuredClone(event.payload.recipe);
      next.permissionOverrides = structuredClone(event.payload.recipe?.permissions ?? {});
      if (event.payload.agentContext) next.agentContext = structuredClone(event.payload.agentContext);
      next.modelSettings = event.payload.profileId
        ? { profileId: event.payload.profileId, reasoningEffortOverride: event.payload.recipe?.reasoningEffort ?? null } : null;
      next.display = { creationTitle: event.payload.displayTitle };
      Object.assign(next, reduceWorkspaceBindings(next, event));
      break;
    case 'session.workspaces.updated': {
      Object.assign(next, reduceWorkspaceBindings(next, event));
      if (next.run && ['running', 'waiting'].includes(next.run.status)) {
        next.run = { ...next.run, workspaceBindings: structuredClone(next.workspaceBindings) };
      }
      break;
    }
    case 'session.directory-index.attached':
      Object.assign(next, reduceWorkspaceBindings(next, event));
      if (next.run && ['running', 'waiting'].includes(next.run.status)) {
        next.run = { ...next.run, workspaceBindings: structuredClone(next.workspaceBindings) };
      }
      break;
    case 'session.directory-index.detached': {
      Object.assign(next, reduceWorkspaceBindings(next, event));
      if (next.run && ['running', 'waiting'].includes(next.run.status)) {
        next.run = { ...next.run, workspaceBindings: structuredClone(next.workspaceBindings) };
      }
      break;
    }
    case 'run.started':
      next.processResultCarriers = {};
      delete next.processWait;
      if (event.payload.contextStart) {
        const reading = replay?.reading;
        if (reading?.measurement && reading.measurement.usage.sequence <= event.payload.contextStart.historyThroughSequence) {
          reading.measurement = null;
        }
        next.contextHandoff = { ...event.payload.contextStart, runId: event.runId,
          profileId: event.payload.runtimeSnapshot.provider.profileId, status: 'reading' };
        next.contextUsage = null;
      }
      writableRecord(next, 'activities');
      writableRecord(next, 'tokenUsageHistory');
      writableRecord(next, 'runRuntimeSnapshots');
      {
        const inputMessage = next.messages.find((message) => (
          message.messageId === event.payload.inputMessageId && (message.role === 'user'
            || message.role === 'system' && (event.payload.runtimeSnapshot.projectAssignment || event.payload.continuation))
        ));
        if (!inputMessage) throw new Error('run_input_message_missing');
        next.tokenUsageHistory[event.runId] = {
          runId: event.runId,
          inputMessageId: event.payload.inputMessageId,
          title: runInputTitle(inputMessage),
          sequence: event.sequence,
          startedAt: event.occurredAt,
          providerCallCount: 0,
          reportedCallCount: 0,
          inputTokens: 0,
          outputTokens: 0,
          cacheReadInputTokens: 0,
          cacheMissInputTokens: 0,
          cacheAvailable: false,
          cacheComplete: false,
          cacheHitRatio: null,
        };
        if (next.runRuntimeSnapshots[event.runId]) {
          throw new Error('run_runtime_snapshot_duplicate');
        }
        next.runRuntimeSnapshots[event.runId] = cloneRunRuntimeSnapshot(
          event.payload.runtimeSnapshot,
        );
      }
      next.run = {
        ...lifecycle!.run!,
        ...(event.payload.continuation ? { continuation: { ...event.payload.continuation } } : {}),
        mode: event.payload.runtimeSnapshot.mode ?? 'full',
        ...(event.payload.runtimeSnapshot.collaborationRole ? { collaborationRole: event.payload.runtimeSnapshot.collaborationRole } : {}),
        ...(event.payload.runtimeSnapshot.environment.hostBinding
          ? { hostBinding: structuredClone(event.payload.runtimeSnapshot.environment.hostBinding) as unknown as NonNullable<RunProjection['hostBinding']> } : {}),
        workspaceBindings: event.payload.workspaceBindings.map((binding) => ({ ...binding })),
        profileId: event.payload.runtimeSnapshot.provider.profileId,
        ...(event.payload.runtimeSnapshot.provider.fileInputMediaTypes
          ? { fileInputMediaTypes: [...event.payload.runtimeSnapshot.provider.fileInputMediaTypes] } : {}),
      };
      next.terminalError = null;
      next.activities[runActivityId(event.runId)] = {
        activityId: runActivityId(event.runId),
        kind: 'run',
        status: 'active',
        label: 'Agent run',
        runId: event.runId,
        sequence: event.sequence,
      };
      break;
    case 'message.committed':
      if (!replay) next.messages = [...next.messages];
      next.acceptedInputs = { ...next.acceptedInputs };
      {
        next.queuedInputs = next.queuedInputs.filter((input) => input.messageId !== event.payload.messageId);
        const acceptedInput = Object.entries(next.acceptedInputs).find(([, input]) => input.messageId === event.payload.messageId);
        const replyToInteraction = acceptedInput?.[1].replyToInteraction;
        if (replyToInteraction && event.payload.role !== 'user') throw new Error('interaction_response_role_invalid');
        if (acceptedInput) delete next.acceptedInputs[acceptedInput[0]];
        const common = {
          messageId: event.payload.messageId,
          ...(event.payload.branchOrigin ? {branchOrigin: {...event.payload.branchOrigin}} : {}),
          ...(event.payload.role === 'user' && acceptedInput ? { commandId: acceptedInput[0] } : {}),
          content: event.payload.content,
          ...(event.payload.guidanceReferences?.length ? {guidanceReferences:structuredClone(event.payload.guidanceReferences)} : {}),
          filesystemReferences: (event.payload.filesystemReferences ?? []).map((reference) => ({
            ...reference,
          })),
          pluginSelections: (event.payload.pluginSelections ?? []).map((selection) => ({
            ...selection,
          })),
          feedback: null,
          sequence: event.sequence,
          createdAt: event.occurredAt,
          ...(replyToInteraction ? { replyToInteraction: { ...replyToInteraction } } : {}),
        };
        if (event.payload.role === 'assistant') {
          if (!event.runId) throw new Error('assistant_message_run_identity_missing');
          if (event.payload.branchOrigin) {
            // Branch rows are read-only history in a fresh journal. No provider
            // state, run or costs are replayed into the destination.
            const origin = event.payload.branchOrigin;
            const expected = `branch-reply:${origin.sequence}`;
            if (!replay || next.run || origin.sessionId === event.sessionId || origin.messageId !== common.messageId
              || event.runId !== expected || event.payload.providerRequestId !== expected) throw new Error('branch_reply_invalid');
            next.messages.push({ ...common, role: 'assistant', runId: expected, providerRequestId: expected });
            break;
          }
          const turn = requiredProviderTurn(
            next,
            event.runId,
            event.payload.providerRequestId,
            'agent',
          );
          assertProviderMessageReference(
            turn,
            'finalMessage',
            event.payload.messageId,
            event.payload.content,
          );
          next.messages.push({
            ...common,
            role: 'assistant',
            runId: event.runId,
            providerRequestId: event.payload.providerRequestId,
          });
        } else {
          if (event.payload.role === 'user' && event.runId && event.payload.filesystemReferences?.length) {
            assertRunningRun(next, event.runId, 'input_resources_run_not_active');
          }
          next.messages.push({
            ...common,
            role: event.payload.role,
            ...(event.payload.assignmentTaskId ? {assignmentTaskId:event.payload.assignmentTaskId} : {}),
            ...(event.runId ? { runId: event.runId } : {}),
          });
        }
      }
      break;
    case 'message.feedback.updated': {
      if (!replay) next.messages = [...next.messages];
      const index = next.messages.findIndex((message) => message.messageId === event.payload.messageId);
      if (index < 0 || next.messages[index].role !== 'assistant') {
        throw new Error('message_feedback_target_missing');
      }
      next.messages[index] = { ...next.messages[index], feedback: event.payload.feedback };
      break;
    }
    case 'narrative.committed':
      if (!replay) next.narratives = [...next.narratives];
      assertProviderMessageReference(
        requiredProviderTurn(next, event.runId, event.payload.providerRequestId, 'agent'),
        'narrative',
        event.payload.narrativeId,
        event.payload.content,
      );
      next.narratives.push({
        narrativeId: event.payload.narrativeId,
        runId: event.runId,
        providerRequestId: event.payload.providerRequestId,
        content: event.payload.content,
        sequence: event.sequence,
        createdAt: event.occurredAt,
      });
      break;
    case 'interaction.requested':
      writableRecord(next, 'activities');
      recordProviderCallFact(
        next,
        event.callId,
        event.runId,
        event.payload.providerCallId,
        SESSION_CONTROL_INTERACTION_REQUEST,
        event.sequence,
      );
      if (next.interactions.some(item => item.interactionId === event.payload.interactionId)) throw new Error('interaction_duplicate');
      next.interactions = [...next.interactions, {
        interactionId: event.payload.interactionId,
        runId: event.runId,
        callId: event.callId,
        kind: event.payload.kind,
        prompt: event.payload.prompt,
        allowFreeform: event.payload.allowFreeform,
        ...(event.payload.mode ? { mode: event.payload.mode } : {}),
        status: 'pending',
        ...(event.payload.options
          ? { options: event.payload.options.map((option) => ({ ...option })) }
          : {}),
        sequence: event.sequence,
        createdAt: event.occurredAt,
      }];
      next.activities[interactionActivityId(event.payload.interactionId)] = {
        activityId: interactionActivityId(event.payload.interactionId),
        kind: 'interaction',
        status: 'waiting',
        label: event.payload.prompt,
        runId: event.runId,
        callId: event.callId,
        sequence: event.sequence,
      };
      break;
    case 'interaction.resolved': {
      const interaction = next.interactions.find(item => item.interactionId === event.payload.interactionId
        && item.runId === event.runId && item.status === 'pending');
      if (!interaction) throw new Error('interaction_request_missing');
      next.acceptedInputs = { ...next.acceptedInputs };
      const input = next.acceptedInputs[event.payload.commandId];
      const queued = next.queuedInputs.find(item => item.commandId === event.payload.commandId
        && item.interactionId === interaction.interactionId && item.text === event.payload.response);
      if (!input && !queued) throw new Error('interaction_response_input_missing');
      if (input) next.acceptedInputs[event.payload.commandId] = { ...input, replyToInteraction: {
        interactionId: interaction.interactionId, prompt: interaction.prompt,
      } };
      next.interactions = next.interactions.map(item => item === interaction
        ? { ...item, status: 'answered', response: event.payload.response } : item);
      settleActivity(next, interactionActivityId(event.payload.interactionId), 'completed');
      break;
    }
    case 'plan.published': {
      next.plans = [...next.plans];
      writableRecord(next, 'activities');
      if (findPlanIndex(next, event.payload.planId, event.payload.revision) >= 0) {
        throw new Error('plan_revision_duplicate');
      }
      const plan = projectPlan(event);
      recordProviderCallFact(
        next,
        event.callId,
        event.runId,
        event.payload.providerCallId,
        SESSION_CONTROL_PLAN_PUBLISH,
        event.sequence,
      );
      next.plans.push(plan);
      next.pendingPlan = { ...clonePlanProjection(plan), responseMode: 'confirmReviseOrCancel' };
      next.activities[planActivityId(event.payload.planId, event.payload.revision)] = {
        activityId: planActivityId(event.payload.planId, event.payload.revision),
        kind: 'plan',
        status: 'waiting',
        label: event.payload.title,
        runId: event.runId,
        callId: event.callId,
        sequence: event.sequence,
      };
      break;
    }
    case 'plan.review.requested':
      updatePlan(next, event.payload.planId, event.payload.revision, plan => ({ ...plan,
        review: { status: 'reviewing', providerRequestId: event.payload.providerRequestId }, updatedAt: event.occurredAt }));
      break;
    case 'plan.reviewed':
      updatePlan(next, event.payload.planId, event.payload.revision, plan => ({ ...plan,
        review: { status: 'completed', providerRequestId: event.payload.providerRequestId,
          decision: event.payload.decision, reason: event.payload.reason,
          ...(event.payload.error ? { error: structuredClone(event.payload.error) } : {}) }, updatedAt: event.occurredAt }));
      break;
    case 'plan.confirmed':
      if (
        !next.pendingPlan
        || next.pendingPlan.planId !== event.payload.planId
        || next.pendingPlan.revision !== event.payload.revision
        || next.pendingPlan.runId !== event.runId
        || next.pendingPlan.callId !== event.callId
      ) throw new Error('plan_request_missing');
      updatePlan(next, event.payload.planId, event.payload.revision, (plan) => ({
        ...plan,
        status: 'confirmed',
        confirmationSource: event.payload.source ?? 'user',
        decisionId: event.payload.decisionId,
        sequence: event.sequence,
        updatedAt: event.occurredAt,
      }));
      next.pendingPlan = null;
      next.activePlanRef = {
        planId: event.payload.planId,
        revision: event.payload.revision,
      };
      settleActivity(
        next,
        planActivityId(event.payload.planId, event.payload.revision),
        'completed',
      );
      break;
    case 'plan.revision.requested':
      assertPendingPlan(next, event);
      updatePlan(next, event.payload.planId, event.payload.revision, (plan) => ({
        ...plan,
        status: 'revisionRequested',
        sequence: event.sequence,
        updatedAt: event.occurredAt,
      }));
      next.pendingPlan = null;
      if (samePlanRef(next.activePlanRef, event.payload)) next.activePlanRef = null;
      settleActivity(
        next,
        planActivityId(event.payload.planId, event.payload.revision),
        'completed',
      );
      break;
    case 'plan.cancelled':
      assertPendingPlan(next, event);
      updatePlan(next, event.payload.planId, event.payload.revision, (plan) => ({
        ...plan,
        status: 'cancelled',
        sequence: event.sequence,
        updatedAt: event.occurredAt,
      }));
      next.pendingPlan = null;
      if (samePlanRef(next.activePlanRef, event.payload)) next.activePlanRef = null;
      settleActivity(
        next,
        planActivityId(event.payload.planId, event.payload.revision),
        'cancelled',
      );
      break;
    case 'plan.superseded':
      if (!['confirmed', 'revisionRequested'].includes(
        planFor(next, event.payload.planId, event.payload.revision).status,
      )) throw new Error('plan_supersede_state_invalid');
      updatePlan(next, event.payload.planId, event.payload.revision, (plan) => ({
        ...plan,
        status: 'superseded',
        sequence: event.sequence,
        updatedAt: event.occurredAt,
      }));
      if (samePlanRef(next.activePlanRef, event.payload)) next.activePlanRef = null;
      break;
    case 'plan.invalidated':
      if (!['published', 'confirmed', 'revisionRequested'].includes(
        planFor(next, event.payload.planId, event.payload.revision).status,
      )) throw new Error('plan_invalidation_state_invalid');
      invalidatePlan(next, event.payload, event);
      break;
    case 'artifacts.presented': {
      assertRunningRun(next, event.runId, 'artifact_presentation_run_not_active');
      recordProviderCallFact(next, event.callId, event.runId, event.payload.providerCallId, 'artifact.present', event.sequence);
      // The transcript needs the call identity; presentation ownership can refer to an earlier turn.
      if (!replay?.transcriptCompositions) next.deliverables = advanceDeliverables(next, event);
      break;
    }
    case 'todo.updated': {
      assertRunningRun(next, event.runId, 'todo_run_not_active');
      if (Boolean(event.callId) !== Boolean(event.payload.providerCallId)) throw new Error('todo_call_identity_invalid');
      if (event.callId && event.payload.providerCallId) {
        recordProviderCallFact(next, event.callId, event.runId, event.payload.providerCallId, 'todo.update', event.sequence);
      }
      if (!replay?.transcriptCompositions) next.todoList = advanceTodoList(next.todoList, event);
      break;
    }
    case 'tool.requested': {
      writableRecord(next, 'activities');
      recordProviderCallFact(
        next,
        event.callId,
        event.runId,
        event.payload.providerCallId,
        event.payload.toolName,
        event.sequence,
      );
      next.activities[toolActivityId(event.callId)] = {
        activityId: toolActivityId(event.callId),
        kind: 'tool',
        status: 'requested',
        label: event.payload.toolName,
        runId: event.runId,
        callId: event.callId,
        sequence: event.sequence,
      };
      // The request already owns the command. Do not wait for a terminal record
      // to make a long-running Shell visible; result/exit status remain absent.
      const input = event.payload.input;
      if (['bash', 'powershell'].includes(event.payload.toolName) && typeof input.command === 'string') {
        next.activities[toolActivityId(event.callId)].tool = {
          operation: event.payload.toolName, resources: [],
          shellIntents: shellCommandIntents(input.command, event.payload.toolName),
          shell: { command: input.command, cwd: '.',
            executionScope: typeof input.requestHostPermission === 'string' ? 'host' : 'workspace',
            terminal: input.terminal !== undefined },
        };
      }
      const computer = computerRequest(event.payload.toolName, event.payload.input);
      if (computer) next.activities[toolActivityId(event.callId)].tool = {
        operation: event.payload.toolName, resources: [], computer,
      };
      break;
    }
    case 'tool.started': {
      writableRecord(next, 'activities');
      const activity = next.activities[toolActivityId(event.callId)];
      if (!activity || activity.status !== 'requested') throw new Error('tool_started_without_request');
      next.activities[activity.activityId] = { ...activity, status: 'active', startedAt: event.payload.startedAt };
      break;
    }
    case 'approval.requested': {
      const previousApproval = next.pendingApprovals.find(item => item.callId === event.callId);
      if (previousApproval) settleActivity(next, approvalActivityId(previousApproval.approvalId), 'cancelled');
      writableRecord(next, 'activities');
      const approval = {
        approvalId: event.payload.approvalId,
        runId: event.runId,
        callId: event.callId,
        preview: {
          ...event.payload.preview,
          summary: event.payload.preview.summary,
          effects: [...event.payload.preview.effects],
          logicalTargets: [...event.payload.preview.logicalTargets],
        },
        sequence: event.sequence,
        createdAt: event.occurredAt,
      };
      next.pendingApprovals = [...next.pendingApprovals.filter(item => item.callId !== event.callId), approval];
      next.activities[approvalActivityId(event.payload.approvalId)] = {
        activityId: approvalActivityId(event.payload.approvalId),
        kind: 'approval',
        status: 'waiting',
        label: event.payload.preview.summary,
        runId: event.runId,
        callId: event.callId,
        sequence: event.sequence,
      };
      break;
    }
    case 'approval.resolved': {
      const approval = next.pendingApprovals.find(item => item.callId === event.callId);
      const grant = resolvedFileAuthorization(approval, event);
      if (grant) next.shellAuthorizations = [...next.shellAuthorizations, grant];
      next.pendingApprovals = next.pendingApprovals.filter(item => item.callId !== event.callId);
      settleActivity(next, approvalActivityId(event.payload.approvalId), event.payload.decision === 'allow' ? 'completed' : 'denied');
      break;
    }
    case 'tool.input-rejected': {
      settleUnrecordedTool(next, event.callId, 'rejected', {
        inputRejection: structuredClone(event.payload.rejection.error),
      });
      break;
    }
    case 'process.updated': {
      writableRecord(next, 'processes')[event.payload.job.jobId] = structuredClone(event.payload.job);
      projectProcess(next, event.payload.job);
      break;
    }
    case 'tool.completed': {
      const approval = next.pendingApprovals.find(item => item.callId === event.callId);
      if (approval) settleActivity(next, approvalActivityId(approval.approvalId), 'completed');
      next.pendingApprovals = next.pendingApprovals.filter(item => item.callId !== event.callId);
      settleActivity(
        next,
        toolActivityId(event.callId),
        event.payload.record.outcome,
      );
      const { tool, artifacts } = projectToolRecord(event.payload.record, next.activities);
      next.activities[toolActivityId(event.callId)] = {
        ...next.activities[toolActivityId(event.callId)],
        tool,
      };
      if (replay?.reading && event.payload.record.outcome === 'completed' && tool.recordId
        && tool.shell?.result && (tool.shell.result.stdout || tool.shell.result.stderr)) {
        replay.reading.shellCompletions.set(toolActivityId(event.callId), event.sequence);
      }
      const record = event.payload.record;
      if (next.contextHandoff?.status === 'reading'
        && isHandoffRead(record, next.sessionId, next.contextHandoff.historyThroughSequence)) {
        next.contextHandoff = { ...next.contextHandoff, status: 'ready' };
      }
      if (['process', 'bash', 'powershell', 'container'].includes(record.toolName)
        && record.outcome === 'completed' && isRecord(record.output)) {
        const initial = record.output.job;
        if (isManagedProcessSnapshot(initial) && initial.callId === event.callId && initial.runId === event.runId
          && initial.sessionId === event.sessionId && !next.processes[initial.jobId]) {
          writableRecord(next, 'processes')[initial.jobId] = structuredClone(initial);
        }
      }
      const job = Object.values(next.processes).find(job => job.callId === event.callId);
      if (job) projectProcess(next, job);
      writableRecord(next, 'artifacts');
      for (const artifact of artifacts) {
        next.artifacts[artifact.artifactId] = artifact;
      }
      break;
    }
    case 'tool.not-executed': {
      settleUnrecordedTool(next, event.callId, event.payload.reason === 'cancelled' ? 'cancelled' : 'rejected', {
        notExecuted: { reason: event.payload.reason,
          ...(event.payload.predecessorCallId ? { predecessorCallId: event.payload.predecessorCallId } : {}) },
      });
      break;
    }
    case 'tool.interrupted':
      if (!next.runRuntimeReleases[event.runId]
        || !['requested', 'active'].includes(next.activities[toolActivityId(event.callId)]?.status ?? '')) {
        throw new Error('tool_interruption_state_invalid');
      }
      settleUnrecordedTool(next, event.callId, 'indeterminate', {
        interruption: structuredClone(event.payload.error),
      });
      break;
    case 'agent.task.created':
      assertRunningRun(next, event.runId, 'agent_task_run_not_active');
      Object.assign(next, reduceAgentLifetime(next, event));
      recordAgentActivity(writableRecord(next, 'activities'), next.agentTasks, event, 'started');
      break;
    case 'agent.task.started':
    case 'agent.task.completed':
    case 'agent.closed':
      Object.assign(next, reduceAgentLifetime(next, event));
      if (event.type === 'agent.task.completed') recordAgentActivity(writableRecord(next, 'activities'), next.agentTasks, event, 'completed');
      break;
    case 'agent.control.completed':
    case 'session.control.completed':
      assertRunningRun(next, event.runId, 'agent_control_run_not_active');
      recordProviderCallFact(next, event.callId, event.runId, event.payload.providerCallId,
        event.type === 'agent.control.completed' ? SESSION_CONTROL_AGENT : SESSION_CONTROL_SESSION, event.sequence);
      if (event.type === 'agent.control.completed') {
        const { operation, result } = event.payload;
        if (operation.action === 'send' && result.delivered === true && result.agentId === operation.agentId) {
          const child = next.agentChildren.find(item => item.agentSessionId === result.agentId);
          if (child) {
            const activityId = `agent:sent:${event.sequence}`;
            writableRecord(next, 'activities')[activityId] = {
              activityId, kind: 'agent', label: child.displayName, status: 'completed',
              runId: event.runId, sequence: event.sequence, callId: event.callId,
              agent: { agentSessionId: child.agentSessionId, phase: 'updated' },
            };
          }
        }
      }
      break;
    case 'process.wait.changed':
      if (next.run?.runId !== event.runId || !['running', 'waiting'].includes(next.run.status)) throw new Error('wake_run_not_active');
      if (event.payload.phase === 'waiting') next.processWait = { runId: event.runId, jobIds: [...event.payload.jobIds] };
      else delete next.processWait; // Review/resumed means the Loop can do other work again.
      break;
    case 'wake.scheduled':
    case 'wake.cancelled':
    case 'wake.triggered':
      if (next.run?.runId !== event.runId || !['running', 'waiting'].includes(next.run.status)) throw new Error('wake_run_not_active');
      break;
    case 'agent.message.received':
      if (next.run?.runId !== event.runId || !['running', 'waiting'].includes(next.run.status)) throw new Error('agent_message_run_not_active');
      recordAgentMessageActivity(next, event);
      break;
    case 'session.plugins.requested': {
      assertRunningRun(next, event.runId, 'plugin_activation_run_not_active');
      if (next.pendingPluginActivation) throw new Error('plugin_activation_already_pending');
      const activityId = pluginActivationActivityId(event.callId);
      if (next.activities[toolActivityId(event.callId)]) throw new Error('provider_call_fact_duplicate');
      recordProviderCallFact(next, event.callId, event.runId, event.payload.providerCallId,
        SESSION_CONTROL_PLUGIN_ACTIVATE, event.sequence);
      next.pendingPluginActivation = { ...structuredClone(event.payload), runId: event.runId, callId: event.callId, phase: 'requested' };
      // Display the Session operation and its targets, never a fabricated Kernel execution record.
      writableRecord(next, 'activities')[activityId] = { activityId, kind: 'tool', status: 'requested',
        label: SESSION_CONTROL_PLUGIN_ACTIVATE, runId: event.runId, callId: event.callId, sequence: event.sequence,
        tool: { operation: SESSION_CONTROL_PLUGIN_ACTIVATE, resources: event.payload.pluginUris.map(label => ({ kind: 'logicalTarget', label })) } };
      break;
    }
    case 'session.plugins.preparing':
    case 'session.plugins.failed': {
      const slot = next.pendingPluginActivation;
      // A transcript page may omit the parent request. It is a read, never a scheduling input.
      if (!slot && replay?.transcriptCompositions) break;
      if (!slot || slot.callId !== event.callId || slot.runId !== event.runId) throw new Error('plugin_activation_request_missing');
      if (event.type === 'session.plugins.preparing') {
        assertRunningRun(next, event.runId, 'plugin_activation_run_not_active');
        if (slot.phase !== 'requested') throw new Error('plugin_activation_already_preparing');
        next.pendingPluginActivation = { ...slot, phase: 'preparing' };
        settleActivity(next, pluginActivationActivityId(event.callId), 'active');
      } else {
        const { outcome, error } = event.payload;
        if (slot.phase === 'requested' ? outcome !== 'notExecuted' : outcome !== 'failed' && outcome !== 'indeterminate') {
          throw new Error('plugin_activation_outcome_mismatch');
        }
        const id = pluginActivationActivityId(event.callId);
        const activity = next.activities[id];
        writableRecord(next, 'activities')[id] = { ...activity, status: outcome === 'notExecuted' ? 'cancelled' : outcome,
          tool: { ...activity.tool!, error: structuredClone(error) } };
        delete next.pendingPluginActivation;
      }
      break;
    }
    case 'session.plugins.activated': {
      const slot = next.pendingPluginActivation;
      if (slot) {
        if (slot.phase !== 'preparing' || slot.runId !== event.runId || slot.callId !== event.callId
          || slot.providerCallId !== event.payload.providerCallId
          || JSON.stringify(slot.pluginUris) !== JSON.stringify(event.payload.pluginUris)) throw new Error('plugin_activation_result_mismatch');
        settleActivity(next, pluginActivationActivityId(event.callId), 'completed');
        delete next.pendingPluginActivation;
      } else {
        // Standalone historical activations registered their provider call on success.
        assertRunningRun(next, event.runId, 'plugin_activation_run_not_active');
        recordProviderCallFact(next, event.callId, event.runId, event.payload.providerCallId,
          SESSION_CONTROL_PLUGIN_ACTIVATE, event.sequence);
      }
      break;
    }
    case 'session.control.rejected':
      writableRecord(next, 'activities');
      assertRunningRun(next, event.runId, 'session_control_rejection_run_not_active');
      recordProviderCallFact(
        next,
        event.callId,
        event.runId,
        event.payload.providerCallId,
        event.payload.toolName,
        event.sequence,
      );
      if (event.payload.error.code !== 'plan_revision_unchanged') {
        next.activities[toolActivityId(event.callId)] = {
          activityId: toolActivityId(event.callId),
          kind: 'tool',
          status: 'rejected',
          label: event.payload.toolName,
          runId: event.runId,
          callId: event.callId,
          sequence: event.sequence,
          inputRejection: {
            ...event.payload.error,
            issues: [{ path: '$', rule: 'session_control_schema', message: event.payload.error.message }],
          },
        };
      }
      break;
    case 'context.compaction.scheduled':
      break;
    case 'context.compaction.requested':
      assertRunningRun(next, event.runId, 'context_compaction_run_not_active');
      break;
    case 'context.compacted':
      assertRunningRun(next, event.runId, 'context_compaction_run_not_active');
      requiredProviderTurn(
        next,
        event.runId,
        event.payload.providerRequestId,
        'contextCompaction',
      );
      break;
    case 'context.composed':
      if (!replay) next.contextCompositions = [...next.contextCompositions];
      assertProviderRun(next, event.runId, event.payload.purpose, 'provider_request_run_not_active');
      if (compositionIndex(next, event.payload.providerRequestId, replay) >= 0) throw new Error('provider_request_receipt_duplicate');
      validateContextPartitions(event.payload.partitions);
      next.contextCompositions.push({
        runId: event.runId,
        providerRequestId: event.payload.providerRequestId,
        ...(event.payload.kernelCatalogSnapshotRef ? { kernelCatalogSnapshotRef: event.payload.kernelCatalogSnapshotRef } : {}),
        purpose: event.payload.purpose,
        responseConstraint: event.payload.responseConstraint,
        ...(event.payload.outputAudience ? {outputAudience:event.payload.outputAudience} : {}),
        dynamicInstructionBytes: event.payload.dynamicInstructionBytes,
        messages: replay?.borrowReceiptMessages && canBorrowReceiptMessages(event.payload.messages)
          ? event.payload.messages : event.payload.messages.map((message) => ({
            ...message,
            blocks: message.blocks.map((block) => ({ ...block })),
            filesystemReferences: message.filesystemReferences.map((reference) => ({ ...reference })),
          })),
        workspaceBindings: event.payload.workspaceBindings.map((binding) => ({ ...binding })),
        tools: event.payload.tools.map((tool) => ({ ...tool })),
        partitions: event.payload.partitions.map((partition) => ({ ...partition })),
        sequence: event.sequence,
        createdAt: event.occurredAt,
      });
      replay?.compositions.set(event.payload.providerRequestId, next.contextCompositions.length - 1);
      break;
    case 'provider.turn.settled': {
      writableRecord(next, 'activities');
      writableRecord(next, 'providerTurns');
      writableRecord(next, 'tokenUsageHistory');
      assertProviderRun(next, event.runId, event.payload.purpose, 'provider_turn_run_not_active');
      const runtime = requiredRunRuntimeSnapshot(next, event.runId);
      if (event.payload.providerRuntimeRef !== providerRuntimeForPurpose(runtime, event.payload.purpose).providerRuntimeRef) {
        throw new Error('provider_turn_runtime_identity_mismatch');
      }
      const receipt = replay?.transcriptCompositions?.get(event.payload.providerRequestId) ?? next.contextCompositions[compositionIndex(next, event.payload.providerRequestId, replay)];
      if (!receipt || receipt.sequence >= event.sequence || receipt.runId !== event.runId || receipt.purpose !== event.payload.purpose) {
        throw new Error('provider_turn_composition_missing');
      }
      if (next.providerTurns[event.payload.providerRequestId]) {
        throw new Error('provider_turn_completion_duplicate');
      }
      const currentTurnCallFacts: [string, ProviderCallFactState][] = replay ? [] : Object.entries(next.providerCallFacts)
        .filter(([, fact]) => (
          fact.runId === event.runId
          && fact.sequence > receipt.sequence
          && fact.sequence < event.sequence
        ))
        .sort((left, right) => left[1].sequence - right[1].sequence);
      if (replay) {
        for (let index = replay.calls.length - 1; index >= 0; index--) {
          const entry = replay.calls[index];
          if (entry[1].sequence <= receipt.sequence) break;
          if (entry[1].runId === event.runId && entry[1].sequence < event.sequence) currentTurnCallFacts.push(entry);
        }
        currentTurnCallFacts.reverse();
      }
      const currentTurnCallIds = currentTurnCallFacts.map(([callId]) => callId);
      const settlement = event.payload;
      if (settlement.outcome === 'completed' && settlement.purpose === 'agent') {
        const results = settlement.processResults ?? (Object.keys(next.processResultCarriers).length ? selectedProcessResults('messages' in receipt
          ? receipt.messages.map(m => m.contributionId) : receipt.processResultContributionIds ?? [],
          id => next.processResultCarriers[id], event.runId, receipt.sequence) : []);
        for (const ref of results) {
          if (ref.sessionId !== event.sessionId || ref.runId !== event.runId) continue;
          const key = deliveryKey(ref);
          writableRecord(next, 'processDeliveries')[ref.jobId] = key;
          const job = next.processes[ref.jobId];
          if (!job || job.status === 'active' || deliveryKey(job) !== key) continue;
          const id = toolActivityId(job.callId), activity = next.activities[id], process = activity?.tool?.process;
          if (process?.jobId === ref.jobId && activity?.tool) writableRecord(next, 'activities')[id] = { ...activity,
            tool: { ...activity.tool, process: { ...process, delivery: 'sent' } } };
        }
      }
      const native = settlement.outcome === 'completed' && settlement.providerReplay !== undefined
        ? decodeProviderNativeReplay(settlement.providerReplay) : undefined;
      if (settlement.outcome === 'completed') {
        if (native) {
          if (providerRuntimeForPurpose(runtime, settlement.purpose).apiSurface !== native.apiSurface
            || settlement.orderedOutputBlocks !== undefined || settlement.hostedWebSearchCalls !== undefined
            || settlement.reasoningSignature !== undefined) throw new Error('provider_native_replay_source_mismatch');
          const calls = native.content.filter(block => block.type === 'tool_use');
          if (calls.length !== (settlement.toolCallInputs?.length ?? 0)
            || calls.some((block, index) => block.id !== settlement.toolCallInputs?.[index]?.providerCallId)) throw new Error('provider_native_replay_calls_mismatch');
        }
        if (settlement.purpose === 'approvalReview'
          && (currentTurnCallFacts.some(([, fact]) => !['fs.read', 'session.read'].includes(fact.toolName))
            || settlement.hostedWebSearchCalls?.length
            || settlement.orderedOutputBlocks?.some(block => block.kind === 'providerHosted'))) {
          throw new Error('approval_review_tool_invalid');
        }
        if (new Set(settlement.orderedCallIds).size !== settlement.orderedCallIds.length) {
          throw new Error('provider_turn_call_order_invalid');
        }
        if (
          currentTurnCallIds.length !== settlement.orderedCallIds.length
          || currentTurnCallIds.some((callId, index) => (
            callId !== settlement.orderedCallIds[index]
          ))
        ) {
          throw new Error('provider_turn_call_order_mismatch');
        }
        if (settlement.toolCallInputs) {
          const accepted = settlement.toolCallInputs.filter((call) => !call.error);
          if (settlement.orderedOutputBlocks || accepted.length !== currentTurnCallFacts.length
            || accepted.some((call, index) => {
              const fact = currentTurnCallFacts[index];
              return !fact || fact[0] !== call.callId || fact[1].providerCallId !== call.providerCallId
                || fact[1].toolName !== call.toolName;
            })) throw new Error('provider_turn_call_identity_mismatch');
        }
        if (settlement.orderedOutputBlocks !== undefined) {
          validateOrderedProviderOutputBlocks(
            settlement.orderedOutputBlocks,
            settlement.orderedCallIds,
          );
          const orderedToolCalls = settlement.orderedOutputBlocks.filter((block) => (
            block.kind === 'toolCall'
          ));
          if (orderedToolCalls.some((block, index) => {
            const fact = currentTurnCallFacts[index];
            return !fact
              || fact[0] !== block.callId
              || fact[1].providerCallId !== block.providerCallId
              || fact[1].toolName !== block.toolName;
          })) {
            throw new Error('provider_turn_call_identity_mismatch');
          }
          if (settlement.purpose !== 'agent' && settlement.purpose !== 'approvalReview') {
            throw new Error('provider_output_blocks_purpose_invalid');
          }
          if (
            settlement.orderedOutputBlocks.some((block) => block.kind === 'providerHosted')
            && runtime.webSearch.owner !== 'providerHosted'
          ) {
            throw new Error('provider_hosted_search_owner_mismatch');
          }
        }
      } else if (currentTurnCallIds.length > 0) {
        throw new Error('provider_turn_terminal_call_facts_invalid');
      }
      if (settlement.outcome !== 'completed' && settlement.outcome !== 'cancelled' && settlement.toolCallInputs) {
        const calls = settlement.toolCallInputs;
        if (settlement.outcome !== 'failed' || settlement.purpose !== 'agent' || settlement.error.code !== 'provider_output_truncated'
          || !calls.length || new Set(calls.map(call => call.callId)).size !== calls.length
          || new Set(calls.map(call => call.providerCallId)).size !== calls.length
          || calls.some(call => !call.error || !['provider_output_truncated', 'provider_tool_alias_unknown'].includes(call.error.code))) {
          throw new Error('provider_truncated_calls_invalid');
        }
      }
      next.providerTurns[event.payload.providerRequestId] = {
        ...(event.payload.outputAudience ? {outputAudience:event.payload.outputAudience} : {}),
        runId: event.runId,
        providerRequestId: event.payload.providerRequestId,
        purpose: event.payload.purpose,
        providerRuntimeRef: event.payload.providerRuntimeRef,
        outcome: event.payload.outcome,
        ...(event.payload.outcome === 'completed'
          ? {
              orderedCallIds: [...event.payload.orderedCallIds],
              ...(native ? { providerReplay: native } : {}),
              ...(event.payload.toolCallInputs ? { toolCallInputs: structuredClone(event.payload.toolCallInputs) } : {}),
              ...(event.payload.reasoningContent !== undefined
                ? { reasoningContent: event.payload.reasoningContent }
                : {}),
              ...(event.payload.reasoningSignature !== undefined
                ? { reasoningSignature: event.payload.reasoningSignature }
                : {}),
              ...(event.payload.hostedWebSearchCalls !== undefined
                ? {
                    hostedWebSearchCalls: event.payload.hostedWebSearchCalls
                      .map((item) => structuredClone(item)),
                  }
                : {}),
              ...(event.payload.orderedOutputBlocks !== undefined
                ? {
                    orderedOutputBlocks: event.payload.orderedOutputBlocks.map((block) => ({
                      ...block,
                      item: structuredClone(block.item),
                    })),
                  }
                : {}),
            }
          : event.payload.outcome === 'cancelled' ? {} : { error: { ...event.payload.error },
            ...(event.payload.toolCallInputs ? { toolCallInputs: structuredClone(event.payload.toolCallInputs) } : {}) }),
        sequence: event.sequence,
      };
      if (settlement.outcome !== 'cancelled') {
        for (const call of settlement.toolCallInputs ?? []) {
          if (!call.error) continue;
          if (next.providerCallFacts[call.callId] || next.activities[toolActivityId(call.callId)]) {
            throw new Error('provider_turn_rejected_call_identity_duplicate');
          }
          next.activities[toolActivityId(call.callId)] = {
            activityId: toolActivityId(call.callId), kind: 'tool', status: 'rejected',
            label: call.toolName, runId: event.runId, callId: call.callId, sequence: event.sequence,
            inputRejection: structuredClone(call.error),
          };
        }
        for (const block of settlement.outcome === 'completed' ? settlement.orderedOutputBlocks ?? [] : []) {
          if (block.kind === 'toolCallRejected') {
            if (next.providerCallFacts[block.callId] || next.activities[toolActivityId(block.callId)]) {
              throw new Error('provider_turn_rejected_call_identity_duplicate');
            }
            next.activities[toolActivityId(block.callId)] = {
              activityId: toolActivityId(block.callId),
              kind: 'tool',
              status: 'rejected',
              label: block.toolName,
              runId: event.runId,
              callId: block.callId,
              sequence: event.sequence,
              inputRejection: structuredClone(block.error),
            };
          }
          if (block.kind !== 'providerHosted') continue;
          const status = block.item.status;
          const action = block.item.action;
          if (
            status !== 'completed' && status !== 'failed'
            || action !== undefined && !isRecord(action)
          ) throw new Error('provider_hosted_search_item_invalid');
          next.activities[block.activityId] = {
            activityId: block.activityId,
            kind: 'providerHosted',
            status,
            label: 'web.search',
            runId: event.runId,
            sequence: event.sequence,
            providerHosted: {
              providerToolType: block.providerToolType,
              providerCallId: block.providerCallId,
              ...(action === undefined ? {} : { action: structuredClone(action) }),
            },
          };
        }
      }
      next.tokenUsage = withProviderCompletion(next.tokenUsage);
      const runUsage = next.tokenUsageHistory[event.runId];
      if (!runUsage) throw new Error('token_usage_run_missing');
      next.tokenUsageHistory[event.runId] = withProviderCompletion(runUsage);
      // Auxiliary calls retain their own receipts and billing totals.
      if (settlement.purpose === 'agent') next.contextUsage = null;
      break;
    }
    case 'context.updated': {
      if (!replay) next.contextCompositions = [...next.contextCompositions];
      writableRecord(next, 'providerUsageRequestIds');
      writableRecord(next, 'tokenUsageHistory');
      assertProviderRun(next, event.runId, next.providerTurns[event.payload.providerRequestId]?.purpose, 'provider_usage_run_not_active');
      const providerRequestId = event.payload.providerRequestId;
      const settled = next.providerTurns[providerRequestId];
      const exceedsWindow = addTokenCount(event.payload.inputTokens, event.payload.outputTokens) > event.payload.contextWindowTokens;
      const rejectedWindow = exceedsWindow && settled?.runId === event.runId
        && settled.outcome === 'failed' && settled.error?.code === 'provider_usage_invalid';
      const turn = rejectedWindow ? settled : requiredProviderTurn(next, event.runId, providerRequestId);
      const provider = providerRuntimeForPurpose(requiredRunRuntimeSnapshot(next, event.runId), turn.purpose);
      if (
        event.payload.providerRuntimeRef !== provider.providerRuntimeRef
        || event.payload.contextWindowTokens !== provider.contextWindowTokens
      ) {
        throw new Error('provider_usage_runtime_identity_mismatch');
      }
      const cacheReadPresent = event.payload.cacheReadInputTokens !== undefined;
      const cacheMissPresent = event.payload.cacheMissInputTokens !== undefined;
      if (
        cacheReadPresent !== cacheMissPresent
        || cacheReadPresent
          && addTokenCount(
            event.payload.cacheReadInputTokens!,
            event.payload.cacheMissInputTokens!,
          ) !== event.payload.inputTokens
      ) {
        throw new Error('provider_usage_cache_invalid');
      }
      if (next.providerUsageRequestIds[providerRequestId]) {
        throw new Error('provider_usage_duplicate');
      }
      const receiptIndex = compositionIndex(next, providerRequestId, replay);
      if (receiptIndex < 0 || next.contextCompositions[receiptIndex].runId !== event.runId) throw new Error('provider_request_receipt_missing');
      next.providerUsageRequestIds[providerRequestId] = true;
      const hosted = hasHostedSearchSteps(turn.hostedWebSearchCalls, turn.orderedOutputBlocks);
      if (!hosted && exceedsWindow && !rejectedWindow) {
        throw new Error('provider_usage_exceeds_context_window');
      }
      if (!hosted && !exceedsWindow) {
        const receipt = next.contextCompositions[receiptIndex];
        next.contextCompositions[receiptIndex] = {
          ...receipt,
          partitions: estimatePartitionTokens(receipt.partitions, event.payload.inputTokens),
        };
        if (turn.purpose === 'agent') {
          next.contextUsage = { ...event.payload, providerRequestId, runId: event.runId,
            sequence: event.sequence, updatedAt: event.occurredAt };
          if (replay?.reading) replay.reading.measurement = { usage: next.contextUsage,
            receipt: { sequence: receipt.sequence, partitions: next.contextCompositions[receiptIndex].partitions } };
        }
      }
      next.tokenUsage = withProviderUsage(next.tokenUsage, event.payload);
      const runUsage = next.tokenUsageHistory[event.runId];
      if (!runUsage) throw new Error('token_usage_run_missing');
      next.tokenUsageHistory[event.runId] = withProviderUsage(runUsage, event.payload);
      break;
    }
    case 'run.waiting':
      assertCurrentRun(next, event.runId, 'run_workspace_snapshot_missing');
      break;
    case 'run.finishing':
      delete next.processWait;
      next.pendingRunSettlements = { ...next.pendingRunSettlements };
      assertCurrentRun(next, event.runId, 'run_finishing_identity_mismatch');
      if (
        next.pendingRunSettlements[event.runId]
        || next.runRuntimeReleases[event.runId]
        || !['running', 'waiting'].includes(next.run!.status)
      ) throw new Error('run_finishing_state_invalid');
      if (event.payload.outcome === 'completed' && next.interactions.some(item => item.runId === event.runId && item.status === 'pending')) {
        throw new Error('run_finishing_unanswered_interaction');
      }
      next.pendingRunSettlements[event.runId] = structuredClone(event.payload);
      next.activePlanRef = null;
      // An interrupted review has no user verdict. Preserve the published plan
      // in history while retiring the decision with its owning run.
      if (next.pendingPlan && lifecycle?.pendingPlan === null) invalidatePlan(next, next.pendingPlan, event);
      closeInteractions(next, event.runId);
      for (const approval of next.pendingApprovals) {
        settleActivity(next, approvalActivityId(approval.approvalId), 'cancelled');
      }
      next.pendingApprovals = [];
      next.pendingApproval = null;
      break;
    case 'run.runtime.release_failed': {
      assertCurrentRun(next, event.runId, 'run_runtime_release_failure_identity_mismatch');
      const runtime = requiredRunRuntimeSnapshot(next, event.runId);
      if (
        !next.pendingRunSettlements[event.runId]
        || next.runRuntimeReleases[event.runId]
        || !['releasing', 'releaseFailed'].includes(next.run!.status)
        || event.payload.runRuntimeSnapshotRef !== runtime.runRuntimeSnapshotRef
        || event.payload.extensionGenerationRef !== runtime.extensionGenerationRef
        || event.payload.kernelCatalogSnapshotRef !== runtime.kernelCatalogSnapshotRef
        || event.payload.providerRuntimeRef !== runtime.provider.providerRuntimeRef
      ) throw new Error('run_runtime_release_failure_state_invalid');
      next.terminalError = { ...event.payload.error };
      break;
    }
    case 'run.runtime.released': {
      writableRecord(next, 'runRuntimeReleases');
      assertCurrentRun(next, event.runId, 'run_runtime_release_identity_mismatch');
      const runtime = requiredRunRuntimeSnapshot(next, event.runId);
      if (
        !next.pendingRunSettlements[event.runId]
        || next.runRuntimeReleases[event.runId]
        || !['releasing', 'releaseFailed'].includes(next.run!.status)
        || event.payload.runRuntimeSnapshotRef !== runtime.runRuntimeSnapshotRef
        || event.payload.extensionGenerationRef !== runtime.extensionGenerationRef
        || event.payload.kernelCatalogSnapshotRef !== runtime.kernelCatalogSnapshotRef
        || event.payload.providerRuntimeRef !== runtime.provider.providerRuntimeRef
        || new Set(event.payload.pluginInstanceRefs).size !== event.payload.pluginInstanceRefs.length
        || event.payload.pluginInstanceRefs.some((pluginInstanceRef) => (
          !(next.runToolViews[event.runId] ?? runtime).selectedPlugins.plugins.some((plugin) => (
            plugin.pluginInstanceRef === pluginInstanceRef
          ))
        ))
      ) throw new Error('run_runtime_release_receipt_invalid');
      next.runRuntimeReleases[event.runId] = {
        ...event.payload,
        pluginInstanceRefs: [...event.payload.pluginInstanceRefs],
      };
      next.terminalError = null;
      break;
    }
    case 'run.settled':
      assertCurrentRun(next, event.runId, 'run_workspace_snapshot_missing');
      next.shellAuthorizations = authorizationsAfterSettlement(next.shellAuthorizations, event.runId);
      writableRecord(next, 'tokenUsageHistory');
      next.pendingRunSettlements = { ...next.pendingRunSettlements };
      // Session admission enforces tool closure for new settlements. Replaying
      // stored failures must preserve unfinished calls, not hide the entire run.
      if (
        !next.pendingRunSettlements[event.runId]
        || !next.runRuntimeReleases[event.runId]
        || !sameRunSettlement(next.pendingRunSettlements[event.runId], event.payload)
      ) throw new Error('run_settlement_release_receipt_missing');
      if (!next.tokenUsageHistory[event.runId]) throw new Error('token_usage_run_missing');
      next.tokenUsageHistory[event.runId] = {
        ...next.tokenUsageHistory[event.runId],
        completedAt: event.occurredAt,
        outcome: event.payload.outcome,
      };
      closeInteractions(next, event.runId);
      next.pendingApprovals = [];
      next.pendingApproval = null;
      // A settled run has no future delivery turn. Keep confirmed acknowledgements
      // and omit the live waiting indicator for jobs lacking that evidence.
      for (const job of Object.values(next.processes)) {
        if (job.runId !== event.runId) continue;
        const id = toolActivityId(job.callId), activity = next.activities[id];
        if (activity?.tool?.process?.delivery !== 'pending') continue;
        const { delivery: _, ...process } = activity.tool.process;
        writableRecord(next, 'activities')[id] = { ...activity, tool: { ...activity.tool, process } };
      }
      settleActivity(next, runActivityId(event.runId), event.payload.outcome);
      next.terminalError = event.payload.outcome === 'failed'
        || event.payload.outcome === 'indeterminate'
        ? { ...event.payload.error }
        : null;
      delete next.pendingRunSettlements[event.runId];
      break;
  }
  if (lifecycle?.run && next.run) {
    const { waitingReason: _waitingReason, ...run } = next.run;
    next.run = { ...run, ...lifecycle.run };
  }
  if (next.run) {
    const provider = requiredRunRuntimeSnapshot(next, next.run.runId).provider;
    // Lifecycle transitions preserve the explicitly selected GUI target.
    const binding = event.type === 'run.started' || event.type === 'run.host.rebound'
      ? next.run.hostBinding : previous.run?.hostBinding;
    next.run = {
      ...next.run,
      ...(binding ? { hostBinding: { ...binding } } : {}),
      ...(provider.reasoningEffort ? { reasoningEffort: provider.reasoningEffort } : {}),
      ...(provider.thinking ? { thinking: provider.thinking } : {}),
    };
  }
  next.pendingApproval = next.pendingApprovals[0] ?? null;
  if (replay && 'callId' in event && event.callId) {
    const fact = next.providerCallFacts[event.callId];
    if (fact?.sequence === event.sequence) replay.calls.push([event.callId, fact]);
  }
  recordOwnership.delete(next);
  return next;
}

function recordAgentActivity(activities: SessionState['activities'], tasks: SessionState['agentTasks'],
  event: Extract<SessionEvent, { type: 'agent.task.created' | 'agent.task.completed' }>,
  phase: 'started' | 'completed'): void {
  const task = tasks.find(task => task.taskId === event.payload.taskId)!;
  const activityId = `agent:${task.taskId}:${phase}`;
  activities[activityId] = {
    activityId, kind: 'agent', label: task.displayName, runId: event.runId,
    sequence: event.sequence, status: phase === 'started' ? 'completed' : task.result!.outcome,
    agent: { taskId: task.taskId, agentSessionId: task.agentSessionId, phase },
  };
}

function recordAgentMessageActivity(state: SessionState,
  event: Extract<SessionEvent, { type: 'agent.message.received' }>): void {
  const child = state.agentChildren.find(child => child.agentSessionId === event.payload.sourceSessionId);
  if (!child) return; // Parent and peer messages are not child status notifications in this Session.
  const activityId = `agent:message:${event.sequence}`;
  writableRecord(state, 'activities')[activityId] = {
    activityId, kind: 'agent', label: child.displayName, runId: event.runId,
    sequence: event.sequence, status: 'completed',
    agent: { agentSessionId: child.agentSessionId, phase: 'updated' },
  };
}


export function recoverSession(sessionId: string, events: readonly SessionEvent[]): SessionState {
  return replaySession(sessionId, events, false);
}

/** No intermediate state escapes this synchronous read; projectSession copies the public receipts. */
export function projectSessionHistory(sessionId: string, events: readonly SessionEvent[], reading?: ArchivedReadingFacts): SessionProjection {
  return projectSession(replaySession(sessionId, events, true, undefined, undefined, reading));
}

function queuedInput(event: Extract<SessionEvent, { type: 'input.queued' }>, status: 'queued' | 'notApplied'): SessionProjection['queuedInputs'][number] {
  return {
    ...event.payload,
    runId: event.runId,
    filesystemReferences: (event.payload.filesystemReferences ?? []).map((reference) => ({ ...reference })),
    pluginSelections: (event.payload.pluginSelections ?? []).map((selection) => ({ ...selection })),
    sequence: event.sequence,
    createdAt: event.occurredAt,
    status,
  };
}

export function projectTranscriptFacts(sessionId: string, facts: TranscriptFacts, around = facts.end): TranscriptPage {
  return transcriptPageAt(projectTranscriptTurn(sessionId, facts), around);
}

export function projectTranscriptTurn(sessionId: string, facts: TranscriptFacts) {
  const { events, compositions, tip, ...range } = facts;
  if (range.sessionId !== sessionId || events[0]?.type !== 'session.created' || events[0].sequence !== 1
    || !(range.start >= 1 && range.start <= range.end && range.end <= range.revision)) throw new Error('conversation_transcript_range_invalid');
  const slots = [...events.filter(e => e.sequence >= range.start && e.sequence <= range.end), ...compositions].map(e => e.sequence).sort((a,b) => a-b);
  if (slots.length !== range.end - range.start + 1 || slots.some((n,i) => n !== range.start + i)) throw new Error('session_event_sequence_gap');
  const edits = events.flatMap(e => e.type === 'conversation.revised' ? [e.payload] : []);
  const visible = compositions.filter(c => !edits.some(e => c.sequence >= e.fromSequence && c.sequence <= e.throughSequence));
  const receipts = new Map(visible.map(c => [c.providerRequestId,c]));
  if (receipts.size !== visible.length) throw new Error('provider_request_receipt_duplicate');
  const state = replaySession(sessionId, events, true, range, receipts);
  const groups = timelineGroups(state, visible);
  const current = range.end === range.revision ? projectTranscriptRun(state) : undefined;
  if (current && range.start > 1) {
    const history = activeConversationEvents(events).filter(e => e.sequence < range.start);
    const settled = new Set(history.flatMap(e => e.type === 'run.settled' ? [e.runId] : []));
    current.queuedInputs = [...history.flatMap(e => e.type === 'input.queued'
      ? [queuedInput(e, settled.has(e.runId) ? 'notApplied' : 'queued')] : []), ...current.queuedInputs];
  }
  return { range, groups, content: transcriptContent(state, groups.flatMap(g => g.items)), current };
}

export type TranscriptTurn = ReturnType<typeof projectTranscriptTurn>;

export function transcriptPageAt(turn: TranscriptTurn, around = turn.range.end): TranscriptPage {
  const { range, groups, content: source } = turn;
  const page = selectTranscriptPage(groups, range, around);
  const within = (seq: number) => seq >= page.start && seq <= page.end;
  const { timeline } = page;
  const planKeys = new Set(timeline.flatMap(row => row.kind === 'plan' ? [JSON.stringify([row.planId, row.revision])] : []));
  const toolIds = new Set(timeline.flatMap(row => row.kind === 'toolGroup' ? row.activityIds : []));
  // File summaries need the immutable records for the whole run, even when earlier rows
  // have left the GUI window. Publish the summary with that run's final displayed group.
  const footerRuns = new Set<string>();
  const activities = source.activities;
  for (const activity of activities) {
    if (activity.kind !== 'run') continue;
    if (within(page.lastRowByRun.get(activity.runId) ?? activity.sequence)) footerRuns.add(activity.runId);
  }
  const selected = activities.filter(a => toolIds.has(a.activityId)
    || ((a.kind === 'run' || a.kind === 'plan') && within(a.sequence)));
  const fileActivities = activities.filter(a => footerRuns.has(a.runId) && a.tool?.fileChanges?.length && a.tool.recordId);
  const fileChangeDetails = fileActivities.map(({ runId, activityId, tool }) => ({
    runId, activityId, tool: { recordId: tool!.recordId!, fileChanges: tool!.fileChanges! },
  }));
  const calls = new Set(selected.flatMap(a => a.callId ? [a.callId] : []));
  const messages = source.messages.filter(m => within(m.sequence));
  const replies = new Set(messages.flatMap(m => m.replyToInteraction ? [m.replyToInteraction.interactionId] : []));
  const fileChangeRounds = source.fileChangeRounds?.filter(r => footerRuns.has(r.runId));
  const runTimings = source.runTimings?.filter(t => page.runIds.has(t.runId) || footerRuns.has(t.runId));
  const content: TranscriptContent = {
    sessionId: source.sessionId, revision: source.revision, workspaceBindings: source.workspaceBindings,
    timeline, messages, narratives: source.narratives.filter(n => within(n.sequence)), activities: selected,
    artifacts: source.artifacts.filter(a => calls.has(a.callId)),
    plans: source.plans.filter(p => planKeys.has(JSON.stringify([p.planId, p.revision]))),
    interactions: source.interactions.filter(i => within(i.sequence) || calls.has(i.callId) || replies.has(i.interactionId)),
    ...(fileChangeRounds?.length ? { fileChangeRounds } : {}),
    ...(runTimings?.length ? { runTimings } : {}),
  };
  return {
    ...range, start: page.start, end: page.end, previous: page.start > 1 ? page.start - 1 : null,
    next: page.end < range.revision ? page.end + 1 : null, content, fileChangeDetails,
    ...(page.end === range.revision ? { current: turn.current } : {}),
  };
}

function replaySession(sessionId: string, events: readonly SessionEvent[], borrowReceiptMessages: boolean,
  range?: Pick<TranscriptFacts, 'start' | 'end' | 'revision'>, receipts?: ReadonlyMap<string,TranscriptComposition>, reading?: ArchivedReadingFacts): SessionState {
  let agents: AgentLifetime = { agentTasks: [], agentChildren: [] };
  let expected = 1;
  let previous = 0;
  for (const event of events) {
    if (event.sessionId !== sessionId) throw new Error('session_event_identity_mismatch');
    if (event.sequence <= previous || range && event.sequence > range.revision) throw new Error('session_event_sequence_gap');
    if (!range) {
      if (event.sequence !== expected++) throw new Error('session_event_sequence_gap');
    }
    previous = event.sequence;
    if (isAgentLifetimeEvent(event)) agents = reduceAgentLifetime(agents, event);
  }
  let state = emptySessionState(sessionId);
  // Archived child identities also label received messages during history-only replay.
  state.agentChildren = agents.agentChildren;
  const active = activeSessionEvents(events);
  const replay: ReplayIndexes = { reading, transcriptCompositions: receipts, borrowReceiptMessages, compositions: new Map(), attempts: new Map(), calls: [] };
  const pageMessages = range ? new Set(active.flatMap(event => event.type === 'message.committed'
    && event.sequence >= range.start && event.sequence <= range.end ? [event.payload.messageId] : [])) : undefined;
  for (const event of active) {
    const outside = !!range && (event.sequence < range.start || event.sequence > range.end);
    if (outside && (event.type === 'input.queued' || event.type === 'run.settled')) continue;
    if (pageMessages && event.type === 'message.feedback.updated' && !pageMessages.has(event.payload.messageId)) continue;
    // Delivery and accounting references may span multiple turns. They belong to the
    // current controls / execution read; transcript rows only depend on their source tools.
    if (range && (event.type === 'approval.revoked' || event.type === 'context.updated' || event.type.startsWith('context.compact'))) continue;
    // The lifetime stream above has already reduced these facts exactly once.
    if (isAgentLifetimeEvent(event)) {
      // Lifetime and visible history are different projections of the same fact.
      // Editing may hide an activity without deleting the archived child.
      if (!outside && (event.type === 'agent.task.created' || event.type === 'agent.task.completed')) {
        recordAgentActivity(state.activities, agents.agentTasks, event, event.type === 'agent.task.created' ? 'started' : 'completed');
      }
      continue;
    }
    // Only explicitly superseded journal ranges may create a gap in active history.
    state = reduceSessionEvent({ ...state, revision: event.sequence - 1 }, event, replay, outside && event.type.startsWith('plan.'));
  }
  // Editing changes model history, but cannot erase usage already incurred.
  if (range) return { ...state, ...agents, revision: range.revision };
  const activeSequences = new Set(active.map((event) => event.sequence));
  for (const event of events) {
    if (activeSequences.has(event.sequence)) continue;
    if (event.type === 'provider.turn.settled') state.tokenUsage = withProviderCompletion(state.tokenUsage);
    if (event.type === 'context.updated') state.tokenUsage = withProviderUsage(state.tokenUsage, event.payload);
  }
  return { ...state, ...agents, revision: events.at(-1)?.sequence ?? 0 };
}

function sourceReferenceProjection(state: SessionState, content: string, requestId: string, referenceId: string) {
  const block = state.providerTurns[requestId]?.orderedOutputBlocks?.find(candidate => (
    candidate.kind === 'finalMessage' && candidate.messageId === referenceId
    || candidate.kind === 'narrative' && candidate.narrativeId === referenceId
  ));
  return projectSourceContent(content, block?.item);
}

function publicationLabel(message: {role:string;providerRequestId?:string}, state: SessionState): {publicationKind?:'progress'|'acceptance'} {
  const kind = message.role === 'assistant' && message.providerRequestId ? state.providerTurns[message.providerRequestId]?.outputAudience : undefined;
  return kind === 'progress' || kind === 'acceptance' ? {publicationKind:kind} : {};
}

function transcriptContent(state: SessionState, timeline = projectTimeline(state)): TranscriptContent {
  const hasInternal=Object.values(state.providerTurns).some(turn=>turn.outputAudience==='internal');
  const visibleActivities=hasInternal ? new Set(timeline.flatMap(row=>row.kind==='toolGroup'?row.activityIds:[])) : undefined;
  const visiblePlans=hasInternal ? new Set(timeline.flatMap(row=>row.kind==='plan'?[row.planId]:[])) : undefined;
  const rounds = new Map<string, string[]>();
  for (const activity of Object.values(state.activities).sort((left, right) => left.sequence - right.sequence)) {
    if (!activity.tool?.fileChanges?.length || !activity.tool.recordId) continue;
    const records = rounds.get(activity.runId) ?? [];
    records.push(activity.tool.recordId); rounds.set(activity.runId, records);
  }
  const wait = state.processWait;
  const blockingCalls = new Map<string, string>();
  if (wait && state.run?.runId === wait.runId && state.run.status === 'running') {
    for (const id of wait.jobIds) {
      const job = state.processes[id];
      if (job?.status === 'active' && job.sessionId === state.sessionId && job.runId === wait.runId) {
        blockingCalls.set(job.callId, id);
      }
    }
  }
  return {
    messages: state.messages.filter(m=>m.role!=='assistant' || state.providerTurns[m.providerRequestId]?.outputAudience!=='internal').map((message) => ({
      ...message,
      ...publicationLabel(message, state),
      ...(message.role === 'assistant' ? sourceReferenceProjection(state, message.content, message.providerRequestId, message.messageId) : {}),
      ...(message.replyToInteraction ? { replyToInteraction: { ...message.replyToInteraction } } : {}),
      filesystemReferences: message.filesystemReferences.map((reference) => ({ ...reference })),
      pluginSelections: message.pluginSelections.map((selection) => ({ ...selection })),
    })),
    narratives: state.narratives.filter(n=>state.providerTurns[n.providerRequestId]?.outputAudience!=='internal').map((narrative) => ({ ...narrative,
      ...sourceReferenceProjection(state, narrative.content, narrative.providerRequestId, narrative.narrativeId) })),
    timeline,
    interactions: state.interactions.map(item => cloneInteraction(item)!),
    plans: state.plans.filter(plan=>!visiblePlans || visiblePlans.has(plan.planId)).map((plan) => clonePlanProjection(plan)),
    activities: Object.values(state.activities)
      .filter(a=>!visibleActivities || !['tool','providerHosted','approval','interaction','agent'].includes(a.kind) || visibleActivities.has(a.activityId))
      .sort((left, right) => left.sequence - right.sequence)
      .map(activity => {
        const copy = cloneActivity(activity);
        if (copy.tool?.process && copy.status === 'active' && copy.runId === wait?.runId && copy.callId
          && blockingCalls.get(copy.callId) === copy.tool.process.jobId) {
          // Never annotate the reducer's original activity or its nested process in-place.
          copy.tool.process = { ...copy.tool.process, blocking: true };
        }
        return copy;
      }),
    artifacts: Object.values(state.artifacts).map((artifact) => ({ ...artifact })),
    ...(Object.keys(state.runTimings).length ? { runTimings: Object.values(state.runTimings).map(value => structuredClone(value)) } : {}),
    ...(rounds.size ? { fileChangeRounds: [...rounds].map(([runId, recordIds]) => ({ runId, recordIds })) } : {}),
    sessionId: state.sessionId,
    revision: state.revision,
    workspaceBindings: state.workspaceBindings.map((binding) => ({ ...binding })),
  };
}

export function projectTranscriptRun(
  state: SessionState,
  assistantDraft: AssistantDraftProjection | null = null,
): TranscriptRun {
  const draft = assistantDraft ? structuredClone(assistantDraft) : null;
  for (const block of draft?.blocks ?? []) {
    if (block.kind !== 'providerHosted') Object.assign(block, projectDraftSourceContent(block.content));
  }
  // Journals without an explicit Session preference can still show their recorded task selection.
  const savedSubagents = state.subagentSettings ?? (state.run ? state.runRuntimeSnapshots[state.run.runId]?.subagentSettings : undefined);
  return {
    sessionId: state.sessionId, revision: state.revision, mode: state.mode, collaborationRole: state.collaborationRole,
    run: state.run ? cloneRun(state.run) : null,
    modelSettings: state.modelSettings ? { ...state.modelSettings } : null,
    terminalError: state.terminalError ? { ...state.terminalError } : null,
    effectivePermissions: state.run ? state.publishedPermissions ?? permissionSettings({ ...state.runRuntimeSnapshots[state.run.runId]?.permissions, ...state.permissionOverrides }) : null,
    pendingPlan: state.pendingPlan ? clonePlanProjection(state.pendingPlan) : null,
    ...(savedSubagents ? { subagentSettings: structuredClone(savedSubagents) } : {}),
    ...(state.agentContext ? { agentContext: structuredClone(state.agentContext) } : {}),
    ...(state.agentTasks.length ? { agentTasks: structuredClone(state.agentTasks) } : {}),
    ...(state.agentChildren.length ? { agentChildren: structuredClone(state.agentChildren) } : {}),
    ...(Object.keys(state.providerAttempts).length ? { providerAttempts: Object.values(state.providerAttempts)
      .filter((attempt) => attempt.runId === state.run?.runId).map((attempt) => structuredClone(attempt)) } : {}),
    ...(state.run && state.failureSnapshots[state.run.runId] ? { failureSnapshot: structuredClone(state.failureSnapshots[state.run.runId]) } : {}),
    queuedInputs: state.queuedInputs.map((input) => ({
      ...input,
      filesystemReferences: input.filesystemReferences.map((reference) => ({ ...reference })),
      pluginSelections: input.pluginSelections.map((selection) => ({ ...selection })),
      status: state.tokenUsageHistory[input.runId]?.outcome ? 'notApplied' : 'queued',
    })),
    assistantDraft: draft,
    pendingInteraction: cloneInteraction(pendingInteraction(state)),
    pendingApprovals: state.pendingApprovals.map(item => cloneApproval(item)!),
    pendingApproval: cloneApproval(state.pendingApproval),
    ...(state.contextHandoff ? { contextHandoff: { ...state.contextHandoff } } : {}),
  };
}

export function projectSession(state: SessionState, assistantDraft: AssistantDraftProjection | null = null): SessionProjection {
  return {
    ...transcriptContent(state),
    ...projectTranscriptRun(state, assistantDraft),
    ...(state.recipe ? { recipe: structuredClone(state.recipe) } : {}),
    permissionOverrides: structuredClone(state.permissionOverrides),
    shellAuthorizations: structuredClone(state.shellAuthorizations),
    schemaVersion: SESSION_PROJECTION_VERSION,
    display: { ...state.display },
    mode: state.mode, collaborationRole: state.collaborationRole,
    sessionDirectoryIndexes: state.sessionDirectoryIndexes.map((binding) => ({ ...binding })),
    activePlanRef: state.activePlanRef ? { ...state.activePlanRef } : null,
    todoList: cloneTodoList(state.todoList),
    contextUsage: state.contextUsage ? { ...state.contextUsage } : null,
    // Keep the latest Agent usage receipt and the pending call composition.
    contextCompositions: state.contextCompositions.filter((receipt, index) => (
      receipt.providerRequestId === state.contextUsage?.providerRequestId
      || index === state.contextCompositions.length - 1
    )).map(cloneContextComposition),
    tokenUsage: { ...state.tokenUsage },
    // SessionService adds descendants at the public snapshot boundary.
    totalTokenUsage: { ...state.tokenUsage },
    tokenUsageHistory: Object.values(state.tokenUsageHistory)
      .sort((left, right) => right.sequence - left.sequence)
      .map((usage) => ({ ...usage })),
    deliverables: Object.values(state.deliverables).sort(compareDeliverables).map(item => ({ ...item })),
  };
}

function cloneRun(run: NonNullable<SessionProjection['run']>): NonNullable<SessionProjection['run']> {
  return {
    ...run,
    ...(run.fileInputMediaTypes ? { fileInputMediaTypes: [...run.fileInputMediaTypes] } : {}),
    ...(run.hostBinding ? { hostBinding: { ...run.hostBinding } } : {}),
    workspaceBindings: run.workspaceBindings.map((binding) => ({ ...binding })),
  };
}

function cloneRunRuntimeSnapshot(snapshot: RunRuntimeSnapshot): RunRuntimeSnapshot {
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

function validateOrderedProviderOutputBlocks(
  blocks: readonly ProviderOutputBlock[],
  orderedCallIds: readonly string[],
): void {
  if (blocks.length === 0) throw new Error('provider_output_blocks_empty');
  const callIds: string[] = [];
  const allCallIds = new Set<string>();
  const referenceIds = new Set<string>();
  const providerCallIds = new Set<string>();
  let previousOutputIndex = -1;
  let finalMessageCount = 0;
  const addUnique = (values: Set<string>, value: string): boolean => {
    if (values.has(value)) return false;
    values.add(value);
    return true;
  };
  for (const block of blocks) {
    if (
      !Number.isSafeInteger(block.outputIndex)
      || block.outputIndex < 0
      || block.outputIndex <= previousOutputIndex
      || !isRecord(block.item)
    ) throw new Error('provider_output_block_invalid');
    previousOutputIndex = block.outputIndex;
    switch (block.kind) {
      case 'reasoning':
        if (block.item.type !== 'reasoning') throw new Error('provider_output_block_invalid');
        break;
      case 'narrative':
        if (
          block.item.type !== 'message'
          || !addUnique(referenceIds, `narrative:${block.narrativeId}`)
        ) throw new Error('provider_output_block_invalid');
        break;
      case 'finalMessage':
        finalMessageCount += 1;
        if (
          block.item.type !== 'message'
          || !addUnique(referenceIds, `message:${block.messageId}`)
        ) throw new Error('provider_output_block_invalid');
        break;
      case 'toolCall':
      case 'toolCallRejected':
        if (
          block.item.type !== 'function_call'
          || block.item.call_id !== block.providerCallId
          || !block.callId || !block.providerCallId || !block.toolName
          || typeof block.item.name !== 'string' || !block.item.name
          || typeof block.item.arguments !== 'string'
          || !addUnique(allCallIds, block.callId)
          || !addUnique(providerCallIds, block.providerCallId)
        ) throw new Error('provider_output_block_invalid');
        if (block.kind === 'toolCall') callIds.push(block.callId);
        else if (!block.error.code || !block.error.message || !block.error.issues?.length
          || block.error.issues.some((issue) => !issue.path || !issue.rule || !issue.message)) {
          throw new Error('provider_output_rejection_invalid');
        }
        break;
      case 'providerHosted':
        if (
          block.providerToolType !== 'web_search'
          || block.item.type !== 'web_search_call'
          || block.item.id !== block.providerCallId
          || !addUnique(providerCallIds, block.providerCallId)
          || !addUnique(referenceIds, `activity:${block.activityId}`)
        ) throw new Error('provider_output_block_invalid');
        break;
    }
  }
  const narratives = blocks.filter((block) => block.kind === 'narrative');
  const commentaryOnly = narratives.length > 0 && narratives.every((block) => block.item.phase === 'commentary');
  if (
    finalMessageCount > 1
    || callIds.length !== orderedCallIds.length
    || callIds.some((callId, index) => callId !== orderedCallIds[index])
    || allCallIds.size === 0 && finalMessageCount !== 1 && !commentaryOnly
    || allCallIds.size > 0 && finalMessageCount !== 0
  ) throw new Error('provider_output_block_normalization_invalid');
}

function assertProviderMessageReference(
  turn: ProviderTurnState,
  kind: 'narrative' | 'finalMessage',
  referenceId: string,
  content: string,
): void {
  if (!turn.orderedOutputBlocks) return;
  const matches = turn.orderedOutputBlocks.filter((block) => (
    block.kind === kind
    && (kind === 'narrative'
      ? block.kind === 'narrative' && block.narrativeId === referenceId
      : block.kind === 'finalMessage' && block.messageId === referenceId)
  ));
  if (
    matches.length !== 1
    || providerOutputMessageText(matches[0]!.item) !== content
  ) throw new Error('provider_output_message_reference_invalid');
}

function providerOutputMessageText(item: Record<string, unknown>): string {
  if (item.type !== 'message' || !Array.isArray(item.content)) {
    throw new Error('provider_output_message_item_invalid');
  }
  let text = '';
  for (const part of item.content) {
    if (!isRecord(part) || part.type !== 'output_text') continue;
    if (typeof part.text !== 'string') throw new Error('provider_output_message_item_invalid');
    text += part.text;
  }
  if (!text.trim()) throw new Error('provider_output_message_item_invalid');
  return text;
}

function requiredRunRuntimeSnapshot(state: SessionState, runId: string): RunRuntimeSnapshot {
  const snapshot = state.runRuntimeSnapshots[runId];
  if (!snapshot) throw new Error('run_runtime_snapshot_missing');
  return snapshot;
}

function requiredProviderTurn(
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

function timelineIndexes(state: SessionState, compositions: readonly TranscriptComposition[] = state.contextCompositions) {
  // Preserve first-match semantics while avoiding a full history scan per call.
  const firstBy = <T>(values: readonly T[], key: (value: T) => string) => {
    const result = new Map<string, T>();
    for (const value of values) if (!result.has(key(value))) result.set(key(value), value);
    return result;
  };
  const requestKey = (value: { runId: string; providerRequestId: string }) => JSON.stringify([value.runId, value.providerRequestId]);
  const activities = Object.values(state.activities);
  const approvals = new Map<string, ActivityProjection[]>();
  for (const activity of activities) if (activity.kind === 'approval' && activity.callId) {
    const group = approvals.get(activity.callId) ?? [];
    group.push(activity); approvals.set(activity.callId, group);
  }
  for (const group of approvals.values()) group.sort((a, b) => a.sequence - b.sequence);
  const messages = state.messages.filter(message => message.role === 'assistant');
  return {
    requestKey, approvals,
    compositions: firstBy(compositions, requestKey),
    messages: firstBy(messages, requestKey),
    messageIds: firstBy(messages, message => JSON.stringify([message.messageId, message.providerRequestId])),
    narratives: firstBy(state.narratives, requestKey),
    narrativeIds: firstBy(state.narratives, narrative => JSON.stringify([narrative.narrativeId, narrative.providerRequestId])),
    plans: firstBy(state.plans, plan => plan.callId),
    calls: firstBy(activities.filter(activity => activity.kind === 'tool' || activity.kind === 'interaction'), activity => activity.callId!),
  };
}

export function projectTimeline(state: SessionState, compositions?: readonly TranscriptComposition[]): SessionProjection['timeline'] {
  return timelineGroups(state, compositions).flatMap(group => group.items);
}

function timelineGroups(state: SessionState, compositions?: readonly TranscriptComposition[]): TimelineGroup[] {
  const index = timelineIndexes(state, compositions);
  const groups: TimelineGroup[] = [];
  for (const message of state.messages) {
    if (message.role !== 'user' && !(message.role === 'assistant' && message.branchOrigin)) continue;
    groups.push({
      sequence: message.sequence, runId: message.runId,
      items: [{
        kind: 'message',
        timelineId: `message:${message.messageId}`,
        sequence: message.sequence,
        messageId: message.messageId,
        ...(message.role === 'assistant' ? {
          streamId: providerTextStreamId(state.sessionId, message.runId, message.providerRequestId),
        } : {}),
      }],
    });
  }
  for (const activity of Object.values(state.activities)) {
    if (activity.kind !== 'agent') continue;
    groups.push({ sequence: activity.sequence, runId: activity.runId, items: [{ kind: 'toolGroup',
      timelineId: activity.activityId, sequence: activity.sequence, activityIds: [activity.activityId] }] });
  }
  for (const turn of Object.values(state.providerTurns)) {
    if (turn.outputAudience==='internal') continue;
    if (turn.purpose === 'contextCompaction' || turn.outcome !== 'completed' && !turn.toolCallInputs?.length) continue;
    const composition = index.compositions.get(index.requestKey(turn));
    if (!composition) throw new Error('provider_turn_composition_missing');
    if (turn.purpose === 'approvalReview' || turn.outcome !== 'completed') {
      // Reviews expose evidence calls, not their reasoning or decision JSON.
      // Truncated turns expose rejected calls, never partial assistant output.
      const callIds = turn.orderedOutputBlocks
        ? turn.orderedOutputBlocks.flatMap(block => block.kind === 'toolCall' || block.kind === 'toolCallRejected' ? [block.callId] : [])
        : turn.toolCallInputs?.map(call => call.callId) ?? turn.orderedCallIds ?? [];
      const item = providerToolGroup(turn, callIds, index);
      if (item) groups.push({ sequence: composition.sequence, runId: turn.runId, items: [item] });
      continue;
    }
    if (turn.orderedOutputBlocks) {
      const items = projectOrderedProviderTurnTimeline(state, turn, index);
      if (items.length > 0) groups.push({ sequence: composition.sequence, runId: turn.runId, items });
      continue;
    }
    const items: SessionProjection['timeline'] = [];
    const message = index.messages.get(index.requestKey(turn));
    if (message) {
      items.push({
        kind: 'message',
        timelineId: `message:${message.messageId}`,
        sequence: message.sequence,
        messageId: message.messageId,
        streamId: providerTextStreamId(state.sessionId, turn.runId, turn.providerRequestId),
      });
    }
    const narrative = index.narratives.get(index.requestKey(turn));
    if (narrative) {
      items.push({
        kind: 'narrative',
        timelineId: `provider-turn:${turn.providerRequestId}:narrative`,
        sequence: narrative.sequence,
        providerRequestId: turn.providerRequestId,
        narrativeId: narrative.narrativeId,
        streamId: providerTextStreamId(state.sessionId, turn.runId, turn.providerRequestId),
      });
    }
    const orderedCallIds = turn.toolCallInputs?.map((call) => call.callId) ?? turn.orderedCallIds ?? [];
    for (const callId of orderedCallIds) {
      const plan = index.plans.get(callId);
      if (!plan) continue;
      items.push({
        kind: 'plan',
        timelineId: `provider-turn:${turn.providerRequestId}:plan:${callId}`,
        sequence: plan.sequence,
        providerRequestId: turn.providerRequestId,
        planId: plan.planId,
        revision: plan.revision,
      });
    }
    const toolGroup = providerToolGroup(turn, orderedCallIds, index);
    if (toolGroup) items.push(toolGroup);
    if (items.length > 0) groups.push({ sequence: composition.sequence, runId: turn.runId, items });
  }
  return groups.sort((left, right) => left.sequence - right.sequence);
}

function providerToolGroup(
  turn: ProviderTurnState,
  callIds: readonly string[],
  index: ReturnType<typeof timelineIndexes>,
): Extract<SessionProjection['timeline'][number], { kind: 'toolGroup' }> | undefined {
  const activities = callIds.flatMap(callId => callActivities(index, callId));
  if (!activities.length) return undefined;
  return {
    kind: 'toolGroup', timelineId: `provider-turn:${turn.providerRequestId}:tools`,
    sequence: Math.max(...activities.map(activity => activity.sequence)),
    providerRequestId: turn.providerRequestId,
    activityIds: activities.map(activity => activity.activityId),
  };
}

// A Session-owned dispatch can have an approval without a Kernel tool activity.
function callActivities(index: ReturnType<typeof timelineIndexes>, callId: string): ActivityProjection[] {
  const approvals = index.approvals.get(callId) ?? [];
  const call = index.calls.get(callId);
  return call ? [...approvals, call] : approvals;
}

function projectOrderedProviderTurnTimeline(
  state: SessionState,
  turn: ProviderTurnState,
  index: ReturnType<typeof timelineIndexes>,
): SessionProjection['timeline'] {
  const items: SessionProjection['timeline'] = [];
  let groupedActivities: ActivityProjection[] = [];
  let activityGroupIndex = 0;
  const flushActivities = (): void => {
    if (groupedActivities.length === 0) return;
    items.push({
      kind: 'toolGroup',
      timelineId: `provider-turn:${turn.providerRequestId}:activities:${activityGroupIndex}`,
      sequence: Math.max(...groupedActivities.map((activity) => activity.sequence)),
      providerRequestId: turn.providerRequestId,
      activityIds: groupedActivities.map((activity) => activity.activityId),
    });
    activityGroupIndex += 1;
    groupedActivities = [];
  };
  for (const block of turn.orderedOutputBlocks ?? []) {
    switch (block.kind) {
      case 'reasoning':
        break;
      case 'narrative': {
        flushActivities();
        const narrative = index.narrativeIds.get(JSON.stringify([block.narrativeId, turn.providerRequestId]));
        if (!narrative) throw new Error('provider_output_narrative_missing');
        items.push({
          kind: 'narrative',
          timelineId: `provider-turn:${turn.providerRequestId}:narrative:${block.outputIndex}`,
          sequence: narrative.sequence,
          providerRequestId: turn.providerRequestId,
          narrativeId: narrative.narrativeId,
          outputIndex: block.outputIndex,
          streamId: providerTextStreamId(
            state.sessionId, turn.runId, turn.providerRequestId, block.outputIndex,
          ),
        });
        break;
      }
      case 'finalMessage': {
        flushActivities();
        const message = index.messageIds.get(JSON.stringify([block.messageId, turn.providerRequestId]));
        if (!message) throw new Error('provider_output_final_message_missing');
        items.push({
          kind: 'message',
          timelineId: `message:${message.messageId}`,
          sequence: message.sequence,
          messageId: message.messageId,
          outputIndex: block.outputIndex,
          streamId: providerTextStreamId(
            state.sessionId, turn.runId, turn.providerRequestId, block.outputIndex,
          ),
        });
        break;
      }
      case 'providerHosted': {
        const activity = state.activities[block.activityId];
        if (!activity || activity.kind !== 'providerHosted') {
          throw new Error('provider_hosted_activity_missing');
        }
        groupedActivities.push(activity);
        break;
      }
      case 'toolCallRejected':
      case 'toolCall': {
        const plan = index.plans.get(block.callId);
        if (plan) {
          flushActivities();
          items.push({
            kind: 'plan',
            timelineId: `provider-turn:${turn.providerRequestId}:plan:${block.callId}`,
            sequence: plan.sequence,
            providerRequestId: turn.providerRequestId,
            planId: plan.planId,
            revision: plan.revision,
          });
          break;
        }
        groupedActivities.push(...callActivities(index, block.callId));
        break;
      }
    }
  }
  flushActivities();
  return items;
}

function cloneApproval(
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

function sameRunSettlement(left: RunSettlement, right: RunSettlement): boolean {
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
  return left.outcome === 'cancelled' && right.outcome === 'cancelled';
}

function projectPlan(
  event: Extract<SessionEvent, { type: 'plan.published' }>,
): PlanProjection & { status: 'published' } {
  return {
    planId: event.payload.planId,
    revision: event.payload.revision,
    runId: event.runId,
    callId: event.callId,
    title: event.payload.title,
    summary: event.payload.summary,
    steps: event.payload.steps.map((step) => ({
      ...step,
      ...(step.verification ? { verification: [...step.verification] } : {}),
    })),
    mutationManifest: event.payload.mutationManifest.map((operation) => ({ ...operation })),
    ...(event.payload.workspaceRequests?.length ? { workspaceRequests: structuredClone(event.payload.workspaceRequests) } : {}),
    status: 'published',
    sequence: event.sequence,
    createdAt: event.occurredAt,
    updatedAt: event.occurredAt,
  };
}

export function pendingInteraction(state: SessionState): SessionProjection['pendingInteraction'] {
  const pending = state.interactions.filter(item => item.runId === state.run?.runId && item.status === 'pending');
  return pending.find(item => item.mode !== 'continue') ?? pending[0] ?? null;
}

function closeInteractions(state: SessionState, runId: string): void {
  state.interactions = state.interactions.map(item => item.runId === runId && item.status === 'pending'
    ? { ...item, status: 'closed' } : item);
  for (const item of state.interactions) {
    if (item.runId === runId && item.status === 'closed') settleActivity(state, interactionActivityId(item.interactionId), 'cancelled');
  }
}

function cloneInteraction(
  interaction: SessionProjection['pendingInteraction'],
): SessionProjection['pendingInteraction'] {
  if (!interaction) return null;
  return {
    ...interaction,
    ...(interaction.options
      ? { options: interaction.options.map((option) => ({ ...option })) }
      : {}),
  };
}

function clonePlanProjection<T extends PlanProjection | PendingPlanProjection>(plan: T): T;
function clonePlanProjection(plan: null): null;
function clonePlanProjection(
  plan: PlanProjection | PendingPlanProjection | null,
): PlanProjection | PendingPlanProjection | null {
  if (plan === null) return null;
  return {
    ...plan,
    steps: plan.steps.map((step) => ({
      ...step,
      ...(step.verification ? { verification: [...step.verification] } : {}),
    })),
    mutationManifest: plan.mutationManifest.map((operation) => ({ ...operation })),
    ...(plan.workspaceRequests ? { workspaceRequests: structuredClone(plan.workspaceRequests) } : {}),
    ...(plan.review ? { review: structuredClone(plan.review) } : {}),
  };
}

function findPlanIndex(state: SessionState, planId: string, revision: number): number {
  return state.plans.findIndex((plan) => plan.planId === planId && plan.revision === revision);
}

function planFor(state: SessionState, planId: string, revision: number): PlanProjection {
  const plan = state.plans[findPlanIndex(state, planId, revision)];
  if (!plan) throw new Error('plan_revision_missing');
  return plan;
}

function updatePlan(
  state: SessionState,
  planId: string,
  revision: number,
  update: (plan: PlanProjection) => PlanProjection,
): void {
  const index = findPlanIndex(state, planId, revision);
  if (index < 0) throw new Error('plan_revision_missing');
  state.plans = [...state.plans];
  state.plans[index] = update(planFor(state, planId, revision));
  if (state.plans[index].status === 'published' && samePlanRef(state.pendingPlan, { planId, revision })) {
    state.pendingPlan = { ...clonePlanProjection(state.plans[index]), status: 'published', responseMode: 'confirmReviseOrCancel' };
  }
}

function invalidatePlan(state: SessionState, ref: Pick<PlanProjection, 'planId' | 'revision'>, event: SessionEvent): void {
  updatePlan(state, ref.planId, ref.revision, plan => ({
    ...plan, status: 'invalidated', sequence: event.sequence, updatedAt: event.occurredAt,
  }));
  if (samePlanRef(state.activePlanRef, ref)) state.activePlanRef = null;
  if (samePlanRef(state.pendingPlan, ref)) state.pendingPlan = null;
  settleActivity(state, planActivityId(ref.planId, ref.revision), 'failed');
}

function assertPendingPlan(
  state: SessionState,
  event: Extract<SessionEvent, { type: 'plan.revision.requested' | 'plan.cancelled' }>,
): void {
  if (
    !state.pendingPlan
    || state.pendingPlan.planId !== event.payload.planId
    || state.pendingPlan.revision !== event.payload.revision
    || state.pendingPlan.runId !== event.runId
    || state.pendingPlan.callId !== event.callId
  ) throw new Error('plan_request_missing');
}

function samePlanRef(
  reference: { planId: string; revision: number } | null,
  candidate: { planId: string; revision: number },
): boolean {
  return Boolean(
    reference
    && reference.planId === candidate.planId
    && reference.revision === candidate.revision
  );
}

function cloneTodoList(todoList: SessionProjection['todoList']): SessionProjection['todoList'] {
  if (!todoList) return null;
  return {
    ...todoList,
    items: todoList.items.map((item) => ({ ...item })),
  };
}

type ReceiptMessages = SessionState['contextCompositions'][number]['messages'];

// Only reuse ordinary decoded receipt trees. Anything the original copy would reject or
// normalize must still go through that copy, even on an old receipt not shown by the UI.
function canBorrowReceiptMessages(messages: ReceiptMessages): boolean {
  return Array.isArray(messages) && messages.every(message => isRecord(message)
    && Array.isArray(message.blocks) && message.blocks.every(isRecord)
    && Array.isArray(message.filesystemReferences) && message.filesystemReferences.every(isRecord));
}

function cloneContextComposition(
  receipt: SessionProjection['contextCompositions'][number],
): SessionProjection['contextCompositions'][number] {
  return {
    ...receipt,
    messages: receipt.messages.map((message) => ({
      ...message,
      blocks: message.blocks.map((block) => ({ ...block })),
      filesystemReferences: message.filesystemReferences.map((reference) => ({ ...reference })),
    })),
    workspaceBindings: receipt.workspaceBindings.map((binding) => ({ ...binding })),
    tools: receipt.tools.map((tool) => ({ ...tool })),
    partitions: receipt.partitions.map((partition) => ({ ...partition })),
  };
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

function validateContextPartitions(
  partitions: Extract<SessionEvent, { type: 'context.composed' }>['payload']['partitions'],
): void {
  if (
    partitions.length !== CONTEXT_PARTITION_ORDER.length
    || partitions.some((partition, index) => (
      partition.kind !== CONTEXT_PARTITION_ORDER[index]
      || !Number.isSafeInteger(partition.itemCount)
      || partition.itemCount < 0
      || !Number.isSafeInteger(partition.requestShapeUnits)
      || partition.requestShapeUnits < 0
    ))
    || partitions.every((partition) => partition.requestShapeUnits === 0)
  ) throw new Error('context_partition_receipt_invalid');
}

export function estimatePartitionTokens(
  partitions: NonNullable<SessionProjection['contextCompositions'][number]['partitions']>,
  inputTokens: number,
): NonNullable<SessionProjection['contextCompositions'][number]['partitions']> {
  validateContextPartitions(partitions);
  const totalUnits = partitions.reduce(
    (total, partition) => total + BigInt(partition.requestShapeUnits),
    0n,
  );
  const totalTokens = BigInt(inputTokens);
  const allocated = partitions.map((partition, index) => {
    const weighted = totalTokens * BigInt(partition.requestShapeUnits);
    return {
      index,
      tokens: weighted / totalUnits,
      remainder: weighted % totalUnits,
    };
  });
  let remaining = totalTokens - allocated.reduce((total, item) => total + item.tokens, 0n);
  for (const item of [...allocated].sort((left, right) => {
    if (left.remainder === right.remainder) return left.index - right.index;
    return left.remainder > right.remainder ? -1 : 1;
  })) {
    if (remaining === 0n) break;
    item.tokens += 1n;
    remaining -= 1n;
  }
  return partitions.map((partition, index) => ({
    kind: partition.kind,
    itemCount: partition.itemCount,
    requestShapeUnits: partition.requestShapeUnits,
    estimatedInputTokens: Number(allocated[index].tokens),
    tokenSource: 'sessionEstimated',
  }));
}

function cloneActivity(activity: ActivityProjection): ActivityProjection {
  return {
    ...activity,
    ...(activity.approvalReview ? { approvalReview: { ...activity.approvalReview } } : {}),
    ...(activity.inputRejection ? { inputRejection: structuredClone(activity.inputRejection) } : {}),
    ...(activity.notExecuted ? { notExecuted: { ...activity.notExecuted } } : {}),
    ...(activity.interruption ? { interruption: { ...activity.interruption } } : {}),
    ...(activity.tool
      ? {
          tool: {
            ...activity.tool,
            ...(activity.tool.error ? { error: structuredClone(activity.tool.error) } : {}),
            resources: activity.tool.resources.map((resource) => ({ ...resource })),
            ...(activity.tool.shellIntents ? { shellIntents: structuredClone(activity.tool.shellIntents) } : {}),
            ...(activity.tool.fileChanges ? { fileChanges: structuredClone(activity.tool.fileChanges) } : {}),
            ...(activity.tool.shell
              ? {
                  shell: {
                    ...activity.tool.shell,
                    ...(activity.tool.shell.result
                      ? { result: { ...activity.tool.shell.result } }
                      : {}),
                  },
                }
              : {}),
          },
        }
      : {}),
    ...(activity.providerHosted
      ? {
          providerHosted: {
            ...activity.providerHosted,
            ...(activity.providerHosted.action === undefined
              ? {} : { action: structuredClone(activity.providerHosted.action) }),
          },
        }
      : {}),
  };
}

function assertCurrentRun(state: SessionState, runId: string, code: string): void {
  if (!state.run || state.run.runId !== runId) throw new Error(code);
}

function recordProviderCallFact(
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
function assertProviderRun(state: SessionState, runId: string, purpose: ContextCompositionReceipt['purpose'] | undefined, code: string): void {
  if (purpose === 'approvalReview' && state.run?.runId === runId && state.run.status === 'waiting'
    && state.run.waitingReason === 'approval' && state.pendingApprovals.some(item => item.runId === runId && item.preview.approvalReviewer === 'agent')) return;
  assertRunningRun(state, runId, code);
}

function assertRunningRun(state: SessionState, runId: string, code: string): void {
  if (!state.run || state.run.runId !== runId || state.run.status !== 'running') {
    throw new Error(code);
  }
}

function settleActivity(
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
function settleUnrecordedTool(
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

function projectProcess(state: SessionState, job: ManagedProcessSnapshot): void {
  const id = toolActivityId(job.callId);
  const previous = state.activities[id];
  if (!previous) throw new Error('managed_process_call_missing');
  const activity: ActivityProjection = { ...previous, status: job.status, startedAt: job.startedAt,
    tool: { recordId: previous.tool?.recordId, operation: job.toolName,
      resources: job.targets.map(label => ({kind: 'logicalTarget', label})),
      process: { jobId: job.jobId, command: job.command, output: structuredClone(job.output),
        delivery: job.status === 'active' ? 'running' : state.processDeliveries[job.jobId] === deliveryKey(job) ? 'sent' : 'pending' },
      shellIntents: shellCommandIntents(job.command, job.toolName),
      ...(job.error ? { error: structuredClone(job.error) } : {}) } };
  delete activity.liveOutput;
  if (job.status === 'active') activity.liveOutput = structuredClone(job.output);
  if (job.result != null && (job.toolName === 'bash' || job.toolName === 'powershell'
    || job.toolName === 'container' && isRecord(job.result) && job.result.exitCode !== undefined)) {
    const result = job.result;
    const sandbox = job.toolName === 'container' ? undefined : sandboxDiagnosticFromOutput(result);
    const host = readHostShellReceipt({ ...job, errorCode: job.error?.code }, result);
    if (host) activity.tool!.process!.host = host;
    if (sandbox) activity.tool!.process!.sandbox = sandbox;
    if (isRecord(result) && (result.exitCode === null || Number.isSafeInteger(result.exitCode))
      && isNaturalSafeInteger(result.durationMs) && typeof result.timedOut === 'boolean') {
      activity.tool!.process!.result = { exitCode: result.exitCode as number | null,
        durationMs: result.durationMs, timedOut: result.timedOut };
    } else if (!host && !(job.status !== 'completed' && sandbox && isRecord(result) && result.stage === 'execution' && !('exitCode' in result))) {
      activity.tool!.projectionError = {code: 'process_result_projection_invalid', message: '进程结果详情无法显示；原始记录已保留。'};
    }
  }
  writableRecord(state, 'activities')[id] = activity;
}

class ToolDetailProjectionError extends Error {}

/** Resource lookups share the full projection's file-change and artifact decoder. */
export function projectResourceTool(record: ToolExecutionRecord) {
  const { tool, artifacts } = projectToolRecord(record, {});
  const job = record.outcome === 'completed' && isRecord(record.output) ? record.output.job : undefined;
  const managed = record.preparedEffect.providerRef === 'achbit:processes' && record.input.action === 'start'
    && isManagedProcessSnapshot(job) && job.callId === record.callId && job.runId === record.runId && job.sessionId === record.sessionId;
  return { tool: { recordId: record.recordId, ...(!managed && tool.fileChanges ? { fileChanges: tool.fileChanges } : {}) }, artifacts };
}

function projectToolRecord(record: ToolExecutionRecord, activities: SessionState['activities']): {
  tool: NonNullable<ActivityProjection['tool']>; artifacts: ArtifactProjection[];
} {
  const { preparedEffect } = record;
  const tool: NonNullable<ActivityProjection['tool']> = {
    recordId: record.recordId,
    operation: preparedEffect.operation,
    resources: [],
  };
  const source = historyReference(record);
  if (source) tool.historyReference = source;
  let artifacts: ArtifactProjection[] = [];
  try {
    if ('error' in record && record.error) {
      const { code, message, diagnostics } = record.error;
      const error = { code, message };
      if (!isLocalAgentErrorValue(error)) throw new ToolDetailProjectionError('tool_error_projection_invalid');
      tool.error = error;
      if (diagnostics !== undefined) {
        if (!isLocalAgentErrorValue({ ...error, diagnostics })) throw new ToolDetailProjectionError('tool_error_diagnostics_invalid');
        tool.error.diagnostics = structuredClone(diagnostics);
      }
    }
    if (!Array.isArray(preparedEffect.logicalTargets)) throw new ToolDetailProjectionError('tool_resource_projection_invalid');
    tool.resources = preparedEffect.logicalTargets.map((target) => {
      if (typeof target !== 'string' || !target.trim() || target.includes('\0')) {
        throw new ToolDetailProjectionError('tool_resource_projection_invalid');
      }
      const relativePath = target === '.' || Boolean(target) && !target.includes('\\') && !target.includes('\0')
        && !/^[a-z]:/iu.test(target) && target.split('/').every((segment) => segment !== '' && segment !== '.' && segment !== '..');
      if (preparedEffect.workspaceId && relativePath) {
        return {
          kind: 'workspacePath' as const,
          label: target,
          workspaceId: preparedEffect.workspaceId,
          logicalPath: target,
        };
      }
      if (/^https?:\/\//iu.test(target)) {
        return { kind: 'url' as const, label: target, uri: target };
      }
      return { kind: 'logicalTarget' as const, label: target };
    });
    if (['bash', 'powershell'].includes(preparedEffect.operation) && !('output' in record && isRecord(record.output) && isManagedProcessSnapshot(record.output.job))) tool.shell = projectShellActivity(record);
    if (tool.shell) tool.shellIntents = shellCommandIntents(tool.shell.command, preparedEffect.operation);
    Object.assign(tool, projectFileChanges(record));
    artifacts = artifactsFromRecord(record);
    const computer = projectComputerActivity(record, artifacts, activities);
    if (computer) tool.computer = computer;
  } catch (error) {
    if (!(error instanceof ToolDetailProjectionError)) throw error;
    tool.projectionError = { code: error.message, message: '工具详情无法显示；原始执行记录已保留。' };
  }
  return { tool, artifacts };
}

function projectShellActivity(
  record: ToolExecutionRecord,
): NonNullable<NonNullable<ActivityProjection['tool']>['shell']> {
  const canonicalArguments = record.preparedEffect.canonicalInvocation.arguments;
  if (!isRecord(canonicalArguments)) {
    throw new ToolDetailProjectionError('bash_projection_input_invalid');
  }
  const command = canonicalArguments.command;
  const cwd = '.';
  const workspaceMode = canonicalArguments.workspaceMode;
  const executionScope = canonicalArguments.executionScope;
  const terminal = canonicalArguments.terminal !== undefined;
  if (
    typeof command !== 'string'
    || !command.trim()
    || !matchesProcessWorkspaceMode(workspaceMode)
    || !matchesProcessExecutionScope(executionScope)
    || terminal && !isCanonicalTerminalInput(canonicalArguments.terminal)
  ) {
    throw new ToolDetailProjectionError('bash_projection_input_invalid');
  }
  const output = record.outcome === 'completed'
    ? record.output
    : record.outcome === 'failed' || record.outcome === 'indeterminate' || record.outcome === 'cancelled'
      ? record.output
      : undefined;
  // Kernel failures before a process result exists carry diagnostics (or null),
  // not stdout/exit status. Keep the failed record intact without inventing a
  // process result. Executed commands, including nonzero exits, still validate
  // and project their complete output below.
  const diagnostic = executionScope === 'workspace' ? sandboxDiagnosticFromOutput(output) : undefined;
  const host = readHostShellReceipt({ toolName: record.toolName, status: record.outcome, scope: executionScope,
    attemptId: record.attemptId, errorCode: 'error' in record ? record.error?.code : undefined }, output);
  const sandbox = diagnostic ? { sandbox: diagnostic } : host ? { host } : {};
  // A historical wrapper or a post-wait failure may have no ordinary shell result. Do not
  // invent a complete environment, duration or exit just to make it fit that shape.
  if (host && isRecord(output) && !('command' in output)) return { command, cwd, executionScope, terminal, host };
  if ((record.outcome === 'failed' || diagnostic && (record.outcome === 'indeterminate' || record.outcome === 'cancelled')) && (
    output == null
    || isRecord(output)
      && typeof output.stage === 'string'
      && Object.hasOwn(output, 'details')
      && Object.keys(output).every((key) => key === 'stage' || key === 'details')
  )) return { command, cwd, executionScope, terminal, ...sandbox };
  if (output === undefined && record.outcome !== 'completed') return { command, cwd, executionScope, terminal };
  if (!isRecord(output)) throw new ToolDetailProjectionError('bash_projection_output_invalid');
  const {
    command: outputCommand,
    cwd: outputCwd,
    workspaceId: outputWorkspaceId,
    workspaceMode: outputWorkspaceMode,
    executionScope: outputExecutionScope,
    terminal: outputTerminal,
    stdout,
    stderr,
    exitCode,
    success,
    timedOut,
    truncated,
    capturedBytes,
    durationMs,
  } = output;
  if (
    outputCommand !== command
    || outputCwd !== cwd
    || outputWorkspaceId !== record.preparedEffect.workspaceId
    || outputWorkspaceMode !== workspaceMode
    || outputExecutionScope !== executionScope
    || outputTerminal !== terminal
    || typeof stdout !== 'string'
    || typeof stderr !== 'string'
    || !(exitCode === null || typeof exitCode === 'number' && Number.isSafeInteger(exitCode))
    || typeof success !== 'boolean'
    || success && (timedOut || exitCode !== 0)
    || typeof timedOut !== 'boolean'
    || typeof truncated !== 'boolean'
    || !isNaturalSafeInteger(capturedBytes)
    || !isNaturalSafeInteger(durationMs)
  ) {
    throw new ToolDetailProjectionError('bash_projection_output_invalid');
  }
  const environment = projectShellEnvironment(
    output.environment,
    executionScope,
    terminal,
  );
  return {
    command,
    cwd,
    executionScope,
    terminal,
    ...sandbox,
    result: {
      stdout,
      stderr,
      exitCode,
      success,
      timedOut,
      truncated,
      capturedBytes,
      durationMs,
      environment,
    },
  };
}

function projectShellEnvironment(
  value: unknown,
  executionScope: 'workspace' | 'host',
  terminal: boolean,
): ShellExecutionEnvironmentProjection {
  if (!isRecord(value)) throw new ToolDetailProjectionError('bash_projection_environment_invalid');
  const {
    shell,
    interactive,
    executionScope: outputExecutionScope,
    terminal: outputTerminal,
    pathSource,
    writeScope,
    homeWritable,
    networkAccess,
  } = value;
  // History describes the environment at execution time. Current sandbox
  // policy applies to new calls, not to these recorded diagnostics.
  if (
    typeof shell !== 'string'
    || !shell.trim()
    || interactive !== terminal
    || outputExecutionScope !== executionScope
    || outputTerminal !== terminal
    || typeof pathSource !== 'string'
    || !pathSource.trim()
    || typeof writeScope !== 'string'
    || !writeScope.trim()
    || typeof homeWritable !== 'boolean'
    || typeof networkAccess !== 'boolean'
  ) {
    throw new ToolDetailProjectionError('bash_projection_environment_invalid');
  }
  return {
    shell,
    interactive,
    executionScope,
    terminal,
    pathSource,
    writeScope,
    homeWritable,
    networkAccess,
  };
}

function matchesProcessWorkspaceMode(value: unknown): value is 'read' | 'write' {
  return value === 'read' || value === 'write';
}

function matchesProcessExecutionScope(value: unknown): value is 'workspace' | 'host' {
  return value === 'workspace' || value === 'host';
}

function isCanonicalTerminalInput(value: unknown): value is { stdin: string } {
  return isRecord(value)
    && Object.keys(value).length === 1
    && typeof value.stdin === 'string'
    && new TextEncoder().encode(value.stdin).byteLength <= 65_536;
}

export function artifactsFromRecord(record: ToolExecutionRecord): ArtifactProjection[] {
  if (!('output' in record) || !isRecord(record.output)) return [];
  const artifacts = record.output.artifacts;
  if (artifacts === undefined) return [];
  if (!Array.isArray(artifacts)) throw new ToolDetailProjectionError('tool_artifact_invalid');
  return artifacts.flatMap((candidate) => {
    if (!isRecord(candidate)) throw new ToolDetailProjectionError('tool_artifact_invalid');
    const { artifactId, label, workspaceId, logicalPath, uri, contentType, contentMode, sourcePage, modifiedAt, resourceKey } = candidate;
    if (typeof artifactId !== 'string' || !artifactId.trim() || typeof label !== 'string' || !label.trim()
      || typeof contentType !== 'string' || !contentType
      || !['fixed', 'live'].includes(String(contentMode))) throw new ToolDetailProjectionError('tool_artifact_invalid');
    if (
      workspaceId !== undefined && typeof workspaceId !== 'string'
      || logicalPath !== undefined && typeof logicalPath !== 'string'
      || uri !== undefined && typeof uri !== 'string'
      || logicalPath === undefined && uri === undefined
    ) throw new ToolDetailProjectionError('tool_artifact_resource_invalid');
    return [{
      artifactId,
      label,
      sessionId: record.sessionId,
      runId: record.runId,
      callId: record.callId,
      recordId: record.recordId,
      createdAt: record.completedAt,
      contentType,
      contentMode: contentMode as 'fixed' | 'live',
      ...(typeof modifiedAt === 'string' ? { modifiedAt } : {}),
      ...(typeof resourceKey === 'string' ? { resourceKey } : {}),
      ...(isRecord(sourcePage) ? { sourcePage: structuredClone(sourcePage) as JsonObject } : {}),
      ...(typeof workspaceId === 'string' ? { workspaceId } : {}),
      ...(typeof logicalPath === 'string' ? { logicalPath } : {}),
      ...(typeof uri === 'string' ? { uri } : {}),
    }];
  });
}

function runActivityId(runId: string): string { return `run:${runId}`; }
function toolActivityId(callId: string): string { return `tool:${callId}`; }
function pluginActivationActivityId(callId: string): string { return `plugin-activation:${callId}`; }
function approvalActivityId(approvalId: string): string { return `approval:${approvalId}`; }
function interactionActivityId(interactionId: string): string { return `interaction:${interactionId}`; }
function planActivityId(planId: string, revision: number): string {
  return `plan:${planId}:${revision}`;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === 'object' && !Array.isArray(value);
}

function isNaturalSafeInteger(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0;
}

function withProviderCompletion<T extends SessionProjection['tokenUsage']>(usage: T): T {
  return recomputeCacheAggregate({
    ...usage,
    providerCallCount: addTokenCount(usage.providerCallCount, 1),
  });
}

function withProviderUsage<T extends SessionProjection['tokenUsage']>(
  usage: T,
  reported: Extract<SessionEvent, { type: 'context.updated' }>['payload'],
): T {
  const cacheReported = reported.cacheReadInputTokens !== undefined;
  if (reported.reasoningOutputTokens !== undefined && (!isNaturalSafeInteger(reported.reasoningOutputTokens)
    || reported.reasoningOutputTokens > reported.outputTokens)) throw new Error('provider_usage_reasoning_invalid');
  const reasoning = reported.reasoningOutputTokens === undefined ? undefined
    : { outputTokens: reported.reasoningOutputTokens, reportedCallCount: 1, complete: false };
  return recomputeCacheAggregate({
    ...usage,
    ...combinedReasoningUsage(usage.reasoningUsage, reasoning),
    reportedCallCount: addTokenCount(usage.reportedCallCount, cacheReported ? 1 : 0),
    inputTokens: addTokenCount(usage.inputTokens, reported.inputTokens),
    outputTokens: addTokenCount(usage.outputTokens, reported.outputTokens),
    cacheReadInputTokens: addTokenCount(
      usage.cacheReadInputTokens,
      reported.cacheReadInputTokens ?? 0,
    ),
    cacheMissInputTokens: addTokenCount(
      usage.cacheMissInputTokens,
      reported.cacheMissInputTokens ?? 0,
    ),
  });
}

function combinedReasoningUsage(left: SessionProjection['tokenUsage']['reasoningUsage'],
  right: SessionProjection['tokenUsage']['reasoningUsage']): Pick<SessionProjection['tokenUsage'], 'reasoningUsage'> {
  if (!left && !right) return {};
  return { reasoningUsage: {
    outputTokens: addTokenCount(left?.outputTokens ?? 0, right?.outputTokens ?? 0),
    reportedCallCount: addTokenCount(left?.reportedCallCount ?? 0, right?.reportedCallCount ?? 0),
    complete: false,
  } };
}

export function combineTokenUsage(
  own: SessionProjection['tokenUsage'],
  descendant: SessionProjection['tokenUsage'],
): SessionProjection['tokenUsage'] {
  return recomputeCacheAggregate({
    ...own,
    ...combinedReasoningUsage(own.reasoningUsage, descendant.reasoningUsage),
    providerCallCount: addTokenCount(own.providerCallCount, descendant.providerCallCount),
    reportedCallCount: addTokenCount(own.reportedCallCount, descendant.reportedCallCount),
    inputTokens: addTokenCount(own.inputTokens, descendant.inputTokens),
    outputTokens: addTokenCount(own.outputTokens, descendant.outputTokens),
    cacheReadInputTokens: addTokenCount(own.cacheReadInputTokens, descendant.cacheReadInputTokens),
    cacheMissInputTokens: addTokenCount(own.cacheMissInputTokens, descendant.cacheMissInputTokens),
  });
}

export function runInputTitle(message: { content: string; filesystemReferences: ReadonlyArray<{ displayName: string }> }) {
  return message.content.trim() ? message.content : message.filesystemReferences.map(ref => ref.displayName).join(', ');
}

/** Replay compact receipts without loading child prompts, outputs or execution state. */
export function providerUsageFromEvents(read: import('@achbit/protocol').ProviderUsageRead): SessionProjection['tokenUsage'] {
  let usage = emptySessionState(read.sessionId).tokenUsage;
  const completed = new Set<string>(), reported = new Set<string>();
  let previous = 0;
  for (const event of read.events) {
    if (event.sessionId !== read.sessionId) throw new Error('session_event_identity_mismatch');
    if (event.sequence <= previous || event.sequence > read.revision) throw new Error('provider_usage_sequence_invalid');
    previous = event.sequence;
    const requestId = event.payload.providerRequestId;
    if (event.type === 'provider.turn.settled') {
      if (completed.has(requestId)) throw new Error('provider_turn_completion_duplicate');
      completed.add(requestId);
      usage = withProviderCompletion(usage);
    } else {
      if (!completed.has(requestId)) throw new Error('provider_turn_missing');
      if (reported.has(requestId)) throw new Error('provider_usage_duplicate');
      reported.add(requestId);
      usage = withProviderUsage(usage, event.payload);
    }
  }
  return usage;
}

function recomputeCacheAggregate<T extends SessionProjection['tokenUsage']>(usage: T): T {
  const cacheAvailable = usage.reportedCallCount > 0;
  return {
    ...usage,
    ...(usage.reasoningUsage ? { reasoningUsage: { ...usage.reasoningUsage,
      complete: usage.providerCallCount > 0 && usage.reasoningUsage.reportedCallCount === usage.providerCallCount } } : {}),
    cacheAvailable,
    cacheComplete: usage.providerCallCount > 0
      && usage.reportedCallCount === usage.providerCallCount,
    cacheHitRatio: cacheAvailable && usage.inputTokens > 0
      ? usage.cacheReadInputTokens / usage.inputTokens
      : null,
  };
}

function addTokenCount(left: number, right: number): number {
  const total = left + right;
  if (!Number.isSafeInteger(total)) throw new Error('token_usage_overflow');
  return total;
}

function projectFileChanges(record: ToolExecutionRecord): Pick<NonNullable<ActivityProjection['tool']>, 'fileChanges'> {
  if (!('output' in record) || !record.output || typeof record.output !== 'object' || Array.isArray(record.output)) return {};
  const changes = (record.output as Record<string, unknown>).fileChanges;
  if (changes === undefined) return {};
  if (!Array.isArray(changes) || changes.some((change) => {
    if (!change || typeof change !== 'object' || Array.isArray(change)) return true;
    return typeof change.workspaceId !== 'string' || !change.workspaceId.trim() || change.workspaceId !== record.preparedEffect.workspaceId
      || typeof change.path !== 'string' || !change.path.trim() || !['create', 'modify', 'delete'].includes(String(change.kind))
      || ![change.before, change.after].every((side) => side && typeof side === 'object' && !Array.isArray(side)
        && typeof side.exists === 'boolean'
        && (side.sizeBytes === undefined || isNaturalSafeInteger(side.sizeBytes))
        && (side.contentRef === undefined || typeof side.contentRef === 'string' && Boolean(side.contentRef.trim()))
        && (side.error === undefined || typeof side.error === 'string' && Boolean(side.error.trim()))
        && (!side.exists || typeof side.contentRef === 'string' || typeof side.error === 'string'))
      || (change.kind === 'create' && (change.before?.exists !== false || change.after?.exists !== true))
      || (change.kind === 'delete' && (change.before?.exists !== true || change.after?.exists !== false))
      || (change.kind === 'modify' && (change.before?.exists !== true || change.after?.exists !== true));
  })) throw new ToolDetailProjectionError('kernel_file_changes_invalid');
  return { fileChanges: changes.map(({ workspaceId, path, kind, before, after }) => ({
    workspaceId, path, kind,
    before: projectFileChangeSide(before), after: projectFileChangeSide(after),
  })) };
}

function projectFileChangeSide({ exists, contentRef, sizeBytes, error }: import('@achbit/protocol').FileChangeSide) {
  return { exists, ...(contentRef === undefined ? {} : { contentRef }),
    ...(sizeBytes === undefined ? {} : { sizeBytes }), ...(error === undefined ? {} : { error }) };
}
