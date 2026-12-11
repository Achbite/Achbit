type StreamMessage = { bytes: number[] } | { error: string };

/** WKWebView fetch can strand the final network chunk while the page is busy. The shell
 * reads the same authenticated Host subscription and supplies the bytes on this window's channel. */
export async function readNativeConversationBytes(signal: AbortSignal, receive: (bytes: Uint8Array) => void): Promise<void> {
  if (signal.aborted) return;
  const { invoke, Channel } = window.__TAURI__?.core ?? {};
  if (!invoke || !Channel) throw new Error('native_conversation_events_unavailable');

  let stopped = false;
  let finish!: (result: Error | null) => void;
  const ended = new Promise<Error | null>(resolve => { finish = result => { stopped = true; resolve(result); }; });
  const abort = () => finish(null);
  const channel = new Channel<StreamMessage>(message => {
    if (stopped) return;
    try {
      if ('error' in message) finish(new Error(message.error));
      else receive(new Uint8Array(message.bytes));
    } catch (error) { finish(error instanceof Error ? error : new Error(String(error))); }
  });

  signal.addEventListener('abort', abort, { once: true });
  try {
    const generation = await invoke<number>('achbit_start_conversation_events', { channel });
    const error = await ended;
    // A late stop must not close a newly opened subscription.
    try { await invoke('achbit_stop_conversation_events', { generation }); }
    catch (closeError) { if (!error) throw closeError; }
    if (error) throw error;
  } finally {
    stopped = true;
    signal.removeEventListener('abort', abort);
  }
}
