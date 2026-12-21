import type { ProviderNativeReplay, ProviderOutputBlock } from './turns.js';
import { type JsonObject, LOCAL_AGENT_PROTOCOL_VERSION, PROVIDER_EVENT_VERSION } from './versions.js';
import type { LlmReasoningEffort, LlmThinkingMode } from '../llm.js';
import type { ProviderResponseConstraint } from './context.js';
import type { WorkspaceBindingDisplay } from './catalog.js';
import type { LocalAgentError } from './diagnostics.js';


export type ModelToolOutcome = 'completed' | 'denied' | 'failed' | 'cancelled' | 'inputRejected' | 'notExecuted' | 'indeterminate';

export interface ModelMessage {
  role: 'system' | 'user' | 'assistant' | 'tool';
  content: string;
  /** Immutable sources; Kernel resolves bytes at the Provider transport boundary. */
  toolImages?: readonly { callId: string; artifactId: string }[];
  images?: readonly { workspaceId: string; logicalPath: string; mediaType: string }[];
  /** Native task attachments remain with their user message while it is in context. */
  files?: readonly { workspaceId: string; logicalPath: string; mediaType: string; displayName: string }[];
  reasoningContent?: string;
  reasoningSignature?: string;
  providerReplay?: ProviderNativeReplay;
  toolCallId?: string;
  providerCallId?: string;
  /** Terminal tool fact, separate from its textual result; never inferred by an adapter. */
  toolOutcome?: ModelToolOutcome;
  toolCalls?: readonly ModelToolCall[];
  providerItems?: readonly JsonObject[];
  providerOutputBlocks?: readonly ProviderOutputBlock[];
}

export interface ModelToolCall {
  callId: string;
  providerCallId: string;
  name: string;
  input: JsonObject | string;
  thoughtSignature?: string;
}

export interface ProviderToolDefinition {
  name: string;
  description: string;
  inputSchema: JsonObject;
}

export interface ProviderRuntimeSnapshot {
  /** Frozen vendor model, when recorded by the run producer. */
  model?: string;
  providerRuntimeRef: string;
  /** Stable, credential-free identity for reusing input-token estimates; never a runtime binding. */
  inputTokenCalibrationKey?: string;
  /** Credential-free, resolved service/account/model identity for native continuation. */
  continuationKey?: string;
  profileId: string;
  fileInputMediaTypes?: string[];
  reasoningEffort?: LlmReasoningEffort;
  reasoningEffortOverride?: LlmReasoningEffort;
  thinking?: LlmThinkingMode;
  /** Capacity used by Provider usage receipts, including completed answers. */
  contextWindowTokens: number;
  /** Local management target when the route has a larger known capacity. */
  contextTargetTokens?: number;
  /** Route-specific input cap independent of the combined input/output budget. */
  maxInputTokens?: number;
  /** Smallest usable request limit. Equals the ceiling on routes that cannot reduce it. */
  minimumOutputTokens?: number;
  /** Frozen output ceiling for this runtime. */
  maxOutputTokens: number;
  apiSurface: 'chatCompletions' | 'responses' | 'anthropicMessages' | 'ollamaChat';
  hostedWebSearch: 'none' | 'web_search';
}

export type WebSearchBinding =
  | { owner: 'providerHosted'; providerToolType: 'web_search' }
  | { owner: 'kernelAdapter'; toolName: 'web.search' }
  | { owner: 'unavailable' };

export interface ProviderHostedToolDefinition {
  type: 'webSearch';
  providerToolType: 'web_search';
}

export interface ProviderRequest {
  providerAttemptId?: string;
  attempt?: number;
  protocolVersion: typeof LOCAL_AGENT_PROTOCOL_VERSION;
  requestId: string;
  sessionId: string;
  runId: string;
  providerRuntimeRef: string;
  profileId: string;
  purpose: 'agent' | 'contextCompaction' | 'approvalReview';
  responseConstraint: ProviderResponseConstraint;
  responseFormat?: { name: string; schema: JsonObject };
  /** Per-request limit. Agent and compaction may request less than the frozen ceiling. */
  maxOutputTokens: number;
  workspaceBindings: readonly WorkspaceBindingDisplay[];
  messages: readonly ModelMessage[];
  tools: readonly ProviderToolDefinition[];
  /** Stage-selected subset of the frozen run's hosted capabilities; omission never changes ownership. */
  hostedTools: readonly ProviderHostedToolDefinition[];
}

export type ProviderEvent = { providerAttemptId?: string } & (
  | {
      schemaVersion: typeof PROVIDER_EVENT_VERSION;
      requestId: string;
      type: 'tool.call.delta';
      data: { callIndex: number; callId: string; name: string; argumentsDelta: string; outputIndex?: number };
    }
  | {
      schemaVersion: typeof PROVIDER_EVENT_VERSION;
      requestId: string;
      type: 'text.delta';
      data: { text: string; outputIndex?: number };
    }
  | {
      schemaVersion: typeof PROVIDER_EVENT_VERSION;
      requestId: string;
      type: 'reasoning.delta';
      data: { text: string; outputIndex?: number; kind?: 'text' | 'summary' };
    }
  | {
      schemaVersion: typeof PROVIDER_EVENT_VERSION;
      requestId: string;
      type: 'output.item.completed';
      data: { outputIndex: number; item: JsonObject };
    }
  | {
      schemaVersion: typeof PROVIDER_EVENT_VERSION;
      requestId: string;
      type: 'assistant.message';
      data: {
        messageId: string;
        content: string;
        providerReplay?: ProviderNativeReplay;
        reasoningContent?: string;
        reasoningSignature?: string;
      };
    }
  | {
      schemaVersion: typeof PROVIDER_EVENT_VERSION;
      requestId: string;
      type: 'tool.call';
      data: { callId: string; name: string; thoughtSignature?: string } & ({ input: JsonObject; arguments?: never } | { arguments: string; input?: never });
    }
  | {
      schemaVersion: typeof PROVIDER_EVENT_VERSION;
      requestId: string;
      type: 'hosted.web-search.completed';
      data: { item: JsonObject };
    }
  | {
      schemaVersion: typeof PROVIDER_EVENT_VERSION;
      requestId: string;
      type: 'completed';
      data: JsonObject;
    }
  | {
      schemaVersion: typeof PROVIDER_EVENT_VERSION;
      requestId: string;
      type: 'failed';
      data: LocalAgentError;
    });

export interface ProviderPort {
  stream(request: ProviderRequest, signal: AbortSignal): AsyncIterable<ProviderEvent>;
}
