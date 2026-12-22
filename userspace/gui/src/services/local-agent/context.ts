import type {
  ContextCompositionMessageBlock,
  ContextCompositionProjection,
  ContextUsageProjection,
  ContextCompositionTool,
} from '@achbit/protocol';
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

const CONTEXT_TOOL_ORIGINS: Readonly<Record<ContextCompositionTool['origin'], true>> = {
  coreBuiltin: true,
  extension: true,
  sessionControl: true,
  providerHosted: true,
};

const CONTEXT_MESSAGE_BLOCK_KINDS: Readonly<
  Record<ContextCompositionMessageBlock['kind'], true>
> = {
  text: true,
  reasoning: true,
  toolCall: true,
  toolResult: true,
  hostedWebSearch: true,
};

export function isContextUsage(value: unknown): boolean {
  if (!isExactRecord(
    value,
    [
      'providerRequestId',
      'providerRuntimeRef',
      'runId',
      'sequence',
      'updatedAt',
      'inputTokens',
      'outputTokens',
      'contextWindowTokens',
    ],
    ['cacheReadInputTokens', 'cacheMissInputTokens', 'reasoningOutputTokens', 'contextTargetTokens'],
  )) return false;
  if (
    !isIdentifier(value.runId)
    || !isNaturalNumber(value.sequence)
    || !isNonEmptyText(value.updatedAt)
  ) return false;
  return validWindowMeasurement(value);
}

export function validWindowMeasurement(value: Record<string, unknown>): value is Record<string, unknown> & Omit<ContextUsageProjection, 'runId' | 'sequence' | 'updatedAt'> {
  if (
    !isIdentifier(value.providerRequestId)
    || !isIdentifier(value.providerRuntimeRef)
    || !isNaturalNumber(value.inputTokens)
    || !isNaturalNumber(value.outputTokens)
    || (value.reasoningOutputTokens !== undefined && (!isNaturalNumber(value.reasoningOutputTokens)
      || value.reasoningOutputTokens > value.outputTokens))
    || !isPositiveNaturalNumber(value.contextWindowTokens)
    || (value.contextTargetTokens !== undefined && (!isPositiveNaturalNumber(value.contextTargetTokens)
      || value.contextTargetTokens >= value.contextWindowTokens))
    || value.inputTokens + value.outputTokens > value.contextWindowTokens
  ) return false;
  const hasRead = value.cacheReadInputTokens !== undefined;
  const hasMiss = value.cacheMissInputTokens !== undefined;
  return hasRead === hasMiss
    && (!hasRead || (
      isNaturalNumber(value.cacheReadInputTokens)
      && isNaturalNumber(value.cacheMissInputTokens)
      && value.cacheReadInputTokens + value.cacheMissInputTokens === value.inputTokens
    ));
}

export function isContextComposition(value: unknown): value is ContextCompositionProjection {
  return isExactRecord(value, [
    'providerRequestId',
    'purpose',
    'responseConstraint',
    'dynamicInstructionBytes',
    'runId',
    'messages',
    'workspaceBindings',
    'tools',
    'partitions',
    'sequence',
    'createdAt',
  ], ['kernelCatalogSnapshotRef','outputAudience'])
    && (value.outputAudience===undefined || value.purpose==='agent' && (value.outputAudience==='internal' || value.outputAudience==='user' || value.outputAudience==='progress' || value.outputAudience==='acceptance'))
    && (value.kernelCatalogSnapshotRef === undefined || isIdentifier(value.kernelCatalogSnapshotRef))
    && isIdentifier(value.providerRequestId)
    && isStringChoice(value.purpose, ['agent', 'contextCompaction', 'approvalReview'])
    && isStringChoice(value.responseConstraint, ['normal', 'answerOnly'])
    && isNaturalNumber(value.dynamicInstructionBytes)
    && isIdentifier(value.runId)
    && isNaturalNumber(value.sequence)
    && isNonEmptyText(value.createdAt)
    && Array.isArray(value.messages)
    && value.messages.every((message, index) => isContextMessage(message, index))
    && isArrayOf(value.workspaceBindings, isContextItem)
    && isArrayOf(value.tools, isContextTool)
    && contextPartitionsAreValid(value.partitions);
}

const CONTEXT_PARTITION_ORDER = [
  'instructions',
  'sessionControls',
  'tools',
  'workspaceBindings',
  'contextProviders',
  'journalMessages',
  'filesystemReferences',
] as const;

export function contextPartitionsAreValid(value: unknown): boolean {
  if (
    !Array.isArray(value)
    || value.length !== CONTEXT_PARTITION_ORDER.length
    || value.some((partition, index) => !isContextPartition(
      partition,
      CONTEXT_PARTITION_ORDER[index],
    ))
    || value.every((partition) => partition.requestShapeUnits === 0)
  ) return false;
  const first = value[0] as Record<string, unknown>;
  const hasEstimates = first.estimatedInputTokens !== undefined;
  return value.every((partition) => (
    (partition as Record<string, unknown>).estimatedInputTokens !== undefined
  ) === hasEstimates);
}

function isContextPartition(value: unknown, kind: string): boolean {
  if (!isExactRecord(
    value,
    ['kind', 'itemCount', 'requestShapeUnits'],
    ['estimatedInputTokens', 'tokenSource'],
  )) return false;
  const hasEstimate = value.estimatedInputTokens !== undefined;
  return value.kind === kind
    && isNaturalNumber(value.itemCount)
    && isNaturalNumber(value.requestShapeUnits)
    && (hasEstimate
      ? isNaturalNumber(value.estimatedInputTokens) && value.tokenSource === 'sessionEstimated'
      : value.tokenSource === undefined);
}

function isContextMessage(value: unknown, messageIndex: number): boolean {
  const kinds = [
    'instructions',
    'workspaceBindings',
    'sessionControls',
    'journalMessages',
    'contextProviders',
  ];
  return isExactRecord(value, [
    'messageIndex',
    'contributionId',
    'contributionKind',
    'label',
    'role',
    'blocks',
    'filesystemReferences',
  ])
    && value.messageIndex === messageIndex
    && isIdentifier(value.contributionId)
    && isStringChoice(value.contributionKind, kinds)
    && isNonEmptyText(value.label)
    && isStringChoice(value.role, ['system', 'user', 'assistant', 'tool'])
    && Array.isArray(value.blocks)
    && value.blocks.every((block, index) => isContextMessageBlock(block, index))
    && isArrayOf(value.filesystemReferences, isContextItem);
}

function isContextMessageBlock(value: unknown, blockIndex: number): boolean {
  if (!isRecord(value) || value.blockIndex !== blockIndex) return false;
  if (typeof value.kind !== 'string' || !Object.hasOwn(CONTEXT_MESSAGE_BLOCK_KINDS, value.kind)) return false;
  if (value.kind === 'text' || value.kind === 'reasoning') {
    return isExactRecord(value, ['blockIndex', 'kind']);
  }
  if (value.kind === 'toolCall') {
    return isExactRecord(value, ['blockIndex', 'kind', 'callId', 'toolName'])
      && isIdentifier(value.callId)
      && isNonEmptyText(value.toolName);
  }
  if (value.kind === 'toolResult') {
    return isExactRecord(value, ['blockIndex', 'kind', 'resultForCallId'])
      && isIdentifier(value.resultForCallId);
  }
  if (value.kind === 'hostedWebSearch') {
    return isExactRecord(value, ['blockIndex', 'kind', 'providerCallId'])
      && isIdentifier(value.providerCallId);
  }
  return false;
}

function isContextItem(value: unknown): boolean {
  return isExactRecord(value, ['itemId', 'label'])
    && isIdentifier(value.itemId)
    && isNonEmptyText(value.label);
}

function isContextTool(value: unknown): boolean {
  return isExactRecord(
    value,
    ['itemId', 'label', 'canonicalName', 'wireName', 'origin', 'availability'],
    ['pluginUri'],
  )
    && isIdentifier(value.itemId)
    && isNonEmptyText(value.label)
    && isNonEmptyText(value.canonicalName)
    && isNonEmptyText(value.wireName)
    && typeof value.origin === 'string' && Object.hasOwn(CONTEXT_TOOL_ORIGINS, value.origin)
    && isStringChoice(value.availability, ['callable', 'blocked'])
    && (value.pluginUri === undefined
      || typeof value.pluginUri === 'string'
        && /^plugin:\/\/[A-Za-z0-9][A-Za-z0-9._-]*@[A-Za-z0-9][A-Za-z0-9._-]*$/u
          .test(value.pluginUri));
}
