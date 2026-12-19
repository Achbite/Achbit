import type { AssistantDraftBlockProjection, ProjectionMessage } from '@achbit/protocol';
import {
  isArrayOf,
  isExactRecord,
  isIdentifier,
  isNonEmptyText,
  isStreamId,
  isNaturalNumber,
  isRecord,
  isStringChoice,
} from './shape';

export function isProjectionMessage(value: unknown): value is ProjectionMessage {
  if (!isExactRecord(value, [
    'messageId', 'role', 'content', 'filesystemReferences',
    'pluginSelections', 'feedback', 'sequence', 'createdAt',
  ], ['branchOrigin', 'commandId', 'runId', 'providerRequestId', 'assignmentTaskId', 'publicationKind', 'replyToInteraction', 'guidanceReferences', 'sourceReferences', 'displayContent'])) return false;
  const hasRunId = value.runId !== undefined;
  const hasProviderRequestId = value.providerRequestId !== undefined;
  const origin = value.branchOrigin;
  return isIdentifier(value.messageId)
    && (origin === undefined || isExactRecord(origin, ['sessionId','sequence','messageId','tip'], ['question','choice'])
      && (origin.question === undefined || value.role === 'user' && isNonEmptyText(origin.question))
      && (origin.choice === undefined || !!origin.question && isNonEmptyText(origin.choice))
      && isIdentifier(origin.sessionId) && origin.messageId === value.messageId
      && typeof origin.sequence === 'number' && Number.isSafeInteger(origin.sequence) && origin.sequence > 1
      && typeof origin.tip === 'boolean' && (!origin.tip || value.role === 'assistant'))
    && (value.commandId === undefined || value.role === 'user' && isIdentifier(value.commandId))
    && (value.publicationKind === undefined || value.role === 'assistant' && (value.publicationKind === 'progress' || value.publicationKind === 'acceptance'))
    && (value.assignmentTaskId === undefined || value.role === 'user' && isIdentifier(value.assignmentTaskId))
    && (value.replyToInteraction === undefined || value.role === 'user'
      && isExactRecord(value.replyToInteraction, ['interactionId', 'prompt'])
      && isIdentifier(value.replyToInteraction.interactionId) && isNonEmptyText(value.replyToInteraction.prompt))
    && isStringChoice(value.role, ['user', 'assistant', 'tool', 'system'])
    && typeof value.content === 'string'
    && (value.displayContent === undefined || value.role === 'assistant' && typeof value.displayContent === 'string')
    && (value.sourceReferences === undefined || value.role === 'assistant' && isSourceReferences(value.sourceReferences))
    && isArrayOf(value.filesystemReferences, isFilesystemReference)
    && isArrayOf(value.pluginSelections, isPluginSelection)
    && (value.feedback === null || isStringChoice(value.feedback, ['up', 'down']))
    && isNaturalNumber(value.sequence)
    && isNonEmptyText(value.createdAt)
    && (!hasRunId || isIdentifier(value.runId))
    && (!hasProviderRequestId || isIdentifier(value.providerRequestId))
    && (value.role === 'assistant'
      ? hasRunId && hasProviderRequestId
      : !hasProviderRequestId);
}

export function isPluginSelection(value: unknown): boolean {
  return isExactRecord(value, ['selectionId', 'uri', 'label'])
    && isIdentifier(value.selectionId)
    && typeof value.uri === 'string'
    && /^plugin:\/\/[A-Za-z0-9][A-Za-z0-9._-]*@[A-Za-z0-9][A-Za-z0-9._-]*$/u.test(value.uri)
    && isNonEmptyText(value.label);
}

export function isFilesystemReference(value: unknown): boolean {
  if (!isRecord(value)) return false;
  const common = ['referenceId', 'workspaceId', 'logicalPath', 'displayName', 'kind'];
  const keys = value.kind === 'file' ? [...common, 'mediaType', 'byteLength'] : common;
  if (!isExactRecord(value, keys, value.kind === 'file' ? ['source'] : [])) return false;
  if (value.source !== undefined && value.source !== 'pastedText') return false;
  const commonValid = isIdentifier(value.referenceId)
    && isIdentifier(value.workspaceId)
    && isNonEmptyText(value.logicalPath)
    && isNonEmptyText(value.displayName);
  if (!commonValid) return false;
  if (value.kind === 'directory') return value.logicalPath === '.';
  return value.kind === 'file'
    && value.logicalPath !== '.'
    && isMediaType(value.mediaType)
    && isNaturalNumber(value.byteLength);
}

export function isMediaType(value: unknown): value is string {
  return typeof value === 'string'
    && /^[A-Za-z0-9!#$&^_.+-]+\/[A-Za-z0-9!#$&^_.+-]+$/u.test(value);
}

export function isNarrative(value: unknown): boolean {
  return isExactRecord(value, [
    'narrativeId', 'runId', 'providerRequestId', 'content', 'sequence', 'createdAt',
  ], ['sourceReferences', 'displayContent'])
    && isIdentifier(value.narrativeId)
    && isIdentifier(value.runId)
    && isIdentifier(value.providerRequestId)
    && isNonEmptyText(value.content)
    && (value.displayContent === undefined || typeof value.displayContent === 'string')
    && (value.sourceReferences === undefined || isSourceReferences(value.sourceReferences))
    && isNaturalNumber(value.sequence)
    && isNonEmptyText(value.createdAt);
}

function isSourceReferences(value: unknown): boolean {
  return isExactRecord(value, ['citations', 'unresolved']) && typeof value.unresolved === 'boolean'
    && isArrayOf(value.citations, source => isExactRecord(source, ['url', 'title'])
      && isNonEmptyText(source.title) && typeof source.url === 'string' && /^https?:\/\//u.test(source.url));
}

export function isAssistantDraft(value: unknown): boolean {
  if (!isExactRecord(
    value,
    ['runId', 'turnId', 'blocks'],
    ['activity', 'planPreview', 'providerAttemptId'],
  )
    || !isIdentifier(value.runId)
    || !isIdentifier(value.turnId)
    || value.providerAttemptId !== undefined && !isIdentifier(value.providerAttemptId)
    || !isArrayOf(value.blocks, isAssistantDraftBlock)
    || value.activity !== undefined && !isProviderActivity(value.activity)
    || value.planPreview !== undefined && !isPlanPreview(value.planPreview)
  ) return false;
  const streams = new Set<string>();
  const blockCount = value.blocks.length;
  let previousOutputIndex = -1;
  return value.blocks.every((block) => {
    if (block.outputIndex === undefined && blockCount !== 1) return false;
    if (block.outputIndex !== undefined) {
      if (block.outputIndex <= previousOutputIndex) return false;
      previousOutputIndex = block.outputIndex;
    }
    if (block.kind === 'providerHosted') return true;
    if (streams.has(block.streamId)) return false;
    streams.add(block.streamId);
    return true;
  });
}

function isPlanPreview(value: unknown): boolean {
  return isExactRecord(value, ['callIndex', 'providerCallId', 'title', 'summary', 'steps', 'truncated'], ['outputIndex'])
    && Number.isSafeInteger(value.callIndex) && Number(value.callIndex) >= 0
    && isIdentifier(value.providerCallId)
    && (value.outputIndex === undefined || Number.isSafeInteger(value.outputIndex) && Number(value.outputIndex) >= 0)
    && typeof value.title === 'string' && value.title.length <= 256
    && typeof value.summary === 'string' && value.summary.length <= 4096
    && isArrayOf(value.steps, (step) => typeof step === 'string' && step.length <= 256) && value.steps.length <= 12
    && typeof value.truncated === 'boolean';
}

function isProviderActivity(value: unknown): boolean {
  return isExactRecord(value, ['purpose', 'phase', 'startedAt'], ['lastContentAt'])
    && isStringChoice(value.purpose, ['agent', 'contextCompaction', 'approvalReview'])
    && isStringChoice(value.phase, ['waitingResponse', 'reasoning', 'awaitingOutput', 'generatingOutput'])
    && isNonEmptyText(value.startedAt) && Number.isFinite(Date.parse(value.startedAt))
    && (value.lastContentAt === undefined || isNonEmptyText(value.lastContentAt) && Number.isFinite(Date.parse(value.lastContentAt)));
}

function isAssistantDraftBlock(value: unknown): value is AssistantDraftBlockProjection {
  if (!isRecord(value)) return false;
  if (value.kind === 'narrative' || value.kind === 'finalMessage' || value.kind === 'message') {
    return isExactRecord(value, ['kind', 'content', 'streamId'], ['outputIndex', 'displayContent'])
      && typeof value.content === 'string' && value.content.length > 0
      && (value.displayContent === undefined || typeof value.displayContent === 'string')
      && isStreamId(value.streamId)
      && (value.outputIndex === undefined || isNaturalNumber(value.outputIndex));
  }
  return value.kind === 'providerHosted'
    && isExactRecord(value, [
      'outputIndex', 'kind', 'providerCallId', 'providerToolType', 'status',
    ], ['action'])
    && isIdentifier(value.providerCallId)
    && isNaturalNumber(value.outputIndex)
    && value.providerToolType === 'web_search'
    && (value.status === 'completed' || value.status === 'failed')
    && (value.action === undefined || isRecord(value.action));
}
