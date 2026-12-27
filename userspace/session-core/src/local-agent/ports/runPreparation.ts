import { type HttpPortOptions, LocalAgentHttpPort, RemoteRejection } from './transport.js';
import { type InstructionContribution, decodeRunPluginConfig, runtimeInstructions } from '../skillPlugins.js';
import type { ProductEnvironmentInstructions } from '../sessionConfiguration.js';
import {
  type RunPreparationPort, type PrepareRunRuntimeRequest, type PreparedRunRuntime,
  isLocalAgentErrorValue, LOCAL_AGENT_PROTOCOL_VERSION, decodeAgentCapabilities, decodeAgentSettings,
  decodeAgentToolSelection, decodeContextManagementSettings, type PreparedToolPromptContribution,
  type RetireToolViewsRequest, type ReleaseRunRuntimeRequest, type ReleaseRunRuntimeResult,
} from '@achbit/protocol';
import { errorFact, LoopFailure } from '../loopFailure.js';
import type { ResolveAttachmentLocations } from '../plugins.js';
import { absoluteFilePath } from '../fileAddresses.js';
import { isExactRecord, isNonEmptyText, isPositiveSafeInteger, isRecord } from './validation.js';
import {
  decodeProviderRuntime, decodePreparedToolDescriptors, decodeWebSearchBinding,
  decodeSelectedPluginSnapshot, decodeSkillReferences, decodeRunRuntimeReleased,
} from './runtimeDecoders.js';
import { decodeToolPromptProviderSnapshots, prepareToolPromptContributions } from '../toolPromptContributions.js';
import { createProviderToolAliases, aliasesForNewCoreInterface } from '../providerToolCodec.js';
import { sessionControlToolDefinitions } from '../sessionControls.js';
import { decodeSessionEnvironment } from '../sessionEnvironment.js';
import { USER_SYSTEM_PROMPT_ID } from '../coreInstructions.js';
import { conversationFormat } from '../productInstructions.js';
import { decodeResponseStyle, responseStyleInstruction } from '../responseStyle.js';


interface HttpRunPreparationPortOptions extends HttpPortOptions {
  codingTools?: boolean;
  stableCoreInstructions: readonly InstructionContribution[];
  promptContributions?: readonly InstructionContribution[];
  environmentInstructions?: ProductEnvironmentInstructions;
}

export class HttpRunPreparationPort extends LocalAgentHttpPort implements RunPreparationPort {
  readonly #instructions: readonly InstructionContribution[];
  readonly #environmentInstructions?: ProductEnvironmentInstructions;
  readonly #codingTools: boolean;

  constructor(options: HttpRunPreparationPortOptions) {
    super(options);
    this.#codingTools = options.codingTools === true;
    this.#environmentInstructions = options.environmentInstructions;
    this.#instructions = Object.freeze([...options.stableCoreInstructions, ...(options.promptContributions ?? [])]
      .map((instruction) => Object.freeze({ ...instruction })));
  }

  async prepare(request: PrepareRunRuntimeRequest): Promise<PreparedRunRuntime> {
    try { return await this.prepareView(request); }
    catch (cause) {
      if (!request.modelActivation || cause instanceof RemoteRejection) throw cause;
      const error = errorFact(cause);
      const detail = isLocalAgentErrorValue(error) ? error : undefined;
      throw new LoopFailure('plugin_activation_outcome_unknown', 'No conclusive plugin preparation receipt; do not automatically retry.'
        + (detail ? ` ${detail.code}: ${detail.message}` : ''), detail?.diagnostics);
    }
  }

  private async prepareView(request: PrepareRunRuntimeRequest): Promise<PreparedRunRuntime> {
    const { previousProviderToolAliases, existingPresentation, ...kernelRequest } = request;
    const shared = !existingPresentation || existingPresentation.coreToolInterface === 'shared';
    const coding = existingPresentation ? existingPresentation.codingTools === true : this.#codingTools;
    const path = '/api/local-agent/runtime/prepare-run';
    const init = {
      method: 'POST',
      body: JSON.stringify(kernelRequest),
    };
    // Restore only looks up an existing binding. Preparation may start MCP servers
    // and acquire resources; retain its reply so its original owner can release them.
    const value = request.restoreEnvironment ? await this.control(path, init) : await this.json(path, init);
    // Establish release ownership before decoding the rest of the prepared runtime.
    if (!isRecord(value)
      || value.schemaVersion !== LOCAL_AGENT_PROTOCOL_VERSION
      || value.type !== 'run.runtime.prepared'
      || value.sessionId !== request.sessionId
      || value.runId !== request.runId
      || !isNonEmptyText(value.kernelCatalogSnapshotRef)
    ) throw new Error('run_runtime_prepared_invalid');
    const releaseRequest = {
      sessionId: request.sessionId,
      runId: request.runId,
      kernelCatalogSnapshotRef: value.kernelCatalogSnapshotRef,
    };
    try {
      if (!isExactRecord(value, [
        'schemaVersion', 'type', 'sessionId', 'runId', 'provider', 'webSearch', 'extensionGenerationRef',
        'kernelCatalogSnapshotRef', 'tools', 'toolPromptProviders', 'pluginConfig', 'selectedPlugins',
        'environment', 'agentCapabilities', 'contextManagement',
      ], ['legacyContinuationKey', 'approvalReviewer', 'approvalReviewerError', 'agentToolsEnabled', 'toolSelection', 'projectInstructions', 'userSystemPrompt',
        'responseStyle', 'collaborationRole', 'mode', 'subagentSettings', 'skillReferences'])
        || !isNonEmptyText(value.extensionGenerationRef)) throw new Error('run_runtime_prepared_invalid');
      if (value.collaborationRole !== undefined && value.collaborationRole !== 'planner' && value.collaborationRole !== 'standard') throw new Error('session_role_invalid');
      if (value.mode !== undefined && value.mode !== 'minimal' && value.mode !== 'full') throw new Error('session_mode_invalid');
      const agentCapabilities = decodeAgentCapabilities(value.agentCapabilities);
      const subagentSettings = value.subagentSettings === undefined ? undefined : decodeAgentSettings(value.subagentSettings);
      if (value.agentToolsEnabled === true && !subagentSettings) throw new Error('agent_settings_missing');
      const toolSelection = value.toolSelection === undefined ? undefined : decodeAgentToolSelection(value.toolSelection);
      if (value.agentToolsEnabled !== undefined && typeof value.agentToolsEnabled !== 'boolean') throw new Error('agent_runtime_capabilities_invalid');
      const provider = decodeProviderRuntime(value.provider);
      const legacy = value.legacyContinuationKey;
      if (legacy !== undefined && (!request.legacyModelContext || typeof legacy !== 'string'
        || !/^model-context:[a-f0-9]{64}$/u.test(legacy))) throw new Error('run_runtime_prepared_invalid');
      const approvalReviewer = value.approvalReviewer === undefined
        ? undefined : decodeProviderRuntime(value.approvalReviewer);
      const approvalReviewerError = value.approvalReviewerError;
      if (approvalReviewerError !== undefined
        && (approvalReviewer !== undefined || !isLocalAgentErrorValue(approvalReviewerError))) {
        throw new Error('run_runtime_approval_reviewer_error_invalid');
      }
      if (provider.reasoningEffortOverride !== request.reasoningEffortOverride) {
        throw new Error('run_runtime_reasoning_override_mismatch');
      }
      const pluginConfig = decodeRunPluginConfig(value.pluginConfig);
      if (pluginConfig.extensionGenerationRef !== value.extensionGenerationRef) {
        throw new Error('run_runtime_extension_identity_mismatch');
      }
      if (request.profileId !== undefined && provider.profileId !== request.profileId) {
        throw new Error('run_runtime_profile_identity_mismatch');
      }
      const tools = [...decodePreparedToolDescriptors(value.tools)];
      const webSearch = decodeWebSearchBinding(value.webSearch, provider, tools);
      const selectedPlugins = decodeSelectedPluginSnapshot(
        value.selectedPlugins,
        value.extensionGenerationRef,
        request,
      );
      const toolPromptProviders = decodeToolPromptProviderSnapshots(value.toolPromptProviders);
      const toolPromptContributions = prepareToolPromptContributions(
        toolPromptProviders,
        tools,
        selectedPlugins,
      );
      const providerToolAliases = createProviderToolAliases([
        ...tools
          .filter((tool) => tool.availability === 'callable')
          .map((tool) => tool.name),
        ...(toolSelection?.controls ?? sessionControlToolDefinitions().map(tool => tool.name)),
      ], existingPresentation ? previousProviderToolAliases : aliasesForNewCoreInterface(previousProviderToolAliases),
        shared ? 'shared' : coding);
      const { data: environment } = decodeSessionEnvironment(value.environment);
      const userPrompt = userSystemPromptContribution(value.userSystemPrompt);
      const style = decodeResponseStyle(value.responseStyle);
      // Validate Kernel sources on every response. Only a new run composes their wording.
      const project = projectInstructionContributions(value.projectInstructions, coding);
      const instructions = existingPresentation?.instructions
        ?? [...this.#instructions,
          ...(style && value.mode === 'full' && this.#instructions.some(item => item.id === conversationFormat.id)
            ? responseStyleInstruction(style) : []),
          ...userPrompt, ...(this.#environmentInstructions?.(environment) ?? []), ...project];
      return {
        ...(legacy ? { legacyContinuationKey: legacy } : {}),
        runtimeSnapshot: Object.freeze({
          ...(value.collaborationRole ? { collaborationRole: value.collaborationRole } : {}),
          ...(value.mode ? { mode: value.mode as 'minimal' | 'full' } : {}),
          ...(shared ? { coreToolInterface: 'shared' as const } : {}),
          ...(coding ? { codingTools: true as const } : {}),
          contextManagement: decodeContextManagementSettings(value.contextManagement),
          ...(subagentSettings ? { subagentSettings } : {}),
          agentCapabilities,
          ...(toolSelection ? { toolSelection } : {}),
          ...(value.agentToolsEnabled === true ? { agentToolsEnabled: true } : {}),
          runRuntimeSnapshotRef: `run-runtime:${request.sessionId}:${request.runId}`,
          extensionGenerationRef: value.extensionGenerationRef,
          kernelCatalogSnapshotRef: value.kernelCatalogSnapshotRef,
          provider,
          ...(approvalReviewer ? { approvalReviewer } : {}),
          ...(approvalReviewerError ? { approvalReviewerError: structuredClone(approvalReviewerError) } : {}),
          webSearch,
          environment,
          permissions: pluginConfig.permissions,
          instructions: [...runtimeInstructions(instructions)],
          tools,
          toolPromptContributions: toolPromptContributions as PreparedToolPromptContribution[],
          providerToolAliases,
          selectedPlugins,
          ...(value.skillReferences === undefined ? {} : { skillReferences: decodeSkillReferences(value.skillReferences) }),
        }),
      };
    } catch (error) {
      // Only initial acquisition owns whole-run rollback. A captured presentation or an
      // explicit same-run operation borrows resources that still serve other calls and jobs.
      if (existingPresentation || request.restoreEnvironment || request.modelActivation
        || request.rebindHost || request.refreshPlugins !== undefined) throw error;
      try {
        await this.release(releaseRequest);
      } catch (releaseError) {
        throw new AggregateError([error, releaseError], 'run_runtime_prepare_rollback_failed');
      }
      throw error;
    }
  }

  async retireToolViews(request: RetireToolViewsRequest): Promise<void> {
    const value = await this.json('/api/local-agent/runtime/retire-tool-views', {
      method: 'POST', body: JSON.stringify(request),
    });
    if (!isExactRecord(value, ['sessionId', 'runId', 'keepKernelCatalogSnapshotRef'])
      || value.sessionId !== request.sessionId || value.runId !== request.runId
      || value.keepKernelCatalogSnapshotRef !== request.keepKernelCatalogSnapshotRef) {
      throw new Error('tool_views_retired_invalid');
    }
  }

  readonly resolveAttachmentLocations: ResolveAttachmentLocations = async (query, signal) => {
    const rows = await this.control<unknown>('/api/local-agent/runtime/attachment-locations', {
      method: 'POST', body: JSON.stringify(query), signal,
    });
    const path = (value: unknown) => isNonEmptyText(value) && !value.includes('\0') && absoluteFilePath(value);
    if (!isExactRecord(rows, ['roots', 'locations']) || !Array.isArray(rows.roots) || !Array.isArray(rows.locations)
      || rows.roots.some(root => !isExactRecord(root, ['workspaceId','path']) || !isNonEmptyText(root.workspaceId) || (root.path !== null && !path(root.path)))
      || rows.locations.some(row => !isExactRecord(row, ['sequence','referenceId','workspaceId'], ['path','error'])
        || !isPositiveSafeInteger(row.sequence) || !query.sequences.includes(row.sequence)
        || !isNonEmptyText(row.referenceId) || !isNonEmptyText(row.workspaceId)
        || (row.error === undefined ? !path(row.path) : !isNonEmptyText(row.error) || row.path !== undefined))) {
      throw new Error('attachment_locations_invalid');
    }
    return { roots: rows.roots, locations: rows.locations };
  };

  async release(request: ReleaseRunRuntimeRequest): Promise<ReleaseRunRuntimeResult> {
    const released = decodeRunRuntimeReleased(await this.control('/api/local-agent/runtime/release-run', {
      method: 'POST',
      body: JSON.stringify(request),
    }), request);
    return Object.freeze({
      kernelCatalogSnapshotRef: released.kernelCatalogSnapshotRef,
      alreadyReleased: released.alreadyReleased,
      ...(released.recoveredAfterRestart ? { recoveredAfterRestart: true as const } : {}),
    });
  }
}

function userSystemPromptContribution(value: unknown): InstructionContribution[] {
  if (value === undefined) return [];
  if (typeof value !== 'string' || Buffer.byteLength(value) > 64 * 1024) throw new Error('run_runtime_user_system_prompt_invalid');
  return value.trim() ? [{ id: USER_SYSTEM_PROMPT_ID, text: value }] : [];
}

function projectInstructionContributions(value: unknown, coding = false): InstructionContribution[] {
  if (value === undefined) return [];
  if (!Array.isArray(value)) throw new Error('run_runtime_project_instructions_invalid');
  const sources = value.map(source => {
    if (!isExactRecord(source, ['path', 'text']) || !isNonEmptyText(source.path)
      || typeof source.text !== 'string') throw new Error('run_runtime_project_instructions_invalid');
    return { path: source.path, text: source.text };
  }).filter(source => source.text.trim().length > 0);
  if (sources.length === 0) return [];
  return [{
    id: 'achbit.project-instructions',
    text: ['Project-specific instructions and guidelines:',
      ...(!coding ? ['Project instructions apply to the directory containing each file and its descendants. '
        + 'More specific instructions take precedence within their scope.'] : []),
      ...sources.map(source => `<project_instructions path=${JSON.stringify(source.path)}>\n${source.text}\n</project_instructions>`),
    ].join('\n\n'),
  }];
}
