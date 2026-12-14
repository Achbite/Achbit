import type { SessionEvent, NewSessionEvent } from './events.js';
import type { AgentTaskResult, AgentSettings, AgentContext } from './agents.js';
import type { EffectPreview } from './authority.js';
import type { ToolExecutionRecord, ManagedProcessSnapshot } from './kernel.js';
import type { WorkspaceBindingDisplay } from './catalog.js';
import type { SessionProjection, ArtifactProjection, ActivityProjection } from './projections.js';
import type { OverviewFact, TranscriptFacts } from './reading.js';
import type { ContextCompositionProjection } from './context.js';
import type { ConversationCommand, CommandReply } from './commands.js';
import type { AgentRecipe } from '../agentRecipe.js';
import type { RunRuntimeSnapshot } from './runtime.js';


type RunLifecycleEventFields<Event extends SessionEvent, Field extends keyof Event['payload'] = never> =
  Omit<Event, 'schemaVersion' | 'eventId' | 'occurredAt' | 'payload'>
  & { payload: Pick<Event['payload'], Field> };

/** Read-only field projection of journal facts, never a separately stored status. */
export type RunLifecycleEvent =
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'run.started' }>>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'run.waiting' }>, 'reason'>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'run.finishing' }>>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'run.runtime.release_failed' }>>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'run.runtime.released' }>>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'run.settled' }>, 'outcome'>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'interaction.requested' }>, 'interactionId' | 'mode'>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'interaction.resolved' }>, 'interactionId'>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'plan.published' }>, 'planId' | 'revision'>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'plan.review.requested' }>, 'planId' | 'revision'>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'plan.confirmed' }>, 'planId' | 'revision'>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'plan.revision.requested' }>, 'planId' | 'revision'>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'plan.cancelled' }>, 'planId' | 'revision'>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'plan.invalidated' }>, 'planId' | 'revision'>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'approval.requested' }>, 'approvalId'>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'approval.resolved' }>, 'approvalId' | 'decision' | 'authorizationScope' | 'authorityId'>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'approval.revoked' }>, 'authorityId'>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'tool.completed' }>>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'tool.input-rejected' }>>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'tool.not-executed' }>>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'session.permissions.updated' }>>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'conversation.revised' }>, 'fromSequence' | 'throughSequence'>;

export interface RunLifecycleCursor { sessionId: string; after: number }

export interface RunLifecycleRead {
  sessionId: string;
  /** Latest journal sequence, including events omitted from the field projection. */
  revision: number;
  events: RunLifecycleEvent[];
}

/** Field projection only: child ownership survives conversation edits. */
export type AgentLifecycleEvent =
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'session.created' }>, 'agentContext'>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'agent.task.created' }>,
      'taskId' | 'agentSessionId' | 'capabilities' | 'createsAgent' | 'displayName' | 'delivery' | 'helperId'>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'agent.task.started' }>, 'taskId' | 'childRunId'>
  | (RunLifecycleEventFields<Extract<SessionEvent, { type: 'agent.task.completed' }>, 'taskId'>
      & { payload: { result: Pick<AgentTaskResult, 'outcome'> } })
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'agent.closed' }>, 'agentSessionId'>;

export interface AgentLifecycleRead {
  sessionId: string;
  revision: number;
  events: AgentLifecycleEvent[];
}

/** Compact persisted receipts; aggregation remains owned by Session. */
export type ProviderUsageEvent =
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'provider.turn.settled' }>, 'providerRequestId'>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'context.updated' }>, keyof Extract<SessionEvent, { type: 'context.updated' }>['payload']>;

export interface ProviderUsageRead {
  sessionId: string;
  revision: number;
  events: ProviderUsageEvent[];
}

/** Resource reads project journal fields before transport; Session still owns their lifecycle. */
export type ResourceJournalEvent =
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'session.created' }>, 'workspaceBindings'>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'session.workspaces.updated' }>, 'baseBindings' | 'workspaceBindings'>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'session.directory-index.attached' }>, 'workspaceBinding'>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'session.directory-index.detached' }>, 'workspaceId'>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'message.committed' }>, 'filesystemReferences'>
  | (RunLifecycleEventFields<Extract<SessionEvent, { type: 'approval.requested' }>, 'approvalId'>
      & { payload: { preview: Pick<EffectPreview, 'summary' | 'authorizationContext'> } })
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'approval.resolved' }>, 'approvalId' | 'decision' | 'authorizationScope' | 'authorityId'>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'approval.revoked' }>, 'authorityId'>
  | (RunLifecycleEventFields<Extract<SessionEvent, { type: 'tool.completed' }>> & { payload: { record?: ToolExecutionRecord } })
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'tool.input-rejected' | 'tool.not-executed' }>>
  | (RunLifecycleEventFields<Extract<SessionEvent, { type: 'process.updated' }>> & { payload: { job: Pick<ManagedProcessSnapshot, 'callId'> } })
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'run.settled' }>>
  | RunLifecycleEventFields<Extract<SessionEvent, { type: 'conversation.revised' }>, 'fromSequence' | 'throughSequence'>;

export interface ResourceJournalRead {
  sessionId: string;
  revision: number;
  events: ResourceJournalEvent[];
}

export interface SessionResourceProjection {
  sessionId: string;
  revision: number;
  baseWorkspaceBindings: WorkspaceBindingDisplay[];
  workspaceBindings: WorkspaceBindingDisplay[];
  messages: Array<Pick<SessionProjection['messages'][number], 'filesystemReferences'>>;
  shellAuthorizations: SessionProjection['shellAuthorizations'];
  artifacts: ArtifactProjection[];
  activities: Array<{ tool: Pick<NonNullable<ActivityProjection['tool']>, 'recordId' | 'fileChanges'> }>;
}

export interface JournalPort {
  append(event: NewSessionEvent): Promise<SessionEvent>;
  appendBatch(events: readonly NewSessionEvent[]): Promise<SessionEvent[]>;
  read(sessionId: string, afterSequence?: number): AsyncIterable<SessionEvent>;
  readRunLifecycle(sessionId: string, afterSequence?: number): Promise<RunLifecycleRead>;
  readRunLifecycles?(cursors: readonly RunLifecycleCursor[]): Promise<RunLifecycleRead[] | undefined>;
  readOverviewFacts(sessionId: string): Promise<{ sessionId: string; revision: number; events: OverviewFact[] }>;
  readRunInput(sessionId: string, startSequence: number): Promise<{ messageId: string; content: string; filesystemReferences: Array<{ displayName: string }> }>;
  readWindowPartitions(sessionId: string, usageSequence: number): Promise<Pick<ContextCompositionProjection, 'sequence' | 'partitions'>>;
  readTranscriptFacts(sessionId: string, around?: number, knownTip?: string): Promise<TranscriptFacts | null>;
  readAgentLifecycle(sessionId: string): Promise<AgentLifecycleRead>;
  readProviderUsage(sessionId: string): Promise<ProviderUsageRead>;
  readResources(sessionId: string, recordIds?: readonly string[]): Promise<ResourceJournalRead>;
}

export interface StoredCommand {
  command: ConversationCommand;
  reply: CommandReply;
}

export interface SessionCreationInput {
  /** Host-approved journal copy request, never supplied by model tools. */
  branch?: { sessionId: string; messageId: string; sequence: number; workspaces: Record<string, string>; deliveries?: Record<string, unknown> };
  subagentSettings?: AgentSettings;
  recipe?: AgentRecipe;
  agentContext?: AgentContext;
  sessionId: string;
  displayTitle: string;
  workspaceBindings: WorkspaceBindingDisplay[];
  profileId?: string;
}

/** Session journal owns atomic command admission; it is not a second state machine. */
export interface CommandJournalPort extends JournalPort {
  /** Opaque identity of the journal connection and its committed data. A change can invalidate any history view. */
  historyVersion?(): Promise<string | undefined>;
  /** Ordered facts used by the public messages view, with the revision of the complete validated history. */
  readMessageHistory?(sessionId: string): Promise<{ revision: number; events: SessionEvent[] } | undefined>;
  /** Kernel policy publications; callback is synchronous and never writes facts. */
  subscribePermissions(sessionId: string, publish: (settings: RunRuntimeSnapshot['permissions']) => void): () => void;
  createSession(input: SessionCreationInput): Promise<SessionEvent>;
  /** Check current Host ownership for the whole family, without releasing or deleting anything. */
  assertSessionsDeletable(sessionIds: readonly string[]): Promise<void>;
  /** Additional exclusive roots must join the same preflight before Host cleanup is registered. */
  prepareFamilyDeletion?(rootSessionId: string, sessionIds: readonly string[], inactivePreview?: string): Promise<string[]>;
  deleteSession(sessionId: string): Promise<void>;
  readCommand(sessionId: string, commandId: string): Promise<StoredCommand | null>;
  commitCommand(
    command: ConversationCommand,
    events: readonly NewSessionEvent[],
    reply: Omit<CommandReply, 'revision'>,
  ): Promise<{ reply: CommandReply; events: SessionEvent[] }>;
}
