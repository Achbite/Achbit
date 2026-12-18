import type { ProviderTokenUsage, ProviderEvent } from '@achbit/protocol';
import { isRecord } from '../loopFacts.js';
import { LoopFailure, ProviderUsageWindowFailure } from '../loopFailure.js';


export function decodeProviderUsage(data: Record<string, unknown>, hasHostedSteps: boolean): ProviderTokenUsage | undefined {
  const value = data.usage;
  if (value === undefined) return undefined;
  if (!isRecord(value)) {
    throw new LoopFailure('provider_usage_invalid', 'Provider completion usage is not an object.');
  }
  const count = (field: string, minimum = 0): number => {
    const raw = value[field];
    if (typeof raw !== 'number' || !Number.isSafeInteger(raw) || raw < minimum) {
      const actual = typeof raw === 'number' || raw == null ? String(raw) : typeof raw;
      throw new LoopFailure('provider_usage_invalid', `${field}=${actual} must be a safe integer of at least ${minimum}.`);
    }
    return raw;
  };
  const inputTokens = count('inputTokens');
  const outputTokens = count('outputTokens');
  const contextWindowTokens = count('contextWindowTokens', 1);
  const reasoningOutputTokens = Object.hasOwn(value, 'reasoningOutputTokens') ? count('reasoningOutputTokens') : undefined;
  const cacheReadInputTokens = Object.hasOwn(value, 'cacheReadInputTokens') ? count('cacheReadInputTokens') : undefined;
  const cacheMissInputTokens = Object.hasOwn(value, 'cacheMissInputTokens') ? count('cacheMissInputTokens') : undefined;
  if (reasoningOutputTokens !== undefined && reasoningOutputTokens > outputTokens) {
    throw new LoopFailure('provider_usage_invalid', `reasoningOutputTokens=${reasoningOutputTokens} exceeds outputTokens=${outputTokens}.`);
  }
  const total = inputTokens + outputTokens;
  if (!Number.isSafeInteger(total)) {
    throw new LoopFailure('provider_usage_invalid', `The sum of inputTokens=${inputTokens} and outputTokens=${outputTokens} exceeds the safe integer range.`);
  }
  if (cacheReadInputTokens !== undefined || cacheMissInputTokens !== undefined) {
    if (cacheReadInputTokens === undefined || cacheMissInputTokens === undefined || cacheReadInputTokens + cacheMissInputTokens !== inputTokens) {
      throw new LoopFailure('provider_usage_invalid', `cacheReadInputTokens=${cacheReadInputTokens ?? 'missing'} and cacheMissInputTokens=${cacheMissInputTokens ?? 'missing'} must completely partition inputTokens=${inputTokens}.`);
    }
  }
  const usage = {
    inputTokens,
    outputTokens,
    ...(reasoningOutputTokens === undefined ? {} : { reasoningOutputTokens }),
    contextWindowTokens,
    ...(cacheReadInputTokens === undefined
      ? {}
      : { cacheReadInputTokens, cacheMissInputTokens: cacheMissInputTokens! }),
  };
  if (!hasHostedSteps && total > contextWindowTokens) throw new ProviderUsageWindowFailure(usage);
  return usage;
}

export function assertProviderEvent(event: ProviderEvent, requestId: string): void {
  if (event.requestId !== requestId) {
    throw new LoopFailure('provider_request_identity_mismatch', 'The provider event belongs to another request.');
  }
}
