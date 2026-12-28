import type { LocalAgentError, SessionEvent, ToolExecutionRecord } from '@achbit/protocol';
import { isRecord } from './controls/validation.js';
import type { LoopSnapshot } from './loopTypes.js';
import { activationDirectoryIds } from './resourceProjection.js';

export function isPluginSetup(name: string): boolean {
  return name === 'plugin.install' || name === 'plugin.enable';
}

export function declinedSetupGuidance(name: string) {
  const action = name === 'plugin.install' ? 'installation of this plugin' : 'enabling this plugin';
  return `The user declined ${action}. Do not ask again, send the user to settings, or suggest they paste or upload anything. Only use an already available, authorized alternative. No shell probes or improvised replacements. Otherwise say permission was not granted and what is unverified. Never present it as your decision. Distinguish user-supplied locations from content. Never claim untried methods failed.`;
}

export const unsuccessfulSetupGuidance = 'The approved change did not return a success receipt. Do not ask again, repeat discovery or retry. If no ready authorized tool can finish this task, report the original outcome and error now. Do not guess or look for unrelated files.';

function coreSetup(record: ToolExecutionRecord): boolean {
  return isPluginSetup(record.toolName) && record.preparedEffect.origin === 'coreBuiltin'
    && record.preparedEffect.providerRef === 'achbit:product' && record.preparedEffect.operation === record.toolName;
}

export interface SetupBarrier {
  error: LocalAgentError;
  uri?: string;
}

// Continuation and restart reassessment keep the same input. Neither clears
// a real decision about a sibling plugin. A new user input starts fresh.
export function setupBarriers(events: readonly SessionEvent[], runId: string): ReadonlyMap<string, SetupBarrier> {
  const barriers = new Map<string, SetupBarrier>();
  for (let i = events.length - 1; i >= 0; i--) {
    const event = events[i]!;
    if (!('runId' in event) || event.runId !== runId) continue;
    if (event.type === 'run.started') {
      const source = event.payload.continuation?.runId ?? event.payload.reassessedRunId;
      if (!source) break;
      runId = source;
      continue;
    }
    if (event.type !== 'tool.completed') continue;
    const { record } = event.payload;
    // Only the earlier Host offer binds a registration to a reader URI.
    // A failed or denied change has no installation receipt of its own.
    if (barriers.size && record.toolName === 'plugin.search' && record.outcome === 'completed'
      && record.preparedEffect.origin === 'coreBuiltin' && record.preparedEffect.providerRef === 'achbit:product'
      && record.preparedEffect.operation === 'plugin.search' && isRecord(record.output) && isRecord(record.output.details)) {
      const { setup } = record.output.details;
      if (isRecord(setup) && typeof setup.registrationId === 'string' && typeof setup.uri === 'string') {
        const barrier = barriers.get(setup.registrationId);
        if (barrier) barrier.uri ??= setup.uri;
      }
      continue;
    }
    if (record.authority.source !== 'user' || !coreSetup(record)) continue;
    const { registrationId } = record.input;
    if (typeof registrationId !== 'string' || barriers.has(registrationId)) continue;
    if (record.outcome === 'denied' && record.authority.decision === 'deny') {
      barriers.set(registrationId, { error: { code: 'plugin_setup_declined', message: declinedSetupGuidance(record.toolName) } });
    } else if (record.authority.decision === 'allow' && (record.outcome !== 'completed'
      || !isRecord(record.output) || record.output.status !== 'succeeded')) {
      barriers.set(registrationId, { error: { code: 'plugin_setup_already_attempted',
        message: unsuccessfulSetupGuidance } });
    }
  }
  return barriers;
}

// Only a pending setup cancelled by this restart needs fresh discovery.
// Keep the recorded offer intact for replay, but never use it as a new grant.
export function setupRecoveryStep(events: readonly SessionEvent[], currentRunId: string,
  catalog: string, barriers: ReadonlyMap<string, SetupBarrier>): 'search' | 'plugin.install' | 'plugin.enable' | undefined {
  const offers = new Map<string, 'plugin.install' | 'plugin.enable'>();
  let searchedWithoutOffer = false;
  let runId = currentRunId;
  const settled = new Set(barriers.keys());
  const cancelled = new Map<string, string>();
  const pending = new Set<string>();
  let source: string | undefined;
  for (let i = events.length - 1; i >= 0; i--) {
    const event = events[i]!;
    if (!('runId' in event) || event.runId !== (source ?? runId)) continue;
    // Provider retries can span multiple runs before a fresh offer is used.
    if (!source) {
      if (event.type === 'run.started') {
        if (event.payload.continuation) runId = event.payload.continuation.runId;
        else if (event.payload.reassessedRunId) source = event.payload.reassessedRunId;
        else break;
      } else if (event.type === 'tool.completed') {
        const { record } = event.payload;
        // A new run or tool view has its own Host offers. Decisions below
        // still apply across the whole task, even if discovery must restart.
        if (!searchedWithoutOffer && runId === currentRunId && record.kernelCatalogSnapshotRef === catalog
          && record.toolName === 'plugin.search' && record.preparedEffect.origin === 'coreBuiltin') {
          const details = record.outcome === 'completed' && isRecord(record.output) ? record.output.details : undefined;
          const offer = isRecord(details) ? details.setup : undefined;
          // Follow the fresh result instead of repeatedly prompting an empty search.
          if (!isRecord(offer) || typeof offer.registrationId !== 'string'
            || (offer.tool !== 'plugin.install' && offer.tool !== 'plugin.enable')) {
            searchedWithoutOffer = true;
          } else if (!offers.has(offer.registrationId)) offers.set(offer.registrationId, offer.tool);
        }
        if (coreSetup(record) && typeof record.input.registrationId === 'string') settled.add(record.input.registrationId);
      }
      continue;
    }
    if (event.type === 'run.started') break;
    if (event.type === 'tool.not-executed' && event.payload.reason === 'cancelled') {
      cancelled.set(event.callId, event.payload.attemptId);
    } else if (event.type === 'approval.resolved') {
      cancelled.delete(event.callId);
    } else if (event.type === 'approval.requested' && cancelled.has(event.callId)) {
      pending.add(event.callId);
    } else if (event.type === 'tool.requested' && pending.has(event.callId)
      && event.payload.attemptId === cancelled.get(event.callId) && isPluginSetup(event.payload.toolName)) {
      const { registrationId } = event.payload.input;
      if (typeof registrationId === 'string' && !settled.has(registrationId)) {
        return offers.get(registrationId) ?? (searchedWithoutOffer ? undefined : 'search');
      }
    }
  }
}

export function setupBarrier(events: readonly SessionEvent[], runId: string, registrationId?: string): LocalAgentError | undefined {
  const barriers = setupBarriers(events, runId);
  return (registrationId === undefined ? barriers.values().next().value : barriers.get(registrationId))?.error;
}

export function setupRequestError(events: readonly SessionEvent[], runId: string, batch: readonly { name: string; registrationId: string }[],
  name: string, registrationId: unknown): LocalAgentError | undefined {
  if (!isPluginSetup(name) || typeof registrationId !== 'string') return;
  if (batch.some(e => e.registrationId === registrationId)) {
    return { code: 'plugin_setup_duplicate', message: 'This plugin change was already requested in this batch.' };
  }
  const previous = setupBarrier(events, runId, registrationId);
  if (previous) return previous;
  // Enable changes the shared disabled list. A later setup in this batch
  // would ask the user to approve a proposal bound to the old preferences.
  if (batch.some(e => e.name === 'plugin.enable')) {
    return { code: 'plugin_setup_refresh_required',
      message: 'This target was not submitted for approval. Another enable request can change plugin preferences. If still needed, call plugin.search again for this target in the current tool view, then use its new offer.' };
  }
}

export function setupInputError(error: LocalAgentError, providerCallId: string) {
  return { ...error, issues: [{ path: '$.registrationId', rule: error.code,
    message: `[${providerCallId}] ${error.message}` }] };
}

// Only the pinned Kernel execution can supply the URI. Discovery, extension
// output, stored conversation text and provider arguments are never receipts.
export function approvedSetupUri(record: ToolExecutionRecord,
  decision: Extract<SessionEvent, { type: 'approval.resolved' }>['payload'] | undefined): string | undefined {
  if (record.outcome !== 'completed' || !coreSetup(record)
    || record.authority.source !== 'user' || record.authority.decision !== 'allow') return;
  const result = record.output;
  if (!isRecord(result) || result.status !== 'succeeded' || result.action !== record.toolName.slice('plugin.'.length)
    || typeof result.registrationId !== 'string' || result.registrationId !== record.input.registrationId
    || typeof result.operationId !== 'string' || !result.operationId || typeof result.uri !== 'string') return;
  if (decision?.decision === 'allow' && decision.source !== 'agent'
    && decision.authorityId === record.authority.authorityId) return result.uri;
}

/** Only the just-drained batch can refresh its own view. Never replay an
 * earlier installation after a new request, Host change or service restart. */
export function approvedSetup(snapshot: LoopSnapshot, runId: string, recoveredThrough: number) {
  const { events, state } = snapshot;
  const catalog = (state.runToolViews[runId] ?? state.runRuntimeSnapshots[runId])?.kernelCatalogSnapshotRef;
  const uris = new Set<string>();
  const calls: string[] = [];
  for (let i = events.length - 1; i >= 0; i--) {
    const e = events[i]!;
    if (e.type === 'run.started' || e.type === 'run.host.rebound' || e.type === 'run.tools.prepared') return;
    if (e.type === 'context.composed' && e.payload.purpose === 'agent') {
      if (!uris.size || e.runId !== runId || e.payload.kernelCatalogSnapshotRef !== catalog
        || !calls.every(callId => state.providerTurns[e.payload.providerRequestId]?.orderedCallIds?.includes(callId))
        || !e.payload.tools.some(t => t.canonicalName === 'plugin.activate' && t.origin === 'sessionControl'
          && t.availability === 'callable')) return;
      return { pluginUris: [...uris].reverse(), workspaceBindingIds: activationDirectoryIds(events, e.sequence) };
    }
    if (e.type !== 'tool.completed' || e.runId !== runId || e.sequence <= recoveredThrough) continue;
    const record = e.payload.record;
    if (record.runId !== runId || record.callId !== e.callId || record.kernelCatalogSnapshotRef !== catalog) continue;
    if (!isPluginSetup(record.toolName)) continue;
    const decision = events.findLast(item => item.type === 'approval.resolved' && item.runId === record.runId && item.callId === record.callId);
    const uri = approvedSetupUri(record, decision?.type === 'approval.resolved' ? decision.payload : undefined);
    if (uri) {
      uris.add(uri);
      calls.push(record.callId);
    }
  }
}
