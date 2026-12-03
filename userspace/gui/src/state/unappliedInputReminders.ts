type Receipt = 'seen' | 'dismissed';
const storageKey = (sessionId: string, receipt: Receipt) => `achbit:unapplied-${receipt}:${sessionId}`;
const listeners = new Set<(sessionId: string, commandIds: string[]) => void>();

function storedIds(key: string): string[] {
  const value: unknown = JSON.parse(localStorage.getItem(key) ?? '[]');
  if (!Array.isArray(value) || !value.every(id => typeof id === 'string')) throw new Error('unapplied_reminder_receipt_invalid');
  return value;
}

/** Device-local presentation receipts, not drafts, message content or Session acknowledgements. */
function readReceipt(sessionId: string, receipt: Receipt): string[] {
  try { return typeof localStorage === 'undefined' ? [] : storedIds(storageKey(sessionId, receipt)); }
  catch (error) { console.error('Cannot read message reminder receipts.', error); return []; }
}

function remember(sessionId: string, receipt: Receipt, ids: readonly string[]): string[] {
  const key = storageKey(sessionId, receipt), previous = storedIds(key);
  const next = [...new Set([...previous, ...ids])];
  // Propagate failed reads/writes before reporting success or notifying the mounted view.
  if (next.length !== previous.length) localStorage.setItem(key, JSON.stringify(next));
  return next;
}

export const readSeenUnappliedInputs = (sessionId: string) => readReceipt(sessionId, 'seen');
export function markUnappliedInputsSeen(sessionId: string, ids: readonly string[]): void {
  try { remember(sessionId, 'seen', ids); }
  catch (error) { console.error('Cannot remember presentation of the message recovery offer.', error); }
}
export const readDismissedUnappliedInputs = (sessionId: string) => readReceipt(sessionId, 'dismissed');

export function dismissUnappliedInputs(sessionId: string, commandIds: readonly string[]): string[] {
  const next = remember(sessionId, 'dismissed', commandIds);
  for (const listener of listeners) listener(sessionId, next);
  return next;
}

export function subscribeUnappliedInputReminders(sessionId: string, onChange: (commandIds: string[]) => void): () => void {
  const listener = (id: string, ids: string[]) => { if (id === sessionId) onChange(ids); };
  listeners.add(listener);
  onChange(readDismissedUnappliedInputs(sessionId));
  return () => { listeners.delete(listener); };
}
