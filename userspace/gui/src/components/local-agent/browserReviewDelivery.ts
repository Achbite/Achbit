import type { BrowserAnnotation } from './browserReview';

interface ReviewState {
  active: boolean;
  exitReason: string | null;
  pending: BrowserAnnotation | null;
}

interface ReviewDelivery {
  request<T>(input: Record<string, unknown>): Promise<T>;
  isCurrent(): boolean;
  deliver(note: BrowserAnnotation, screenshot?: string): void;
}

/** Escape can arrive after confirmation and before the next poll. Deliver
 * the pending note before handling the exit, only to its original preview. */
export function createBrowserReviewReader({ request, isCurrent, deliver }: ReviewDelivery) {
  // The native page only accepts a new selection after acknowledgement.
  // Keep just this note through a full draft or lost acknowledgement.
  let current: { id: string; screenshot?: string; delivered: boolean } | undefined;
  // Toolbar exit and effect cleanup own the same native review.
  let stopping: Promise<unknown> | undefined;
  const stop = () => stopping ??= request({ action: 'reviewEnd' }).catch(error => {
    stopping = undefined;
    throw error;
  });
  const read = async ({ exit = false } = {}) => {
    if (!isCurrent()) return;
    if (exit) {
      // Native disposal stops new gestures but preserves the last confirmed
      // note. Read it after disposal, including when the last poll was empty.
      await stop();
      if (!isCurrent()) return;
    }
    const state = await request<ReviewState>({ action: 'reviewRead' });
    if (!isCurrent()) return;
    const note = state.pending;
    if (!note) return state;
    if (current?.id !== note.id) {
      const status = await request<{ captureAvailable: boolean }>({ action: 'hostStatus' });
      if (!isCurrent()) return;
      const image = status.captureAvailable ? await request<{ contentRef: string }>({ action: 'capture' }) : undefined;
      if (!isCurrent()) return;
      current = { id: note.id, screenshot: image?.contentRef, delivered: false };
    }
    if (!current.delivered) {
      deliver(note, current.screenshot);
      current.delivered = true;
    }
    const acknowledge = () => request({ action: 'reviewAcknowledge', id: note.id });
    try { await acknowledge(); }
    catch (first) {
      if (!isCurrent()) return;
      try { await acknowledge(); }
      catch (retry) { throw new Error(String(first) + '\n' + String(retry)); }
    }
    if (isCurrent()) return state;
  };
  return Object.assign(read, { stop });
}
