import type { ContextCompositionMessage, ManagedProcessSnapshot, ProcessDeliveryRef, SessionEvent } from '@achbit/protocol';
import { managedJobFromRecord } from './modelToolResult.js';

/** An old receipt without an attempt cannot acknowledge a new, identified attempt. */
export const deliveryKey = (j: ProcessDeliveryRef) => JSON.stringify([j.sessionId, j.runId, j.callId, j.attemptId ?? null, j.jobId, j.revision]);
export function deliveryRef({ sessionId, runId, callId, attemptId, jobId, revision }: ProcessDeliveryRef): ProcessDeliveryRef {
  return { sessionId, runId, callId, ...(attemptId === undefined ? {} : {attemptId}), jobId, revision };
}

type Source = { job: ManagedProcessSnapshot; id: string; sequence: number };
export function terminalProcessSource(event: SessionEvent): Source | undefined {
  if (event.type !== 'process.updated' && event.type !== 'tool.completed') return;
  const job = event.type === 'process.updated' ? event.payload.job : managedJobFromRecord(event.payload.record);
  if (!job || job.runId !== event.runId || job.sessionId !== event.sessionId || job.status === 'active') return;
  const id = event.type === 'process.updated' ? `process-update:${event.eventId}` : `tool-result:${event.callId}`;
  return { job, id, sequence: event.sequence };
}

/** Selected IDs identify the exact revision that existed when this request was composed. */
export function selectedProcessResults(ids: Iterable<string>, lookup: (id: string) => { job: ProcessDeliveryRef; sequence: number } | undefined,
  runId: string, throughSequence: number): ProcessDeliveryRef[] {
  const selected = new Map<string, ProcessDeliveryRef>();
  for (const id of ids) {
    const carrierId = id.startsWith('process-resume:tool-result:') ? id.slice('process-resume:'.length) : id;
    if (!carrierId.startsWith('tool-result:') && !carrierId.startsWith('process-update:')) continue;
    const source = lookup(carrierId);
    if (source && source.job.runId === runId && source.sequence <= throughSequence) {
      selected.set(deliveryKey(source.job), deliveryRef(source.job));
    }
  }
  return [...selected.values()];
}

export function processDeliveryIndex(events: readonly SessionEvent[], runId: string) {
  const carriers = new Map<string, Source>(), terminals = new Map<string, Source>(), sent = new Set<string>();
  const requests = new Map<string, Extract<SessionEvent, {type: 'context.composed'}>>();
  for (const event of events) {
    if (!('runId' in event) || event.runId !== runId) continue;
    if (event.type === 'context.composed' && event.payload.purpose === 'agent' && carriers.size) {
      requests.set(event.payload.providerRequestId, event);
    } else if (event.type === 'provider.turn.settled') {
      if (event.payload.purpose === 'agent' && event.payload.outcome === 'completed') {
        const request = requests.get(event.payload.providerRequestId);
        const results = event.payload.processResults ?? (request
          ? selectedProcessResults(request.payload.messages.map(m => m.contributionId), id => carriers.get(id), runId, request.sequence) : []);
        for (const result of results) sent.add(deliveryKey(result));
      }
      requests.delete(event.payload.providerRequestId);
    } else {
      const source = terminalProcessSource(event);
      if (!source) continue;
      carriers.set(source.id, source);
      if (event.type === 'tool.completed') carriers.set(`process-resume:${source.id}`, source);
      const key = deliveryKey(source.job);
      if (!terminals.has(key) || event.type === 'process.updated') terminals.set(key, source);
    }
  }
  return { carriers, terminals, sent };
}

export function deliveredByRequest(events: readonly SessionEvent[], runId: string, messages: ReadonlyArray<Pick<ContextCompositionMessage,'contributionId'>>) {
  const { carriers, sent } = processDeliveryIndex(events, runId);
  return selectedProcessResults(messages.map(m => m.contributionId), id => carriers.get(id), runId, Infinity)
    .filter(result => !sent.has(deliveryKey(result)));
}
