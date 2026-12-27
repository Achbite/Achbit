import {
  isLlmReasoningEffort,
  validatePermissionPatches,
  decodeAgentContext,
  decodeAgentRecipe,
  decodeAgentSettings,
  teamKeyPattern,
  type SessionMode,
  RUN_PROJECTION_STATUSES,
} from '@achbit/protocol';
import { isWorkspaceBindings } from './catalog';
import { isPlanReference } from './decisions';
import { isLocalAgentError } from './activities';
import { isNullable, isArrayOf, isExactRecord, isIdentifier, isNonEmptyText, isNaturalNumber, isStringChoice } from './shape';

function isAgentCapabilities(value: unknown): boolean {
  return isExactRecord(value, ['messaging', 'continuation', 'delegation'])
    && (typeof value.messaging === 'boolean' || value.messaging === 'parent') && typeof value.continuation === 'boolean' && typeof value.delegation === 'boolean';
}

export function isPendingAgentDecision(value: unknown): boolean {
  return isExactRecord(value, ['agentSessionId', 'displayName', 'runId', 'interactionIds'], ['plan', 'approval'])
    && isIdentifier(value.agentSessionId) && isNonEmptyText(value.displayName) && isIdentifier(value.runId)
    && isArrayOf(value.interactionIds, isIdentifier)
    && (value.plan === undefined || isPlanReference(value.plan))
    && (value.approval === undefined || isExactRecord(value.approval, ['approvalId', 'callId'])
      && isIdentifier(value.approval.approvalId) && isIdentifier(value.approval.callId))
    && (value.plan !== undefined || value.approval !== undefined || value.interactionIds.length > 0);
}

export function isAgentContext(value: unknown): boolean {
  try {
    const context = decodeAgentContext(value);
    return [context.ownerSessionId, context.parentSessionId, context.parentRunId, context.parentCallId].every(isIdentifier);
  } catch { return false; }
}

export function isAgentRecipe(value: unknown): boolean {
  try { decodeAgentRecipe(value); return true; } catch { return false; }
}

function isAgentTaskResult(value: unknown): boolean {
  return isExactRecord(value, ['outcome'], ['content', 'error', 'finalMessageId'])
    && (value.outcome === 'completed' || value.outcome === 'failed' || value.outcome === 'cancelled' || value.outcome === 'indeterminate')
    && (value.content === undefined || typeof value.content === 'string')
    && (value.error === undefined || isLocalAgentError(value.error))
    && (value.finalMessageId === undefined || isIdentifier(value.finalMessageId));
}

const teamKey = new RegExp(teamKeyPattern, 'u');
export function isAgentTask(value: unknown): boolean {
  return isExactRecord(value, ['taskId', 'agentSessionId', 'capabilities', 'displayName', 'text', 'delivery', 'parentRunId', 'status'], ['childRunId', 'result', 'helperId'])
    && (value.helperId === undefined || (typeof value.helperId === 'string' && teamKey.test(value.helperId)))
    && isIdentifier(value.taskId) && isIdentifier(value.agentSessionId) && isAgentCapabilities(value.capabilities)
    && isNonEmptyText(value.displayName) && isNonEmptyText(value.text)
    && (value.delivery === 'wait' || value.delivery === 'async') && isIdentifier(value.parentRunId)
    && (value.childRunId === undefined || isIdentifier(value.childRunId))
    && (value.status === 'running' || value.status === 'completed' || value.status === 'failed' || value.status === 'cancelled' || value.status === 'indeterminate')
    && (value.result === undefined || isAgentTaskResult(value.result));
}

export function isAgentChild(value: unknown): boolean {
  return isExactRecord(value, ['agentSessionId', 'displayName', 'capabilities', 'closed'])
    && isIdentifier(value.agentSessionId) && isNonEmptyText(value.displayName) && isAgentCapabilities(value.capabilities)
    && typeof value.closed === 'boolean';
}

export function isRun(value: unknown): boolean {
  return isExactRecord(
    value,
    ['runId', 'profileId', 'workspaceBindings', 'status'],
    ['mode', 'collaborationRole', 'waitingReason', 'reasoningEffort', 'thinking', 'hostBinding', 'fileInputMediaTypes', 'continuation', 'approvalRecovery'],
  )
    && isIdentifier(value.runId)
    && (value.collaborationRole === undefined || isCollaborationRole(value.collaborationRole))
    && (value.mode === undefined || isSessionMode(value.mode))
    && (value.approvalRecovery === undefined || isStringChoice(value.approvalRecovery, ['reassess', 'stop', 'retry']))
    && (value.continuation === undefined || (isExactRecord(value.continuation, ['runId', 'providerRequestId', 'retryAt'])
      && isIdentifier(value.continuation.runId) && isIdentifier(value.continuation.providerRequestId)
      && isNaturalNumber(value.continuation.retryAt) && value.continuation.retryAt <= 8_640_000_000_000_000))
    && isIdentifier(value.profileId)
    && (value.fileInputMediaTypes === undefined || (isArrayOf(value.fileInputMediaTypes, item => item === 'application/pdf')
      && new Set(value.fileInputMediaTypes).size === value.fileInputMediaTypes.length))
    && (value.hostBinding === undefined || (isExactRecord(value.hostBinding, ['hostInstanceId', 'windowLabel'])
      && isIdentifier(value.hostBinding.hostInstanceId) && isIdentifier(value.hostBinding.windowLabel)))
    && (value.reasoningEffort === undefined || isReasoningEffort(value.reasoningEffort))
    && (value.thinking === undefined || isStringChoice(value.thinking, ['enabled', 'disabled']))
    && isWorkspaceBindings(value.workspaceBindings)
    && RUN_PROJECTION_STATUSES.includes(
      value.status as typeof RUN_PROJECTION_STATUSES[number],
    )
    && (value.waitingReason === undefined
      || isStringChoice(value.waitingReason, ['approval', 'userInput', 'plan']));
}

export function isCollaborationRole(value: unknown): boolean {
  return value === 'standard' || value === 'planner';
}

export function isSessionMode(value: unknown): value is SessionMode {
  return value === 'minimal' || value === 'full';
}

function isReasoningEffort(value: unknown): boolean {
  return isLlmReasoningEffort(value);
}

export function isAgentSettings(value: unknown): boolean {
  try { decodeAgentSettings(value); return true; } catch { return false; }
}

export function isModelSettings(value: unknown): boolean {
  return isExactRecord(value, ['profileId', 'reasoningEffortOverride']) && isIdentifier(value.profileId)
    && (value.reasoningEffortOverride === null || isReasoningEffort(value.reasoningEffortOverride));
}

export function isProviderAttempt(value: unknown): boolean {
  return isExactRecord(value, ['providerRequestId', 'providerAttemptId', 'attempt', 'purpose', 'phase', 'runId', 'updatedAt'], ['error', 'retryAt', 'timing'])
    && ['providerRequestId', 'providerAttemptId', 'runId'].every((key) => isIdentifier(value[key]))
    && Number.isInteger(value.attempt) && Number(value.attempt) >= 1
    && isStringChoice(value.purpose, ['agent', 'contextCompaction', 'approvalReview'])
    && isStringChoice(value.phase, ['started', 'completed', 'failed', 'retryWaiting'])
    && isNonEmptyText(value.updatedAt)
    && (value.timing === undefined || isProviderTiming(value.timing))
    && (isStringChoice(value.phase, ['failed', 'retryWaiting']) ? isLocalAgentError(value.error) : value.error === undefined)
    && (value.phase === 'retryWaiting' ? isNonEmptyText(value.retryAt) && Number.isFinite(Number(value.retryAt)) : value.retryAt === undefined);
}

function isDuration(value: unknown): boolean { return typeof value === 'number' && Number.isFinite(value) && value >= 0; }

export function isRunTiming(value: unknown): boolean {
  return isExactRecord(value, ['runId', 'clockDomain', 'acceptedAt', 'coverage'], ['startedAt', 'firstResponseAt', 'firstResponseKind', 'firstResponseMs', 'firstTextAt', 'firstTextMs', 'settledAt', 'totalMs', 'responseElapsedMs'])
    && ['runId', 'clockDomain', 'acceptedAt'].every(key => isNonEmptyText(value[key]))
    && ['startedAt', 'firstResponseAt', 'firstTextAt', 'settledAt'].every(key => value[key] === undefined || isNonEmptyText(value[key]))
    && ['firstResponseMs', 'firstTextMs', 'totalMs', 'responseElapsedMs'].every(key => value[key] === undefined || isDuration(value[key]))
    && (value.firstResponseKind === undefined || isStringChoice(value.firstResponseKind, ['text', 'tool']))
    && isStringChoice(value.coverage, ['complete', 'partial']);
}

function isProviderTiming(value: unknown): boolean {
  return isExactRecord(value, ['clockDomain', 'startedAt'], ['completedAt', 'durationMs', 'textSegments', 'firstContentAt', 'firstContentMs', 'firstContentKind', 'firstTextAt', 'firstTextMs'])
    && ['clockDomain', 'startedAt'].every(key => isNonEmptyText(value[key]))
    && ['completedAt', 'firstContentAt', 'firstTextAt'].every(key => value[key] === undefined || isNonEmptyText(value[key]))
    && ['durationMs', 'firstContentMs', 'firstTextMs'].every(key => value[key] === undefined || isDuration(value[key]))
    && (value.firstContentKind === undefined || isStringChoice(value.firstContentKind, ['text', 'tool', 'reasoning']))
    && (value.textSegments === undefined || isArrayOf(value.textSegments, item => isExactRecord(item, ['outputItemId', 'startedAt', 'characters'], ['outputIndex', 'endedAt', 'durationMs', 'outcome'])
      && isIdentifier(item.outputItemId) && isNonEmptyText(item.startedAt) && isNaturalNumber(item.characters)
      && (item.outputIndex === undefined || isNaturalNumber(item.outputIndex))
      && (item.endedAt === undefined || isNonEmptyText(item.endedAt))
      && (item.durationMs === undefined || isDuration(item.durationMs))
      && (item.outcome === undefined || isStringChoice(item.outcome, ['completed', 'interrupted']))));
}

export function isFailureSnapshot(value: unknown): boolean {
  return isExactRecord(value, ['revision', 'phase', 'error', 'providerAttemptIds', 'toolRecordIds', 'pendingCallIds', 'queuedMessageIds', 'planRef'], ['providerRequestId', 'lastMessageId'])
    && isNaturalNumber(value.revision) && isNonEmptyText(value.phase) && isLocalAgentError(value.error)
    && ['providerAttemptIds', 'toolRecordIds', 'pendingCallIds', 'queuedMessageIds'].every((key) => isArrayOf(value[key], isIdentifier))
    && ['providerRequestId', 'lastMessageId'].every((key) => value[key] === undefined || isIdentifier(value[key]))
    && isNullable(value.planRef, isPlanReference);
}

export function isPermissionSettings(value: unknown): boolean {
  try { validatePermissionPatches(value); return true; } catch { return false; }
}
