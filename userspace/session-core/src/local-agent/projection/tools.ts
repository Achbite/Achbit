import { type SessionState, toolActivityId, isRecord, isNaturalSafeInteger, writableRecord } from '../reducer/state.js';
import {
  type ManagedProcessSnapshot, type ActivityProjection, sandboxDiagnosticFromOutput,
  readHostShellReceipt, type ToolExecutionRecord, isManagedProcessSnapshot, type ArtifactProjection,
  isLocalAgentErrorValue, type ShellExecutionEnvironmentProjection, type JsonObject,
} from '@achbit/protocol';
import { validLogicalPath } from '../workspaceBindings.js';
import { absoluteFilePath } from '../fileAddresses.js';
import { deliveryKey } from '../processDelivery.js';
import { shellCommandIntents } from '../shellIntent.js';
import { historyReference } from '../historyReference.js';
import { projectComputerActivity } from '../computerActivity.js';


export function projectProcess(state: SessionState, job: ManagedProcessSnapshot): void {
  const id = toolActivityId(job.callId);
  const previous = state.activities[id];
  if (!previous) throw new Error('managed_process_call_missing');
  const activity: ActivityProjection = { ...previous, status: job.status, startedAt: job.startedAt,
    tool: { recordId: previous.tool?.recordId, operation: job.toolName,
      resources: job.targets.map(label => ({kind: 'logicalTarget', label})),
      process: { jobId: job.jobId, command: job.command, output: structuredClone(job.output),
        delivery: job.status === 'active' ? 'running' : state.processDeliveries[job.jobId] === deliveryKey(job) ? 'sent' : 'pending' },
      shellIntents: shellCommandIntents(job.command, job.toolName),
      ...(job.error ? { error: structuredClone(job.error) } : {}) } };
  delete activity.liveOutput;
  if (job.status === 'active') activity.liveOutput = structuredClone(job.output);
  if (job.result != null && (job.toolName === 'bash' || job.toolName === 'powershell'
    || job.toolName === 'container' && isRecord(job.result) && job.result.exitCode !== undefined)) {
    const result = job.result;
    const sandbox = job.toolName === 'container' ? undefined : sandboxDiagnosticFromOutput(result);
    const host = readHostShellReceipt({ ...job, errorCode: job.error?.code }, result);
    if (host) activity.tool!.process!.host = host;
    if (sandbox) activity.tool!.process!.sandbox = sandbox;
    if (isRecord(result) && (result.exitCode === null || Number.isSafeInteger(result.exitCode))
      && isNaturalSafeInteger(result.durationMs) && typeof result.timedOut === 'boolean') {
      activity.tool!.process!.result = { exitCode: result.exitCode as number | null,
        durationMs: result.durationMs, timedOut: result.timedOut };
    } else if (!host && !(job.status !== 'completed' && sandbox && isRecord(result) && result.stage === 'execution' && !('exitCode' in result))) {
      activity.tool!.projectionError = {code: 'process_result_projection_invalid', message: 'Cannot display process details. The original record is intact.'};
    }
  }
  writableRecord(state, 'activities')[id] = activity;
}

class ToolDetailProjectionError extends Error {}

/** Resource lookups share the full projection's file-change and artifact decoder. */
export function projectResourceTool(record: ToolExecutionRecord) {
  const { tool, artifacts } = projectToolRecord(record, {});
  const job = record.outcome === 'completed' && isRecord(record.output) ? record.output.job : undefined;
  const managed = record.preparedEffect.providerRef === 'achbit:processes' && record.input.action === 'start'
    && isManagedProcessSnapshot(job) && job.callId === record.callId && job.runId === record.runId && job.sessionId === record.sessionId;
  return { tool: { recordId: record.recordId, ...(!managed && tool.fileChanges ? { fileChanges: tool.fileChanges } : {}) }, artifacts };
}

export function projectToolRecord(record: ToolExecutionRecord, activities: SessionState['activities']): {
  tool: NonNullable<ActivityProjection['tool']>; artifacts: ArtifactProjection[];
} {
  const { preparedEffect } = record;
  const tool: NonNullable<ActivityProjection['tool']> = {
    recordId: record.recordId,
    operation: preparedEffect.operation,
    resources: [],
  };
  const source = historyReference(record);
  if (source) tool.historyReference = source;
  let artifacts: ArtifactProjection[] = [];
  try {
    if ('error' in record && record.error) {
      const { code, message, diagnostics } = record.error;
      const error = { code, message };
      if (!isLocalAgentErrorValue(error)) throw new ToolDetailProjectionError('tool_error_projection_invalid');
      tool.error = error;
      if (diagnostics !== undefined) {
        if (!isLocalAgentErrorValue({ ...error, diagnostics })) throw new ToolDetailProjectionError('tool_error_diagnostics_invalid');
        tool.error.diagnostics = structuredClone(diagnostics);
      }
    }
    if (!Array.isArray(preparedEffect.logicalTargets)) throw new ToolDetailProjectionError('tool_resource_projection_invalid');
    tool.resources = preparedEffect.logicalTargets.map((target) => {
      if (typeof target !== 'string' || !target.trim() || target.includes('\0')) {
        throw new ToolDetailProjectionError('tool_resource_projection_invalid');
      }
      // Only the Kernel's successful resolution can supply the Reader address.
      // Keep the original spelling as the label and in the recorded call.
      const path = absoluteFilePath(target) && record.toolName === 'fs.read'
        && preparedEffect.origin === 'coreBuiltin' && record.outcome === 'completed' && isRecord(record.output)
        ? record.output.verifiedProjectPath : target;
      if (preparedEffect.workspaceId && typeof path === 'string' && validLogicalPath(path) && !/^[a-z]:/iu.test(path)) {
        return { kind: 'workspacePath' as const, label: target,
          workspaceId: preparedEffect.workspaceId, logicalPath: path };
      }
      if (/^https?:\/\//iu.test(target)) {
        return { kind: 'url' as const, label: target, uri: target };
      }
      return { kind: 'logicalTarget' as const, label: target };
    });
    if (['bash', 'powershell'].includes(preparedEffect.operation) && !('output' in record && isRecord(record.output) && isManagedProcessSnapshot(record.output.job))) tool.shell = projectShellActivity(record);
    if (tool.shell) tool.shellIntents = shellCommandIntents(tool.shell.command, preparedEffect.operation);
    Object.assign(tool, projectFileChanges(record));
    artifacts = artifactsFromRecord(record);
    const computer = projectComputerActivity(record, artifacts, activities);
    if (computer) tool.computer = computer;
  } catch (error) {
    if (!(error instanceof ToolDetailProjectionError)) throw error;
    tool.projectionError = { code: error.message, message: 'Cannot display tool details. The original execution record is intact.' };
  }
  return { tool, artifacts };
}

function projectShellActivity(
  record: ToolExecutionRecord,
): NonNullable<NonNullable<ActivityProjection['tool']>['shell']> {
  const canonicalArguments = record.preparedEffect.canonicalInvocation.arguments;
  if (!isRecord(canonicalArguments)) {
    throw new ToolDetailProjectionError('bash_projection_input_invalid');
  }
  const command = canonicalArguments.command;
  const cwd = '.';
  const workspaceMode = canonicalArguments.workspaceMode;
  const executionScope = canonicalArguments.executionScope;
  const terminal = canonicalArguments.terminal !== undefined;
  if (
    typeof command !== 'string'
    || !command.trim()
    || !matchesProcessWorkspaceMode(workspaceMode)
    || !matchesProcessExecutionScope(executionScope)
    || terminal && !isCanonicalTerminalInput(canonicalArguments.terminal)
  ) {
    throw new ToolDetailProjectionError('bash_projection_input_invalid');
  }
  const output = record.outcome === 'completed'
    ? record.output
    : record.outcome === 'failed' || record.outcome === 'indeterminate' || record.outcome === 'cancelled'
      ? record.output
      : undefined;
  // Kernel failures before a process result exists carry diagnostics (or null),
  // not stdout/exit status. Keep the failed record intact without inventing a
  // process result. Executed commands, including nonzero exits, still validate
  // and project their complete output below.
  const diagnostic = executionScope === 'workspace' ? sandboxDiagnosticFromOutput(output) : undefined;
  const host = readHostShellReceipt({ toolName: record.toolName, status: record.outcome, scope: executionScope,
    attemptId: record.attemptId, errorCode: 'error' in record ? record.error?.code : undefined }, output);
  const sandbox = diagnostic ? { sandbox: diagnostic } : host ? { host } : {};
  // A historical wrapper or a post-wait failure may have no ordinary shell result. Do not
  // invent a complete environment, duration or exit just to make it fit that shape.
  if (host && isRecord(output) && !('command' in output)) return { command, cwd, executionScope, terminal, host };
  if ((record.outcome === 'failed' || diagnostic && (record.outcome === 'indeterminate' || record.outcome === 'cancelled')) && (
    output == null
    || isRecord(output)
      && typeof output.stage === 'string'
      && Object.hasOwn(output, 'details')
      && Object.keys(output).every((key) => key === 'stage' || key === 'details')
  )) return { command, cwd, executionScope, terminal, ...sandbox };
  if (output === undefined && record.outcome !== 'completed') return { command, cwd, executionScope, terminal };
  if (!isRecord(output)) throw new ToolDetailProjectionError('bash_projection_output_invalid');
  const {
    command: outputCommand,
    cwd: outputCwd,
    workspaceId: outputWorkspaceId,
    workspaceMode: outputWorkspaceMode,
    executionScope: outputExecutionScope,
    terminal: outputTerminal,
    stdout,
    stderr,
    exitCode,
    success,
    timedOut,
    truncated,
    capturedBytes,
    durationMs,
  } = output;
  if (
    outputCommand !== command
    || outputCwd !== cwd
    || outputWorkspaceId !== record.preparedEffect.workspaceId
    || outputWorkspaceMode !== workspaceMode
    || outputExecutionScope !== executionScope
    || outputTerminal !== terminal
    || typeof stdout !== 'string'
    || typeof stderr !== 'string'
    || !(exitCode === null || typeof exitCode === 'number' && Number.isSafeInteger(exitCode))
    || typeof success !== 'boolean'
    || success && (timedOut || exitCode !== 0)
    || typeof timedOut !== 'boolean'
    || typeof truncated !== 'boolean'
    || !isNaturalSafeInteger(capturedBytes)
    || !isNaturalSafeInteger(durationMs)
  ) {
    throw new ToolDetailProjectionError('bash_projection_output_invalid');
  }
  const environment = projectShellEnvironment(
    output.environment,
    executionScope,
    terminal,
  );
  return {
    command,
    cwd,
    executionScope,
    terminal,
    ...sandbox,
    result: {
      stdout,
      stderr,
      exitCode,
      success,
      timedOut,
      truncated,
      capturedBytes,
      durationMs,
      environment,
    },
  };
}

function projectShellEnvironment(
  value: unknown,
  executionScope: 'workspace' | 'host',
  terminal: boolean,
): ShellExecutionEnvironmentProjection {
  if (!isRecord(value)) throw new ToolDetailProjectionError('bash_projection_environment_invalid');
  const {
    shell,
    interactive,
    executionScope: outputExecutionScope,
    terminal: outputTerminal,
    pathSource,
    writeScope,
    homeWritable,
    networkAccess,
  } = value;
  // History describes the environment at execution time. Current sandbox
  // policy applies to new calls, not to these recorded diagnostics.
  if (
    typeof shell !== 'string'
    || !shell.trim()
    || interactive !== terminal
    || outputExecutionScope !== executionScope
    || outputTerminal !== terminal
    || typeof pathSource !== 'string'
    || !pathSource.trim()
    || typeof writeScope !== 'string'
    || !writeScope.trim()
    || typeof homeWritable !== 'boolean'
    || typeof networkAccess !== 'boolean'
  ) {
    throw new ToolDetailProjectionError('bash_projection_environment_invalid');
  }
  return {
    shell,
    interactive,
    executionScope,
    terminal,
    pathSource,
    writeScope,
    homeWritable,
    networkAccess,
  };
}

function matchesProcessWorkspaceMode(value: unknown): value is 'read' | 'write' {
  return value === 'read' || value === 'write';
}

function matchesProcessExecutionScope(value: unknown): value is 'workspace' | 'host' {
  return value === 'workspace' || value === 'host';
}

function isCanonicalTerminalInput(value: unknown): value is { stdin: string } {
  return isRecord(value)
    && Object.keys(value).length === 1
    && typeof value.stdin === 'string'
    && new TextEncoder().encode(value.stdin).byteLength <= 65_536;
}

export function artifactsFromRecord(record: ToolExecutionRecord): ArtifactProjection[] {
  if (!('output' in record) || !isRecord(record.output)) return [];
  const artifacts = record.output.artifacts;
  if (artifacts === undefined) return [];
  if (!Array.isArray(artifacts)) throw new ToolDetailProjectionError('tool_artifact_invalid');
  return artifacts.flatMap((candidate) => {
    if (!isRecord(candidate)) throw new ToolDetailProjectionError('tool_artifact_invalid');
    const { artifactId, label, workspaceId, logicalPath, uri, contentType, contentMode, sourcePage, modifiedAt, resourceKey } = candidate;
    if (typeof artifactId !== 'string' || !artifactId.trim() || typeof label !== 'string' || !label.trim()
      || typeof contentType !== 'string' || !contentType
      || (contentMode !== 'fixed' && contentMode !== 'live')) throw new ToolDetailProjectionError('tool_artifact_invalid');
    if (
      workspaceId !== undefined && typeof workspaceId !== 'string'
      || logicalPath !== undefined && typeof logicalPath !== 'string'
      || uri !== undefined && typeof uri !== 'string'
      || logicalPath === undefined && uri === undefined
    ) throw new ToolDetailProjectionError('tool_artifact_resource_invalid');
    return [{
      artifactId,
      label,
      sessionId: record.sessionId,
      runId: record.runId,
      callId: record.callId,
      recordId: record.recordId,
      createdAt: record.completedAt,
      contentType,
      contentMode,
      ...(typeof modifiedAt === 'string' ? { modifiedAt } : {}),
      ...(typeof resourceKey === 'string' ? { resourceKey } : {}),
      ...(isRecord(sourcePage) ? { sourcePage: structuredClone(sourcePage) as JsonObject } : {}),
      ...(typeof workspaceId === 'string' ? { workspaceId } : {}),
      ...(typeof logicalPath === 'string' ? { logicalPath } : {}),
      ...(typeof uri === 'string' ? { uri } : {}),
    }];
  });
}

function projectFileChanges(record: ToolExecutionRecord): Pick<NonNullable<ActivityProjection['tool']>, 'fileChanges'> {
  if (!('output' in record) || !record.output || typeof record.output !== 'object' || Array.isArray(record.output)) return {};
  const changes = (record.output as Record<string, unknown>).fileChanges;
  if (changes === undefined) return {};
  if (!Array.isArray(changes) || changes.some((change) => {
    if (!change || typeof change !== 'object' || Array.isArray(change)) return true;
    return typeof change.workspaceId !== 'string' || !change.workspaceId.trim() || change.workspaceId !== record.preparedEffect.workspaceId
      || typeof change.path !== 'string' || !change.path.trim() || !['create', 'modify', 'delete'].includes(change.kind)
      || ![change.before, change.after].every((side) => side && typeof side === 'object' && !Array.isArray(side)
        && typeof side.exists === 'boolean'
        && (side.sizeBytes === undefined || isNaturalSafeInteger(side.sizeBytes))
        && (side.contentRef === undefined || typeof side.contentRef === 'string' && Boolean(side.contentRef.trim()))
        && (side.error === undefined || typeof side.error === 'string' && Boolean(side.error.trim()))
        && (!side.exists || typeof side.contentRef === 'string' || typeof side.error === 'string'))
      || (change.kind === 'create' && (change.before?.exists !== false || change.after?.exists !== true))
      || (change.kind === 'delete' && (change.before?.exists !== true || change.after?.exists !== false))
      || (change.kind === 'modify' && (change.before?.exists !== true || change.after?.exists !== true));
  })) throw new ToolDetailProjectionError('kernel_file_changes_invalid');
  return { fileChanges: changes.map(({ workspaceId, path, kind, before, after }) => ({
    workspaceId, path, kind,
    before: projectFileChangeSide(before), after: projectFileChangeSide(after),
  })) };
}

function projectFileChangeSide({ exists, contentRef, sizeBytes, error }: import('@achbit/protocol').FileChangeSide) {
  return { exists, ...(contentRef === undefined ? {} : { contentRef }),
    ...(sizeBytes === undefined ? {} : { sizeBytes }), ...(error === undefined ? {} : { error }) };
}
