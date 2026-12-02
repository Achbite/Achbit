import type { ContextCompositionMessage, ManagedProcessSnapshot, ProcessDeliveryRef, SessionEvent } from '@achbit/protocol';
import { managedJobFromRecord } from './modelToolResult.js';

/** The identity is not a command string. Old receipts without an attempt keep their
 * original call binding; absence can never match a new, identified attempt. */
export const deliveryKey = (j: ProcessDeliveryRef) => JSON.stringify([j.sessionId, j.runId, j.callId, j.attemptId ?? null, j.jobId, j.revision]);
const ref = ({sessionId, runId, callId, attemptId, jobId, revision}: ManagedProcessSnapshot): ProcessDeliveryRef =>
  ({sessionId, runId, callId, ...(attemptId === undefined ? {} : {attemptId}), jobId, revision});

type Source = { job: ManagedProcessSnapshot; id: string; sequence: number };
/** Index only trusted journal carriers. Never inspect tool stdout, parse model JSON or
 * use a prior status request as proof of delivery. No command or output is duplicated. */
export function processDeliveryIndex(events: readonly SessionEvent[], runId: string) {
  const carriers = new Map<string,Source>(), terminals = new Map<string,Source>(), sent = new Set<string>();
  for (const e of events) {
    if (!('runId' in e) || e.runId !== runId) continue;
    if (e.type === 'provider.turn.settled' && e.payload.purpose === 'agent' && e.payload.outcome === 'completed') {
      for (const reference of e.payload.processResults ?? []) sent.add(deliveryKey(reference));
      continue;
    }
    const job = e.type === 'process.updated' ? e.payload.job : e.type === 'tool.completed' ? managedJobFromRecord(e.payload.record) : undefined;
    if (!job || job.runId !== runId || job.sessionId !== e.sessionId || job.status === 'active') continue;
    const id = e.type === 'process.updated' ? `process-update:${e.eventId}` : `tool-result:${'callId' in e ? e.callId : ''}`;
    const source = {job, id, sequence:e.sequence};
    carriers.set(id, source);
    if (e.type === 'tool.completed') carriers.set(`process-resume:${id}`, source);
    const key = deliveryKey(job);
    if (!terminals.has(key) || e.type === 'process.updated') terminals.set(key, source);
  }
  return { carriers, terminals, sent };
}
export function deliveredByRequest(events: readonly SessionEvent[], runId: string, messages: ReadonlyArray<Pick<ContextCompositionMessage,'contributionId'>>) {
  const index = processDeliveryIndex(events,runId), unique = new Map<string,ProcessDeliveryRef>();
  for (const message of messages) {
    const source = index.carriers.get(message.contributionId);
    if (!source) continue;
    const key = deliveryKey(source.job);
    if (!index.sent.has(key)) unique.set(key,ref(source.job));
  }
  return [...unique.values()];
}
