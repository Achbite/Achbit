import type { LocalAgentError } from './diagnostics.js';
import type { JsonObject } from './versions.js';
import type { ToolInputIssue, ManagedProcessSnapshot } from './kernel.js';


export type RunSettlement =
  | { outcome: 'completed'; finalMessageId: string }
  | { outcome: 'failed'; error: LocalAgentError }
  | { outcome: 'cancelled'; reassess?: true }
  | { outcome: 'indeterminate'; error: LocalAgentError };

export type ProviderOutputBlock = {
  outputIndex: number;
  item: JsonObject;
} & (
  | { kind: 'reasoning' }
  | { kind: 'narrative'; narrativeId: string }
  | { kind: 'finalMessage'; messageId: string }
  | { kind: 'toolCall'; callId: string; providerCallId: string; toolName: string }
  | {
      /** Session rejected the original Provider input before requesting any effect. */
      kind: 'toolCallRejected';
      callId: string;
      providerCallId: string;
      /** Canonical name, or the original wire name when the tool is undeclared. */
      toolName: string;
      error: LocalAgentError & { issues: ToolInputIssue[] };
    }
  | {
      kind: 'providerHosted';
      activityId: string;
      providerCallId: string;
      providerToolType: 'web_search';
    }
);

/** Original aggregate Provider calls; rejected inputs never request a Kernel effect. */
export interface ProviderToolCallInput {
  callId: string;
  providerCallId: string;
  /** Canonical name, or the original wire name for provider_tool_alias_unknown. */
  toolName: string;
  arguments: string;
  /** Opaque provider tool-call signature, replayed without interpretation. */
  thoughtSignature?: string;
  error?: LocalAgentError & { issues: ToolInputIssue[] };
}

/** Adapter-owned native content; signatures and redacted data are opaque and retain block order. */
export interface ProviderNativeReplay {
  apiSurface: 'anthropicMessages';
  content: JsonObject[];
}

export function assertProviderNativeReplay(value: unknown): asserts value is ProviderNativeReplay {
  const object = (item: unknown): item is JsonObject => !!item && typeof item === 'object' && !Array.isArray(item);
  if (!object(value) || Object.keys(value).some(key => key !== 'apiSurface' && key !== 'content')
    || value.apiSurface !== 'anthropicMessages' || !Array.isArray(value.content) || !value.content.length) {
    throw new Error('provider_native_replay_invalid');
  }
  for (const block of value.content) {
    if (!object(block)) throw new Error('provider_native_replay_invalid');
    const valid = block.type === 'text' ? typeof block.text === 'string'
      : block.type === 'thinking' ? typeof block.thinking === 'string' && (block.signature === undefined || typeof block.signature === 'string')
      : block.type === 'redacted_thinking' ? typeof block.data === 'string' && block.data.length > 0
      : block.type === 'tool_use' && typeof block.id === 'string' && block.id.length > 0
        && typeof block.name === 'string' && block.name.length > 0 && object(block.input);
    if (!valid) throw new Error('provider_native_replay_invalid');
  }
}

export function decodeProviderNativeReplay(value: unknown): ProviderNativeReplay {
  assertProviderNativeReplay(value);
  return structuredClone(value);
}

export type ProcessDeliveryRef = Pick<ManagedProcessSnapshot, 'sessionId' | 'runId' | 'callId' | 'attemptId' | 'jobId' | 'revision'>;

export type ProviderTurnSettlement = {
  outputAudience?: 'user'|'internal'|'progress'|'acceptance';
  providerRequestId: string;
  purpose: 'agent' | 'contextCompaction' | 'approvalReview';
  providerRuntimeRef: string;
} & (
  | { outcome: 'cancelled' }
  | {
      outcome: 'completed';
      orderedCallIds: string[];
      /** Only terminal carriers selected in this acknowledged main request. */
      processResults?: ProcessDeliveryRef[];
      providerReplay?: ProviderNativeReplay;
      reasoningContent?: string;
      reasoningSignature?: string;
      hostedWebSearchCalls?: JsonObject[];
      orderedOutputBlocks?: ProviderOutputBlock[];
      toolCallInputs?: ProviderToolCallInput[];
    }
  | {
      outcome: 'failed' | 'indeterminate';
      error: LocalAgentError;
      /** Truncated Agent output only: every raw call is rejected, none requested an effect. */
      toolCallInputs?: ProviderToolCallInput[];
    }
);

export interface RunRuntimeReleaseReceipt {
  runRuntimeSnapshotRef: string;
  extensionGenerationRef: string;
  kernelCatalogSnapshotRef: string;
  providerRuntimeRef: string;
  pluginInstanceRefs: string[];
  alreadyReleased: boolean;
  recoveredAfterRestart?: true;
}

export interface InteractionOption {
  id: string;
  label: string;
  description?: string;
}

export interface ModelInteractionRequest {
  /** wait blocks immediately; continue leaves a question open during independent work. */
  mode?: 'wait' | 'continue';
  kind: 'question' | 'confirmation';
  prompt: string;
  options?: InteractionOption[];
  allowFreeform: boolean;
}

export interface ProviderTokenUsage {
  /** Complete input including cache reads/writes exactly once; normalized by Provider adapter. */
  inputTokens: number;
  outputTokens: number;
  /** Actual reported subset of outputTokens; omitted when the Provider does not report it. */
  reasoningOutputTokens?: number;
  contextWindowTokens: number;
  cacheReadInputTokens?: number;
  /** Ordinary input + cache writes; together with reads exactly partitions inputTokens. */
  cacheMissInputTokens?: number;
}

export interface ContextUsageProjection extends ProviderTokenUsage {
  /** Working target of the measured run when lower than the provider capacity. */
  contextTargetTokens?: number;
  providerRequestId: string;
  providerRuntimeRef: string;
  runId: string;
  sequence: number;
  updatedAt: string;
}

export interface TokenUsageProjection {
  /** Known reasoning subset and its coverage; absent when no call reported it. */
  reasoningUsage?: { outputTokens: number; reportedCallCount: number; complete: boolean };
  providerCallCount: number;
  reportedCallCount: number;
  inputTokens: number;
  outputTokens: number;
  cacheReadInputTokens: number;
  cacheMissInputTokens: number;
  cacheAvailable: boolean;
  cacheComplete: boolean;
  /** Known cache-read input tokens / all reported input tokens; coverage is cacheComplete. */
  cacheHitRatio: number | null;
}

export interface TokenUsageRoundProjection extends TokenUsageProjection {
  runId: string;
  inputMessageId: string;
  title: string;
  sequence: number;
  startedAt: string;
  completedAt?: string;
  outcome?: RunSettlement['outcome'];
}
