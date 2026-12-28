import type {
  ContextCompositionTool,
  FilesystemReference,
  JsonObject,
  ModelMessage,
  PreparedToolDescriptor,
  ProviderToolAlias,
  ProviderToolDefinition,
  RunRuntimeSnapshot,
  SessionEvent,
  WorkspaceBindingDisplay,
} from '@achbit/protocol';
import { SESSION_CONTROL_PLAN_PUBLISH } from '@achbit/protocol';
import capabilities from './pluginCapabilities.json' with { type: 'json' };
import { absoluteFilePath, fileWorkspace, type FileAddresses } from './fileAddresses.js';
import type { SessionReadScope } from './sessionReading.js';
import { LoopFailure } from './loopFailure.js';
import { codingToolNames, codingToolView, sharedCodingToolView, decodeCodingRead, encodeCodingRead } from './codingTools.js';

const PROVIDER_TOOL_NAME_PATTERN = /^[A-Za-z0-9_-]{1,64}$/u;
const CANONICAL_TOOL_NAME_PATTERN = /^[A-Za-z0-9_.-]+$/u;
const HASH_SUFFIX_LENGTH = 10;
export const CORE_TOOL_ORDER = [
  'fs.read',
  'fs.write',
  'fs.edit',
  'fs.delete',
  'bash',
  'powershell',
  'web.search',
  'web.fetch',
  'session.read',
  'skill.read',
  'browser.page',
  'browser.service',
  'browser.capture',
  'browser.observe',
  'computer.control',
] as const;

export interface ProviderToolCodec {
  addresses?: FileAddresses;
  readonly codingTools?: boolean;
  readonly sharedCoreTools?: boolean;
  readonly sessionReadScope?: SessionReadScope;
  definitions: readonly ProviderToolDefinition[];
  kernelDefinitions: readonly ProviderToolDefinition[];
  controlDefinitions: readonly ProviderToolDefinition[];
  canonicalByWire: ReadonlyMap<string, string>;
  wireByCanonical: ReadonlyMap<string, string>;
  workspaceIdByHandle: ReadonlyMap<string, string>;
  workspaceHandleById: ReadonlyMap<string, string>;
  workspaceToolNames: ReadonlySet<string>;
  receiptTools: readonly ContextCompositionTool[];
}

interface ProviderMessageToolCodec {
  readonly codingTools?: boolean;
  readonly sharedCoreTools?: boolean;
  /** A rejected model name is replay data, never an executable alias. */
  rejectedWireName?: string;
  wireByCanonical: ReadonlyMap<string, string>;
  workspaceIdByHandle: ReadonlyMap<string, string>;
  workspaceHandleById: ReadonlyMap<string, string>;
  workspaceToolNames: ReadonlySet<string>;
}

const reservedCoreWires = new Set(codingToolNames.values());

/** At a NEW run boundary only, retire conflicting legacy names. Old calls keep their own codec. */
export function aliasesForNewCoreInterface(previous: readonly ProviderToolAlias[] = []): ProviderToolAlias[] {
  return previous.filter(({ canonicalName, wireName }) => codingToolNames.has(canonicalName)
    ? codingToolNames.get(canonicalName) === wireName : !reservedCoreWires.has(wireName));
}

export function createProviderToolAliases(
  canonicalNames: readonly string[],
  previous: readonly ProviderToolAlias[] = [],
  codingTools: boolean | 'shared' = false,
): ProviderToolAlias[] {
  const names = [...new Set(canonicalNames)]
    .sort((left, right) => left.localeCompare(right, 'en'));
  for (const name of names) {
    if (!CANONICAL_TOOL_NAME_PATTERN.test(name)) {
      throw new LoopFailure('provider_tool_name_invalid', `Invalid canonical tool name: ${name}`);
    }
  }

  const bases = new Map(names.map(name => [name, codingTools && codingToolNames.get(name) || readableWireBase(name)]));
  const baseGroups = new Map<string, string[]>();
  for (const name of names) {
    const base = bases.get(name)!;
    baseGroups.set(base, [...(baseGroups.get(base) ?? []), name]);
  }

  const seenWireNames = new Map<string, string>();
  const previousNames = new Set<string>();
  const retained = previous.map(alias => {
    if (!CANONICAL_TOOL_NAME_PATTERN.test(alias.canonicalName)
      || !PROVIDER_TOOL_NAME_PATTERN.test(alias.wireName)
      || previousNames.has(alias.canonicalName) || seenWireNames.has(alias.wireName)) {
      throw new LoopFailure('provider_tool_alias_snapshot_invalid', 'Previous tool aliases are invalid.');
    }
    previousNames.add(alias.canonicalName);
    seenWireNames.set(alias.wireName, alias.canonicalName);
    return { ...alias };
  });
  // Keep existing names and declaration order. New registrations cannot rename
  // existing tools, even when their readable names collide with a new plugin.
  return [...retained, ...names.filter(name => !previousNames.has(name)).map((canonicalName) => {
    const base = bases.get(canonicalName)!;
    const collides = (baseGroups.get(base)?.length ?? 0) > 1 && !(codingTools && codingToolNames.has(canonicalName));
    const needsSuffix = collides || base.length > 64 || seenWireNames.has(base)
      || codingTools === 'shared' && reservedCoreWires.has(base) && !codingToolNames.has(canonicalName);
    const wireName = needsSuffix
      ? `${base.slice(0, 64 - HASH_SUFFIX_LENGTH - 1)}_${shortNameHash(canonicalName)}`
      : base;
    if (!PROVIDER_TOOL_NAME_PATTERN.test(wireName)) {
      throw new LoopFailure(
        'provider_tool_alias_invalid',
        `Invalid provider tool alias: ${canonicalName} -> ${wireName}`,
      );
    }
    const existing = seenWireNames.get(wireName);
    if (existing !== undefined) {
      throw new LoopFailure(
        'provider_tool_alias_conflict',
        `Provider tool alias collision: ${existing} / ${canonicalName}`,
      );
    }
    seenWireNames.set(wireName, canonicalName);
    return { canonicalName, wireName };
  })];
}

export function providerWireName(
  runtime: RunRuntimeSnapshot,
  canonicalName: string,
): string {
  const alias = runtime.providerToolAliases.find((candidate) => (
    candidate.canonicalName === canonicalName
  ));
  if (!alias) {
    throw new LoopFailure(
      'provider_tool_alias_missing',
      `Missing provider tool alias in this run: ${canonicalName}`,
    );
  }
  return alias.wireName;
}

/** One binding-to-model projection for all contexts; optional plugins retain their own definitions. */
export function providerToolView(tools: readonly PreparedToolDescriptor[], runtime: RunRuntimeSnapshot,
  bindings: readonly WorkspaceBindingDisplay[], directories?: readonly WorkspaceBindingDisplay[], addresses?: FileAddresses): readonly PreparedToolDescriptor[] {
  if (runtime.coreToolInterface === 'shared') {
    return sharedCodingToolView(hostShellToolView(tools, runtime, bindings, directories, true, addresses));
  }
  const selection = runtime.toolSelection;
  const compact = runtime.codingTools === true && selection?.plugins === false && selection.controls?.length === 0
    && selection.kernel?.every(name => codingToolNames.has(name)) === true;
  return codingToolView(hostShellToolView(tools, runtime, bindings, directories, compact, addresses), runtime.codingTools === true, compact);
}

/** Render the actual Shell route and only the permission requests its policy can admit. */
export function hostShellToolView(
  tools: readonly PreparedToolDescriptor[],
  runtime: RunRuntimeSnapshot,
  bindings: readonly WorkspaceBindingDisplay[],
  directories: readonly WorkspaceBindingDisplay[] | undefined,
  compact = false, addresses?: FileAddresses,
): readonly PreparedToolDescriptor[] {
  const composition = runtime.environment.agentComposition;
  const hostForbidden = isRecord(composition) && isRecord(composition.policyConstraints)
    && composition.policyConstraints.allowHostExecution === false;
  const host = Boolean(directories?.length) && runtime.permissions['agent.permissions.shellAccess'] === 'full' && !hostForbidden;
  const directoryIds = new Set((directories ?? []).map(binding => binding.workspaceId));
  const hasResources = bindings.some(binding => !directoryIds.has(binding.workspaceId));
  const handles = bindings.flatMap(({workspaceId}, i) =>
    directoryIds.has(workspaceId) || addresses?.resourceOnly.has(workspaceId) ? [] : [workspaceHandle(i)]);
  const fileScope = handles.length ? `File references (${handles.join(', ')})` : 'File references';
  return tools.map(tool => {
    if (tool.origin !== 'coreBuiltin' || (tool.name !== 'bash' && tool.name !== 'powershell')) return tool;
    const inputSchema = structuredClone(tool.inputSchema);
    const properties = inputSchema.properties;
    if (!isRecord(properties)) throw new LoopFailure('provider_workspace_schema_invalid', `Invalid Shell schema for ${tool.name}.`);
    if (host || hostForbidden) delete properties.requestHostPermission;
    if (host && !hasResources) {
      delete properties.requestFileAccess;
      delete properties.requestNetworkPermission;
    }
    if (!compact && host && tool.name === 'bash' && isRecord(properties.command)) {
      properties.command.description = 'Bash script in the selected workspace. Preserve the target command\'s exit status through pipelines and trailing diagnostics.';
    }
    const shell = tool.name === 'bash' ? 'Bash' : 'PowerShell';
    const discovery = tool.name === 'bash' ? ' Use ls or find when the target path is unknown.' : ' List or search when the target path is unknown.';
    const access = hasResources
      ? `Project and session directories use host-user filesystem permissions. ${fileScope} retain their own access permissions.`
      : "Commands run as the host user and can write files writable by that user.";
    const target = runtime.environment.shell;
    const environment = isRecord(target) && target.tool === tool.name
      ? `\nCommand environment: ${target.dialect} on ${runtime.environment.os} (${runtime.environment.arch}).` : '';
    let description = host ? `Run ${shell} from the selected workspace. ${access}${discovery}` : tool.description;
    if (compact) {
      // Scope comes from the resolved route; discovery is already in the callable-tool rules.
      if (!host) description = `Run ${shell} in the workspace sandbox. Project writes need authorized output paths; session scratch space is writable.`;
      else description = hasResources
        ? `Run ${shell} as the host user in project and session directories. ${fileScope} retain their own permissions.`
        : `Run ${shell} as the host user in the selected workspace.`;
      if (runtime.coreToolInterface !== 'shared' && tool.name === 'bash' && isRecord(properties.command)) properties.command.description = host
        ? 'Bash script; preserve the target exit status.'
        : 'Bash script. Sandbox HOME is session-local; TMPDIR lasts one call. Preserve the target exit status.';
      if (isRecord(properties.timeout)) properties.timeout.description = 'Seconds; omit for no time limit.';
      if (isRecord(properties.requestHostPermission)) properties.requestHostPermission.description = 'Reason to run on the host instead of in the sandbox.';
      if (isRecord(properties.requestNetworkPermission)) properties.requestNetworkPermission.description = 'If this sandboxed command needs the network, give its destination and purpose with the call. Omit if already granted.';
      if (isRecord(properties.requestFileAccess)) properties.requestFileAccess.description = 'External absolute paths only. Approved read-only grants can be reused in this task and file environment.';
    }
    return { ...tool, inputSchema, description: description + environment };
  });
}

export function createProviderToolCodec(
  runtimeTools: readonly PreparedToolDescriptor[],
  controls: readonly ProviderToolDefinition[],
  aliases: readonly ProviderToolAlias[],
  workspaceBindings: readonly WorkspaceBindingDisplay[],
  sessionReadScope?: SessionReadScope,
  codingTools = false,
  sharedCoreTools = false,
  addresses?: FileAddresses,
): ProviderToolCodec {
  const workspaceToolNames = new Set(runtimeTools
    .filter(isWorkspaceScopedTool)
    .map((tool) => tool.name));
  const callableKernel = runtimeTools.filter((tool) => tool.availability === 'callable');
  const byName = new Map(callableKernel.map((tool) => [tool.name, tool]));
  const order: readonly string[] = sharedCoreTools || codingTools ? [...codingToolNames.keys(), ...CORE_TOOL_ORDER] : CORE_TOOL_ORDER;
  const core = callableKernel.filter((tool) => tool.origin === 'coreBuiltin')
    .sort((left, right) => {
      const position = (name: string) => {
        const index = order.indexOf(name);
        return index < 0 ? order.length : index;
      };
      return position(left.name) - position(right.name) || left.name.localeCompare(right.name, 'en');
    })
    .map((tool) => freezeProviderToolDefinition(tool, workspaceToolNames.has(tool.name)));
  const plugin = callableKernel
    .filter((tool) => tool.origin === 'extension')
    .map((tool) => {
      if (tool.origin !== 'extension' || !tool.pluginUri) {
        throw new LoopFailure('plugin_tool_origin_invalid', `Invalid plugin tool origin: ${tool.name}`);
      }
      return tool;
    })
    .sort((left, right) => (
      aliases.findIndex(alias => alias.canonicalName === left.name)
      - aliases.findIndex(alias => alias.canonicalName === right.name)
    ))
    .map((tool) => freezeProviderToolDefinition(tool, workspaceToolNames.has(tool.name)));
  const kernel = [...core, ...plugin];
  const control = controls
    .map((tool) => freezeProviderToolDefinition(tool))
    .sort((left, right) => left.name.localeCompare(right.name, 'en'));
  const workspaceIdByHandle = new Map<string, string>();
  const workspaceHandleById = new Map<string, string>();
  workspaceBindings.forEach((binding, index) => {
    const handle = workspaceHandle(index);
    workspaceIdByHandle.set(handle, binding.workspaceId);
    workspaceHandleById.set(binding.workspaceId, handle);
  });
  const canonical = [...core, ...control, ...plugin];
  const callableNames = new Set<string>();
  for (const tool of canonical) {
    if (callableNames.has(tool.name)) {
      throw new LoopFailure('provider_tool_name_conflict', `Provider tool name collision: ${tool.name}`);
    }
    callableNames.add(tool.name);
  }

  const canonicalByWire = new Map<string, string>();
  const wireByCanonical = new Map<string, string>();
  for (const alias of aliases) {
    if (
      !CANONICAL_TOOL_NAME_PATTERN.test(alias.canonicalName)
      || !PROVIDER_TOOL_NAME_PATTERN.test(alias.wireName)
      || wireByCanonical.has(alias.canonicalName)
      || canonicalByWire.has(alias.wireName)
    ) {
      throw new LoopFailure(
        'provider_tool_alias_snapshot_invalid',
        'Invalid provider tool alias map pinned to the run.',
      );
    }
    wireByCanonical.set(alias.canonicalName, alias.wireName);
    if (callableNames.has(alias.canonicalName)) {
      canonicalByWire.set(alias.wireName, alias.canonicalName);
    }
  }
  for (const name of callableNames) {
    if (!wireByCanonical.has(name)) {
      throw new LoopFailure(
        'provider_tool_alias_missing',
        `The pinned provider tool alias map is missing: ${name}`,
      );
    }
  }

  const encoded = new Map<string, ProviderToolDefinition>();
  for (const tool of canonical) {
    encoded.set(tool.name, Object.freeze({
      ...tool,
      name: wireByCanonical.get(tool.name)!,
    }));
  }
  const encodedFor = (tools: readonly ProviderToolDefinition[]) => Object.freeze(
    tools.map((tool) => encoded.get(tool.name)!),
  );
  const receiptTools = Object.freeze(canonical.map((tool): ContextCompositionTool => {
    const wireName = wireByCanonical.get(tool.name)!;
    const runtimeTool = byName.get(tool.name);
    return Object.freeze({
      itemId: tool.name,
      label: wireName,
      canonicalName: tool.name,
      wireName,
      origin: runtimeTool?.origin ?? 'sessionControl',
      availability: runtimeTool?.availability ?? 'callable',
      ...(runtimeTool?.pluginUri ? { pluginUri: runtimeTool.pluginUri } : {}),
    });
  }));
  return Object.freeze({
    definitions: encodedFor(canonical),
    codingTools, sharedCoreTools, addresses,
    kernelDefinitions: encodedFor(kernel),
    controlDefinitions: encodedFor(control),
    canonicalByWire,
    wireByCanonical,
    workspaceIdByHandle,
    workspaceHandleById,
    workspaceToolNames,
    sessionReadScope,
    receiptTools,
  });
}

function workspaceHandle(index: number): string {
  return index === 0 ? 'primary' : `workspace${index + 1}`;
}

export function providerWorkspaceBindings(
  bindings: readonly WorkspaceBindingDisplay[],
): Array<{ handle: string; displayName: string }> {
  return bindings.map((binding, index) => ({
    handle: workspaceHandle(index),
    displayName: binding.displayName,
  }));
}

export function workspaceHandleMap(bindings: readonly WorkspaceBindingDisplay[]): Map<string, string> {
  return new Map(bindings.map((binding, index) => [binding.workspaceId, workspaceHandle(index)]));
}

// Only a formal directory needs a workspace selector for relative Plan targets.
// Reading the original message from history must preserve the same distinction.
export function suppliedLocation(path: string, kind: unknown, workspaceId: string,
  handles: ReadonlyMap<string, string>, addresses: FileAddresses) {
  const workspace = handles.get(workspaceId);
  if (kind === 'directory' && workspace && !addresses.resourceOnly.has(workspaceId)) return { path, workspace };
  // An external file may require an explicit Plan request for its parent.
  // Keep its sole read address and identify only the existing approval scope.
  if (kind === 'file' && workspace && addresses.resourceOnly.has(workspaceId)
    && !addresses.directories.some(root => root.workspaceId === workspaceId)
    && fileWorkspace(addresses, path) === workspaceId) return { path, planWorkspace: workspace };
  return { path };
}

/** Keep the selection ID for delegation. Never infer a live file from its display name. */
export function providerFilesystemReferences(
  references: readonly FilesystemReference[],
  bindings: readonly WorkspaceBindingDisplay[],
  addresses?: FileAddresses, sequence?: number,
) {
  const handleById = workspaceHandleMap(bindings);
  return references.map((reference) => {
    const location = addresses?.locations.find(row => row.sequence === sequence && row.referenceId === reference.referenceId && row.workspaceId === reference.workspaceId);
    const identity = { referenceId: reference.referenceId, kind: reference.kind };
    if (location?.error) return { ...identity, displayName: reference.displayName, error: location.error };
    const details = reference.kind === 'file'
      ? { mediaType: reference.mediaType, byteLength: reference.byteLength, ...(reference.source ? { source: reference.source } : {}) }
      : {};
    const workspace = handleById.get(reference.workspaceId);
    if (addresses && location?.path && workspace) {
      return { ...identity, ...suppliedLocation(location.path, reference.kind, reference.workspaceId, handleById, addresses), ...details };
    }
    return { referenceId: reference.referenceId, workspace: workspace ?? 'unavailable',
      path: reference.logicalPath, displayName: reference.displayName, kind: reference.kind, ...details };
  });
}

export class InvalidToolField extends LoopFailure {
  constructor(readonly field: string | undefined, message: string, readonly rule = 'additionalProperties') {
    super('tool_input_invalid', message);
  }
}

function dynamicSchema(schema: JsonObject): boolean {
  return ['patternProperties', '$ref', '$dynamicRef', '$recursiveRef', 'allOf', 'anyOf', 'oneOf', 'if', 'then', 'else']
    .some(keyword => Object.hasOwn(schema, keyword));
}

/** Only a flat, closed declaration gives an exhaustive list of top-level keys. */
export function closedToolFields(schema: JsonObject): { allowed: string[]; required: string[] } | undefined {
  const properties = schema.properties;
  if (schema.type !== 'object' || schema.additionalProperties !== false || !isRecord(properties)) return;
  if (dynamicSchema(schema)) return;
  const required = schema.required === undefined ? [] : schema.required;
  if (!Array.isArray(required) || !required.every(key => typeof key === 'string' && Object.hasOwn(properties, key))) return;
  return { allowed: Object.keys(properties), required };
}

function checkPluginFields(codec: ProviderToolCodec, canonicalName: string, input: JsonObject): void {
  const tool = codec.receiptTools.find(item => item.canonicalName === canonicalName);
  if (tool?.origin !== 'extension') return;
  // A forged workspace identity must still take the workspace rejection path.
  if (codec.workspaceToolNames.has(canonicalName) && 'workspaceId' in input) return;
  const schema = codec.definitions.find(definition => definition.name === tool.wireName)?.inputSchema;
  const properties = schema?.properties;
  if (!schema || !isRecord(properties)) return;
  const fields = closedToolFields(schema);
  if (!fields) return;
  const unknown = Object.keys(input).find(key => !Object.hasOwn(properties, key));
  if (unknown === undefined) {
    for (const [key, value] of Object.entries(input)) {
      if (typeof value !== 'number') continue;
      const spec = properties[key];
      if (!isRecord(spec) || (spec.type !== 'integer' && spec.type !== 'number') || dynamicSchema(spec)) continue;
      const minimum = typeof spec.minimum === 'number' ? spec.minimum : undefined;
      const maximum = typeof spec.maximum === 'number' ? spec.maximum : undefined;
      const rule = minimum !== undefined && value < minimum ? 'minimum'
        : maximum !== undefined && value > maximum ? 'maximum' : undefined;
      if (!rule) continue;
      const range = JSON.stringify({ minimum, maximum });
      const field = key.length <= 128 ? key : undefined;
      const label = field === undefined ? 'a numeric field' : JSON.stringify(field);
      throw new InvalidToolField(field, `Use the declared range for ${tool.wireName} ${label}: ${range}.`, rule);
    }
    return;
  }
  const guidance = `Allowed fields: ${JSON.stringify(fields.allowed)}. Required: ${JSON.stringify(fields.required)}.`;
  const field = unknown.length <= 128 ? unknown : undefined;
  const label = field === undefined ? 'with a long name' : JSON.stringify(field);
  throw new InvalidToolField(field, `Undeclared field ${label} for ${tool.wireName}. `
    + (guidance.length <= 1024 ? guidance : 'Use the fields declared in this tool’s current input schema.'));
}

function canInferFileWorkspace(codec: ProviderToolCodec, name: string): boolean {
  if (['fs.read', 'fs.edit', 'fs.write', 'fs.delete'].includes(name)) return true;
  const tool = codec.receiptTools.find(item => item.canonicalName === name);
  return tool?.origin === 'extension' && tool.availability === 'callable'
    && capabilities.some(item => item.uri === tool.pluginUri && item.effect === 'workspaceRead'
      && item.reader?.operation === name && item.reader.fileExtensions?.length);
}

export function decodeProviderToolInput(
  codec: ProviderToolCodec,
  canonicalName: string,
  input: JsonObject,
): JsonObject {
  if (codec.sharedCoreTools && canonicalName === 'fs.read') {
    const wire = codec.wireByCanonical.get(canonicalName);
    const schema = codec.definitions.find(tool => tool.name === wire)?.inputSchema;
    if (schema?.additionalProperties === false && isRecord(schema.properties)) {
      const fields = schema.properties;
      const unknown = Object.keys(input).find(key => key !== 'workspaceId' && !Object.hasOwn(fields, key));
      if (unknown !== undefined) throw new InvalidToolField(unknown, `Undeclared read field: ${unknown}.`);
    }
  } else checkPluginFields(codec, canonicalName, input);
  const decoded = (codec.sharedCoreTools || codec.codingTools) && canonicalName === 'fs.read'
    ? decodeCodingRead(structuredClone(input), codec.sharedCoreTools) : structuredClone(input);
  if (canonicalName === 'session.read' && codec.sessionReadScope?.historyThroughSequence !== undefined
    && decoded.sessionId === codec.sessionReadScope.currentId && !['images', 'resources'].includes(String(decoded.view))) {
    decoded.throughSequence = codec.sessionReadScope.historyThroughSequence;
  }
  if (codec.workspaceToolNames.has(canonicalName)) {
    if (codec.addresses && decoded.workspace === undefined && typeof decoded.path === 'string' && absoluteFilePath(decoded.path)
      && canInferFileWorkspace(codec, canonicalName)) {
      const id = fileWorkspace(codec.addresses, decoded.path);
      if (id && codec.workspaceHandleById.has(id) && !('workspaceId' in decoded)) {
        return { ...decoded, workspaceId: id };
      }
    }
    return decodeWorkspaceHandle(codec, decoded);
  }
  if (canonicalName === SESSION_CONTROL_PLAN_PUBLISH) {
    const manifest = decoded.mutationManifest;
    if (!Array.isArray(manifest)) return decoded;
    decoded.mutationManifest = manifest.map((operation) => {
      if (!isRecord(operation)) return operation;
      return decodeWorkspaceHandle(codec, operation);
    });
  }
  return decoded;
}

export function encodeProviderMessage(
  message: ModelMessage,
  codec: ProviderToolCodec,
  journalCodecsByCallId: ReadonlyMap<string, ProviderMessageToolCodec> = new Map(),
): ModelMessage {
  // Each rewritten tool input is cloned by encodeProviderToolInput below.
  const encoded = { ...message };
  if (!encoded.toolCalls) return encoded;
  encoded.toolCalls = encoded.toolCalls.map((call) => {
    const callCodec: ProviderMessageToolCodec = journalCodecsByCallId.get(call.callId) ?? codec;
    const wire = callCodec.rejectedWireName ?? callCodec.wireByCanonical.get(call.name);
    if (!wire) {
      throw new LoopFailure(
        'provider_tool_continuation_unknown',
        `The tool call has no pinned provider alias for its run: ${call.name}`,
      );
    }
    return {
      ...call,
      name: wire,
      input: typeof call.input === 'string' ? call.input : encodeProviderToolInput(callCodec, call.name, call.input),
    };
  });
  return encoded;
}

/** Calls retain the aliases and workspace handles from the request that produced them. */
export function providerMessageCodecsByCallId(
  events: readonly SessionEvent[],
): ReadonlyMap<string, ProviderMessageToolCodec> {
  const runtimes = new Map<string, Extract<SessionEvent, { type: 'run.started' }>['payload']>();
  const views = new Map<string, RunRuntimeSnapshot>();
  const requests = new Map<string, ProviderMessageToolCodec>();
  const currentRequests = new Map<string, ProviderMessageToolCodec>();
  const result = new Map<string, ProviderMessageToolCodec>();
  for (const event of events) {
    if (event.type === 'run.started') {
      runtimes.set(event.runId, event.payload);
      views.set(event.payload.runtimeSnapshot.kernelCatalogSnapshotRef, event.payload.runtimeSnapshot);
      continue;
    }
    if (event.type === 'run.tools.prepared' || event.type === 'run.host.rebound') {
      const base = runtimes.get(event.runId);
      if (!base) throw new LoopFailure('provider_tool_call_runtime_missing', 'Missing run for tool view.');
      views.set(event.payload.toolView.kernelCatalogSnapshotRef, { ...base.runtimeSnapshot, ...event.payload.toolView });
      continue;
    }
    if (event.type === 'context.composed') {
      const base = runtimes.get(event.runId);
      const runtime = event.payload.kernelCatalogSnapshotRef
        ? views.get(event.payload.kernelCatalogSnapshotRef) : base?.runtimeSnapshot;
      if (!base || !runtime) throw new LoopFailure('provider_tool_call_runtime_missing', 'Missing tool view for provider request.');
      const workspaceIdByHandle = new Map<string, string>();
      const workspaceHandleById = new Map<string, string>();
      event.payload.workspaceBindings.forEach((binding, index) => {
        const handle = workspaceHandle(index);
        workspaceIdByHandle.set(handle, binding.itemId);
        workspaceHandleById.set(binding.itemId, handle);
      });
      const codec = {
        // The old short result formatter must not discard fields from shared-budget calls.
        codingTools: runtime.codingTools === true && runtime.coreToolInterface !== 'shared',
        sharedCoreTools: runtime.coreToolInterface === 'shared',
        wireByCanonical: new Map(runtime.providerToolAliases.map((alias) => [alias.canonicalName, alias.wireName])),
        workspaceIdByHandle, workspaceHandleById,
        workspaceToolNames: new Set(runtime.tools.filter(isWorkspaceScopedTool).map((tool) => tool.name)),
      };
      requests.set(event.payload.providerRequestId, codec);
      currentRequests.set(event.runId, codec);
      continue;
    }
    // Session grants can outlive edited-away calls; tool.requested owns their codec.
    if (event.type === 'approval.requested' || event.type === 'approval.resolved') continue;
    const completion = event.type === 'provider.turn.settled' && event.payload.outcome !== 'cancelled' ? event.payload : undefined;
    const inputs = completion?.toolCallInputs ?? [];
    const callIds = completion ? inputs.map((call) => call.callId)
      : 'callId' in event && event.callId ? [event.callId] : [];
    if (!callIds.length || !('runId' in event) || !event.runId) continue;
    const codec = completion ? requests.get(completion.providerRequestId) : currentRequests.get(event.runId);
    for (const callId of callIds) {
      if (result.has(callId)) continue;
      if (!codec) throw new LoopFailure('provider_tool_call_runtime_missing', `Missing request tool view for call: ${callId}`);
      const rejected = inputs.find((call) => call.callId === callId && call.error?.code === 'provider_tool_alias_unknown');
      result.set(callId, rejected ? { ...codec, rejectedWireName: rejected.toolName } : codec);
    }
  }
  return result;
}

export function canonicalJsonValue(value: unknown): unknown {
  if (Array.isArray(value)) return Object.freeze(value.map(canonicalJsonValue));
  if (!isRecord(value)) return value;
  return Object.freeze(Object.fromEntries(
    Object.keys(value)
      .sort((left, right) => left.localeCompare(right, 'en'))
      .map((key) => [key, canonicalJsonValue(value[key])]),
  ));
}

function readableWireBase(canonical: string): string {
  return canonical.replace(/[.-]/gu, '_');
}

function shortNameHash(value: string): string {
  let left = 0x811c9dc5;
  let right = 0x9e3779b9;
  for (let index = 0; index < value.length; index += 1) {
    const code = value.charCodeAt(index);
    left = Math.imul((left ^ code) >>> 0, 0x01000193) >>> 0;
    right = Math.imul((right ^ code ^ index) >>> 0, 0x85ebca6b) >>> 0;
  }
  return `${left.toString(16).padStart(8, '0')}${right.toString(16).padStart(8, '0')}`
    .slice(0, HASH_SUFFIX_LENGTH);
}

function freezeProviderToolDefinition(
  tool: Pick<ProviderToolDefinition, 'name' | 'description' | 'inputSchema'>,
  workspaceScoped = false,
): ProviderToolDefinition {
  const inputSchema = workspaceScoped
    ? providerWorkspaceSchema(tool.name, tool.inputSchema)
    : tool.inputSchema;
  return Object.freeze({
    name: tool.name,
    description: tool.description,
    inputSchema: canonicalJsonValue(inputSchema) as Record<string, unknown>,
  });
}

function providerWorkspaceSchema(toolName: string, schema: JsonObject): JsonObject {
  const copy = structuredClone(schema);
  if (
    copy.type !== 'object'
    || !isRecord(copy.properties)
    || !Array.isArray(copy.required)
    || 'workspace' in copy.properties
    || 'workspaceId' in copy.properties
  ) {
    throw new LoopFailure(
      'provider_workspace_schema_invalid',
      `Cannot add a logical handle to the workspace schema for ${toolName}.`,
    );
  }
  copy.properties.workspace = {
    type: 'string',
    minLength: 1,
    description: 'Per-call handle. Omit for the default working directory (primary).',
  };
  return copy;
}

/** Lists the logical handles the current run bound; the model needs them to correct its input. */
function availableWorkspaceHandles(codec: ProviderToolCodec): string {
  const handles = [...codec.workspaceIdByHandle.keys()];
  return handles.length > 0 ? handles.join('、') : '(no workspace bindings available for this run)';
}

function decodeWorkspaceHandle(
  codec: ProviderToolCodec,
  input: JsonObject,
): JsonObject {
  if ('workspaceId' in input) {
    throw new LoopFailure(
      'provider_workspace_identity_forbidden',
      'Provider tool input cannot include a canonical workspaceId directly.',
    );
  }
  const handle = input.workspace === undefined ? 'primary' : input.workspace;
  if (typeof handle !== 'string' || !handle) {
    throw new LoopFailure(
      'provider_workspace_handle_required',
      `Workspace tools require a logical workspace handle from this session. Available handles: ${availableWorkspaceHandles(codec)}.`,
    );
  }
  const workspaceId = codec.workspaceIdByHandle.get(handle);
  if (!workspaceId) {
    throw new LoopFailure(
      'provider_workspace_handle_not_bound',
      `Workspace handle ${handle} does not belong to this run. Available handles: ${availableWorkspaceHandles(codec)}.`,
    );
  }
  delete input.workspace;
  input.workspaceId = workspaceId;
  return input;
}

function encodeProviderToolInput(
  codec: ProviderMessageToolCodec,
  canonicalName: string,
  input: JsonObject,
): JsonObject {
  const encoded = (codec.sharedCoreTools || codec.codingTools) && canonicalName === 'fs.read'
    ? encodeCodingRead(structuredClone(input), codec.sharedCoreTools) : structuredClone(input);
  if (codec.workspaceToolNames.has(canonicalName)) {
    return encodeWorkspaceIdentity(codec, encoded);
  }
  if (canonicalName === SESSION_CONTROL_PLAN_PUBLISH) {
    const manifest = encoded.mutationManifest;
    if (!Array.isArray(manifest)) return encoded;
    encoded.mutationManifest = manifest.map((operation) => {
      if (!isRecord(operation)) return operation;
      return encodeWorkspaceIdentity(codec, operation);
    });
  }
  return encoded;
}

export function encodeWorkspaceIdentity(
  codec: Pick<ProviderMessageToolCodec, 'workspaceHandleById'>,
  input: JsonObject,
): JsonObject {
  const workspaceId = input.workspaceId;
  if (typeof workspaceId !== 'string') return input;
  delete input.workspaceId;
  input.workspace = codec.workspaceHandleById.get(workspaceId) ?? 'unavailable';
  return input;
}

function isWorkspaceScopedTool(tool: PreparedToolDescriptor): boolean {
  return tool.possibleEffects.some((effect) => (
    effect === 'workspaceRead'
    || effect === 'workspaceMutation'
    || effect === 'process'
  ));
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === 'object' && !Array.isArray(value);
}
