import type { AssistantDraftProjection, SessionEvent, ToolExecutionProgress } from '@achbit/protocol';
import type { LoopSnapshot } from './loop.js';
import { isInternalOutput } from './conversationHistory.js';
import { isObservationId, isObservationMail } from './observationDelivery.js';

/** Optional read-only runtime port. It must enqueue synchronously, never await consumers. */
export type SessionObservationInput = (
  | { kind: 'event'; sessionId: string; event: SessionEvent }
  | { kind: 'draft'; sessionId: string; draft: AssistantDraftProjection }
  | { kind: 'toolProgress'; sessionId: string; runId: string; callId: string; progress: ToolExecutionProgress }
) & {
  /** Canonical creation lineage supplied by SessionService, never inferred by the UI. */
  parentSessionId?: string | null;
};

/** The consumer can attach after composition or tool admission. The originating
 * Session still knows the audience and whether this run has received a relay. */
export function isPublicResult(input: SessionObservationInput, snapshot?: LoopSnapshot): boolean {
  if (!snapshot || snapshot.state.agentContext) return false;
  const { state, journalEvents } = snapshot;
  const runId = state.run?.runId;
  if (!runId) return false;
  const trigger = state.tokenUsageHistory[runId];
  if (!trigger || isObservationId(trigger.inputMessageId)) return false;
  // Only inspect the current run. A busy human turn can receive mail too.
  for (let i = trigger.sequence; i < journalEvents.length; i++) {
    const event = journalEvents[i]!;
    if (event.type === 'agent.message.received' && event.runId === runId && isObservationMail(event.payload)) return false;
  }
  if (input.kind === 'toolProgress') {
    if (input.runId !== runId) return false;
    const owner = journalEvents.findLast(event => event.type === 'provider.turn.settled' && event.runId === runId
      && event.payload.outcome === 'completed' && event.payload.orderedCallIds.includes(input.callId));
    return owner?.type === 'provider.turn.settled' && owner.payload.purpose === 'agent' && !isInternalOutput(owner.payload);
  }
  if (input.kind === 'draft') {
    if (input.draft.runId !== runId) return false;
    const request = state.contextCompositions.findLast(item => item.providerRequestId === input.draft.turnId && item.runId === runId);
    return request?.purpose === 'agent' && !isInternalOutput(request);
  }
  const event = input.event;
  if (event.type !== 'narrative.committed' && event.type !== 'message.committed') return false;
  if (event.runId !== runId || !('providerRequestId' in event.payload)) return false;
  const turn = state.providerTurns[event.payload.providerRequestId];
  return turn?.runId === runId && turn.purpose === 'agent' && turn.outcome === 'completed' && !isInternalOutput(turn);
}
export interface SessionObservationSink {
  /** Serialized reading data retained by this Session service. Runtime log only. */
  readingCacheChanged?(usage: {
    snapshotEntries: number; snapshotBytes: number; transcriptTurns: number; transcriptBytes: number; totalBytes: number;
  }): void;
  /** Invalidate runtime activity after an in-memory wait/Loop transition; never a journal fact. */
  activityChanged?(sessionId: string): void;
  /** Keep the data cloneable. A binding alone needs the synchronous audience check. */
  accept(input: SessionObservationInput, publicResult?: () => boolean): void;
  failed(sessionId: string, error: unknown): void;
}
