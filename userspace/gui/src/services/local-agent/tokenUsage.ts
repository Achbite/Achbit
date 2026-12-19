import {
  isArrayOf,
  isExactRecord,
  isIdentifier,
  isNonEmptyText,
  isNaturalNumber,
  isPositiveNaturalNumber,
  isStringChoice,
} from './shape';

const TOKEN_USAGE_REQUIRED_FIELDS = [
  'providerCallCount',
  'reportedCallCount',
  'inputTokens',
  'outputTokens',
  'cacheReadInputTokens',
  'cacheMissInputTokens',
  'cacheAvailable',
  'cacheComplete',
  'cacheHitRatio',
] as const;
const TOKEN_USAGE_OPTIONAL_FIELDS = ['reasoningUsage'] as const;

export function isTokenUsage(value: unknown): boolean {
  return isExactRecord(value, TOKEN_USAGE_REQUIRED_FIELDS, TOKEN_USAGE_OPTIONAL_FIELDS)
    && isTokenUsageFields(value);
}

export function isTokenUsageHistory(value: unknown): boolean {
  if (!isArrayOf(value, isTokenUsageRound)) return false;
  return value.every((round, index) => index === 0 || value[index - 1].sequence >= round.sequence);
}

function isTokenUsageRound(value: unknown): value is Record<string, unknown> & { sequence: number } {
  return isExactRecord(value, [
    'runId',
    'inputMessageId',
    'title',
    'sequence',
    'startedAt',
    ...TOKEN_USAGE_REQUIRED_FIELDS,
  ], ['completedAt', 'outcome', ...TOKEN_USAGE_OPTIONAL_FIELDS])
    && isIdentifier(value.runId)
    && isIdentifier(value.inputMessageId)
    && isNonEmptyText(value.title)
    && isNaturalNumber(value.sequence)
    && isNonEmptyText(value.startedAt)
    && (value.completedAt === undefined || isNonEmptyText(value.completedAt))
    && (value.outcome === undefined
      || isStringChoice(value.outcome, ['completed', 'failed', 'cancelled', 'indeterminate']))
    && isTokenUsageFields(value);
}

function isTokenUsageFields(value: Record<string, unknown>): boolean {
  if (!(isNaturalNumber(value.providerCallCount)
    && isNaturalNumber(value.reportedCallCount)
    && isNaturalNumber(value.inputTokens)
    && isNaturalNumber(value.outputTokens)
    && isNaturalNumber(value.cacheReadInputTokens)
    && isNaturalNumber(value.cacheMissInputTokens)
    && typeof value.cacheAvailable === 'boolean'
    && typeof value.cacheComplete === 'boolean'
    && isCacheHitRatio(value.cacheHitRatio)
    && value.reportedCallCount <= value.providerCallCount
    && Number.isSafeInteger(value.inputTokens + value.outputTokens)
    && Number.isSafeInteger(value.cacheReadInputTokens + value.cacheMissInputTokens)
    && value.cacheReadInputTokens + value.cacheMissInputTokens <= value.inputTokens)) {
    return false;
  }
  if (value.reasoningUsage !== undefined) {
    const reasoning = value.reasoningUsage;
    if (!(isExactRecord(reasoning, ['outputTokens', 'reportedCallCount', 'complete'])
      && isNaturalNumber(reasoning.outputTokens) && reasoning.outputTokens <= value.outputTokens
      && isPositiveNaturalNumber(reasoning.reportedCallCount) && reasoning.reportedCallCount <= value.providerCallCount
      && reasoning.complete === (reasoning.reportedCallCount === value.providerCallCount))) return false;
  }
  const expectedRatio = value.reportedCallCount > 0 && value.inputTokens > 0
    ? value.cacheReadInputTokens / value.inputTokens
    : null;
  return value.cacheAvailable === (value.reportedCallCount > 0)
    && value.cacheComplete === (
      value.providerCallCount > 0
      && value.reportedCallCount === value.providerCallCount
    )
    && (expectedRatio === null
      ? value.cacheHitRatio === null
      : typeof value.cacheHitRatio === 'number'
        && Math.abs(value.cacheHitRatio - expectedRatio) <= Number.EPSILON * 8);
}

function isCacheHitRatio(value: unknown): value is number | null {
  return value === null
    || (typeof value === 'number' && Number.isFinite(value) && value >= 0 && value <= 1);
}
