import type {
  PreparedToolDescriptor,
  ContextCompositionReceipt,
  ContextCompositionPartitionKind,
  PreparedRunRuntime,
  ContextManagementSettings,
  RunRuntimeSnapshot,
  KernelPort,
  ModelMessage,
  ProviderPort,
  RunPreparationPort,
} from '@achbit/protocol';
import type { buildAgentProviderRequest } from './contextComposer.js';
import type { estimateContextInput } from './contextBudget.js';
import type { prepareContextCompaction, pressureCompactionCutoff } from './compaction.js';
import type { decodeSessionControlCall } from './sessionControls.js';
import type { publishPlan } from './planStage.js';
import type { presentArtifacts } from './deliverables.js';
import type { todoUpdateFact } from './todoState.js';
import type { AgentLoopDriver } from './loopRegistry.js';
import type { ToolGuidanceContributor } from './toolPromptContributions.js';
import type { LoopSnapshot } from './loop.js';
import type { SessionProductComponent } from './sessionConfiguration.js';

export interface ContextMessageContribution {
  contributionId: string;
  contributionKind: Exclude<ContextCompositionPartitionKind, 'filesystemReferences' | 'tools'>;
  label: string;
  message: ModelMessage;
  sourceSequence?: number;
}

/** Optional ongoing execution. The Loop does not interpret process/container state. */
export interface RunActivity {
  waitPending(snapshot: LoopSnapshot, signal: AbortSignal): Promise<void>;
  sync(): Promise<void>;
  checkpoint(snapshot: LoopSnapshot): void;
  needsContinuation(snapshot: LoopSnapshot): boolean;
  wait(signal: AbortSignal): Promise<void>;
}

export interface PluginActivationInput {
  sessionId: string;
  runId: string;
  runtime: RunRuntimeSnapshot;
  pluginUris: readonly string[];
  workspaceBindingIds: readonly string[];
  nextId(kind: string): string;
  preparation: RunPreparationPort;
}

/** A controls component may narrow the current request's tool surface. */
export interface SessionToolStage extends Pick<RunRuntimeSnapshot, 'tools' | 'webSearch'> {
  readonly controls?: readonly string[];
  /** A required intermediate step owns the response format until normal work resumes. */
  readonly intermediate?: boolean;
  readonly instruction?: string;
}

/** Implementations are selected together for one logical request, including retries. */
export interface SessionCapabilities {
  readonly context: {
    readonly windowTokens: (runtime: RunRuntimeSnapshot) => number;
    readonly prepare: (
      input: Parameters<typeof buildAgentProviderRequest>[0], signal: AbortSignal,
    ) => ReturnType<typeof buildAgentProviderRequest>;
  };
  readonly compaction?: {
    readonly settings: (runtime: RunRuntimeSnapshot) => ContextManagementSettings;
    readonly prepare: (
      input: Parameters<typeof prepareContextCompaction>[0], signal: AbortSignal,
    ) => ReturnType<typeof prepareContextCompaction> | Promise<ReturnType<typeof prepareContextCompaction>>;
    readonly pressureCutoff: typeof pressureCompactionCutoff;
    readonly estimateInput: typeof estimateContextInput;
  };
  readonly controls?: {
    readonly toolStage?: (runtime: RunRuntimeSnapshot, state: LoopSnapshot['state']) => SessionToolStage | undefined;
    readonly optionalTools?: readonly string[];
    readonly decode: typeof decodeSessionControlCall;
    readonly preparePlugins: (input: PluginActivationInput) => Promise<PreparedRunRuntime>;
    readonly publishPlan: typeof publishPlan;
    readonly presentArtifacts: typeof presentArtifacts;
    readonly updateTodo: typeof todoUpdateFact;
  };
  dispose(): Promise<void>;
}

/** An installed owner may narrow its captured text at request time. */
export type InstructionSurface = {
  readonly runtime: RunRuntimeSnapshot;
  readonly userReply: boolean;
  readonly child?: boolean;
  readonly outputAudience?: ContextCompositionReceipt['outputAudience'];
  /** Retain an already presented conversation header without opening the user-reply stage. */
  readonly replayConversationFormat?: boolean;
  readonly tools: readonly PreparedToolDescriptor[];
};
export type InstructionProjector = (text: string, surface: InstructionSurface) => string | undefined;

export function productProjectors(products: readonly SessionProductComponent[]) {
  const projectors = new Map<string, InstructionProjector>();
  for (const product of products) {
    if (product.project) projectors.set(product.id, product.project);
    for (const [id, project] of Object.entries(product.additionalProjectors ?? {})) projectors.set(id, project);
  }
  return projectors;
}

export interface PromptContributions {
  instructionProjectors?: ReadonlyMap<string, InstructionProjector>;
  toolGuidance?: readonly ToolGuidanceContributor[];
}

export interface AttachmentLocation {
  sequence: number;
  referenceId: string;
  workspaceId: string;
  path?: string;
  error?: string;
}

export type ResolveAttachmentLocations = (
  query: { sessionId: string; runId: string; sequences: number[]; priorSequences: number[] }, signal?: AbortSignal,
) => Promise<{ roots: Array<{workspaceId: string; path: string | null}>; locations: AttachmentLocation[] }>;

/** Trusted ports assembled by the Host; extension activation remains in Kernel. */
export interface AgentComposition extends PromptContributions {
  provider: ProviderPort;
  kernel: KernelPort;
  runPreparation: RunPreparationPort & { resolveAttachmentLocations?: ResolveAttachmentLocations };
  /** Actor owns this implementation; replacement is a trusted Session operator action. */
  capabilities?: SessionCapabilities;
  /** Actor owns this driver and disposes it after all active execution stops. */
  runner?: AgentLoopDriver;
  dispose(): Promise<void>;
}
