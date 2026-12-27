import type { ProjectDeliveryMode } from '../collaboration.js';
import { SESSION_EVENT_VERSION, type JsonObject } from './versions.js';
import type { CollaborationRole, SessionMode, HostWindowBinding, MessageFeedback, ExecutionPlan } from './commands.js';
import type { AgentCapabilities, AgentTaskResult, AgentSettings, AgentContext } from './agents.js';
import type { UserSettings } from '../userSettings.js';
import type { LocalAgentError, ProviderAttemptFact, RunTimingFact, RunFailureSnapshot } from './diagnostics.js';
import type { SessionModelSettings, ProviderContinuation, BranchOrigin } from './projections.js';
import type { AgentRecipe } from '../agentRecipe.js';
import type { WorkspaceBindingDisplay, FilesystemReference, PluginSelectionInput, GuidanceReference } from './catalog.js';
import type { PreparedRequestToolView, RunRuntimeSnapshot } from './runtime.js';
import type {
  ModelInteractionRequest, ProviderTurnSettlement, ProviderTokenUsage, RunSettlement,
  RunRuntimeReleaseReceipt,
} from './turns.js';
import type { PlanAuthority, ToolInputRejection, ProcessWaitState, ManagedProcessSnapshot, ToolExecutionRecord } from './kernel.js';
import type { TodoItem, ContextCompactionRequestPayload, ContextCompactedPayload, ContextCompositionReceipt } from './context.js';
import type { EffectPreview } from './authority.js';
import type { ShellAuthorizationScope } from '../permissions.js';


interface SessionEventBase {
  schemaVersion: typeof SESSION_EVENT_VERSION;
  eventId: string;
  sessionId: string;
  sequence: number;
  occurredAt: string;
}

interface ProjectMailDelivery {
  sourceMemberId: string;
  sourceMemberName?: string;
  deliveryId: string;
  messageId: string;
  replyTo?: string;
  senderAwaitingReply?: true;
  inboxWake?: true;
  deliveryMode?: ProjectDeliveryMode;
  reviewStatus?: string;
  messageType?: string;
  resultRef?: { taskId: string; attemptId: string };
  outcome?: string;
  replyMessageId?: string;
  tags?: string[];
}

type ReceivedAgentMessage = { text: string } & (
  | ({ sourceSessionId: string } & Partial<Record<keyof ProjectMailDelivery, never>>)
  | ({ sourceSessionId?: never } & ProjectMailDelivery)
);

export type SessionEvent =
  | (SessionEventBase & { type: 'session.collaboration.updated'; payload: { commandId: string; role: CollaborationRole } })
  | (SessionEventBase & { type: 'session.mode.updated'; payload: { commandId: string; mode: SessionMode } })
  | (SessionEventBase & { type: 'artifacts.presented'; runId: string; callId: string; payload: {
      providerCallId: string;
      items: Array<{ artifactId: string; label: string; deliveryId: string }>;
    } })
  | (SessionEventBase & { type: 'agent.task.created'; runId: string; callId: string; payload: {
      taskId: string; agentSessionId: string; helperId?: string; capabilities: AgentCapabilities; createsAgent: boolean; displayName: string; text: string; delivery: 'wait' | 'async';
    } })
  | (SessionEventBase & { type: 'agent.task.started'; runId: string; payload: { taskId: string; childRunId: string } })
  | (SessionEventBase & { type: 'agent.task.completed'; runId: string; payload: { taskId: string; result: AgentTaskResult } })
  | (SessionEventBase & { type: 'agent.closed'; payload: { agentSessionId: string } })
  | (SessionEventBase & { type: 'agent.capacity.settled'; runId: string; callId: string; payload: { approvalId: string; result: JsonObject } })
  | (SessionEventBase & { type: 'agent.control.completed'; runId: string; callId: string; payload: { providerCallId: string; operation: JsonObject; result: JsonObject } })
  | (SessionEventBase & { type: 'agent.message.received'; runId: string; payload: ReceivedAgentMessage })
  | (SessionEventBase & { type: 'session.control.completed'; runId: string; callId: string; payload: { providerCallId: string; operation: JsonObject; result: JsonObject } })
  | (SessionEventBase & { type: 'wake.scheduled'; runId: string; payload: { scheduleId: string; dueAt: number; text: string } })
  | (SessionEventBase & { type: 'wake.cancelled'; runId: string; payload: { scheduleId: string } })
  | (SessionEventBase & { type: 'wake.triggered'; runId: string; payload: { scheduleId: string; text: string } })
  | (SessionEventBase & { type: 'session.permissions.updated'; payload: { commandId: string; patches: UserSettings } })
  | (SessionEventBase & { type: 'session.subagent-settings.updated'; payload: { commandId: string; settings: AgentSettings } })
  | (SessionEventBase & { type: 'approval.revoked'; runId: string; payload: { commandId: string; authorityId: string } })
  | (SessionEventBase & { type: 'approval.reviewed'; runId: string; callId: string; payload: { approvalId: string; providerRequestId: string; decision: 'allow' | 'deny' | 'ask'; reason: string; error?: LocalAgentError } })
  | (SessionEventBase & { type: 'provider.attempt.updated'; runId: string; payload: ProviderAttemptFact })
  | (SessionEventBase & { type: 'run.timing.updated'; runId: string; payload: RunTimingFact })
  | (SessionEventBase & { type: 'run.failure.recorded'; runId: string; payload: RunFailureSnapshot })
  | (SessionEventBase & {
      type: 'conversation.revised';
      payload: { commandId: string; messageId: string; fromSequence: number; throughSequence: number };
    })
  | (SessionEventBase & {
      type: 'session.model-settings.updated';
      payload: { commandId: string; settings: SessionModelSettings };
    })
  | (SessionEventBase & {
      type: 'session.created';
      payload: {
        subagentSettings?: AgentSettings;
        recipe?: AgentRecipe;
        agentContext?: AgentContext;
        displayTitle: string;
        workspaceBindings: WorkspaceBindingDisplay[];
        profileId?: string;
      };
    })
  | (SessionEventBase & { type: 'session.workspaces.updated'; payload: {
      commandId: string; baseBindings: WorkspaceBindingDisplay[]; workspaceBindings: WorkspaceBindingDisplay[];
    } })
  | (SessionEventBase & {
      type: 'session.directory-index.attached';
      payload: { workspaceBinding: WorkspaceBindingDisplay; commandId: string };
    })
  | (SessionEventBase & {
      type: 'session.directory-index.detached';
      payload: { workspaceId: string; commandId: string };
    })
  | (SessionEventBase & {
      type: 'input.queued';
      runId: string;
      payload: {
        interactionId?: string;
        commandId: string;
        messageId: string;
        text: string;
        filesystemReferences?: FilesystemReference[];
        pluginSelections?: PluginSelectionInput[];
      guidanceReferences?: GuidanceReference[];
      };
    })
  | (SessionEventBase & {
      type: 'input.accepted';
      payload: {
        commandId: string;
        messageId: string;
        text: string;
        pluginSelections?: PluginSelectionInput[];
      guidanceReferences?: GuidanceReference[];
      };
    })
  | (SessionEventBase & {
      type: 'run.host.rebound';
      runId: string;
      payload: { commandId: string; previousBinding: HostWindowBinding; hostBinding: HostWindowBinding; toolView: PreparedRequestToolView };
    })
  | (SessionEventBase & {
      type: 'run.tools.prepared';
      runId: string;
      payload: { toolView: PreparedRequestToolView };
    })
  | (SessionEventBase & {
      type: 'run.started';
      runId: string;
      payload: {
        inputMessageId: string;
        workspaceBindings: WorkspaceBindingDisplay[];
        runtimeSnapshot: RunRuntimeSnapshot;
        continuation?: ProviderContinuation;
        /** A new run after an explicit stop for reassessment, never a replay of the old executor. */
        reassessedRunId?: string;
        /** New model context only; earlier conversation facts remain in this Session. */
        contextStart?: { historyThroughSequence: number; previousProfileId: string };
      };
    })
  | (SessionEventBase & {
      type: 'message.committed';
      runId: string;
      callId?: string;
      payload: {
        branchOrigin?: BranchOrigin;
        messageId: string;
        role: 'assistant';
        content: string;
        filesystemReferences?: FilesystemReference[];
        pluginSelections?: PluginSelectionInput[];
      guidanceReferences?: GuidanceReference[];
        providerRequestId: string;
      };
    })
  | (SessionEventBase & {
      type: 'message.committed';
      runId?: string;
      callId?: string;
      payload: {
        branchOrigin?: BranchOrigin;
        messageId: string;
        role: 'user' | 'tool' | 'system';
        /** Parent task that issued this native agent input. */
        assignmentTaskId?: string;
        content: string;
        filesystemReferences?: FilesystemReference[];
        pluginSelections?: PluginSelectionInput[];
      guidanceReferences?: GuidanceReference[];
      };
    })
  | (SessionEventBase & {
      type: 'message.feedback.updated';
      payload: {
        commandId: string;
        messageId: string;
        feedback: MessageFeedback | null;
      };
    })
  | (SessionEventBase & {
      type: 'narrative.committed';
      runId: string;
      payload: { narrativeId: string; content: string; providerRequestId: string };
    })
  | (SessionEventBase & {
      type: 'interaction.requested';
      runId: string;
      callId: string;
      payload: ModelInteractionRequest & { interactionId: string; providerCallId: string };
    })
  | (SessionEventBase & {
      type: 'interaction.resolved';
      runId: string;
      payload: { interactionId: string; commandId: string; response: string };
    })
  | (SessionEventBase & { type: 'plan.review.requested'; runId: string; callId: string;
      payload: { planId: string; revision: number; providerRequestId: string } })
  | (SessionEventBase & { type: 'plan.reviewed'; runId: string; callId: string;
      payload: { planId: string; revision: number; providerRequestId: string; decision: 'allow' | 'deny' | 'ask'; reason: string; error?: LocalAgentError } })
  | (SessionEventBase & {
      type: 'plan.published';
      runId: string;
      callId: string;
      payload: ExecutionPlan & { providerCallId: string };
    })
  | (SessionEventBase & {
      type: 'plan.confirmed';
      runId: string;
      callId: string;
      payload: {
        planId: string;
        revision: number;
        commandId: string;
        decisionId: string;
        source?: 'user' | 'agent' | 'parent' | 'sessionWorkdir';
        authorities: PlanAuthority[];
      };
    })
  | (SessionEventBase & {
      type: 'plan.revision.requested';
      runId: string;
      callId: string;
      payload: { planId: string; revision: number; commandId: string; text: string };
    })
  | (SessionEventBase & {
      type: 'plan.superseded';
      runId: string;
      payload: {
        planId: string;
        revision: number;
        supersededByPlanId: string;
        supersededByRevision: number;
      };
    })
  | (SessionEventBase & {
      type: 'plan.cancelled';
      runId: string;
      callId: string;
      payload: { planId: string; revision: number; commandId: string };
    })
  | (SessionEventBase & {
      type: 'plan.invalidated';
      runId: string;
      payload: { planId: string; revision: number; reason: string; sourceFactRef: string };
    })
  | (SessionEventBase & {
      type: 'todo.updated';
      runId: string;
      callId?: string;
      payload: {
        providerCallId?: string;
        revision: number;
        items: TodoItem[];
      };
    })
  | (SessionEventBase & {
      type: 'tool.requested';
      runId: string;
      callId: string;
      payload: {
        providerCallId: string;
        attemptId: string;
        toolName: string;
        input: JsonObject;
      };
    })
  | (SessionEventBase & {
      type: 'tool.started';
      runId: string;
      callId: string;
      payload: { attemptId: string; startedAt: string };
    })
  | (SessionEventBase & {
      type: 'approval.requested';
      runId: string;
      callId: string;
      payload: { approvalId: string; preview: EffectPreview };
    })
  | (SessionEventBase & {
      type: 'approval.resolved';
      runId: string;
      callId: string;
      payload: {
        approvalId: string;
        commandId: string;
        decision: 'allow' | 'deny';
        authorityId: string;
        source?: 'user' | 'agent';
        reason?: string;
        authorizationScope?: ShellAuthorizationScope;
      };
    })
  | (SessionEventBase & {
      type: 'tool.input-rejected';
      runId: string;
      callId: string;
      payload: { rejection: ToolInputRejection };
    })
  | (SessionEventBase & {
      type: 'tool.not-executed';
      runId: string;
      callId: string;
      /** Session knows that this call never entered effect execution. */
      payload: { attemptId: string; reason: 'cancelled' | 'dependencyFailed' | 'dependencyPending' | 'approvalRequired'; predecessorCallId?: string };
    })
  | (SessionEventBase & {
      type: 'tool.interrupted';
      runId: string;
      callId: string;
      /** Session disposition after runtime release; it does not assert a Kernel effect outcome. */
      payload: { attemptId: string; error: LocalAgentError };
    })
  | (SessionEventBase & {
      type: 'process.wait.changed';
      runId: string;
      payload: ProcessWaitState;
    })
  | (SessionEventBase & {
      type: 'process.updated';
      runId: string;
      callId: string;
      payload: { job: ManagedProcessSnapshot };
    })
  | (SessionEventBase & {
      type: 'tool.completed';
      runId: string;
      callId: string;
      payload: { record: ToolExecutionRecord };
    })
  | (SessionEventBase & {
      type: 'session.plugins.requested';
      runId: string;
      callId: string;
      /** Ordered directory bindings captured for preparation, not every addressable file reference. */
      payload: { providerRequestId: string; providerCallId: string; pluginUris: string[]; workspaceBindingIds: string[] };
    })
  | (SessionEventBase & {
      type: 'session.plugins.preparing';
      runId: string;
      callId: string;
      /** Beyond this point a missing receipt cannot prove non-execution. */
      payload: Record<string, never>;
    })
  | (SessionEventBase & {
      type: 'session.plugins.failed';
      runId: string;
      callId: string;
      payload: { outcome: 'failed' | 'notExecuted' | 'indeterminate'; error: LocalAgentError };
    })
  | (SessionEventBase & {
      type: 'session.plugins.activated';
      runId: string;
      callId: string;
      payload: { providerCallId: string; pluginUris: string[]; kernelCatalogSnapshotRef: string };
    })
  | (SessionEventBase & {
      type: 'session.control.rejected';
      runId: string;
      callId: string;
      payload: {
        providerCallId: string;
        toolName: string;
        input: JsonObject;
        error: LocalAgentError;
      };
    })
  | (SessionEventBase & {
      type: 'context.compaction.scheduled';
      payload: { compactionId: string; requestedBySessionId: string; focus?: string };
    })
  | (SessionEventBase & {
      type: 'context.compaction.requested';
      runId: string;
      payload: ContextCompactionRequestPayload;
    })
  | (SessionEventBase & {
      type: 'context.compacted';
      runId: string;
      payload: ContextCompactedPayload;
    })
  | (SessionEventBase & {
      type: 'context.composed';
      runId: string;
      payload: ContextCompositionReceipt;
    })
  | (SessionEventBase & {
      type: 'provider.turn.settled';
      runId: string;
      payload: ProviderTurnSettlement;
    })
  | (SessionEventBase & {
      type: 'context.updated';
      runId: string;
      payload: ProviderTokenUsage & { providerRequestId: string; providerRuntimeRef: string };
    })
  | (SessionEventBase & {
      type: 'run.waiting';
      runId: string;
      payload: { reason: 'approval' | 'userInput' | 'plan'; detail?: string };
    })
  | (SessionEventBase & {
      type: 'run.finishing';
      runId: string;
      payload: RunSettlement;
    })
  | (SessionEventBase & {
      type: 'run.runtime.released';
      runId: string;
      payload: RunRuntimeReleaseReceipt;
    })
  | (SessionEventBase & {
      type: 'run.runtime.release_failed';
      runId: string;
      payload: {
        runRuntimeSnapshotRef: string;
        extensionGenerationRef: string;
        kernelCatalogSnapshotRef: string;
        providerRuntimeRef: string;
        error: LocalAgentError;
      };
    })
  | (SessionEventBase & {
      type: 'run.settled';
      runId: string;
      payload: RunSettlement;
    });

export type NewSessionEvent = SessionEvent extends infer Event
  ? Event extends SessionEvent
    ? Omit<Event, 'schemaVersion' | 'eventId' | 'sequence' | 'occurredAt'>
    : never
  : never;
