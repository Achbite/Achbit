import type { ProjectDeliveryMode } from '../collaboration.js';
import { type AgentHelperSpec, teamKey, decodeAgentHelpers } from '../agentTeam.js';
import type { JsonObject } from './versions.js';
import { type LlmReasoningEffort, type LlmThinkingMode, isLlmReasoningEffort } from '../llm.js';
import type { AgentRecipe } from '../agentRecipe.js';
import type { UserSettings } from '../userSettings.js';
import type { LocalAgentError } from './diagnostics.js';
import type { SessionCreationInput } from './journal.js';
import type { SessionProjection } from './projections.js';


export interface AgentCapabilities {
  /** true permits team messages; parent limits communication to the parent. */
  messaging: boolean | 'parent';
  continuation: boolean;
  delegation: boolean;
}

export function decodeAgentCapabilities(value: unknown): AgentCapabilities {
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw new Error('agent_capabilities_invalid');
  const item = value as Record<string, unknown>;
  const fields = ['messaging', 'continuation', 'delegation'] as const;
  if (Object.keys(item).length !== fields.length || fields.some(key =>
    typeof item[key] !== 'boolean' && !(key === 'messaging' && item[key] === 'parent'))) {
    throw new Error('agent_capabilities_invalid');
  }
  return { messaging: item.messaging as AgentCapabilities['messaging'], continuation: item.continuation as boolean, delegation: item.delegation as boolean };
}

export type SessionOperation =
  | { action: 'describe' }
  | { action: 'schedule'; afterSeconds: number; text: string }
  | { action: 'cancelSchedule'; scheduleId: string }
  | { action: 'wait'; timeoutSeconds?: number };

export interface AgentContext {
  peerGroup?: string;
  helpers?: AgentHelperSpec[];
  capabilities: AgentCapabilities;
  configuration?: AgentConfiguration;
  model?: AgentModelConfiguration;
  ownerSessionId: string;
  parentSessionId: string;
  parentRunId: string;
  parentCallId: string;
}

export interface AgentContributionSelection {
  id: string;
  parameters?: JsonObject;
}

export interface AgentModelConfiguration {
  profileId: string;
  model: string;
  reasoningEffort: LlmReasoningEffort | null;
  thinking: LlmThinkingMode | null;
  parameters: AgentModelParameters;
}

export interface AgentModelParameters {
  adapterId: string;
  kind: string;
  providerFlavor: string | null;
  contextWindowTokens: number;
  maxOutputTokens: number;
  imageInput: boolean;
  fileInputMediaTypes?: string[];
  temperature: number | null;
  hostedWebSearch: string | null;
}

export function decodeAgentModelParameters(value: unknown): AgentModelParameters {
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw new Error('agent_model_parameters_invalid');
  const item = value as AgentModelParameters;
  if (Object.keys(item).some(key => !['adapterId', 'kind', 'providerFlavor', 'contextWindowTokens', 'maxOutputTokens', 'imageInput', 'fileInputMediaTypes', 'temperature', 'hostedWebSearch'].includes(key)) || typeof item.adapterId !== 'string' || !item.adapterId
    || !['responses', 'openaiCompatible', 'anthropic', 'ollama'].includes(item.kind)
    || item.providerFlavor !== null && typeof item.providerFlavor !== 'string'
    || !Number.isSafeInteger(item.contextWindowTokens) || !Number.isSafeInteger(item.maxOutputTokens)
    || item.maxOutputTokens <= 0 || item.contextWindowTokens <= item.maxOutputTokens
    || item.fileInputMediaTypes !== undefined && (!Array.isArray(item.fileInputMediaTypes)
      || item.fileInputMediaTypes.some(type => type !== 'application/pdf')
      || new Set(item.fileInputMediaTypes).size !== item.fileInputMediaTypes.length
      || item.fileInputMediaTypes.length > 0 && item.kind !== 'openaiCompatible')
    || typeof item.imageInput !== 'boolean' || item.temperature !== null && (typeof item.temperature !== 'number' || !Number.isFinite(item.temperature))
    || item.hostedWebSearch !== null && item.hostedWebSearch !== 'web_search') throw new Error('agent_model_parameters_invalid');
  return { ...structuredClone(item), fileInputMediaTypes: [...(item.fileInputMediaTypes ?? [])] };
}

/** Instance choices, resolved by the trusted Session contribution registry. */
export interface AgentConfiguration {
  context: AgentContributionSelection;
  compaction: AgentContributionSelection;
  controls: AgentContributionSelection;
}

export function decodeAgentContribution(value: unknown): AgentContributionSelection {
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw new Error('agent_contribution_invalid');
  const item = value as Record<string, unknown>;
  if (typeof item.id !== 'string' || !item.id.trim() || item.id !== item.id.trim()
    || Object.keys(item).some(key => key !== 'id' && key !== 'parameters')
    || item.parameters !== undefined && (!item.parameters || typeof item.parameters !== 'object' || Array.isArray(item.parameters))) {
    throw new Error('agent_contribution_invalid');
  }
  return { id: item.id, ...(item.parameters ? { parameters: structuredClone(item.parameters) as JsonObject } : {}) };
}

export function decodeAgentConfiguration(value: unknown): AgentConfiguration {
  if (!value || typeof value !== 'object' || Array.isArray(value)
    || Object.keys(value).length !== 3) throw new Error('agent_configuration_invalid');
  const item = value as Record<string, unknown>;
  return { context: decodeAgentContribution(item.context), compaction: decodeAgentContribution(item.compaction),
    controls: decodeAgentContribution(item.controls) };
}

export function decodeAgentContext(value: unknown): AgentContext {
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw new Error('agent_context_invalid');
  const item = value as Record<string, unknown>;
  const fields = ['ownerSessionId', 'parentSessionId', 'parentRunId', 'parentCallId'];
  if (Object.keys(item).some(key => ![...fields, 'capabilities', 'configuration', 'model', 'peerGroup', 'helpers'].includes(key))
    || fields.some(key => typeof item[key] !== 'string' || !item[key])) {
    throw new Error('agent_context_invalid');
  }
  if (item.model !== undefined) {
    const model = item.model as AgentModelConfiguration;
    if (!model || typeof model !== 'object' || Object.keys(model).length !== 5
      || typeof model.profileId !== 'string' || !model.profileId || typeof model.model !== 'string' || !model.model
      || model.reasoningEffort !== null && !['low', 'medium', 'high', 'xhigh', 'max'].includes(model.reasoningEffort)
      || model.thinking !== null && model.thinking !== 'enabled' && model.thinking !== 'disabled') throw new Error('agent_model_configuration_invalid');
    decodeAgentModelParameters(model.parameters);
  }
  return { ...(item.peerGroup !== undefined ? {peerGroup:teamKey(item.peerGroup)} : {}),
    ...(item.helpers !== undefined ? {helpers:decodeAgentHelpers(item.helpers)} : {}),
    capabilities: decodeAgentCapabilities(item.capabilities), ownerSessionId: item.ownerSessionId as string,
    parentSessionId: item.parentSessionId as string, parentRunId: item.parentRunId as string, parentCallId: item.parentCallId as string,
    ...(item.configuration !== undefined ? { configuration: decodeAgentConfiguration(item.configuration) } : {}),
    ...(item.model !== undefined ? { model: structuredClone(item.model) as AgentModelConfiguration } : {}) };
}

export interface AgentSettings {
  enabled: boolean;
  /** Empty follows the owner Session's actual current Run model. */
  profileId: string;
  /** Empty follows the owner Run effort when following its model, otherwise the profile preset. */
  reasoningEffort: LlmReasoningEffort | '';
  maxConcurrent: number;
  maxCallsPerRun: number;
  maxMembersPerSession: number;
  allowMemberAnalysis: boolean;
  allowFullConfiguration: boolean;
  /** Snapshot of the selected presets; executable contributions remain Host-installed. */
  presets: string;
}

export function decodeAgentSettings(value: unknown): AgentSettings {
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw new Error('agent_settings_invalid');
  const item = value as Record<string, unknown>;
  const fields = ['enabled', 'profileId', 'reasoningEffort', 'maxConcurrent', 'maxCallsPerRun',
    'maxMembersPerSession', 'allowMemberAnalysis', 'allowFullConfiguration', 'presets'];
  if (Object.keys(item).length !== fields.length || Object.keys(item).some(key => !fields.includes(key))
    || ['enabled', 'allowMemberAnalysis', 'allowFullConfiguration'].some(key => typeof item[key] !== 'boolean')
    || typeof item.profileId !== 'string' || item.profileId !== item.profileId.trim() || /[\u0000-\u001f\u007f]/u.test(item.profileId)
    || item.reasoningEffort !== '' && !isLlmReasoningEffort(item.reasoningEffort)
    || ['maxConcurrent', 'maxCallsPerRun', 'maxMembersPerSession'].some(key => !Number.isSafeInteger(item[key]) || Number(item[key]) <= 0)
    || typeof item.presets !== 'string') throw new Error('agent_settings_invalid');
  try { if (!Array.isArray(JSON.parse(item.presets))) throw new Error(); }
  catch { throw new Error('agent_settings_invalid'); }
  return structuredClone(item) as unknown as AgentSettings;
}

export interface ProjectCustomExecutor {
  name:string; kind:'custom'; executable:string; transport:'oneshot-stdio';
  args?:string[]; model?:string; effort?:string; timeoutMs?:number;
}
export interface ProjectVendorExecutor {
  name:string; kind:'pi'|'dsh'|'codex'; executable:string; transport:'native-protocol';
  model?:string; effort?:string;
}
export type AgentOperation =
  | { action: 'models' }
  | { action: 'projectMembers' }
  | { action: 'projectConnectMembers'; member: string; peer: string }
  | { action: 'projectPublish'; kind?: 'progress'|'acceptance' }
  | ({ action: 'projectCreateMember'; firstWork?:'assignment'|'inbox'; name:string; model?:string; effort?:string;
      roleDescription?:string; canDelegate?:boolean; canBroadcast?:boolean; contacts?:string[];
      subscriptions?:string[]; sendTypes?:string[]; receiveTypes?:string[] }
      & ({registrationId:string; executor?:never} | {executor:ProjectCustomExecutor | ProjectVendorExecutor; registrationId?:never}))
  | ({ action: 'projectAssign'; deliverTo?:string; deliveryMode?: ProjectDeliveryMode; classicWorkerIds?:string[]; requiredForAcceptance?:boolean; task: string; referenceIds?:string[]; reviewerId?:string; failureReviewerId?:string; consult?: {member:string;topic:string}[]; model?:string; effort?:string } & ({ member: string; memberId?: never } | { memberId: string; member?: never }))
  | { action: 'projectSend'; deliveryMode?: ProjectDeliveryMode; to: string[]; text: string; replyTo?: string; type?: string; tags?: string[]; subscribers?: boolean; broadcast?: boolean }
  | { action: 'projectInspect' | 'projectRetry'; taskId: string; attemptId: string }
  | ({action:'projectSetFailureReviewer'} & ({reviewerId:string}|{templateId:string;roleId:string}))
  | { action: 'projectConfigureModel'; member: string; model?: string; effort?: LlmReasoningEffort | 'inherit' }
  | ({ action: 'projectRequestOpinion'; reviewerId: string; question?: string } & ({ taskId: string; attemptId: string; proposal?: string } | { taskId?: never; attemptId?: never; proposal: string }))
  | { action: 'projectReview'; taskId: string; attemptId: string; decisionId: string; decision: 'accept' | 'revise'; note: string }
  | { action: 'projectWait'; replyTo: string }
  | { action: 'spawn'; preset?: string | null; peerGroup?: string; helpers?: AgentHelperSpec[];
      fileScope?: AgentRecipe['fileScope']; capabilities?: Partial<AgentCapabilities>;
      task: string; name: string; delivery: 'wait' | 'async'; requestCapacity?: string; referenceIds?: string[];
      profileId?: string; reasoningEffort?: LlmReasoningEffort;
      loop?: Partial<Pick<AgentConfiguration, 'controls' | 'compaction'>>;
      runner?: AgentContributionSelection;
      permissionPolicy?: AgentContributionSelection;
      workspaceSandbox?: AgentRecipe['workspaceSandbox'];
      tools?: AgentRecipe['tools'];
      productComponents?: AgentRecipe['productComponents'];
      context?: AgentContributionSelection; permissions?: UserSettings }
  | { action: 'send'; agentId: string; text: string }
  | { action: 'compact'; agentId: string; focus?: string }
  | { action: 'assign'; agentId: string; task: string; requestCapacity?: string; referenceIds?: string[] }
  | { action: 'wait'; taskIds?: string[] }
  | { action: 'cancel'; taskId: string }
  | { action: 'close'; agentId: string };

export interface AgentTaskResult {
  outcome: 'completed' | 'failed' | 'cancelled' | 'indeterminate';
  content?: string;
  error?: LocalAgentError;
  finalMessageId?: string;
}

export interface AgentTaskProjection {
  helperId?: string;
  taskId: string;
  agentSessionId: string;
  capabilities: AgentCapabilities;
  displayName: string;
  text: string;
  delivery: 'wait' | 'async';
  parentRunId: string;
  childRunId?: string;
  status: 'running' | AgentTaskResult['outcome'];
  result?: AgentTaskResult;
}

export interface AgentChildProjection {
  agentSessionId: string;
  displayName: string;
  capabilities: AgentCapabilities;
  closed: boolean;
}

/** Read-only routing identities. Concurrent approvals can have distinct rows for the same child run.
 * Full decision content is loaded from the child Session. */
export interface PendingAgentDecision {
  agentSessionId: string;
  displayName: string;
  runId: string;
  plan?: { planId: string; revision: number };
  interactionIds: string[];
  approval?: { approvalId: string; callId: string };
}

export interface AgentModel {
  profileId: string;
  name: string;
  model: string;
  reasoningEfforts: readonly LlmReasoningEffort[];
  reasoningEffort?: LlmReasoningEffort;
  thinking?: LlmThinkingMode;
  parameters: AgentModelParameters;
}

/** Host assembly only. All delegation policy and task facts belong to Session. */
export interface AgentHostPort {
  collaboration?(action: string, args: JsonObject, signal?: AbortSignal): Promise<JsonObject>;
  /** The last selection seeds new root conversations; a resumed Session uses its own journal. */
  settings(): Promise<AgentSettings>;
  models(): Promise<readonly AgentModel[]>;
  createSession(input: SessionCreationInput & { profileId: string; agentContext: AgentContext }): Promise<SessionProjection>;
}
