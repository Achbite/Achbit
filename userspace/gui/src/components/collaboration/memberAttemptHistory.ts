import type { CollaborationAttemptActivity, CollaborationAttemptCommunication } from '@achbit/protocol';
import type { readProjectAttempt } from '../../services/collaboration';

export type AttemptDetail = Awaited<ReturnType<typeof readProjectAttempt>>;
export type AttemptPageKind = 'activity' | 'mail';
type Page = { before: number | null; added: number };
export type AttemptReading = AttemptDetail & { activityPage?: Page; mailPage?: Page };
type Row = CollaborationAttemptActivity | CollaborationAttemptCommunication;

// Activity sequence identifies a recorded event; sent and received letters can share a message ID.
const key = (row: Row) => 'messageId' in row ? row.direction + ':' + row.messageId : JSON.stringify([row.sequence, row.itemId ?? '']);

function mergeRows<T extends Row>(older: readonly T[], newer: readonly T[]) {
  const rows = new Map(older.map(row => [key(row), row]));
  for (const row of newer) rows.set(key(row), row);
  return [...rows.values()].sort((left, right) => left.sequence - right.sequence);
}

function liveWindow<T extends Row>(previous: readonly T[], page: Page | undefined, latest: T[] | undefined, before?: number | null) {
  if (!page || !latest?.length || before == null) return { rows: latest, page: page && { ...page, before: before ?? null } };
  const latestIds = new Set(latest.map(key));
  const overlap = previous.some(row => latestIds.has(key(row)));
  const first = Math.min(...latest.map(row => row.sequence));
  return { rows: mergeRows(previous.filter(row => row.sequence < first), latest),
    // A disjoint latest window can leave unseen rows between the two parts. Follow its Host cursor.
    page: overlap ? page : { ...page, before } };
}

const activitySource = (receipt: AttemptDetail) => {
  const source = receipt.attempt.historySource;
  return JSON.stringify([source?.kind, source?.driver, source?.sessionId]);
};

export function updateAttemptReading(previous: AttemptReading | undefined, latest: AttemptDetail): AttemptReading {
  if (!previous?.activityPage && !previous?.mailPage) return latest;
  const activity = liveWindow(previous.activity ?? [], activitySource(previous) === activitySource(latest) ? previous.activityPage : undefined,
    latest.activity, latest.nextBeforeActivitySequence);
  const mail = liveWindow(previous.communications ?? [], previous.mailPage, latest.communications, latest.nextBeforeCommunicationSequence);
  return { ...latest, activity: activity.rows, activityPage: activity.page, communications: mail.rows, mailPage: mail.page };
}

export function retainAttemptPage(current: AttemptReading, kind: AttemptPageKind, before: number): AttemptReading {
  const field = kind === 'activity' ? 'activityPage' : 'mailPage';
  return current[field] ? current : { ...current, [field]: { before, added: 0 } };
}

function appendWindow<T extends Row>(rows: T[], page: Page, before: number, older: T[], next?: number | null) {
  const merged = mergeRows(older, rows);
  return { rows: merged, page: { before: page.before === before ? next ?? null : page.before, added: page.added + merged.length - rows.length } };
}

export function appendAttemptPage(current: AttemptReading, kind: AttemptPageKind, before: number, older: AttemptDetail): AttemptReading {
  if (kind === 'activity' && current.activityPage && activitySource(current) === activitySource(older)) {
    const result = appendWindow(current.activity ?? [], current.activityPage, before, older.activity ?? [], older.nextBeforeActivitySequence);
    return { ...current, activity: result.rows, activityPage: result.page };
  }
  if (kind === 'mail' && current.mailPage) {
    const result = appendWindow(current.communications ?? [], current.mailPage, before, older.communications ?? [], older.nextBeforeCommunicationSequence);
    return { ...current, communications: result.rows, mailPage: result.page };
  }
  return current;
}
