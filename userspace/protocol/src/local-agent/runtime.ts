import type { JsonObject } from './versions.js';
import type { PluginUri, SelectedPluginSnapshot, PreparedPluginSelection, GuidanceReference } from './catalog.js';
import type { AgentSettings, AgentCapabilities } from './agents.js';
import type { SessionMode, CollaborationRole, HostWindowBinding } from './commands.js';
import type { AgentRecipe } from '../agentRecipe.js';
import type { ContextManagementSettings } from './context.js';
import type { UserSettings } from '../userSettings.js';
import type { ProviderRuntimeSnapshot, WebSearchBinding, ProviderRequest } from './provider.js';
import type { LocalAgentError } from './diagnostics.js';
import type { LlmReasoningEffort } from '../llm.js';


export type EffectKind =
  | 'localRead'
  | 'workspaceRead'
  | 'workspaceMutation'
  | 'process'
  | 'network'
  | 'external';

export interface ToolDescriptor {
  name: string;
  description: string;
  inputSchema: JsonObject;
  possibleEffects: EffectKind[];
  availability: 'callable' | 'blocked';
  availabilityReason?: { code: string; message: string };
  /** Native executor facts observed while preparing this tool view. */
  runtimeStatus?: JsonObject;
}

export interface PreparedToolDescriptor extends ToolDescriptor {
  toolBindingRef: string;
  origin: 'coreBuiltin' | 'extension';
  pluginUri?: PluginUri;
}

export interface ToolPromptContribution {
  contributionRef: string;
  canonicalToolName: string;
  promptSnippet?: string;
  usageGuidelines: string[];
}

export type ToolPromptProviderSnapshot = {
  providerRef: string;
  contributions: ToolPromptContribution[];
} & (
  | {
      origin: 'coreBuiltin';
      pluginUri?: never;
    }
  | {
      origin: 'extension';
      pluginUri: PluginUri;
    }
);

export type PreparedToolPromptContribution = ToolPromptContribution & {
  preparedToolBindingRef: string;
} & (
  | {
      origin: 'coreBuiltin';
      pluginUri?: never;
    }
  | {
      origin: 'extension';
      pluginUri: PluginUri;
    }
);

export interface ProviderToolAlias {
  canonicalName: string;
  wireName: string;
}

export interface SkillReference {
  uri: string;
  displayName: string;
  shortDescription: string;
  /** Present together for a file inside a bound project. Other entries require activation. */
  workspaceId?: string;
  path?: string;
}

export interface RunRuntimeSnapshot {
  /** Verified discovery facts, independent of selected plugins and tool permissions. */
  skillReferences?: SkillReference[];
  /** Delegation settings captured from this Session when the run started. */
  subagentSettings?: AgentSettings;
  /** Captured at run preparation, independent of later Session selections. */
  mode?: SessionMode;
  /** Admitted project assignment with a Host-owned member binding. */
  projectAssignment?: true;
  classicWorker?: true;
  dutyReadOnly?: true;
  projectOpinion?: true;
  collaborationRole?: CollaborationRole;
  /** Captured presentation of newly prepared runs; absent in pre-unification snapshots. */
  coreToolInterface?: 'shared';
  /** Legacy coding context/turn behavior. Not the source of a new run's tool window. */
  codingTools?: true;
  /** Explicit confirmation requested for this run only. */
  planMode?: 'manual';
  /** Execution selection from the Kernel; not model-facing framework metadata. */
  toolSelection?: AgentRecipe['tools'];
  contextManagement: ContextManagementSettings;
  agentCapabilities: AgentCapabilities;
  agentToolsEnabled?: boolean;
  permissions: UserSettings;
  environment: JsonObject;
  runRuntimeSnapshotRef: string;
  extensionGenerationRef: string;
  kernelCatalogSnapshotRef: string;
  provider: ProviderRuntimeSnapshot;
  /** Frozen execution-permission reviewer, independent of the conversation request. */
  approvalReviewer?: ProviderRuntimeSnapshot;
  /** Frozen preparation failure, reported only when this run needs delegated review. */
  approvalReviewerError?: LocalAgentError;
  webSearch: WebSearchBinding;
  instructions: { id: string; text: string }[];
  tools: PreparedToolDescriptor[];
  toolPromptContributions: PreparedToolPromptContribution[];
  providerToolAliases: ProviderToolAlias[];
  selectedPlugins: SelectedPluginSnapshot;
}

export function providerRuntimeForPurpose(runtime: RunRuntimeSnapshot,
  purpose: ProviderRequest['purpose']): ProviderRuntimeSnapshot {
  return purpose === 'approvalReview' ? runtime.approvalReviewer ?? runtime.provider : runtime.provider;
}

/** Immutable tool contribution view; Provider and workspace settings remain run-owned. */
export type PreparedRequestToolView = Pick<RunRuntimeSnapshot,
  'extensionGenerationRef' | 'kernelCatalogSnapshotRef' | 'instructions' | 'tools'
  | 'toolPromptContributions' | 'providerToolAliases' | 'selectedPlugins' | 'skillReferences'>;

export interface PrepareRunRuntimeRequest {
  /** Only old histories used request effort as part of the model identity. */
  legacyModelContext?: Pick<ProviderRuntimeSnapshot, 'reasoningEffort'>;
  /** Session-owned wire names; consumed by the preparation adapter, never sent to Kernel. */
  previousProviderToolAliases?: readonly ProviderToolAlias[];
  /** Same-run activation, rebind or recovery keeps captured instructions and encoding. Never sent to Kernel. */
  existingPresentation?: Pick<RunRuntimeSnapshot, 'coreToolInterface' | 'codingTools' | 'instructions'>;
  rebindHost?: { commandId: string; expectedBinding: HostWindowBinding; hostBinding: HostWindowBinding };
  /** Refresh previously selected sources; disabled/removed sources withdraw at this request boundary. */
  refreshPlugins?: boolean;
  /** Ordered directories for this request. [] withdraws every project; omission keeps the prior view. */
  workspaceBindingIds?: readonly string[];
  /** Configured source folders at run start. Directory attachments are addressable but do not supply project instructions. */
  projectInstructionBindingIds?: readonly string[];
  /** Configured sources and explicitly attached project directories, without pasted resources. */
  skillSourceBindingIds?: readonly string[];
  /** Ordered calls in the latest verified project-read batch. Kernel resolves its own records. */
  skillReadCallIds?: readonly string[];
  /** File-backed registrations already returned by the catalog, revalidated before restoring a reference. */
  encounteredSkillUris?: readonly string[];
  environment?: JsonObject;
  hostBinding?: { hostInstanceId: string; windowLabel: string };
  restoreEnvironment?: boolean;
  /** With restoreEnvironment, look up this still-live tool view instead of the original run snapshot. */
  restoreToolViewRef?: string;
  /** The explicit selections came from plugin.activate rather than the user. */
  modelActivation?: boolean;
  sessionId: string;
  runId: string;
  profileId?: string;
  reasoningEffortOverride?: LlmReasoningEffort;
  /** Session-active plugins from the preceding Loop; current disabled/removed sources withdraw. */
  inheritedPluginSelections?: PreparedPluginSelection[];
  /** Entry addresses recorded in earlier snapshots, used to resolve ordinal-based Skill URIs. */
  legacySkillEntryPaths?: Record<string, string>;
  pluginSelections?: PreparedPluginSelection[];
      guidanceReferences?: GuidanceReference[];
}

export interface PreparedRunRuntime {
  /** Calculated with the current binding and the historical effort. Never journalled. */
  legacyContinuationKey?: string;
  runtimeSnapshot: RunRuntimeSnapshot;
}

export interface ReleaseRunRuntimeRequest {
  sessionId: string;
  runId: string;
  kernelCatalogSnapshotRef: string;
}

export interface ReleaseRunRuntimeResult {
  kernelCatalogSnapshotRef: string;
  alreadyReleased: boolean;
  recoveredAfterRestart?: true;
}

export interface RetireToolViewsRequest {
  sessionId: string;
  runId: string;
  keepKernelCatalogSnapshotRef: string;
}

/** Host composition root owns atomic run preparation across Provider and Kernel generations. */
export interface RunPreparationPort {
  prepare(request: PrepareRunRuntimeRequest): Promise<PreparedRunRuntime>;
  /** Old logical requests/approvals are settled; physical jobs retain their original lease. */
  retireToolViews(request: RetireToolViewsRequest): Promise<void>;
  release(request: ReleaseRunRuntimeRequest): Promise<ReleaseRunRuntimeResult>;
}
