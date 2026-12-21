import {
  type PreparedToolDescriptor, type ProviderRuntimeSnapshot, isLlmReasoningEffort,
  type RunRuntimeSnapshot, type PrepareRunRuntimeRequest, type SelectedPluginSnapshot,
  type ReleaseRunRuntimeRequest, type ReleaseRunRuntimeResult, KERNEL_REPLY_VERSION,
} from '@achbit/protocol';
import { isRecord, isExactRecord, isNonEmptyText, isPositiveSafeInteger } from './validation.js';
import { validLogicalPath } from '../workspaceBindings.js';


export function decodePreparedToolDescriptors(value: unknown): readonly PreparedToolDescriptor[] {
  if (!Array.isArray(value)) throw new Error('kernel_tool_catalog_invalid');
  const seenNames = new Set<string>();
  const seenBindings = new Set<string>();
  return Object.freeze(value.map((candidate): PreparedToolDescriptor => {
    const fields = [
      'toolBindingRef',
      'name',
      'description',
      'inputSchema',
      'possibleEffects',
      'availability',
      'origin',
    ];
    if (isRecord(candidate) && Object.hasOwn(candidate, 'pluginUri')) fields.push('pluginUri');
    if (isRecord(candidate) && Object.hasOwn(candidate, 'availabilityReason')) fields.push('availabilityReason');
    if (isRecord(candidate) && Object.hasOwn(candidate, 'runtimeStatus')) fields.push('runtimeStatus');
    if (
      !isExactRecord(candidate, fields)
      || !isNonEmptyText(candidate.toolBindingRef)
      || !isNonEmptyText(candidate.name)
      || !/^[A-Za-z0-9_.-]+$/u.test(candidate.name)
      || !isNonEmptyText(candidate.description)
      || !isRecord(candidate.inputSchema)
      || !Array.isArray(candidate.possibleEffects)
      || candidate.possibleEffects.some((effect) => typeof effect !== 'string' || ![
        'localRead',
        'workspaceRead',
        'workspaceMutation',
        'process',
        'network',
        'external',
      ].includes(effect))
      || new Set(candidate.possibleEffects).size !== candidate.possibleEffects.length
      || candidate.availability !== 'callable' && candidate.availability !== 'blocked'
      || candidate.availabilityReason !== undefined && (candidate.availability !== 'blocked'
        || !isExactRecord(candidate.availabilityReason, ['code', 'message'])
        || !isNonEmptyText(candidate.availabilityReason.code) || !isNonEmptyText(candidate.availabilityReason.message))
      || candidate.runtimeStatus !== undefined && !isRecord(candidate.runtimeStatus)
      || candidate.origin !== 'coreBuiltin' && candidate.origin !== 'extension'
      || (candidate.origin === 'coreBuiltin' && candidate.pluginUri !== undefined)
      || (candidate.origin === 'extension'
        && (!isNonEmptyText(candidate.pluginUri)
          || !/^plugin:\/\/[^@\s]+@[^@\s]+$/u.test(candidate.pluginUri)))
      || seenNames.has(candidate.name)
      || seenBindings.has(candidate.toolBindingRef)
    ) throw new Error('kernel_tool_catalog_invalid');
    seenNames.add(candidate.name);
    seenBindings.add(candidate.toolBindingRef);
    return Object.freeze({
      toolBindingRef: candidate.toolBindingRef,
      name: candidate.name,
      description: candidate.description,
      inputSchema: structuredClone(candidate.inputSchema),
      possibleEffects: [...candidate.possibleEffects] as PreparedToolDescriptor['possibleEffects'],
      availability: candidate.availability,
      ...(candidate.availabilityReason ? { availabilityReason: structuredClone(candidate.availabilityReason) as PreparedToolDescriptor['availabilityReason'] } : {}),
      ...(candidate.runtimeStatus ? { runtimeStatus: structuredClone(candidate.runtimeStatus) } : {}),
      origin: candidate.origin,
      ...(candidate.origin === 'extension'
        ? { pluginUri: candidate.pluginUri as PreparedToolDescriptor['pluginUri'] }
        : {}),
    });
  }).sort((left, right) => left.name.localeCompare(right.name, 'en')));
}

export function decodeProviderRuntime(value: unknown): ProviderRuntimeSnapshot {
  if (
    !isExactRecord(value, [
      'providerRuntimeRef',
      'profileId',
      'contextWindowTokens',
      'maxOutputTokens',
      'apiSurface',
      'hostedWebSearch',
    ], ['reasoningEffort', 'reasoningEffortOverride', 'thinking', 'fileInputMediaTypes', 'inputTokenCalibrationKey', 'continuationKey', 'model', 'contextTargetTokens', 'maxInputTokens', 'minimumOutputTokens'])
    || value.model !== undefined && !isNonEmptyText(value.model)
    || !isNonEmptyText(value.providerRuntimeRef)
    || value.inputTokenCalibrationKey !== undefined && (typeof value.inputTokenCalibrationKey !== 'string'
      || value.inputTokenCalibrationKey.length < 1 || value.inputTokenCalibrationKey.length > 128
      || /[^!-~]/u.test(value.inputTokenCalibrationKey))
    || value.continuationKey !== undefined && (typeof value.continuationKey !== 'string'
      || value.continuationKey.length < 1 || value.continuationKey.length > 128 || /[^!-~]/u.test(value.continuationKey))
    || !isNonEmptyText(value.profileId)
    || !isPositiveSafeInteger(value.contextWindowTokens)
    || !isPositiveSafeInteger(value.maxOutputTokens)
    || value.maxOutputTokens >= value.contextWindowTokens
    || value.maxInputTokens !== undefined && (!isPositiveSafeInteger(value.maxInputTokens)
      || value.maxInputTokens > value.contextWindowTokens)
    || value.minimumOutputTokens !== undefined && (!isPositiveSafeInteger(value.minimumOutputTokens)
      || value.minimumOutputTokens > value.maxOutputTokens)
    || value.contextTargetTokens !== undefined && (!isPositiveSafeInteger(value.contextTargetTokens)
      || value.contextTargetTokens >= value.contextWindowTokens || value.maxOutputTokens >= value.contextTargetTokens)
    || typeof value.apiSurface !== 'string'
    || !['chatCompletions', 'responses', 'anthropicMessages', 'ollamaChat'].includes(value.apiSurface)
    || value.hostedWebSearch !== 'none' && value.hostedWebSearch !== 'web_search'
    || value.hostedWebSearch === 'web_search' && value.apiSurface !== 'responses'
    || value.fileInputMediaTypes !== undefined && (!Array.isArray(value.fileInputMediaTypes)
      || value.fileInputMediaTypes.some(type => type !== 'application/pdf')
      || new Set(value.fileInputMediaTypes).size !== value.fileInputMediaTypes.length
      || value.fileInputMediaTypes.length > 0 && value.apiSurface !== 'chatCompletions')
    || [value.reasoningEffort, value.reasoningEffortOverride].some((effort) => effort !== undefined && !isLlmReasoningEffort(effort))
    || value.thinking !== undefined && value.thinking !== 'enabled' && value.thinking !== 'disabled'
    || value.reasoningEffortOverride !== undefined && (value.reasoningEffort !== value.reasoningEffortOverride || value.thinking === 'disabled')
  ) throw new Error('provider_runtime_snapshot_invalid');
  return Object.freeze({
    providerRuntimeRef: value.providerRuntimeRef,
    ...(typeof value.model === 'string' ? {model:value.model} : {}),
    ...(value.inputTokenCalibrationKey !== undefined ? { inputTokenCalibrationKey: value.inputTokenCalibrationKey as string } : {}),
    ...(value.continuationKey !== undefined ? { continuationKey: value.continuationKey as string } : {}),
    profileId: value.profileId,
    fileInputMediaTypes: [...((value.fileInputMediaTypes ?? []) as string[])],
    contextWindowTokens: value.contextWindowTokens,
    ...(value.maxInputTokens !== undefined ? { maxInputTokens: value.maxInputTokens } : {}),
    ...(value.minimumOutputTokens !== undefined ? { minimumOutputTokens: value.minimumOutputTokens } : {}),
    ...(value.contextTargetTokens !== undefined ? { contextTargetTokens: value.contextTargetTokens } : {}),
    maxOutputTokens: value.maxOutputTokens,
    apiSurface: value.apiSurface as ProviderRuntimeSnapshot['apiSurface'],
    hostedWebSearch: value.hostedWebSearch as ProviderRuntimeSnapshot['hostedWebSearch'],
    ...(value.reasoningEffort ? { reasoningEffort: value.reasoningEffort as ProviderRuntimeSnapshot['reasoningEffort'] } : {}),
    ...(value.reasoningEffortOverride ? { reasoningEffortOverride: value.reasoningEffortOverride as ProviderRuntimeSnapshot['reasoningEffortOverride'] } : {}),
    ...(value.thinking ? { thinking: value.thinking } : {}),
  });
}

export function decodeWebSearchBinding(
  value: unknown,
  provider: ProviderRuntimeSnapshot,
  tools: readonly PreparedToolDescriptor[],
): RunRuntimeSnapshot['webSearch'] {
  const kernelSearchCallable = tools.some((tool) => (
    tool.name === 'web.search' && tool.availability === 'callable'
  ));
  if (
    isExactRecord(value, ['owner', 'providerToolType'])
    && value.owner === 'providerHosted'
    && value.providerToolType === 'web_search'
    && provider.apiSurface === 'responses'
    && provider.hostedWebSearch === 'web_search'
    && !kernelSearchCallable
  ) return Object.freeze({ owner: 'providerHosted', providerToolType: 'web_search' });
  if (
    isExactRecord(value, ['owner', 'toolName'])
    && value.owner === 'kernelAdapter'
    && value.toolName === 'web.search'
    && kernelSearchCallable
  ) return Object.freeze({ owner: 'kernelAdapter', toolName: 'web.search' });
  if (
    isExactRecord(value, ['owner'])
    && value.owner === 'unavailable'
    && !kernelSearchCallable
  ) return Object.freeze({ owner: 'unavailable' });
  throw new Error('run_runtime_web_search_binding_invalid');
}

export function decodeSkillReferences(value: unknown): import('@achbit/protocol').SkillReference[] {
  if (!Array.isArray(value)) throw new Error('skill_references_invalid');
  const seen = new Set<string>();
  return value.map(item => {
    if (!isExactRecord(item, ['uri','displayName','shortDescription'], ['workspaceId','path'])
      || !isNonEmptyText(item.uri) || !/^plugin:\/\/[\w.-]+@[\w.-]+$/u.test(item.uri) || seen.has(item.uri)
      || !isNonEmptyText(item.displayName) || !isNonEmptyText(item.shortDescription)
      || (item.workspaceId === undefined) !== (item.path === undefined)
      || item.path !== undefined && (!isNonEmptyText(item.workspaceId) || !isNonEmptyText(item.path) || !validLogicalPath(item.path))) throw new Error('skill_reference_invalid');
    seen.add(item.uri);
    return {uri:item.uri, displayName:item.displayName, shortDescription:item.shortDescription,
      ...(isNonEmptyText(item.workspaceId) && isNonEmptyText(item.path) ? {workspaceId:item.workspaceId,path:item.path} : {})};
  });
}

export function decodeSelectedPluginSnapshot(
  value: unknown,
  extensionGenerationRef: string,
  request: PrepareRunRuntimeRequest,
): SelectedPluginSnapshot {
  if (
    !isExactRecord(value, ['catalogRevision', 'plugins'])
    || !isNonEmptyText(value.catalogRevision)
    || !Array.isArray(value.plugins)
  ) throw new Error('selected_plugin_snapshot_invalid');
  const seen = new Set<string>();
  const plugins = value.plugins.map((plugin) => {
    if (
      !isExactRecord(plugin, [
        'uri',
        'pluginArtifactRef',
        'pluginInstanceRef',
        'extensionGenerationRef',
        'capabilityRefs',
      ], ['skillEntryPath'])
      || plugin.skillEntryPath !== undefined && !isNonEmptyText(plugin.skillEntryPath)
      || typeof plugin.uri !== 'string'
      || !/^plugin:\/\/[A-Za-z0-9][A-Za-z0-9._-]*@[A-Za-z0-9][A-Za-z0-9._-]*$/u.test(plugin.uri)
      || seen.has(plugin.uri)
      || !isNonEmptyText(plugin.pluginArtifactRef)
      || !isNonEmptyText(plugin.pluginInstanceRef)
      || plugin.extensionGenerationRef !== extensionGenerationRef
      || !Array.isArray(plugin.capabilityRefs)
      || plugin.capabilityRefs.some((capability) => !isNonEmptyText(capability))
    ) throw new Error('selected_plugin_snapshot_invalid');
    seen.add(plugin.uri);
    return {
      uri: plugin.uri as SelectedPluginSnapshot['plugins'][number]['uri'],
      pluginArtifactRef: plugin.pluginArtifactRef,
      pluginInstanceRef: plugin.pluginInstanceRef,
      extensionGenerationRef,
      capabilityRefs: [...plugin.capabilityRefs] as string[],
      ...(plugin.skillEntryPath === undefined ? {} : { skillEntryPath: plugin.skillEntryPath }),
    };
  });
  const requested = request.pluginSelections ?? [];
  const admitted = [...requested, ...(request.inheritedPluginSelections ?? [])];
  const matches = (selection: (typeof admitted)[number], plugin: (typeof plugins)[number]) =>
    selection.previousMcpRegistration === undefined ? selection.uri === plugin.uri
      : plugin.uri.endsWith('@mcp') && plugin.capabilityRefs.filter(ref => ref.startsWith('mcp-server:')).length === 1
        && plugin.capabilityRefs.includes(`mcp-server:${selection.previousMcpRegistration}`);
  if (
    (admitted.length > 0 || request.restoreEnvironment)
    && (
      (!request.refreshPlugins && requested.some(selection => !plugins.some(plugin => matches(selection, plugin))))
      || plugins.some(plugin => !admitted.some(selection => matches(selection, plugin)))
    )
  ) throw new Error('selected_plugin_snapshot_identity_mismatch');
  return {
    catalogRevision: value.catalogRevision,
    plugins,
  };
}

export function decodeRunRuntimeReleased(
  value: unknown,
  request: ReleaseRunRuntimeRequest,
): ReleaseRunRuntimeResult {
  if (
    !isExactRecord(value, [
      'schemaVersion',
      'type',
      'sessionId',
      'runId',
      'kernelCatalogSnapshotRef',
      'released',
      'alreadyReleased',
    ], ['recoveredAfterRestart'])
    || value.schemaVersion !== KERNEL_REPLY_VERSION
    || value.type !== 'tool.catalog.released'
    || value.sessionId !== request.sessionId
    || value.runId !== request.runId
    || value.kernelCatalogSnapshotRef !== request.kernelCatalogSnapshotRef
    || value.released !== true
    || typeof value.alreadyReleased !== 'boolean'
    || (value.recoveredAfterRestart !== undefined && value.recoveredAfterRestart !== true)
  ) throw new Error('kernel_tool_catalog_released_invalid');
  return Object.freeze({
    kernelCatalogSnapshotRef: request.kernelCatalogSnapshotRef,
    alreadyReleased: value.alreadyReleased,
    ...(value.recoveredAfterRestart ? { recoveredAfterRestart: true as const } : {}),
  });
}
