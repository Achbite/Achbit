import capabilities from './pluginCapabilities.json' with { type: 'json' };
import { hasHostShellEnvelope, readHostShellReceipt, sandboxDiagnosticFromOutput, sandboxProgramReport, isManagedProcessSnapshot, type ContextCompositionTool, type JsonObject, type LocalAgentError, type ManagedProcessSnapshot, type ProviderToolDefinition, type SessionEvent, type ToolExecutionRecord, type ToolInputIssue } from '@achbit/protocol';
import { closedToolFields, encodeWorkspaceIdentity, suppliedLocation } from './providerToolCodec.js';
import { LoopFailure } from './loopFailure.js';
import { approvedSetupUri, declinedSetupGuidance, unsuccessfulSetupGuidance, isPluginSetup, type SetupBarrier } from './pluginSetup.js';
import { codingToolText } from './codingTools.js';
import { absoluteFilePath, type FileAddresses } from './fileAddresses.js';
import { validLogicalPath } from './workspaceBindings.js';

type Approval = Extract<SessionEvent, { type: 'approval.resolved' }>['payload'];
type Handles = ReadonlyMap<string, string>;

function object(value: unknown): value is JsonObject {
  return !!value && typeof value === 'object' && !Array.isArray(value);
}

function fields(value: JsonObject, ...names: string[]): JsonObject {
  return Object.fromEntries(names.filter(name => value[name] !== undefined).map(name => [name, value[name]]));
}

function entries(value: unknown, ...names: string[]): unknown {
  return Array.isArray(value) ? value.map(item => object(item) ? fields(item, ...names) : item) : value;
}

/** Preserve the actual cause and recovery information, not the diagnostic machinery around it. */
function errorDetails(error: LocalAgentError): JsonObject {
  const value = fields({ ...error }, 'code', 'message', 'issues', 'details', 'path', 'operation', 'targets', 'workspaceId');
  if (error.diagnostics) {
    const { causes, secondary, archivePath } = error.diagnostics;
    if (causes?.length) value.causes = causes;
    if (secondary?.length) value.secondary = secondary;
    if (archivePath) value.log = archivePath;
  }
  return value;
}

export function toolError(error: LocalAgentError, handles: Handles): JsonObject {
  return encodeWorkspaceIdentity({ workspaceHandleById: handles }, errorDetails(error));
}

export function rejectionContent(error: LocalAgentError & { issues?: ToolInputIssue[] }, handles: Handles,
  coding: boolean | undefined, kind: 'input' | 'control' | 'indeterminate'): string {
  if (coding) {
    const issues = (error.issues ?? []).filter(issue => issue.message !== error.message)
      .map(issue => `${issue.path}: ${issue.message}`);
    const message = kind === 'indeterminate' ? `Execution outcome unknown. ${error.message}` : error.message;
    const capacity = error.diagnostics?.causes.filter(cause => cause.kind === 'subagentCapacity').map(cause => cause.message) ?? [];
    return [message, ...issues, ...capacity].join('\n');
  }
  const fields = kind === 'input' ? { status: 'inputRejected', executed: false }
    : kind === 'control' ? { accepted: false, executed: false } : { status: 'indeterminate' };
  return JSON.stringify({ ...fields, error: toolError(error, handles) });
}

/** Only suggest an invocation the current request actually declares. No grant or rerun is implied. */
export type ReadSurface = {
  tool: ProviderToolDefinition | undefined;
  handles: Handles;
  tools?: readonly ContextCompositionTool[];
  definitions?: readonly ProviderToolDefinition[];
  setupBarriers?: ReadonlyMap<string, SetupBarrier>;
} | null;
const byteCount = (value: unknown): value is number => typeof value === 'number' && Number.isSafeInteger(value) && value >= 0;
function readArguments(reader: ReadSurface, path: string, startByte: number, workspace?: string) {
  const props = reader?.tool?.inputSchema.properties;
  if (!reader?.tool || !object(props) || !props.path || (startByte && !props.startByte) || (workspace && !props.workspace)) return;
  return { tool: reader.tool.name, input: { path, ...(workspace ? { workspace } : {}), ...(props.startByte ? { startByte } : {}) } };
}

function outputRecovery(value: JsonObject, reader: ReadSurface | undefined, totals?: JsonObject): JsonObject {
  if (value.truncated !== true) return {};
  const files = object(value.fullOutput) ? value.fullOutput : {};
  const sizes = object(value.previewBytes) ? value.previewBytes : {};
  const preview: JsonObject = {};
  for (const key of ['stdout', 'stderr'] as const) {
    const stream = files[key], file = object(stream) ? stream : undefined;
    const text = value[key];
    const total = file?.bytes ?? totals?.[`${key}Bytes`];
    if (total === 0 || !file && total === undefined) continue; // A global truncation flag does not identify a pipe.
    // Old records and sampled job tails can contain lossy UTF-8. Only count original bytes when known.
    const visible = sizes[key] ?? (typeof text === 'string' && !text.includes('\uFFFD') ? Buffer.byteLength(text) : undefined);
    const omitted = byteCount(total) && byteCount(visible) && total >= visible ? total - visible : undefined;
    if (omitted === 0) continue;
    const path = typeof file?.path === 'string' && file.path;
    const read = path && reader && !file?.textReadError && readArguments(reader, path, 0);
    preview[key] = { ...(omitted === undefined ? {} : { omittedBytes: omitted }),
      ...(read ? { read } : file?.textReadError ? { reason: file.textReadError } : !path ? { reason: 'No full archive path was reported for this stream.' }
        : reader !== undefined && !reader?.tool ? { reason: 'No file reader is callable in this request.' } : {}) };
  }
  return Object.keys(preview).length ? { outputRecovery: preview } : !Object.keys(files).length
    ? { outputRecovery: { reason: 'No full output archive was reported.' } } : {};
}

function shellOutput(value: JsonObject, source: { toolName: string; status: string; errorCode?: string }, reader?: ReadSurface, totals?: JsonObject): JsonObject {
  const incomplete = source.status !== 'completed' && source.status !== 'active';
  const sandbox = sandboxDiagnosticFromOutput(value);
  const report = sandboxProgramReport(sandbox, source, value.exitCode);
  const hasSandbox = object(value.details) && Object.hasOwn(value.details, 'sandbox');
  return {
    ...fields(value, 'exitCode'),
    ...(value.stdout ? { stdout: value.stdout } : {}),
    ...(value.stderr ? { stderr: value.stderr } : {}),
    ...(value.timedOut === true ? { timedOut: true } : {}),
    ...(value.truncated === true ? { truncated: true } : {}),
    ...(value.truncated === true || incomplete ? fields(value, 'fullOutput') : {}),
    ...outputRecovery(value, reader, totals),
    ...(report === 'macos_git_tag_lock_reported' ? { recovery: 'Git could not create the requested tag lock (Operation not permitted). The error does not identify the cause. The macOS workspace shell has no tag-write grant. If the tag is needed, the user can write it manually, or request separate Host execution permission if the current policy allows it. Do not retry automatically.' } : {}),
    // Native error details can contain paths or a nested raw execution result. Only the bounded
    // contract crosses this boundary; old records without that contract retain their old view.
    ...(hasSandbox ? { ...fields(value, 'stage'), ...(sandbox ? { details: { sandbox } } : {}) }
      : incomplete && !hasHostShellEnvelope(value) ? fields(value, 'details') : {}),
  };
}

export function managedJobFromRecord(record: ToolExecutionRecord): ManagedProcessSnapshot | undefined {
  if (record.outcome !== 'completed' || !['bash', 'powershell', 'container', 'process'].includes(record.toolName)) return;
  const job = object(record.output) ? record.output.job : undefined;
  return isManagedProcessSnapshot(job) ? job : undefined;
}

function containerProcessFields(native: JsonObject): JsonObject {
  // Exec returns the inspected target; create returns the new ID and its prepared engine.
  const target = object(native.container) ? native.container : undefined;
  const id = target ? target.id : native.containerId;
  const engine = target ? target.engine : native.engine;
  const identity = object(engine) ? Object.fromEntries(Object.entries(fields(engine, 'context', 'endpoint'))
    .filter(([, value]) => typeof value === 'string' && value.trim())) : {};
  return { ...(typeof id === 'string' && id.trim() ? { containerId: id } : {}),
    ...(Object.keys(identity).length ? { engine: identity } : {}),
    ...fields(native, 'projectPath', 'workPath', 'network') };
}

/** A status request or a wake delivers the same bounded command result as a foreground call. */
export function processResult(job: ManagedProcessSnapshot, view: 'start' | 'requested' | 'notification', reader?: ReadSurface): JsonObject {
  const result: JsonObject = { jobId: job.jobId, status: job.status };
  if (view === 'start' && job.status === 'active') return result;
  if (!['bash', 'powershell', 'container'].includes(job.toolName)) {
    return { ...result, tool: job.toolName,
      ...(job.result === undefined ? {} : { result: object(job.result) ? extensionOutput(job.toolName, job.result) : job.result }),
      ...(job.error ? { error: errorDetails(job.error) } : {}) };
  }
  const out = job.output;
  const tail = view === 'notification';
  const native = object(job.result) ? job.result : {};
  const source = { ...job, errorCode: job.error?.code };
  const host = readHostShellReceipt(source, native);
  if (host?.tempCleanup === 'failed') return { ...result, ...host, ...(job.error ? { error: { code: job.error.code } } : {}) };
  const clipped = out.truncated || native.truncated === true || tail && (out.stdout.length > 2000 || out.stderr.length > 2000);
  // Do not start a notification inside a UTF-16 surrogate pair. Its tail can differ from the Kernel's preview.
  const preview = (s: string) => tail && s.length > 2000 ? s.slice(-2000).replace(/^[\uDC00-\uDFFF]/u, '') : s;
  const commandResult = { ...native, previewBytes: undefined, stdout: preview(out.stdout), stderr: preview(out.stderr), truncated: clipped };
  return { ...result, ...shellOutput(commandResult, source, reader, { stdoutBytes: out.stdoutBytes, stderrBytes: out.stderrBytes }),
    ...(job.toolName === 'container' ? containerProcessFields(native) : {}),
    ...(job.error ? { error: errorDetails(job.error) } : {}) };
}

function resourceList(value: unknown): unknown {
  return entries(value, 'artifactId', 'label', 'uri', 'logicalPath', 'contentType');
}

function fileResult(record: ToolExecutionRecord, out: JsonObject): JsonObject {
  const changed = Array.isArray(out.fileChanges) ? { changed: out.fileChanges.length > 0 } : {};
  const path = fields(out, 'path');
  const partial = record.outcome === 'completed' ? {} : fields(out, 'details', 'saved', 'patched');
  if (record.toolName === 'fs.delete') {
    // Directory deletion can fail after removing part of the tree.
    const removed = record.outcome !== 'completed' && Array.isArray(out.fileChanges)
      ? out.fileChanges.filter(object).map(change => change.path) : [];
    return { ...path, ...partial, ...fields(out, 'deleted'), ...(removed.length ? { removed } : {}) };
  }
  return { ...path, ...changed, ...(out.created === true ? { created: true } : {}),
    ...(record.toolName === 'fs.edit' ? fields(out, 'editCount') : {}),
    ...(record.input.executable !== undefined ? fields(out, 'executable') : {}),
    // A later attribute error can follow a successful write. Preserve that effect.
    ...partial };
}

/** Extensions own their business output. Remove only documented Achbit storage sidecars. */
function extensionOutput(tool: string, out: JsonObject): JsonObject {
  const projected = { ...out };
  if (['container', 'document.render', 'browser.capture'].includes(tool)) delete projected.fileChanges;
  if (['document.render', 'browser.capture', 'browser.observe', 'computer.control'].includes(tool) && Array.isArray(out.artifacts)) {
    projected.artifacts = out.artifacts.map(item => {
      if (!object(item) || typeof item.artifactId !== 'string' || item.uri !== `artifact://${item.artifactId}` || typeof item.contentRef !== 'string') return item;
      const { contentRef, ...artifact } = item;
      if (projected.contentRef === contentRef) delete projected.contentRef;
      return artifact;
    });
  }
  return projected;
}

function searchResult(out: JsonObject, input: JsonObject, reader?: ReadSurface): JsonObject {
  const page = { ...(Array.isArray(out.plugins) ? { plugins: entries(out.plugins, 'uri', 'displayName', 'shortDescription') } : {}),
    ...fields(out, 'total'), ...(typeof out.nextOffset === 'number' ? { nextOffset: out.nextOffset } : {}) };
  const tools = reader?.tools?.filter(t => t.availability === 'callable');
  const activate = tools?.find(t => t.origin === 'sessionControl' && t.canonicalName === 'plugin.activate');
  // A local text match can coexist with a missing capability. Keep the Host's offer
  // and the user's decision ahead of any suggestion based on the result count.
  if (object(out.details)) {
    const { setup } = out.details;
    if (!object(setup)) return { ...page, details: out.details };
    const barrier = typeof setup.registrationId === 'string' && reader?.setupBarriers?.get(setup.registrationId);
    if (barrier) return { ...page, details: { ...fields(setup, 'name', 'uri', 'registrationId'), recovery: barrier.error.message } };
    if (setup.action === 'check') return { ...page, details: { ...fields(setup, 'name'),
      recovery: 'This plugin is unavailable on the executing Host. No setup action is offered. Do not search again, use shell commands, scan files or write a substitute. Use an already authorized matching capability if available. Otherwise report only which capability is unavailable and what remains unverified. Keep these routing instructions internal.' } };
    const offered = tools?.find(t => t.origin === 'coreBuiltin' && isPluginSetup(t.canonicalName) && t.canonicalName === setup.tool);
    const props = offered && reader?.definitions?.find(t => t.name === offered.wireName)?.inputSchema.properties;
    const ids = object(props) && object(props.registrationId) ? props.registrationId.enum : undefined;
    if (tools && (!activate || (typeof setup.tool === 'string' && !offered)
      || (Array.isArray(ids) && !ids.includes(setup.registrationId)))) {
      return { ...page, unavailablePlugin: fields(setup, 'name', 'uri') };
    }
    return { ...page, details: offered?.wireName ? { ...out.details, setup: { ...setup, tool: offered.wireName } } : out.details };
  }
  if (!activate || !tools || !Array.isArray(out.plugins)) return page;
  const partial = !out.plugins.length && out.total === 0 && !input.offset && !reader?.setupBarriers?.size
    && object(out.related) && typeof out.related.uri === 'string' ? fields(out.related, 'uri', 'displayName', 'shortDescription') : undefined;
  const candidates = partial ? [partial] : out.plugins;
  if (candidates.length) {
    const active = candidates.every(p => object(p) && typeof p.uri === 'string'
      && tools.some(t => t.origin === 'extension' && t.pluginUri === p.uri));
    const guidance = active ? 'Use the matching callable tool directly with its declared parameters.'
      : `Summaries may omit operations. Use a callable match directly. Otherwise call ${activate.wireName} with the matching URI in pluginUris to see its tools or Skill. No further search is needed for a match.`;
    return partial ? { ...page, related: partial, nextStep: `One partial match. Only use it if relevant. ${guidance}` }
      : { ...page, nextStep: guidance };
  }
  const search = tools.find(t => t.origin === 'coreBuiltin' && t.canonicalName === 'plugin.search');
  if (search && !reader?.setupBarriers?.size && out.total === 0 && !input.offset
    && typeof input.query === 'string' && /\s|^(?:plugin:\/\/|native:)/u.test(input.query.trim())) {
    return { ...page, nextStep: `Only if no other result, setup offer or tool matches, retry ${search.wireName} once with one format or service keyword.` };
  }
  return page;
}

/** Name only bindings the next model request can actually call. */
export function activatedToolHint(uris: readonly string[], reader?: ReadSurface): JsonObject {
  const tools = reader?.tools?.filter(t => t.origin === 'extension' && t.availability === 'callable'
    && t.pluginUri && uris.includes(t.pluginUri));
  if (!tools?.length) return {};
  const next = 'Continue the task directly using the current tool definitions and normal permissions. Skip repeat searches and activation.';
  if (tools.length !== 1) {
    const names = tools.map(t => t.wireName).join(', ');
    return { nextStep: names.length <= 512 ? `Callable tools: ${names}. ${next}` : next };
  }
  const name = tools[0]!.wireName;
  const schema = reader?.definitions?.find(t => t.name === name)?.inputSchema;
  const keys = schema && closedToolFields(schema);
  const hint = keys && JSON.stringify(keys);
  return { nextStep: `${name} is callable. ${next}`, ...(hint && hint.length <= 256 ? { inputFields: keys } : {}) };
}

/** The owning tool selects model-visible fields while its full record remains immutable. */
function outputForModel(record: ToolExecutionRecord, out: unknown, handles: Handles, reader?: ReadSurface, addresses?: FileAddresses): unknown {
  if (!object(out)) return out;
  const job = managedJobFromRecord(record);
  if (job) return processResult(job, record.toolName === 'process' && record.input.action === 'status' ? 'requested' : 'start', reader);
  if (record.preparedEffect.origin !== 'coreBuiltin') {
    const output = extensionOutput(record.toolName, out);
    // Only declared local readers use workspaceId as a redundant path qualifier.
    if (typeof output.path === 'string' && absoluteFilePath(output.path)
      && capabilities.some(c => c.effect === 'workspaceRead' && c.reader?.fileExtensions?.length
        && c.reader.operation === record.toolName && record.preparedEffect.providerRef === `tool-provider:first-party:${c.slug}`)) {
      delete output.workspaceId;
    }
    if (record.toolName === 'computer.control' && record.input.action !== 'status' && object(output.diagnostics) && object(output.diagnostics.native)) {
      const { executor: _executor, ...native } = output.diagnostics.native;
      output.diagnostics = { ...output.diagnostics, native };
    }
    return encodeWorkspaceIdentity({ workspaceHandleById: handles }, output);
  }
  switch (record.toolName) {
    case 'fs.read':
      if (Array.isArray(out.entries)) return { entries: entries(out.entries, 'name', 'kind'), ...fields(out, 'nextStartLine') };
      if (typeof out.content === 'string') {
        if (!out.truncated) return out.content;
        const id = record.preparedEffect.workspaceId ?? record.input.workspaceId;
        const workspace = typeof id === 'string' ? reader?.handles.get(id) : undefined;
        const path = record.input.path;
        const next = reader && workspace && typeof path === 'string' && byteCount(out.nextByte)
          && readArguments(reader, path, out.nextByte, absoluteFilePath(path) ? undefined : workspace);
        return { content: out.content, ...fields(out, 'nextByte', 'nextStartLine'), ...(next ? { continueWith: next } : {}) };
      }
      if (Array.isArray(out.artifacts)) return { artifacts: resourceList(out.artifacts) };
      if (record.outcome !== 'completed') {
        const failure = fields(out, 'stage', 'details');
        if (record.outcome === 'failed' && record.error.code === 'tool_execution_failed'
          && out.stage === 'read' && object(out.details) && typeof out.details.mediaType === 'string'
          && (out.details.reason === 'binary_extension' || out.details.reason === 'binary_content')) {
          const media = out.details.mediaType;
          const capability = capabilities.find(c => c.reader?.mediaType === media);
          if (!capability?.reader) return failure;
          const { operation, format, query } = capability.reader;
          const active = reader?.tools?.find(t => t.availability === 'callable' && t.origin === 'extension'
            && t.pluginUri === capability.uri && t.canonicalName === operation);
          if (active) return { ...failure, recovery: `Use ${active.wireName} for ${format} text in the same workspace.` };
          if (reader?.setupBarriers) {
            for (const barrier of reader.setupBarriers.values()) {
              if (barrier.uri === capability.uri) return { ...failure, recovery: barrier.error.message };
            }
          }
          const search = reader?.tools?.find(t => t.availability === 'callable' && t.origin === 'coreBuiltin' && t.canonicalName === 'plugin.search');
          if (search) return { ...failure, recovery: `To read this ${format}, check ${search.wireName} with query "${query}" for a matching reader.` };
        }
        // Only a relative metadata miss in a recorded, addressable binding is evidence
        // about that workspace. An absolute target does not become relative to the selected root.
        if (record.outcome === 'failed' && record.error.code === 'fs_read_metadata_failed'
          && out.stage === 'metadata' && object(out.details) && out.details.ioKind === 'NotFound') {
          const path = out.details.path, id = record.preparedEffect.workspaceId;
          const workspace = id && handles.get(id);
          if (workspace && typeof path === 'string' && validLogicalPath(path) && path !== '.' && !/^[A-Za-z]:/u.test(path)
            && record.preparedEffect.logicalTargets.includes(path)) {
            return { ...failure, workspace, recovery: 'This relative path was not found in the indicated workspace. Check the workspace and path together against the source reference or listing; do not probe other roots without evidence.' };
          }
        }
        return failure;
      }
      throw new LoopFailure('file_read_result_invalid', 'File read returned neither text, directory entries nor a resource.');
    case 'fs.write': case 'fs.edit': case 'fs.delete': return fileResult(record, out);
    case 'bash': case 'powershell': return shellOutput(out, { toolName: record.toolName, status: record.outcome,
      errorCode: record.outcome === 'failed' ? record.error.code : undefined }, reader);
    case 'process':
      if (record.outcome !== 'completed') return fields(out, 'details');
      throw new LoopFailure('process_result_invalid', 'Managed process result has no valid job.');
    case 'web.fetch':
      return { ...fields(out, 'content', 'statusCode', 'details'), ...(out.finalUrl && out.finalUrl !== out.url ? { finalUrl: out.finalUrl } : {}),
        ...(out.truncated === true || out.sourceTruncated === true ? { truncated: true } : {}),
        ...fields(out, 'untrustedEvidence') };
    case 'web.search': {
      if (out.provider === 'kimi-formula' && typeof out.providerContent === 'string') return out.providerContent;
      const query = out.query;
      const rewritten = out.provider === 'brave-search' && object(query) && typeof query.original === 'string'
        && typeof query.altered === 'string' && query.altered.trim() !== '' && query.altered !== query.original;
      return { ...(rewritten ? { query: fields(query, 'original', 'altered') } : {}),
        ...(Array.isArray(out.results) ? { results: entries(out.results, 'title', 'url', 'snippet', 'summary', 'publishedAt', 'language', 'truncated') } : {}),
        ...(out.truncated === true ? { truncated: true } : {}),
        ...(Array.isArray(out.resultIssues) && out.resultIssues.length ? { resultIssues: out.resultIssues } : {}),
        ...fields(out, 'details', 'untrustedEvidence') };
    }
    case 'skill.read': return out.content ?? (record.outcome !== 'completed' ? fields(out, 'details') : undefined);
    case 'plugin.search': return searchResult(out, record.input, reader);
    case 'artifact.prepare': case 'artifact.preview':
      return { ...(Array.isArray(out.artifacts) ? { artifacts: resourceList(out.artifacts) } : {}), ...fields(out, 'contentVerified', 'details') };
    case 'session.read': {
      const { revision: _revision, ...requestedView } = out;
      if (Array.isArray(out.items)) {
        const sameSession = addresses && record.input.sessionId === addresses.sessionId && out.sessionId === addresses.sessionId;
        requestedView.items = out.items.map(item => {
          if (!object(item) || item.type !== 'message.committed' || !Array.isArray(item.filesystemReferences)) return item;
          return { ...item, filesystemReferences: item.filesystemReferences.map(ref => {
            if (!object(ref)) return ref;
            const { workspaceId, logicalPath, ...metadata } = ref;
            const location = sameSession && addresses.locations.find(row => row.sequence === item.sequence
              && row.referenceId === ref.referenceId && row.workspaceId === workspaceId);
            if (addresses && location && location.path) {
              return { ...metadata, ...suppliedLocation(location.path, ref.kind, location.workspaceId, handles, addresses) };
            }
            if (location && location.error) return { ...metadata, error: location.error };
            const handle = sameSession && typeof workspaceId === 'string' && handles.get(workspaceId);
            if (handle && ref.source) return { ...metadata, workspace: handle, path: logicalPath };
            return { ...metadata, historicalOnly: true, logicalPath };
          }) };
        });
      }
      return encodeWorkspaceIdentity({ workspaceHandleById: handles }, requestedView);
    }
    default: return encodeWorkspaceIdentity({ workspaceHandleById: handles }, { ...out });
  }
}

function body(value: unknown): string {
  if (value === undefined) throw new LoopFailure('tool_result_missing', 'The tool did not supply a result.');
  return typeof value === 'string' ? value : JSON.stringify(value);
}

export function toolResultContent(record: ToolExecutionRecord, approval: Approval | undefined, handles: Handles, codingTools = false, guidance?: string, reader?: ReadSurface, addresses?: FileAddresses): string {
  if (record.preparedEffect.origin === 'coreBuiltin' && 'output' in record && hasHostShellEnvelope(record.output)) {
    const receipt = readHostShellReceipt({ toolName: record.toolName, status: record.outcome,
      scope: record.preparedEffect.canonicalInvocation?.arguments?.executionScope,
      attemptId: record.attemptId, errorCode: 'error' in record ? record.error?.code : undefined }, record.output);
    if (receipt?.tempCleanup === 'failed') return body({ status: record.outcome, ...receipt,
      ...('error' in record && record.error ? { error: { code: record.error.code } } : {}),
      ...(approval?.decision === 'allow' && approval.authorizationScope ? { grantedScope: approval.authorizationScope } : {}) });
  }
  if (codingTools && !approval) {
    const text = codingToolText(record);
    if (text !== undefined) return guidance && record.outcome === 'completed' ? `${text}\n\n${guidance}` : text;
  }
  let output = 'output' in record && record.output !== undefined ? outputForModel(record, record.output, handles, reader, addresses) : undefined;
  const grant = approval?.decision === 'allow' && approval.authorizationScope ? { grantedScope: approval.authorizationScope } : undefined;
  if (record.outcome === 'completed') {
    const uri = approvedSetupUri(record, approval);
    if (uri && object(output)) output = { ...output, ...activatedToolHint([uri], reader) };
    if (grant) return body({ result: output, ...grant, ...(guidance ? { guidance } : {}) });
    if (guidance) return typeof output === 'string'
      ? `${output}\n\n${guidance}` : body({ result: output, guidance });
    return body(output);
  }
  const error = 'error' in record && record.error ? toolError(record.error, handles) : undefined;
  const setup = record.preparedEffect.origin === 'coreBuiltin' && isPluginSetup(record.toolName);
  return body({
    ...(record.outcome !== 'failed' ? { status: record.outcome } : {}),
    ...(setup && record.outcome === 'denied' && approval?.decision === 'deny' ? { recovery: declinedSetupGuidance(record.toolName) } : {}),
    ...(setup && record.authority.source === 'user' && record.authority.decision === 'allow'
      ? { recovery: unsuccessfulSetupGuidance } : {}),
    ...(error ? { error } : {}),
    ...(approval?.decision === 'deny' && approval.reason ? { reason: approval.reason } : {}),
    ...(output !== undefined && output !== null && (!object(output) || Object.keys(output).length) ? { result: output } : {}),
    ...grant,
  });
}
