import { setTimeout as delay } from 'node:timers/promises';
import type { AgentHostPort, JsonObject, ProviderEvent } from '@achbit/protocol';
import { decodeApprovalReview } from './approvalReview.js';
import { LoopFailure } from './loopFailure.js';

const isObject = (value: unknown): value is JsonObject => typeof value === 'object' && value !== null && !Array.isArray(value);
type Stream = (ticket: JsonObject, signal: AbortSignal) => AsyncIterable<ProviderEvent>;
function failureCode(error: unknown) {
  if (error instanceof LoopFailure) return error.code;
  if (error instanceof Error && /^[a-z][a-z0-9_]{1,100}$/.test(error.message)) return error.message;
  return 'invalid_verdict';
}

export async function reviewRead(stream: Stream, ticket: JsonObject, signal: AbortSignal) {
  const requestId = 'evidence-review-' + ticket.id;
  let final: string | undefined;
  let deltas = '', completed = false;
  for await (const event of stream(ticket, signal)) {
    signal.throwIfAborted();
    if (event.requestId !== requestId || completed) throw Error('evidence_review_invalid_stream');
    switch (event.type) {
      case 'failed': throw Error(event.data.code);
      case 'tool.call.delta': case 'tool.call': case 'hosted.web-search.completed': throw Error('evidence_review_tools_prohibited');
      case 'output.item.completed':
        if (!['message', 'reasoning'].includes(String(event.data.item.type))) throw Error('evidence_review_tools_prohibited');
        break;
      case 'assistant.message':
        if (final !== undefined || event.data.content.length > 32_768) throw Error('evidence_review_invalid_verdict');
        final = event.data.content;
        break;
      case 'text.delta':
        deltas += event.data.text;
        if (deltas.length > 32_768) throw Error('evidence_review_invalid_verdict');
        break;
      case 'completed': completed = true; break;
    }
  }
  if (!completed || signal.aborted) throw Error('evidence_review_incomplete');
  return decodeApprovalReview(final ?? deltas);

}

export async function runEvidenceReviewer(host: NonNullable<AgentHostPort['collaboration']>, stream: Stream, signal: AbortSignal) {
  while (!signal.aborted) {
    try {
      const { request } = await host('evidence.nextReview', { waitMs: 25_000 }, signal);
      if (!isObject(request)) continue;
      let verdict;
      try {
        verdict = await reviewRead(stream, request, AbortSignal.any([signal, AbortSignal.timeout(90_000)]));
      } catch (error) {
        verdict = { decision: 'ask', reason: 'review_unavailable: ' + failureCode(error) };
      }
      signal.throwIfAborted();
      await host('evidence.reviewed', { projectId: request.projectId, approvalId: request.id, token: request.token, decision: verdict.decision, note: verdict.reason }, signal);
    } catch {
      if (!signal.aborted) await delay(1500, undefined, { signal }).catch(() => undefined);
    }
  }
}
