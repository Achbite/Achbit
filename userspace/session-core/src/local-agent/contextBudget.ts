import type { ContextCompositionReceipt, JsonObject, ProviderRuntimeSnapshot, RunRuntimeSnapshot, SessionEvent } from '@achbit/protocol';
import type { SessionState } from './reducer.js';

/** A response that ran hosted steps reports no separate single-step window measurement. */
export function hasHostedSearchSteps(
  aggregateItems: readonly JsonObject[] | undefined,
  orderedItems: readonly { item: JsonObject }[] | undefined,
): boolean {
  return Boolean(aggregateItems?.length || orderedItems?.some(({ item }) => item.type === 'web_search_call'));
}

function contextShapeUnits(
  partitions: readonly { requestShapeUnits: number }[],
): number {
  return partitions.reduce((total, partition) => total + partition.requestShapeUnits, 0);
}

export function conversationBudget(provider: ProviderRuntimeSnapshot, capacity = provider.contextWindowTokens, pressureRatio = 1) {
  const targetTokens = Math.min(capacity, provider.contextTargetTokens ?? capacity);
  const maxInputTokens = Math.min(capacity, provider.maxInputTokens ?? capacity);
  const reserveTokens = Math.ceil(targetTokens / 10);
  const minimumOutputTokens = provider.minimumOutputTokens ?? 1;
  // A known larger window lets an in-flight response use the route's real headroom.
  // An explicit child budget can remove that headroom.
  const daily = targetTokens === 512_000 && targetTokens < capacity;
  const fullOutput = targetTokens === 1_000_000 && provider.maxOutputTokens <= targetTokens / 5;
  const adaptive = !fullOutput && minimumOutputTokens < provider.maxOutputTokens
    && (targetTokens < capacity || provider.maxOutputTokens > targetTokens / 5);
  const safetyTokens = adaptive ? Math.ceil(targetTokens / 20) : 0;
  let scheduledPressure: number;
  if (daily) {
    scheduledPressure = Math.floor(500_000 * pressureRatio);
  } else if (fullOutput) {
    const inputLimit = Math.min(targetTokens, maxInputTokens, capacity - provider.maxOutputTokens);
    scheduledPressure = Math.floor(inputLimit * pressureRatio);
  } else if (adaptive) {
    scheduledPressure = Math.floor((targetTokens - reserveTokens) * pressureRatio);
  } else {
    scheduledPressure = Math.floor(targetTokens * pressureRatio) - provider.maxOutputTokens;
  }
  // At equality the floor still fits. The next input token needs a checkpoint.
  const pressureAt = Math.min(scheduledPressure, maxInputTokens + 1,
    capacity - (daily ? 0 : safetyTokens) - minimumOutputTokens + 1);
  return { capacity, targetTokens, maxInputTokens, reserveTokens, minimumOutputTokens, adaptive, daily, safetyTokens, pressureAt };
}

export function fitsReviewBudget(provider: ProviderRuntimeSnapshot, inputTokens: number): boolean {
  return inputTokens <= (provider.maxInputTokens ?? provider.contextWindowTokens)
    && inputTokens + provider.maxOutputTokens < provider.contextWindowTokens;
}

export function requestOutputLimit(
  budget: ReturnType<typeof conversationBudget>, ceiling: number, estimatedInputTokens: number, summary = false,
): number {
  const { capacity, safetyTokens, targetTokens, reserveTokens, minimumOutputTokens } = budget;
  if (estimatedInputTokens > budget.maxInputTokens) return 0;
  if (budget.daily && !summary) {
    const available = Math.min(ceiling, capacity - estimatedInputTokens);
    return available >= minimumOutputTokens ? available : 0;
  }
  const remaining = capacity - safetyTokens - estimatedInputTokens;
  let limit = Math.min(ceiling, remaining);
  if (budget.adaptive) {
    limit = Math.min(limit, Math.max(targetTokens - estimatedInputTokens, reserveTokens));
    if (!summary) limit = Math.min(limit, targetTokens + reserveTokens - estimatedInputTokens);
  } else if (!summary && estimatedInputTokens >= budget.pressureAt) {
    return 0;
  }
  return limit >= minimumOutputTokens ? limit : 0;
}

type BudgetSnapshot = { events: readonly SessionEvent[]; state: SessionState };

function matchingMeasurement(snapshot: BudgetSnapshot, runtime: RunRuntimeSnapshot) {
  const usage = snapshot.state.contextUsage ?? snapshot.state.inputCalibrationBeforeSearch;
  const prior = usage && snapshot.state.contextCompositions.find((item) => item.providerRequestId === usage.providerRequestId);
  const checkpointAfterUsage = usage && snapshot.events.some((event) => event.type === 'context.compacted' && event.sequence > usage.sequence);
  const previousProvider = usage && snapshot.state.runRuntimeSnapshots[usage.runId]?.provider;
  // A runtime ref identifies one execution, not a model's input accounting.
  // Cross-run calibration needs the matching frozen measurement and a stable
  // resolved-model key; profile IDs alone can outlive model/endpoint edits.
  const compatibleProvider = usage && (usage.providerRuntimeRef === runtime.provider.providerRuntimeRef
    || previousProvider?.providerRuntimeRef === usage.providerRuntimeRef
      && runtime.provider.inputTokenCalibrationKey !== undefined
      && previousProvider.inputTokenCalibrationKey === runtime.provider.inputTokenCalibrationKey);
  return usage && prior && !checkpointAfterUsage && compatibleProvider
    && usage.contextWindowTokens === runtime.provider.contextWindowTokens ? { usage, prior } : undefined;
}

// A completed answer may have crossed the target even if its replay is smaller.
// Never add the previous output to the next input estimate, which already includes replay.
export function pressureReached(
  snapshot: BudgetSnapshot, receipt: ContextCompositionReceipt, runtime: RunRuntimeSnapshot,
  budget: ReturnType<typeof conversationBudget>,
): boolean {
  const measurement = matchingMeasurement(snapshot, runtime);
  const last = snapshot.state.contextUsage;
  if (budget.daily && measurement && last && last.inputTokens + last.outputTokens >= budget.pressureAt) return true;
  return estimateInput(receipt, measurement) >= budget.pressureAt;
}

/** Admission estimate only: never report this as Provider token usage. */
export function estimateContextInput(
  snapshot: BudgetSnapshot, receipt: ContextCompositionReceipt, runtime: RunRuntimeSnapshot,
): number {
  return estimateInput(receipt, matchingMeasurement(snapshot, runtime));
}

function estimateInput(receipt: ContextCompositionReceipt, measurement: ReturnType<typeof matchingMeasurement>): number {
  const units = contextShapeUnits(receipt.partitions);
  if (measurement) {
    const { usage, prior } = measurement;
    const priorUnits = contextShapeUnits(prior.partitions);
    if (priorUnits > 0) {
      // A summary reuses the journal but changes the surrounding instructions.
      // Calibrate the historical content and price the fresh envelope by shape,
      // so a dense agent call cannot inflate the cost of the summary prompt.
      if (receipt.purpose === 'contextCompaction') {
        const history = receipt.partitions.find(p => p.kind === 'journalMessages')?.requestShapeUnits ?? 0;
        return Math.ceil(usage.inputTokens * history / priorUnits + (units - history) / 3);
      }
      return Math.ceil(usage.inputTokens * units / priorUnits);
    }
  }
  // No prior usage exists for a first request or after a checkpoint. Bound the
  // request shape, including schemas, instead of treating unavailable usage as zero.
  return Math.ceil(units / 3);
}
