import type { ProviderTokenUsage, ProviderEvent } from '@achbit/protocol';
import { isRecord } from '../loopFacts.js';
import { LoopFailure, ProviderUsageWindowFailure } from '../loopFailure.js';


export function decodeProviderUsage(data: Record<string, unknown>, hasHostedSteps: boolean): ProviderTokenUsage | undefined {
  const value = data.usage;
  if (value === undefined) return undefined;
  if (!isRecord(value)) {
    throw new LoopFailure('provider_usage_invalid', 'Provider 完成事件中的 usage 不是对象。');
  }
  const count = (field: string, minimum = 0): number => {
    const raw = value[field];
    if (typeof raw !== 'number' || !Number.isSafeInteger(raw) || raw < minimum) {
      const actual = typeof raw === 'number' || raw == null ? String(raw) : typeof raw;
      throw new LoopFailure('provider_usage_invalid', `${field}=${actual}，需要不小于 ${minimum} 的安全整数。`);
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
    throw new LoopFailure('provider_usage_invalid', `reasoningOutputTokens=${reasoningOutputTokens} 超过 outputTokens=${outputTokens}。`);
  }
  const total = inputTokens + outputTokens;
  if (!Number.isSafeInteger(total)) {
    throw new LoopFailure('provider_usage_invalid', `inputTokens=${inputTokens} 与 outputTokens=${outputTokens} 之和超出安全整数范围。`);
  }
  if (cacheReadInputTokens !== undefined || cacheMissInputTokens !== undefined) {
    if (cacheReadInputTokens === undefined || cacheMissInputTokens === undefined || cacheReadInputTokens + cacheMissInputTokens !== inputTokens) {
      throw new LoopFailure('provider_usage_invalid', `cacheReadInputTokens=${cacheReadInputTokens ?? '缺失'} 和 cacheMissInputTokens=${cacheMissInputTokens ?? '缺失'} 应完整划分 inputTokens=${inputTokens}。`);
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
    throw new LoopFailure('provider_request_identity_mismatch', 'Provider 事件属于其他请求。');
  }
}
