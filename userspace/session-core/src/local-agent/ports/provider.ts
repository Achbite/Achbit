import { LocalAgentHttpPort, transportErrorMessage } from './transport.js';
import {
  type ProviderPort, type ProviderRequest, type ProviderEvent, type JsonObject,
  decodeProviderNativeReplay, isLocalAgentErrorValue,
} from '@achbit/protocol';
import { LoopFailure, errorFact } from '../loopFailure.js';
import { isExactRecord, isNonEmptyText, isRecord } from './validation.js';


export class HttpProviderPort extends LocalAgentHttpPort implements ProviderPort {
  async *stream(
    request: ProviderRequest,
    signal: AbortSignal,
  ): AsyncIterable<ProviderEvent> {
    yield* this.providerStream('/api/local-agent/provider/stream', request, request.requestId, signal, request.providerAttemptId);
  }

  streamEvidence(ticket: JsonObject, signal: AbortSignal): AsyncIterable<ProviderEvent> {
    const body = { projectId: ticket.projectId, approvalId: ticket.id, token: ticket.token };
    return this.providerStream('/api/local-agent/evidence-review/stream', body, 'evidence-review-' + ticket.id, signal);
  }

  private async *providerStream(path: string, body: unknown, requestId: string, signal: AbortSignal, attemptId?: string): AsyncIterable<ProviderEvent> {
    try {
      const response = await this.postStream(path, body, signal);
      if (!response.ok || !response.body) {
        await response.body?.cancel();
        throw new Error(`provider_http_failed:${response.status}`);
      }
      if (!(response.headers.get('content-type') ?? '').startsWith('text/event-stream')) {
        await response.body.cancel();
        throw new LoopFailure('provider_content_type_invalid', 'Invalid Content-Type for the local provider stream.');
      }
      yield* decodeProviderEvents(response.body, requestId, signal, attemptId);
    } catch (error) {
      if (signal.aborted && (error === signal.reason
        || error instanceof Error && error.name === 'AbortError' && error.cause === signal.reason)) throw signal.reason;
      if (error instanceof LoopFailure) throw error;
      const fact = errorFact(error);
      if (error instanceof AggregateError && error.errors[0] instanceof LoopFailure) throw new LoopFailure(fact.code, fact.message, fact.diagnostics);
      throw new LoopFailure('provider_stream_failed', transportErrorMessage(error), {
        source: 'sessionTransport', phase: 'localStream', category: 'transport', retryable: false,
        causes: fact.diagnostics?.causes ?? [{ message: fact.message }],
        ...(fact.diagnostics?.secondary ? { secondary: fact.diagnostics.secondary } : {}),
      });
    }
  }
}

async function* decodeProviderEvents(
  body: ReadableStream<Uint8Array>,
  requestId: string,
  signal: AbortSignal,
  attemptId?: string,
): AsyncIterable<ProviderEvent> {
  const reader = body.getReader();
  const decoder = new TextDecoder('utf-8', { fatal: true });
  let buffer = '';
  let exhausted = false;
  let primaryFailure: unknown;
  try {
    while (true) {
      if (signal.aborted) throw signal.reason ?? new Error('provider_cancelled');
      const chunk = await reader.read();
      if (chunk.done) {
        exhausted = true;
        buffer += decoder.decode();
        if (buffer.trim()) throw new LoopFailure('provider_sse_truncated', 'Incomplete provider SSE frame.');
        return;
      }
      buffer += decoder.decode(chunk.value, { stream: true });
      while (true) {
        const boundary = buffer.search(/\r?\n\r?\n/u);
        if (boundary < 0) break;
        const frame = buffer.slice(0, boundary);
        const match = buffer.slice(boundary).match(/^\r?\n\r?\n/u);
        buffer = buffer.slice(boundary + (match?.[0].length ?? 2));
        if (!frame.trim()) continue;
        const event = decodeProviderFrame(frame);
        if (event.requestId !== requestId) throw new LoopFailure('provider_request_identity_mismatch', 'Provider request identity mismatch.');
        if (attemptId && event.providerAttemptId !== attemptId && !(event.type === 'failed' && event.providerAttemptId === undefined)) throw new LoopFailure('provider_attempt_identity_mismatch', 'Provider attempt identity mismatch.');
        yield event;
      }
    }
  } catch (error) { primaryFailure = error; throw error; }
  finally {
    try { if (!exhausted) await reader.cancel(); }
    catch (cleanupError) {
      if (cleanupError === primaryFailure) throw primaryFailure;
      if (primaryFailure !== undefined) throw new AggregateError([primaryFailure, cleanupError], errorFact(primaryFailure).message);
      throw cleanupError;
    } finally { reader.releaseLock(); }
  }
}

function decodeProviderFrame(frame: string): ProviderEvent {
  const data = frame
    .split(/\r?\n/u)
    .filter((line) => line.startsWith('data:'))
    .map((line) => line.slice(5).trimStart())
    .join('\n');
  if (!data) throw new LoopFailure('provider_sse_data_missing', 'Provider SSE frame is missing data.');
  let value: unknown;
  try { value = JSON.parse(data); } catch { throw new LoopFailure('provider_event_json_invalid', 'Invalid JSON in provider SSE data.'); }
  if (!isExactRecord(value, ['schemaVersion', 'requestId', 'type', 'data'], ['providerAttemptId'])) {
    throw new LoopFailure('provider_event_invalid', 'Provider event fields do not match the protocol.');
  }
  if (
    value.schemaVersion !== 'achbit.provider-event'
    || !isNonEmptyText(value.requestId)
    || !isRecord(value.data)
  ) throw new LoopFailure('provider_event_invalid', 'Provider event fields do not match the protocol.');
  switch (value.type) {
    case 'tool.call.delta': {
      const fields = ['callIndex', 'callId', 'name', 'argumentsDelta'];
      if (Object.hasOwn(value.data, 'outputIndex')) fields.push('outputIndex');
      if (!isExactRecord(value.data, fields)
        || !Number.isSafeInteger(value.data.callIndex) || Number(value.data.callIndex) < 0
        || !isNonEmptyText(value.data.callId) || !isNonEmptyText(value.data.name)
        || typeof value.data.argumentsDelta !== 'string'
        || value.data.outputIndex !== undefined && (!Number.isSafeInteger(value.data.outputIndex) || Number(value.data.outputIndex) < 0)) {
        throw new LoopFailure('provider_event_invalid', 'Provider event fields do not match the protocol.');
      }
      break;
    }
    case 'text.delta':
    case 'reasoning.delta':
      {
        const fields = ['text'];
        if (Object.hasOwn(value.data, 'outputIndex')) fields.push('outputIndex');
        if (value.type === 'reasoning.delta' && Object.hasOwn(value.data, 'kind')) {
          if (value.data.kind !== 'text' && value.data.kind !== 'summary') {
            throw new LoopFailure('provider_event_invalid', 'Provider event fields do not match the protocol.');
          }
          fields.push('kind');
        }
        if (
          !isExactRecord(value.data, fields)
          || typeof value.data.text !== 'string'
          || value.data.outputIndex !== undefined
            && (!Number.isSafeInteger(value.data.outputIndex) || Number(value.data.outputIndex) < 0)
        ) {
          throw new LoopFailure('provider_event_invalid', 'Provider event fields do not match the protocol.');
        }
      }
      break;
    case 'output.item.completed':
      if (
        !isExactRecord(value.data, ['outputIndex', 'item'])
        || !Number.isSafeInteger(value.data.outputIndex)
        || Number(value.data.outputIndex) < 0
        || !isRecord(value.data.item)
        || typeof value.data.item.type !== 'string'
        || !['message', 'reasoning', 'function_call', 'web_search_call'].includes(value.data.item.type)
      ) throw new LoopFailure('provider_event_invalid', 'Provider event fields do not match the protocol.');
      break;
    case 'assistant.message':
      {
        const fields = ['messageId', 'content'];
        if (Object.hasOwn(value.data, 'reasoningContent')) fields.push('reasoningContent');
        if (Object.hasOwn(value.data, 'reasoningSignature')) fields.push('reasoningSignature');
        if (Object.hasOwn(value.data, 'providerReplay')) {
          fields.push('providerReplay');
          decodeProviderNativeReplay(value.data.providerReplay);
        }
      if (
        !isExactRecord(value.data, fields)
        || !isNonEmptyText(value.data.messageId)
        || typeof value.data.content !== 'string'
        || value.data.reasoningContent !== undefined
          && !isNonEmptyText(value.data.reasoningContent)
        || value.data.reasoningSignature !== undefined
          && !isNonEmptyText(value.data.reasoningSignature)
        || value.data.reasoningSignature !== undefined
          && (value.data.reasoningContent === undefined || value.data.providerReplay !== undefined)
      ) throw new LoopFailure('provider_event_invalid', 'Provider event fields do not match the protocol.');
      break;
      }
    case 'tool.call':
      if (
        !(isExactRecord(value.data, ['callId', 'name', 'input'], ['thoughtSignature']) && isRecord(value.data.input)
          || isExactRecord(value.data, ['callId', 'name', 'arguments'], ['thoughtSignature']) && typeof value.data.arguments === 'string')
        || !isNonEmptyText(value.data.callId)
        || value.data.thoughtSignature !== undefined && !isNonEmptyText(value.data.thoughtSignature)
        || !isNonEmptyText(value.data.name)
      ) throw new LoopFailure('provider_event_invalid', 'Provider event fields do not match the protocol.');
      break;
    case 'hosted.web-search.completed':
      if (
        !isExactRecord(value.data, ['item'])
        || !isRecord(value.data.item)
        || value.data.item.type !== 'web_search_call'
        || !isNonEmptyText(value.data.item.id)
        || value.data.item.status !== 'completed'
          && value.data.item.status !== 'failed'
        || value.data.item.action !== undefined && !isRecord(value.data.item.action)
      ) throw new LoopFailure('provider_event_invalid', 'Provider event fields do not match the protocol.');
      break;
    case 'completed':
      break;
    case 'failed':
      if (
        !isLocalAgentErrorValue(value.data)
        || !isNonEmptyText(value.data.code)
        || !isNonEmptyText(value.data.message)
      ) throw new LoopFailure('provider_event_invalid', 'Provider event fields do not match the protocol.');
      break;
    default:
      throw new LoopFailure('provider_event_invalid', 'Provider event fields do not match the protocol.');
  }
  return value as unknown as ProviderEvent;
}
