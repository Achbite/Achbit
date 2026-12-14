import {
  isHostShellReceipt,
  isProcessActivity,
  isSandboxDiagnostic,
  isErrorDiagnostics,
  isLocalAgentErrorValue,
} from '@achbit/protocol';
import { isShellActivityResult } from '../shellActivityCodec';
import { deferredShells } from '../desktopHistory';
import {
  isArrayOf,
  isExactRecord,
  isIdentifier,
  isNonEmptyText,
  isNaturalNumber,
  isPositiveNaturalNumber,
  isRecord,
} from './shape';

export function isApprovalReview(value: unknown): boolean {
  return isExactRecord(value, ['decision', 'reason'])
    && ['allow', 'deny', 'ask'].includes(String(value.decision)) && isNonEmptyText(value.reason);
}

export function isActivity(value: unknown): boolean {
  return isExactRecord(
    value,
    ['activityId', 'kind', 'status', 'label', 'runId', 'sequence'],
    ['callId', 'tool', 'approvalReview', 'providerHosted', 'inputRejection', 'interruption', 'notExecuted', 'startedAt', 'liveOutput', 'agent'],
  )
    && isIdentifier(value.activityId)
    && ['run', 'tool', 'providerHosted', 'approval', 'plan', 'interaction', 'agent']
      .includes(String(value.kind))
    && ['active', 'requested', 'waiting', 'completed', 'denied', 'rejected', 'failed', 'cancelled', 'indeterminate']
      .includes(String(value.status))
    && isNonEmptyText(value.label)
    && isIdentifier(value.runId)
    && (value.callId === undefined || isIdentifier(value.callId))
    && isNaturalNumber(value.sequence)
    && (value.startedAt === undefined || value.kind === 'tool' && isNonEmptyText(value.startedAt)
      && /^\d+$/u.test(value.startedAt) && Number.isSafeInteger(Number(value.startedAt)))
    && (value.liveOutput === undefined || value.kind === 'tool' && value.status === 'active'
      && value.startedAt !== undefined && isLiveToolOutput(value.liveOutput))
    && (value.tool === undefined || isToolActivity(value.tool, String(value.status)))
    && (value.approvalReview === undefined || value.kind === 'approval' && isApprovalReview(value.approvalReview))
    && (value.providerHosted === undefined || isProviderHostedActivity(value.providerHosted))
    && (value.kind === 'tool'
      ? value.notExecuted !== undefined ? isNotExecuted(value.notExecuted) && value.tool === undefined
          && value.inputRejection === undefined && value.interruption === undefined
          && value.status === (value.notExecuted.reason === 'cancelled' ? 'cancelled' : 'rejected')
        : value.status === 'rejected' ? value.tool === undefined && isInputRejection(value.inputRejection)
        : value.status === 'requested' || value.status === 'active' && value.startedAt !== undefined || value.tool !== undefined
          || value.status === 'indeterminate' && isLocalAgentError(value.interruption)
      : value.tool === undefined)
    && (value.notExecuted === undefined || value.kind === 'tool')
    && (value.status === 'rejected' && value.kind === 'tool' && value.notExecuted === undefined) === (value.inputRejection !== undefined)
    && (value.interruption === undefined || value.kind === 'tool' && value.status === 'indeterminate' && value.tool === undefined && isLocalAgentError(value.interruption))
    && (value.kind === 'providerHosted') === (value.providerHosted !== undefined)
    && (value.kind === 'agent' ? isExactRecord(value.agent, ['agentSessionId', 'phase'], ['taskId'])
      && isIdentifier(value.agent.agentSessionId)
      && (value.agent.phase === 'updated' ? value.agent.taskId === undefined
        : ['started', 'completed'].includes(String(value.agent.phase)) && isIdentifier(value.agent.taskId)) : value.agent === undefined);
}

function isNotExecuted(value: unknown): value is { reason: 'cancelled' | 'dependencyFailed' | 'dependencyPending' | 'approvalRequired'; predecessorCallId?: string } {
  return isExactRecord(value, ['reason'], ['predecessorCallId'])
    && ['cancelled', 'dependencyFailed', 'dependencyPending', 'approvalRequired'].includes(String(value.reason))
    && (['dependencyFailed', 'dependencyPending'].includes(String(value.reason))
      ? isIdentifier(value.predecessorCallId) : value.predecessorCallId === undefined);
}

function isLiveToolOutput(value: unknown): boolean {
  return isExactRecord(value, ['stdout', 'stderr', 'stdoutBytes', 'stderrBytes', 'truncated'])
    && typeof value.stdout === 'string' && typeof value.stderr === 'string'
    && isNaturalNumber(value.stdoutBytes) && isNaturalNumber(value.stderrBytes)
    && typeof value.truncated === 'boolean';
}

function isInputRejection(value: unknown): boolean {
  return isExactRecord(value, ['code', 'message', 'issues'], ['diagnostics'])
    // A rejected argument's description can quote any JSON key, including NUL.
    // It is recorded prose, not an identifier or a new request to execute.
    && isNonEmptyText(value.code) && !value.code.includes('\0') && isNonEmptyText(value.message)
    && (value.diagnostics === undefined || isErrorDiagnostics(value.diagnostics))
    && Array.isArray(value.issues) && value.issues.length > 0
    && value.issues.every((issue) => isExactRecord(issue, ['path', 'rule', 'message'], ['expected'])
      && isNonEmptyText(issue.path) && isNonEmptyText(issue.rule) && isNonEmptyText(issue.message));
}

function isProviderHostedActivity(value: unknown): boolean {
  return isExactRecord(value, ['providerToolType', 'providerCallId'], ['action'])
    && value.providerToolType === 'web_search'
    && isIdentifier(value.providerCallId)
    && (value.action === undefined || isRecord(value.action));
}

export function isFileChange(change: unknown): boolean {
  return isRecord(change)
    && isIdentifier(change.workspaceId) && isNonEmptyText(change.path)
    && ['create', 'modify', 'delete'].includes(String(change.kind))
    && [change.before, change.after].every((side) => isRecord(side) && typeof side.exists === 'boolean'
      && (!side.exists || typeof side.contentRef === 'string' || typeof side.error === 'string'));
}

function isToolActivity(value: unknown, activityStatus: string): boolean {
  return isExactRecord(value, ['operation', 'resources'], ['shell', 'shellIntents', 'process', 'fileChanges', 'computer', 'recordId', 'error', 'projectionError', 'historyReference'])
    && (value.historyReference === undefined || activityStatus === 'completed'
      && isExactRecord(value.historyReference, ['sessionId'], ['messageId'])
      && isIdentifier(value.historyReference.sessionId)
      && (value.historyReference.messageId === undefined || isIdentifier(value.historyReference.messageId)))
    && (value.error === undefined || isLocalAgentError(value.error))
    && (value.projectionError === undefined || isLocalAgentError(value.projectionError))
    && (value.shellIntents === undefined || isArrayOf(value.shellIntents, intent =>
      isExactRecord(intent, ['kind', 'targets'], ['query']) && (intent.kind === 'read' || intent.kind === 'search')
      && isArrayOf(intent.targets, target => typeof target === 'string')
      && (intent.kind === 'search' ? typeof intent.query === 'string' : intent.query === undefined)))
    && (value.recordId === undefined || isIdentifier(value.recordId))
    && isNonEmptyText(value.operation)
    && isArrayOf(value.resources, isActivityResource)
    && (value.fileChanges === undefined || isArrayOf(value.fileChanges, isFileChange))
    && (value.process === undefined || isProcessActivity(value.process))
    && (value.computer === undefined || isComputerActivity(value.computer))
    && (value.process !== undefined ? value.shell === undefined : (value.operation === 'bash' || value.operation === 'powershell')
      ? value.shell === undefined && value.projectionError !== undefined || isShellActivity(value.shell, activityStatus)
      : value.shell === undefined);
}

function isComputerActivity(value: unknown): boolean {
  return isExactRecord(value, ['action', 'input'], ['app', 'window', 'page', 'dispatched', 'observation', 'inputObservation', 'result'])
    && typeof value.action === 'string' && isRecord(value.input)
    && (value.app === undefined || typeof value.app === 'string')
    && ['window', 'page', 'result'].every(key => value[key] === undefined || isRecord(value[key]))
    && (value.dispatched === undefined || typeof value.dispatched === 'boolean')
    && (value.observation === undefined || isExactRecord(value.observation, ['artifactIds'], ['observationId', 'interface'])
      && isArrayOf(value.observation.artifactIds, isIdentifier)
      && (value.observation.observationId === undefined || isIdentifier(value.observation.observationId))
      && (value.observation.interface === undefined || isRecord(value.observation.interface)))
    && (value.inputObservation === undefined || isExactRecord(value.inputObservation, ['observationId', 'artifactIds'], ['element'])
      && isIdentifier(value.inputObservation.observationId) && isArrayOf(value.inputObservation.artifactIds, isIdentifier)
      && (value.inputObservation.element === undefined || isRecord(value.inputObservation.element)));
}

function isShellActivity(value: unknown, activityStatus: string): boolean {
  const resultValid = isRecord(value) && value.result !== undefined
    ? isShellActivityResult(value.result)
    : isRecord(value) && deferredShells.has(value);
  const resultMatchesShell = !isRecord(value) || value.result === undefined || (
    isRecord(value.result)
    && isRecord(value.result.environment)
    && value.result.environment.executionScope === value.executionScope
    && value.result.environment.terminal === value.terminal
  );
  return isExactRecord(value, ['command', 'cwd', 'executionScope', 'terminal'], ['result', 'sandbox', 'host'])
    && (value.host === undefined || value.executionScope === 'host' && isHostShellReceipt(value.host))
    && (value.sandbox === undefined || value.executionScope === 'workspace' && isSandboxDiagnostic(value.sandbox))
    && isNonEmptyText(value.command)
    && isNonEmptyText(value.cwd)
    && (value.executionScope === 'workspace' || value.executionScope === 'host')
    && typeof value.terminal === 'boolean'
    && resultMatchesShell
    && (activityStatus === 'completed'
      ? resultValid
      : activityStatus === 'failed' || activityStatus === 'indeterminate' || activityStatus === 'cancelled'
        ? value.result === undefined || resultValid
        : value.result === undefined);
}

function isActivityResource(value: unknown): boolean {
  return isExactRecord(value, ['kind', 'label'], ['workspaceId', 'logicalPath', 'uri'])
    && ['workspacePath', 'url', 'logicalTarget'].includes(String(value.kind))
    && isNonEmptyText(value.label)
    && (value.workspaceId === undefined || isIdentifier(value.workspaceId))
    && (value.logicalPath === undefined || isNonEmptyText(value.logicalPath))
    && (value.uri === undefined || isNonEmptyText(value.uri));
}

export function isArtifact(value: unknown): boolean {
  return isExactRecord(value, ['artifactId', 'label', 'sessionId', 'runId', 'callId', 'recordId', 'contentType', 'contentMode', 'createdAt'], ['workspaceId', 'logicalPath', 'uri', 'sourcePage', 'modifiedAt', 'resourceKey'])
    && isIdentifier(value.artifactId)
    && isNonEmptyText(value.label)
    && ['sessionId', 'runId', 'callId', 'recordId'].every((key) => isIdentifier(value[key]))
    && isNonEmptyText(value.contentType)
    && (value.contentMode === 'fixed' || value.contentMode === 'live')
    && isNonEmptyText(value.createdAt)
    && (value.modifiedAt === undefined || isNonEmptyText(value.modifiedAt))
    && (value.resourceKey === undefined || isIdentifier(value.resourceKey))
    && (value.sourcePage === undefined || isRecord(value.sourcePage))
    && (value.workspaceId === undefined || isIdentifier(value.workspaceId))
    && (value.logicalPath === undefined || isNonEmptyText(value.logicalPath))
    && (value.uri === undefined || isNonEmptyText(value.uri));
}

export function isDeliverable(value: unknown): boolean {
  if (!isRecord(value)) return false;
  const { deliveryId, presentationRunId, presentedAt, updatedAt, sequence, ...artifact } = value;
  return isArtifact(artifact) && isIdentifier(deliveryId) && isIdentifier(presentationRunId)
    && isNonEmptyText(presentedAt) && isNonEmptyText(updatedAt) && isPositiveNaturalNumber(sequence);
}

export function isLocalAgentError(value: unknown): boolean {
  return isLocalAgentErrorValue(value);
}
