import type { FilesystemReference, PluginSelectionInput, GuidanceReference, WorkspaceBindingDisplay } from './catalog.js';
import type { MessageFeedback, ExecutionPlan, SessionMode, CollaborationRole, HostWindowBinding } from './commands.js';
import type { ModelInteractionRequest, ContextUsageProjection, TokenUsageProjection, TokenUsageRoundProjection } from './turns.js';
import type { EffectPreview, ShellAuthorizationProjection } from './authority.js';
import { type JsonObject, SESSION_PROJECTION_VERSION } from './versions.js';
import type { LocalAgentError, RunTimingFact, ProviderAttemptFact, RunFailureSnapshot } from './diagnostics.js';
import type { LlmReasoningEffort, LlmThinkingMode } from '../llm.js';
import type { ToolInputRejection, ProcessActivityProjection } from './kernel.js';
import type { AgentSettings, AgentContext, AgentTaskProjection, AgentChildProjection, PendingAgentDecision } from './agents.js';
import type { AgentRecipe } from '../agentRecipe.js';
import type { UserSettings } from '../userSettings.js';
import type { TodoListProjection, ContextCompositionProjection } from './context.js';


export interface SourceReferences {
  citations: Array<{ url: string; title: string }>;
  unresolved: boolean;
}

/** Copied evidence in an independent conversation. It conveys no live authority. */
export interface BranchOrigin {
  sessionId: string;
  sequence: number;
  messageId: string;
  tip: boolean;
  question?: string;
  choice?: string;
}

interface ProjectionMessageBase {
  branchOrigin?: BranchOrigin;
  /** Internal task identity for an ordinary subagent assignment. */
  assignmentTaskId?: string;
  publicationKind?: 'progress'|'acceptance';
  messageId: string;
  /** User inputs only: the input.accepted command joined to this committed message by messageId. */
  commandId?: string;
  content: string;
  /** Session-derived citation display. Original Provider text remains in content. */
  displayContent?: string;
  sourceReferences?: SourceReferences;
  filesystemReferences: FilesystemReference[];
  pluginSelections: PluginSelectionInput[];
  guidanceReferences?: GuidanceReference[];
  feedback: MessageFeedback | null;
  sequence: number;
  createdAt: string;
  /** Derived from the matching input command and resolved interaction in the Session journal. */
  replyToInteraction?: { interactionId: string; prompt: string };
}

export type ProjectionMessage = ProjectionMessageBase & (
  | {
      role: 'assistant';
      runId: string;
      providerRequestId: string;
    }
  | {
      role: 'user' | 'tool' | 'system';
      runId?: string;
      providerRequestId?: never;
    }
);

export interface NarrativeProjection {
  narrativeId: string;
  runId: string;
  providerRequestId: string;
  content: string;
  displayContent?: string;
  sourceReferences?: SourceReferences;
  sequence: number;
  createdAt: string;
}

export type SessionTimelineItem =
  | {
      kind: 'message';
      timelineId: string;
      sequence: number;
      messageId: string;
      /** Required for assistant text; absent for user messages. */
      streamId?: string;
      outputIndex?: number;
    }
  | {
      kind: 'narrative';
      timelineId: string;
      sequence: number;
      providerRequestId: string;
      narrativeId: string;
      streamId: string;
      outputIndex?: number;
    }
  | {
      kind: 'plan';
      timelineId: string;
      sequence: number;
      providerRequestId: string;
      planId: string;
      revision: number;
    }
  | {
      kind: 'toolGroup';
      timelineId: string;
      sequence: number;
      providerRequestId?: string;
      activityIds: string[];
    };

export interface InteractionProjection extends ModelInteractionRequest {
  status: 'pending' | 'answered' | 'closed';
  response?: string;
  interactionId: string;
  runId: string;
  callId: string;
  sequence: number;
  createdAt: string;
}

export interface ApprovalProjection {
  approvalId: string;
  runId: string;
  callId: string;
  preview: EffectPreview;
  sequence: number;
  createdAt: string;
}

export type AssistantDraftBlockProjection =
  | {
      kind: 'narrative' | 'finalMessage' | 'message';
      content: string;
      /** Stable prefix while a Provider citation is awaiting its final annotations. */
      displayContent?: string;
      /** Opaque Session-owned identity shared with the committed timeline text. */
      streamId: string;
      /** Present only when the Provider supplied a native output index. */
      outputIndex?: number;
    }
  | {
      outputIndex: number;
      kind: 'providerHosted';
      providerCallId: string;
      providerToolType: 'web_search';
      status: 'completed' | 'failed';
      /** Present only when supplied by the Provider. */
      action?: JsonObject;
    };

/** Session-owned, non-durable presentation for the one Provider turn currently streaming. */
export interface AssistantDraftProjection {
  runId: string;
  turnId: string;
  providerAttemptId?: string;
  /** Session orders these blocks. An empty list can still carry Provider activity. */
  blocks: AssistantDraftBlockProjection[];
  activity?: ProviderActivityProjection;
  /** Display only; not a published plan or authority to execute. */
  planPreview?: PlanPreviewProjection;
}

export interface PlanPreviewProjection {
  callIndex: number;
  providerCallId: string;
  outputIndex?: number;
  title: string;
  summary: string;
  steps: string[];
  truncated: boolean;
}

export interface ProviderActivityProjection {
  purpose: 'agent' | 'contextCompaction' | 'approvalReview';
  phase: 'waitingResponse' | 'reasoning' | 'awaitingOutput' | 'generatingOutput';
  startedAt: string;
  lastContentAt?: string;
}

export type PlanProjectionStatus =
  | 'published'
  | 'revisionRequested'
  | 'confirmed'
  | 'superseded'
  | 'cancelled'
  | 'invalidated';

export interface PlanReviewProjection {
  providerRequestId: string;
  status: 'reviewing' | 'completed';
  decision?: 'allow' | 'deny' | 'ask';
  reason?: string;
  error?: LocalAgentError;
}

export interface PlanProjection extends ExecutionPlan {
  review?: PlanReviewProjection;
  runId: string;
  callId: string;
  status: PlanProjectionStatus;
  confirmationSource?: 'user' | 'agent' | 'parent' | 'sessionWorkdir';
  decisionId?: string;
  sequence: number;
  createdAt: string;
  updatedAt: string;
}

export interface PendingPlanProjection extends PlanProjection {
  status: 'published';
  responseMode: 'confirmReviseOrCancel';
}

export const RUN_PROJECTION_STATUSES = [
  'running',
  'waiting',
  'releasing',
  'releaseFailed',
  'completed',
  'failed',
  'cancelled',
  'indeterminate',
] as const;

export type RunProjectionStatus = typeof RUN_PROJECTION_STATUSES[number];

export interface ProviderContinuation { runId: string; providerRequestId: string; retryAt: number }

export interface RunProjection {
  /** Unavailable original execution binding, or an interrupted handoff awaiting recovery. */
  approvalRecovery?: 'reassess' | 'stop' | 'retry';
  continuation?: ProviderContinuation;
  /** Captured mode; a later Session selection does not change this run. */
  mode?: SessionMode;
  collaborationRole?: CollaborationRole;
  runId: string;
  /** Current GUI target, changed only by an explicit user rebind command. */
  hostBinding?: HostWindowBinding;
  profileId: string;
  /** Native file formats frozen by run.started; omission means none. */
  fileInputMediaTypes?: string[];
  reasoningEffort?: LlmReasoningEffort;
  thinking?: LlmThinkingMode;
  waitingReason?: 'approval' | 'userInput' | 'plan';
  /** Immutable effective directory set captured by run.started. */
  workspaceBindings: WorkspaceBindingDisplay[];
  status: RunProjectionStatus;
}

export interface ActivityProjection {
  activityId: string;
  kind: 'run' | 'tool' | 'providerHosted' | 'approval' | 'plan' | 'interaction' | 'agent';
  status:
    | 'active'
    | 'requested'
    | 'waiting'
    | 'completed'
    | 'denied'
    | 'rejected'
    | 'failed'
    | 'cancelled'
    | 'indeterminate';
  label: string;
  runId: string;
  callId?: string;
  sequence: number;
  startedAt?: string;
  /** Bounded live output, absent after settlement and never persisted in journal. */
  liveOutput?: ToolOutputProjection;
  tool?: ToolActivityProjection;
  approvalReview?: NonNullable<EffectPreview['review']>;
  inputRejection?: ToolInputRejection['error'];
  interruption?: LocalAgentError;
  notExecuted?: { reason: 'cancelled' | 'dependencyFailed' | 'dependencyPending' | 'approvalRequired'; predecessorCallId?: string };
  providerHosted?: ProviderHostedActivityProjection;
  agent?: { agentSessionId: string } & (
    { taskId: string; phase: 'started' | 'completed' }
    | { taskId?: never; phase: 'updated' }
  );
}

export interface ToolOutputProjection {
  stdout: string;
  stderr: string;
  stdoutBytes: number;
  stderrBytes: number;
  truncated: boolean;
}

export interface ProviderHostedActivityProjection {
  providerToolType: 'web_search';
  providerCallId: string;
  /** Present only when supplied by the Provider. */
  action?: JsonObject;
}

export interface ActivityResourceProjection {
  kind: 'workspacePath' | 'url' | 'logicalTarget';
  label: string;
  workspaceId?: string;
  logicalPath?: string;
  uri?: string;
}

/** Literal command targets for display; not a record of actual filesystem reads. */
export interface ShellCommandIntent {
  kind: 'read' | 'search';
  targets: string[];
  query?: string;
}

export interface ToolActivityProjection {
  /** Only completed cross-session reads. This is a navigation hint, never an access grant. */
  historyReference?: {sessionId: string; messageId?: string};
  recordId?: string;
  error?: LocalAgentError;
  /** Detail decoding failed; the execution status and original record are unchanged. */
  projectionError?: LocalAgentError;
  operation: string;
  resources: ActivityResourceProjection[];
  shell?: ShellActivityProjection;
  shellIntents?: ShellCommandIntent[];
  process?: ProcessActivityProjection;
  fileChanges?: FileChangeProjection[];
  computer?: ComputerActivityProjection;
}

/** Historical tool facts. Reading these observations never resumes desktop control. */
export interface ComputerActivityProjection {
  action: string;
  input: JsonObject;
  app?: string;
  window?: JsonObject;
  page?: JsonObject;
  dispatched?: boolean;
  observation?: {
    observationId?: string;
    artifactIds: string[];
    interface?: JsonObject;
  };
  inputObservation?: {
    observationId: string;
    artifactIds: string[];
    element?: JsonObject;
  };
  result?: JsonObject;
}

export interface FileChangeSide {
  exists: boolean;
  contentRef?: string;
  sizeBytes?: number;
  error?: string;
}
export interface FileChangeProjection {
  workspaceId: string;
  path: string;
  kind: 'create' | 'modify' | 'delete';
  before: FileChangeSide;
  after: FileChangeSide;
}

export interface ShellActivityProjection {
  host?: import('../hostShellReceipt.js').HostShellReceipt;
  sandbox?: import('../sandboxDiagnostic.js').SandboxDiagnostic;
  command: string;
  cwd: string;
  executionScope: 'workspace' | 'host';
  terminal: boolean;
  result?: ShellActivityResultProjection;
}

export interface ShellActivityResultProjection {
  stdout: string;
  stderr: string;
  exitCode: number | null;
  success: boolean;
  timedOut: boolean;
  truncated: boolean;
  capturedBytes: number;
  durationMs: number;
  environment: ShellExecutionEnvironmentProjection;
}

export interface ShellExecutionEnvironmentProjection {
  shell: string;
  interactive: boolean;
  executionScope: 'workspace' | 'host';
  terminal: boolean;
  /** Diagnostic recorded by the producer, preserved verbatim when reading history. */
  pathSource: string;
  /** Recorded diagnostic, not an authorization for a later invocation. */
  writeScope: string;
  homeWritable: boolean;
  networkAccess: boolean;
}

export interface ArtifactProjection {
  artifactId: string;
  label: string;
  sessionId: string;
  runId: string;
  callId: string;
  recordId: string;
  contentType: string;
  contentMode: 'fixed' | 'live';
  /** Kernel-observed content modification, when available. */
  modifiedAt?: string;
  resourceKey?: string;
  createdAt: string;
  sourcePage?: JsonObject;
  workspaceId?: string;
  logicalPath?: string;
  uri?: string;
}

export interface DeliverableProjection extends ArtifactProjection {
  deliveryId: string;
  presentationRunId: string;
  presentedAt: string;
  updatedAt: string;
  sequence: number;
}

export interface SessionDisplayProjection {
  creationTitle: string;
}

export interface SessionModelSettings {
  profileId: string;
  reasoningEffortOverride: LlmReasoningEffort | null;
}

export interface QueuedInputProjection {
  interactionId?: string;
  commandId: string;
  messageId: string;
  runId: string;
  text: string;
  filesystemReferences: FilesystemReference[];
  pluginSelections: PluginSelectionInput[];
  guidanceReferences?: GuidanceReference[];
  sequence: number;
  createdAt: string;
  /** A terminal run retains unconsumed input visibly without starting another run. */
  status: 'queued' | 'notApplied';
}

export interface SessionProjection {
  /** Saved selection for the next run. */
  mode?: SessionMode;
  collaborationRole?: CollaborationRole;
  contextHandoff?: { runId: string; historyThroughSequence: number; previousProfileId: string; profileId: string; status: 'reading' | 'ready' };
  /** This Session’s saved selection for future runs. An in-flight run retains its separate snapshot. */
  subagentSettings?: AgentSettings;
  recipe?: AgentRecipe;
  agentContext?: AgentContext;
  agentTasks?: AgentTaskProjection[];
  agentChildren?: AgentChildProjection[];
  pendingAgentDecisions?: PendingAgentDecision[];
  permissionOverrides: UserSettings;
  effectivePermissions: UserSettings | null;
  shellAuthorizations: ShellAuthorizationProjection[];
  runTimings?: Array<RunTimingFact & { runId: string }>;
  providerAttempts?: Array<ProviderAttemptFact & { runId: string; updatedAt: string }>;
  failureSnapshot?: RunFailureSnapshot;
  modelSettings: SessionModelSettings | null;
  schemaVersion: typeof SESSION_PROJECTION_VERSION;
  sessionId: string;
  revision: number;
  display: SessionDisplayProjection;
  /** Current effective set: immutable creation bindings plus attached directory indexes. */
  workspaceBindings: WorkspaceBindingDisplay[];
  /** Session-private directory indexes that the user may detach for future runs. */
  sessionDirectoryIndexes: WorkspaceBindingDisplay[];
  messages: ProjectionMessage[];
  queuedInputs: QueuedInputProjection[];
  narratives: NarrativeProjection[];
  /** Session-owned semantic transcript order. Shells render this list without re-sorting it. */
  timeline: SessionTimelineItem[];
  assistantDraft: AssistantDraftProjection | null;
  interactions: InteractionProjection[];
  /** Current reply target, derived from interactions. Only run.status indicates whether the Loop waits. */
  pendingInteraction: InteractionProjection | null;
  /** All open decisions; pendingApproval is the first item for sequential presentation. */
  pendingApprovals?: ApprovalProjection[];
  pendingApproval: ApprovalProjection | null;
  plans: PlanProjection[];
  activePlanRef: { planId: string; revision: number } | null;
  pendingPlan: PendingPlanProjection | null;
  todoList: TodoListProjection | null;
  contextUsage: ContextUsageProjection | null;
  /** Composition for the displayed Agent usage plus the latest composition; history is read on demand. */
  contextCompositions: ContextCompositionProjection[];
  /** Usage incurred by this Session alone; run history and current context keep this scope. */
  tokenUsage: TokenUsageProjection;
  /** Usage incurred by this Session and every descendant Agent Session, including closed history. */
  totalTokenUsage: TokenUsageProjection;
  tokenUsageHistory: TokenUsageRoundProjection[];
  run: RunProjection | null;
  activities: ActivityProjection[];
  fileChangeRounds?: Array<{ runId: string; recordIds: string[] }>;
  artifacts: ArtifactProjection[];
  deliverables: DeliverableProjection[];
  terminalError: LocalAgentError | null;
}
