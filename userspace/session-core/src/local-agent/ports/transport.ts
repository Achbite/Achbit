import { LoopFailure } from '../loopFailure.js';
import { postLocalStream } from '../localHttpStream.js';
import { isRecord } from './validation.js';
import { isLocalAgentErrorValue } from '@achbit/protocol';


export interface HttpPortOptions {
  apiBase: string;
  serviceToken: string;
  fetchImpl?: typeof fetch;
  /** Overrides the deadline for short control RPCs, never for the executing tool stream. */
  controlTimeoutMs?: number;
}

/** A decoded error envelope, distinct from losing or failing to decode the reply. */
export class RemoteRejection extends LoopFailure {}

export class LocalAgentHttpPort {
  readonly apiBase: string;
  readonly serviceToken: string;
  readonly fetchImpl: typeof fetch;
  readonly #streamFetch?: typeof fetch;
  readonly #controlTimeoutMs: number;

  constructor(options: HttpPortOptions) {
    this.apiBase = options.apiBase.replace(/\/+$/u, '');
    this.serviceToken = options.serviceToken;
    this.fetchImpl = options.fetchImpl ?? fetch;
    this.#streamFetch = options.fetchImpl;
    this.#controlTimeoutMs = options.controlTimeoutMs ?? 15_000;
    if (!Number.isSafeInteger(this.#controlTimeoutMs) || this.#controlTimeoutMs < 1 || this.#controlTimeoutMs > 120_000) throw new Error('invalid_kernel_control_timeout');
  }

  protected postStream(path: string, value: unknown, signal: AbortSignal): Promise<Response> {
    const url = `${this.apiBase}${path}`;
    const headers = { 'x-achbit-session-service-token': this.serviceToken, 'content-type': 'application/json' };
    const body = JSON.stringify(value);
    return this.#streamFetch
      ? this.#streamFetch(url, { method: 'POST', headers, body, signal })
      : postLocalStream(url, headers, body, signal);
  }

  protected async request(path: string, init: RequestInit = {}): Promise<Response> {
    try {
      return await this.fetchImpl(`${this.apiBase}${path}`, {
        ...init,
        headers: {
          'x-achbit-session-service-token': this.serviceToken,
          ...(init.body === undefined ? {} : { 'content-type': 'application/json' }),
          ...init.headers,
        },
      });
    } catch (error) {
      throw new LoopFailure('local_agent_transport_failed',
        `${init.method ?? 'GET'} ${path} headers: ${transportErrorMessage(error)}`);
    }
  }

  async json<T>(path: string, init: RequestInit = {}): Promise<T> {
    return this.decodeJson(await this.request(path, init), path, init.method);
  }

  protected async control<T>(path: string, init: RequestInit = {}, waitMs = 0): Promise<T> {
    const timeout = AbortSignal.timeout(this.#controlTimeoutMs + Math.max(0, Math.min(30_000, waitMs)));
    const signal = init.signal ? AbortSignal.any([init.signal, timeout]) : timeout;
    try { return await this.json<T>(path, { ...init, signal }); }
    catch (error) {
      if (!timeout.aborted || init.signal?.aborted) throw error;
      // A quick independent Host identity probe distinguishes a stalled control RPC
      // from no response on either route. Do not issue a second mutating request.
      let reachable = false;
      try {
        const response = await this.request('/api/host/identity', { signal: AbortSignal.timeout(Math.min(1500, this.#controlTimeoutMs)) });
        reachable = true; await response.body?.cancel();
      } catch { /* Both deadlines are bounded; lack of a reply is not proof of a crash. */ }
      const code = reachable ? 'kernel_control_timeout' : 'kernel_unresponsive';
      throw new LoopFailure(code, `${init.method ?? 'GET'} ${path}: ${reachable ? 'control deadline expired; Host answered the identity probe' : 'control and Host identity probe did not respond'}.`,
        { source:'kernelTransport', phase:'control', category:'timeout', retryable:true, isTimeout:true, causes:[] });
    }
  }

  protected async decodeJson<T>(response: Response, path: string, method = 'GET'): Promise<T> {
    let envelope: unknown;
    try {
      envelope = await response.json();
    } catch (error) {
      throw new LoopFailure('local_agent_http_json_invalid',
        `${method} ${path} body (HTTP ${response.status}): ${transportErrorMessage(error)}`);
    }
    if (!isRecord(envelope) || typeof envelope.ok !== 'boolean') {
      throw new Error('local_agent_http_envelope_invalid');
    }
    if (!response.ok || !envelope.ok) {
      const code = typeof envelope.error === 'string' ? envelope.error : 'local_agent_http_failed';
      const message = typeof envelope.message === 'string' ? envelope.message : code;
      if (!envelope.ok && typeof envelope.error === 'string') {
        if (code !== code.trim() || !isLocalAgentErrorValue({ code, message })
          || envelope.message !== undefined && typeof envelope.message !== 'string') {
          throw new LoopFailure('local_agent_http_error_invalid', `${method} ${path} returned a malformed error (HTTP ${response.status}).`);
        }
        throw new RemoteRejection(code, message);
      }
      throw new LoopFailure(code, message);
    }
    return envelope.data as T;
  }
}

export function transportErrorMessage(error: unknown): string {
  const messages: string[] = [];
  const seen = new Set<unknown>();
  while (error !== undefined && !seen.has(error)) {
    seen.add(error);
    if (!(error instanceof Error)) { messages.push(String(error)); break; }
    messages.push(`${'code' in error ? `${String(error.code)}: ` : ''}${error.message}`);
    error = error.cause;
  }
  return messages.join('; cause ');
}
