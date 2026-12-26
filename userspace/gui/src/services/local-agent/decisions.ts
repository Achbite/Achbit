import { isShellAuthorizationScope } from '@achbit/protocol';
import { isApprovalReview, isLocalAgentError } from './activities';
import {
  isArrayOf,
  isExactRecord,
  isIdentifier,
  isNonEmptyText,
  isNaturalNumber,
  isPositiveNaturalNumber,
  isRecord,
  isStringChoice,
} from './shape';

export function isInteraction(value: unknown): boolean {
  return isExactRecord(
    value,
    [
      'kind', 'prompt', 'allowFreeform', 'interactionId', 'runId', 'callId', 'sequence',
      'createdAt', 'status',
    ],
    ['options', 'mode', 'response'],
  )
    && isStringChoice(value.status, ['pending', 'answered', 'closed'])
    && (value.mode === undefined || isStringChoice(value.mode, ['wait', 'continue']))
    && (value.response === undefined || isNonEmptyText(value.response))
    && isStringChoice(value.kind, ['question', 'confirmation'])
    && isNonEmptyText(value.prompt)
    && typeof value.allowFreeform === 'boolean'
    && isIdentifier(value.interactionId)
    && isIdentifier(value.runId)
    && isIdentifier(value.callId)
    && isNaturalNumber(value.sequence)
    && isNonEmptyText(value.createdAt)
    && (value.options === undefined || isArrayOf(value.options, isInteractionOption));
}

function isInteractionOption(value: unknown): boolean {
  return isExactRecord(value, ['id', 'label'], ['description'])
    && isIdentifier(value.id)
    && isNonEmptyText(value.label)
    && (value.description === undefined || isNonEmptyText(value.description));
}

export function isApproval(value: unknown): boolean {
  return isExactRecord(
    value,
    ['approvalId', 'runId', 'callId', 'preview', 'sequence', 'createdAt'],
  )
    && isIdentifier(value.approvalId)
    && isIdentifier(value.runId)
    && isIdentifier(value.callId)
    && isEffectPreview(value.preview)
    && isNaturalNumber(value.sequence)
    && isNonEmptyText(value.createdAt);
}

function isEffectPreview(value: unknown): boolean {
  const effects = ['localRead', 'workspaceRead', 'workspaceMutation', 'process', 'network', 'external'];
  return isExactRecord(value, ['summary', 'effects', 'logicalTargets'], ['authorizationScope', 'authorizationContext', 'authorizationScopes', 'approvalReviewer', 'review', 'fileAccess', 'operation', 'reviewPolicy', 'revalidation'])
    && (value.operation === undefined || isExactRecord(value.operation, ['toolName', 'arguments'], ['workspaceRoot', 'executionScope'])
      && isNonEmptyText(value.operation.toolName) && isRecord(value.operation.arguments)
      && (value.operation.workspaceRoot === undefined || isNonEmptyText(value.operation.workspaceRoot))
      && (value.operation.executionScope === undefined || isNonEmptyText(value.operation.executionScope)))
    && (value.authorizationScope === undefined || value.authorizationScope === 'sessionBrowser' || isShellAuthorizationScope(value.authorizationScope))
    && (!isShellAuthorizationScope(value.authorizationScope) || isRecord(value.authorizationContext))
    && (value.fileAccess === undefined || (isRecord(value.fileAccess) && isArrayOf(value.fileAccess.read, isNonEmptyText) && isArrayOf(value.fileAccess.write, isNonEmptyText)))
    && (value.authorizationScopes === undefined || isArrayOf(value.authorizationScopes, scope => isShellAuthorizationScope(scope)))
    && (value.approvalReviewer === undefined || isStringChoice(value.approvalReviewer, ['user', 'agent']))
    && (value.review === undefined || isApprovalReview(value.review))
    && (value.reviewPolicy === undefined || isRecord(value.reviewPolicy))
    && (value.revalidation === undefined || isExactRecord(value.revalidation, ['authorityId', 'reason'])
      && isNonEmptyText(value.revalidation.authorityId)
      && isStringChoice(value.revalidation.reason, ['revoked', 'scopeChanged', 'reviewUnavailable', 'githubAuthentication']))
    && isNonEmptyText(value.summary)
    && Array.isArray(value.effects)
    && value.effects.every((effect) => isStringChoice(effect, effects))
    && Array.isArray(value.logicalTargets)
    && value.logicalTargets.every(isNonEmptyText);
}

const PLAN_STATUSES = [
  'published',
  'revisionRequested',
  'confirmed',
  'superseded',
  'cancelled',
  'invalidated',
] as const;

const PLAN_FIELDS = [
  'planId',
  'revision',
  'title',
  'summary',
  'steps',
  'mutationManifest',
  'runId',
  'callId',
  'status',
  'sequence',
  'createdAt',
  'updatedAt',
] as const;

export function isPlanProjection(value: unknown): value is Record<string, unknown> & {
  planId: string;
  revision: number;
} {
  return isExactRecord(value, PLAN_FIELDS, ['decisionId', 'confirmationSource', 'workspaceRequests', 'review'])
    && isPlanProjectionFields(value);
}

export function isPendingPlan(value: unknown): boolean {
  return isExactRecord(value, [...PLAN_FIELDS, 'responseMode'], ['decisionId', 'confirmationSource', 'workspaceRequests', 'review'])
    && isPlanProjectionFields(value)
    && value.status === 'published'
    && value.responseMode === 'confirmReviseOrCancel';
}

function isPlanProjectionFields(value: Record<string, unknown>): boolean {
  if (value.review !== undefined && (!isExactRecord(value.review, ['providerRequestId', 'status'], ['decision', 'reason', 'error'])
    || !isIdentifier(value.review.providerRequestId) || !isStringChoice(value.review.status, ['reviewing', 'completed'])
    || value.review.status === 'completed' && (!isStringChoice(value.review.decision, ['allow', 'deny', 'ask']) || !isNonEmptyText(value.review.reason))
    || value.review.error !== undefined && !isLocalAgentError(value.review.error))) return false;
  if (value.workspaceRequests !== undefined && (!Array.isArray(value.workspaceRequests) || !value.workspaceRequests.length
    || !value.workspaceRequests.every(request => isExactRecord(request, ['workspaceId', 'rootPath'])
      && isIdentifier(request.workspaceId) && isNonEmptyText(request.rootPath))
    || new Set(value.workspaceRequests.map(request => request.workspaceId)).size !== value.workspaceRequests.length)) return false;
  if (value.confirmationSource !== undefined && !isStringChoice(value.confirmationSource, ['user', 'agent', 'parent', 'sessionWorkdir'])) return false;
  if (
    !isIdentifier(value.planId)
    || !isPositiveNaturalNumber(value.revision)
    || !isNonEmptyText(value.title)
    || !isNonEmptyText(value.summary)
    || !isIdentifier(value.runId)
    || !isIdentifier(value.callId)
    || !PLAN_STATUSES.includes(value.status as typeof PLAN_STATUSES[number])
    || !isNaturalNumber(value.sequence)
    || !isNonEmptyText(value.createdAt)
    || !isNonEmptyText(value.updatedAt)
    || (value.decisionId !== undefined && !isIdentifier(value.decisionId))
    || !isArrayOf(value.steps, isPlanStep)
    || value.steps.length < 1
    || !isArrayOf(value.mutationManifest, isPlanOperation)
  ) return false;
  return new Set(value.steps.map((step) => step.stepId)).size === value.steps.length;
}

function isPlanStep(value: unknown): value is Record<string, unknown> & { stepId: string } {
  return isExactRecord(value, ['stepId', 'title', 'details'], ['verification'])
    && isIdentifier(value.stepId)
    && isNonEmptyText(value.title)
    && isNonEmptyText(value.details)
    && (value.verification === undefined
      || (Array.isArray(value.verification) && value.verification.every(isNonEmptyText)));
}

function isPlanOperation(value: unknown): boolean {
  if (!isRecord(value) || !isIdentifier(value.workspaceId)) {
    return false;
  }
  if ((value.operation === 'bash' || value.operation === 'powershell')) {
    return isExactRecord(
      value,
      ['workspaceId', 'operation', 'writablePaths'],
      ['command', 'terminal'],
    )
      && (value.command === undefined || isNonEmptyText(value.command))
      && isArrayOf(value.writablePaths, (entry) => (
        isExactRecord(entry, ['path', 'kind']) && isNonEmptyText(entry.path) && isStringChoice(entry.kind, ['file', 'directory'])
      ))
      && (value.terminal === undefined || (
        isExactRecord(value.terminal, ['stdin'])
        && typeof value.terminal.stdin === 'string'
        && new TextEncoder().encode(value.terminal.stdin).byteLength <= 65_536
      ));
  }
  if (!isNonEmptyText(value.target)) return false;
  if (value.operation === 'fs.delete') {
    return isExactRecord(value, ['workspaceId', 'operation', 'target', 'targetKind'])
      && isStringChoice(value.targetKind, ['file', 'directoryTree']);
  }
  return isExactRecord(value, ['workspaceId', 'operation', 'target'], ['targetKind'])
    && (value.targetKind === undefined || isStringChoice(value.targetKind, ['file', 'directoryTree']))
    && isStringChoice(value.operation, ['fs.write', 'fs.edit', 'document.render', 'browser.capture']);
}

export function isPlanReference(value: unknown): value is { planId: string; revision: number } {
  return isExactRecord(value, ['planId', 'revision'])
    && isIdentifier(value.planId)
    && isPositiveNaturalNumber(value.revision);
}

export function planReferenceKey(value: { planId: string; revision: number }): string {
  return `${value.planId}\u0000${value.revision}`;
}

export function isTodoList(value: unknown): boolean {
  return isExactRecord(value, ['runId', 'revision', 'items', 'sequence', 'updatedAt'])
    && isIdentifier(value.runId)
    && isPositiveNaturalNumber(value.revision)
    && isPositiveNaturalNumber(value.sequence)
    && isNonEmptyText(value.updatedAt)
    && isArrayOf(value.items, isTodoItem);
}

function isTodoItem(value: unknown): boolean {
  return isExactRecord(value, ['text', 'status'])
    && isNonEmptyText(value.text)
    && typeof value.status === 'string'
    && ['pending', 'inProgress', 'completed', 'blocked'].includes(value.status);
}
