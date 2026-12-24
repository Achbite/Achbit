import type { PluginUri } from './catalog.js';
import type { ModelMessage } from './provider.js';


export type ContextCompositionPartitionKind =
  | 'instructions'
  | 'workspaceBindings'
  | 'sessionControls'
  | 'journalMessages'
  | 'contextProviders'
  | 'filesystemReferences'
  | 'tools';

export interface ContextCompositionItem {
  itemId: string;
  label: string;
}

export interface ContextCompositionTool extends ContextCompositionItem {
  canonicalName: string;
  wireName: string;
  origin: 'coreBuiltin' | 'extension' | 'sessionControl' | 'providerHosted';
  availability: 'callable' | 'blocked';
  pluginUri?: PluginUri;
}

export type ContextCompositionMessageKind = Exclude<
  ContextCompositionPartitionKind,
  'filesystemReferences' | 'tools'
>;

export type ContextCompositionMessageBlock =
  | {
      blockIndex: number;
      kind: 'text' | 'reasoning';
    }
  | {
      blockIndex: number;
      kind: 'toolCall';
      callId: string;
      toolName: string;
    }
  | {
      blockIndex: number;
      kind: 'toolResult';
      resultForCallId: string;
    }
  | {
      blockIndex: number;
      kind: 'hostedWebSearch';
      providerCallId: string;
    };

export interface ContextCompositionMessage {
  messageIndex: number;
  contributionId: string;
  contributionKind: ContextCompositionMessageKind;
  label: string;
  role: 'system' | 'user' | 'assistant' | 'tool';
  blocks: ContextCompositionMessageBlock[];
  filesystemReferences: ContextCompositionItem[];
}

export interface ContextCompositionPartitionReceipt {
  kind: ContextCompositionPartitionKind;
  itemCount: number;
  requestShapeUnits: number;
}

export interface ContextCompositionPartitionProjection
  extends ContextCompositionPartitionReceipt {
  estimatedInputTokens?: number;
  tokenSource?: 'sessionEstimated';
}

export type ProviderResponseConstraint = 'normal' | 'answerOnly';

/** A derived Provider view of an existing journal fact, fixed when first prepared. */
export interface ContextModelViewContribution {
  contributionId: string;
  contributionKind: ContextCompositionMessageKind;
  label: string;
  sourceSequence: number;
  /** Already encoded with the original request's tool and workspace bindings. */
  message: ModelMessage;
}

export interface ContextCompositionMetadata {
  outputAudience?: 'user'|'internal'|'progress'|'acceptance';
  kernelCatalogSnapshotRef?: string;
  providerRequestId: string;
  purpose: 'agent' | 'contextCompaction' | 'approvalReview';
  responseConstraint: ProviderResponseConstraint;
  dynamicInstructionBytes: number;
  messages: ContextCompositionMessage[];
  workspaceBindings: ContextCompositionItem[];
  tools: ContextCompositionTool[];
  partitions: ContextCompositionPartitionReceipt[];
}

export type ContextCompositionReceipt = ContextCompositionMetadata & (
  | {
    purpose: 'agent' | 'contextCompaction';
    /** Only newly selected history fragments; excludes transient image selections. */
    modelView: {
      throughSequence: number;
      additions: ContextModelViewContribution[];
    };
  }
  | { purpose: 'approvalReview'; modelView?: never; reviewInput?: { instructions: string; content: string } }
);

interface ContextCompositionProjectionBase {
  providerRequestId: string;
  purpose: 'agent' | 'contextCompaction' | 'approvalReview';
  responseConstraint: ProviderResponseConstraint;
  runId: string;
  sequence: number;
  createdAt: string;
}

export interface ContextCompositionProjection extends ContextCompositionProjectionBase {
  outputAudience?: ContextCompositionMetadata['outputAudience'];
  kernelCatalogSnapshotRef?: string;
  dynamicInstructionBytes: number;
  messages: ContextCompositionMessage[];
  workspaceBindings: ContextCompositionItem[];
  tools: ContextCompositionTool[];
  partitions: ContextCompositionPartitionProjection[];
}

export type TodoStatus = 'pending' | 'inProgress' | 'completed' | 'blocked';

/** Agent-reported progress, independent of execution evidence and permission approval. */
export interface TodoItem {
  text: string;
  status: TodoStatus;
}

export interface TodoListProjection {
  runId: string;
  revision: number;
  items: TodoItem[];
  sequence: number;
  updatedAt: string;
}

export interface ContextManagementSettings {
  enabled: boolean;
  thresholdTokens: number;
}

export function decodeContextManagementSettings(value: unknown): ContextManagementSettings {
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw new Error('context_management_settings_invalid');
  const item = value as Record<string, unknown>;
  if (Object.keys(item).length !== 2 || typeof item.enabled !== 'boolean'
    || !Number.isSafeInteger(item.thresholdTokens) || Number(item.thresholdTokens) <= 0) {
    throw new Error('context_management_settings_invalid');
  }
  return { enabled: item.enabled, thresholdTokens: Number(item.thresholdTokens) };
}

export type ContextCompactionTrigger = 'pressure' | 'userFocus' | 'automatic' | 'agent';

export type ContextCompactionRequestPayload = {
  compactionId: string;
  providerRequestId: string;
  coveredThroughSequence: number;
} & (
  | { trigger: 'pressure' }
  | { trigger: 'automatic'; focus?: string }
  | { trigger: 'agent'; focus?: string }
  | { trigger: 'userFocus'; focus: string; commandId: string }
);

export interface ContextCompactedPayload {
  /** Older checkpoints keep their original role and bytes. */
  contextFormat?: 'referencesThenSummary';
  /** The enclosing event owns sessionId. Unmarked legacy handoffs cover the full prefix. */
  segment?: { fromSequence: number; revision: number; firstMessageId?: string; firstCallId?: string; firstRunId?: string };
  compactionId: string;
  providerRequestId: string;
  trigger: ContextCompactionTrigger;
  coveredThroughSequence: number;
  summary: string;
}
