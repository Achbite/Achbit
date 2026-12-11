import type { CollaborationAttempt, CollaborationAttemptActivity } from '@achbit/protocol';

type DeliveryAttempt = Pick<CollaborationAttempt, 'status' | 'result' | 'deliveryItemId' | 'historySource'>;

export function resolveAttemptDelivery(attempt: DeliveryAttempt, activity: readonly CollaborationAttemptActivity[],
  completeHistory: boolean): {text: string; itemId?: string} {
  const original = {text: attempt.result ?? '', itemId: attempt.deliveryItemId};
  if (original.itemId || !original.text || !completeHistory || attempt.status !== 'succeeded'
    || attempt.historySource?.kind !== 'official' || attempt.historySource.driver !== 'dsh') return original;

  // DSH's assignment receipt contains the text from its first session/prompt only.
  // Further inbox prompts can have their own public replies in the same CLI session.
  const messages = activity.filter(item => item.kind === 'message').sort((a,b) => a.sequence - b.sequence);
  let sawInput = false;
  let offset = 0;
  let last: CollaborationAttemptActivity | undefined;
  const itemIds = new Set<string>();
  let previous: CollaborationAttemptActivity | undefined;
  for (const item of messages) {
    if (previous?.sequence === item.sequence) {
      if (item.itemId === previous.itemId && item.text === previous.text && item.role === previous.role) continue;
      return original;
    }
    previous = item;
    if (item.role === 'user') {
      if (last) break;
      sawInput = true;
      continue;
    }
    if (!sawInput || item.role !== 'assistant' || !item.itemId || !item.text || itemIds.has(item.itemId)) return original;
    if (!original.text.startsWith(item.text, offset)) return original;
    offset += item.text.length;
    itemIds.add(item.itemId);
    last = item;
  }
  if (!last?.text || offset !== original.text.length) return original;
  return {text:last.text, itemId:last.itemId};
}
