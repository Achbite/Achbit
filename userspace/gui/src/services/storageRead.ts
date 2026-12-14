import { ConversationRequestError } from './localAgentApi';

function pause(ms: number, signal: AbortSignal) {
  return new Promise<void>((resolve, reject) => {
    const cancel = () => { clearTimeout(timer); reject(signal.reason); };
    const timer = setTimeout(() => {
      signal.removeEventListener('abort', cancel);
      resolve();
    }, ms);
    signal.addEventListener('abort', cancel, { once: true });
  });
}

/** The catalog can already be available while the Host starts execution services.
 * Retry only explicit reads rejected at that boundary. Never replay a mutation. */
export async function readStorageWhenReady<T>(read: () => Promise<T>, signal: AbortSignal): Promise<T> {
  for (let attempt = 0; ; attempt++) {
    signal.throwIfAborted();
    try { return await read(); }
    catch (error) {
      signal.throwIfAborted();
      if (!(error instanceof ConversationRequestError) || error.code !== 'host_runtime_starting' || attempt >= 17) throw error;
      await pause(Math.min(250 * 2 ** attempt, 2000), signal);
    }
  }
}
