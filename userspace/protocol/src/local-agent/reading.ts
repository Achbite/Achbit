import type { ConversationCommand, CommandReply } from './commands.js';
import type {
  SessionProjection, DeliverableProjection, ActivityProjection, ToolActivityProjection,
  ProjectionMessage,
} from './projections.js';
import type { SessionResourceProjection } from './journal.js';
import type { ConversationSessionStatus } from './catalog.js';
import type { ContextCompositionProjection } from './context.js';
import type { SessionEvent } from './events.js';
import type { TokenUsageRoundProjection, TokenUsageProjection, ContextUsageProjection, RunSettlement } from './turns.js';
import type { ToolExecutionRecord } from './kernel.js';
import type { JsonObject } from './versions.js';


export interface ConversationPort {
  submit(command: ConversationCommand): Promise<CommandReply>;
  /** Read persisted history or a live snapshot without opening an Actor or writing events. */
  snapshot(sessionId: string): Promise<SessionProjection>;
  resourceSnapshot(sessionId: string, recordIds?: readonly string[]): Promise<SessionResourceProjection>;
  /** Read sidebar status without resuming a conversation. */
  statuses(sessionIds: readonly string[]): Promise<ConversationSessionStatus[]>;
  contextComposition(sessionId: string, providerRequestId: string): Promise<ContextCompositionProjection>;
  read(query: ConversationReadQuery): Promise<ConversationReadResult>;
}

export interface ConversationReadQuery {
  sessionId: string;
  /** Inclusive snapshot boundary, applied before revisions and semantic reduction; not a page cursor. */
  throughSequence?: number;
  view?: 'summary' | 'messages' | 'tools' | 'plans' | 'context' | 'reasoning' | 'images' | 'readingWindow' | 'transcript' | 'overview';
  /** Sequence of a row in the desired committed turn. Omit to read the tail. */
  around?: number;
  /** GUI readingWindow only: a canonical transcript row key. Omit to open the tail. */
  anchorKey?: string;
  imageIds?: string[];
  offset?: number;
  before?: number;
  limit?: number;
  recordId?: string;
  /** Exact committed message identity for bounded content chunks. */
  messageId?: string;
  providerRequestId?: string;
}

export type TranscriptComposition = Pick<ContextCompositionProjection, 'sequence' | 'runId' | 'providerRequestId' | 'purpose'> & {
  /** Selected terminal-result IDs for replay of older main responses without an explicit acknowledgement. */
  processResultContributionIds?: string[];
};

export interface TranscriptFacts {
  /** Identity of this immutable journal cut, internal to the reader and journal. */
  tip: string;
  sessionId: string;
  revision: number;
  start: number;
  end: number;
  previous: number | null;
  next: number | null;
  navigation: Array<{ sequence: number; key: string; label: string }>;
  events: SessionEvent[];
  compositions: TranscriptComposition[];
}

export type TranscriptContent = Pick<SessionProjection, 'sessionId' | 'revision' | 'messages' | 'narratives' | 'timeline'
  | 'plans' | 'interactions' | 'activities' | 'artifacts' | 'workspaceBindings' | 'runTimings' | 'fileChangeRounds'>;

/** Controls belonging to the current run. The Session rechecks commands at submission. */
export type TranscriptRun = Pick<SessionProjection, 'sessionId' | 'revision' | 'run' | 'mode' | 'collaborationRole' | 'modelSettings' | 'subagentSettings'
  | 'effectivePermissions' | 'assistantDraft' | 'pendingInteraction' | 'pendingApproval' | 'pendingApprovals' | 'pendingPlan'
  | 'agentContext' | 'agentTasks' | 'agentChildren' | 'pendingAgentDecisions' | 'queuedInputs'
  | 'terminalError' | 'failureSnapshot' | 'contextHandoff' | 'providerAttempts'>;

export interface TranscriptOverview {
  sessionId: string;
  revision: number;
  todoList: SessionProjection['todoList'];
  todoRun: TokenUsageRoundProjection | null;
  deliverables: DeliverableProjection[];
  childDeliverables: DeliverableProjection[];
  memberIds: string[];
  totalTokenUsage: TokenUsageProjection;
  measurement: {
    usage: ContextUsageProjection;
    receipt: Pick<ContextCompositionProjection, 'sequence' | 'partitions'>;
  } | null;
}

/** Only the fields required by the conversation side panel cross this journal port. */
export type OverviewFact =
  | Extract<SessionEvent, { type: 'context.updated' | 'artifacts.presented' | 'todo.updated' | 'conversation.revised' }>
  | (Pick<SessionEvent, 'sessionId' | 'sequence' | 'occurredAt'> & {runId: string} & (
    | { type: 'provider.turn.settled'; payload: {providerRequestId: string; purpose: string; hosted: boolean} }
    | { type: 'run.started'; payload: { boundary: number | null; contextTargetTokens?: number | null } }
    | { type: 'run.settled'; payload: {outcome: RunSettlement['outcome']} }
    | { type: 'message.committed'; payload: object }
    | { type: 'tool.completed'; payload: {record: ToolExecutionRecord} }
  ));

export interface TranscriptPage extends Omit<TranscriptFacts, 'events' | 'compositions' | 'tip'> {
  content: TranscriptContent;
  /** Whole-run file receipts on the page containing its final group. Independent of visible tool rows. */
  fileChangeDetails: Array<Pick<ActivityProjection, 'runId' | 'activityId'> & {
    tool: Required<Pick<ToolActivityProjection, 'recordId' | 'fileChanges'>>;
  }>;
  /** Present on the tail. Earlier pages carry only their committed history. */
  current?: TranscriptRun;
}

export interface ConversationReadingRow {
  key: string;
  timelineId: string;
  sequence: number;
  streamId?: string;
  /** The complete canonical projected message; never a history excerpt. */
  message: ProjectionMessage;
}

export type ConversationReadingWindow =
  | { kind: 'requiresProjection' }
  | { kind: 'ready'; anchorKey: string; startIndex: number; totalRows: number;
      rows: ConversationReadingRow[]; navigation: { keys: string[]; labels: string[] } };

/** A bounded journal read. Reading does not open/recover an Actor or run a Provider. */
export interface ConversationReadResult {
  sessionId: string;
  revision: number;
  view: NonNullable<ConversationReadQuery['view']>;
  summary?: JsonObject;
  /** Present only for the explicitly requested, revision-bound readingWindow view. */
  readingWindow?: ConversationReadingWindow;
  transcript?: TranscriptPage;
  overview?: TranscriptOverview;
  items: JsonObject[];
  nextBefore: number | null;
}
