import type { CollaborationMemberHistory, CollaborationTask } from '@achbit/protocol';
import type { MemberHistoryTarget } from '../../services/collaboration';

export type MemberHistoryCursor = NonNullable<CollaborationMemberHistory['nextBefore']>;
export interface MemberHistoryView {
  latest: CollaborationMemberHistory;
  earlier: CollaborationTask[];
  nextBefore: MemberHistoryCursor | null;
}

/** Authorization is rechecked by member.history before a retained page is displayed. */
export const memberHistoryKey = (target: MemberHistoryTarget, incarnation: string, connection: number) =>
  JSON.stringify([connection, target.projectId, target.scopeSessionId, incarnation, target.memberId]);

export function createMemberHistoryCache(now = Date.now) {
  const entries = new Map<string, { page: CollaborationMemberHistory; expires: number }>();
  const touch = (key: string, page: CollaborationMemberHistory) => {
    entries.delete(key);
    entries.set(key, { page, expires: now() + 30_000 });
    if (entries.size > 6) entries.delete(entries.keys().next().value!);
  };
  return {
    get(key: string) {
      const entry = entries.get(key);
      if (!entry || entry.expires <= now()) {
        entries.delete(key);
        return undefined;
      }
      return entry.page;
    },
    set(key: string, history: CollaborationMemberHistory) {
      entries.delete(key);
      if (!history.revision || history.unchanged || history.tasks.length > 20) return;
      const page = { ...history, focusedTask: undefined };
      if (new TextEncoder().encode(JSON.stringify(page)).byteLength > 256 * 1024) return;
      touch(key, page);
    },
    confirm(key: string, revision: string | undefined) {
      const entry = entries.get(key);
      if (entry && entry.page.revision === revision) touch(key, entry.page);
    },
    delete: (key: string) => entries.delete(key),
    clear: () => entries.clear(),
  };
}

export function initialMemberHistory(latest: CollaborationMemberHistory): MemberHistoryView {
  return { latest, earlier: [], nextBefore: latest.nextBefore ?? null };
}

function mergeTasks(older: readonly CollaborationTask[], newer: readonly CollaborationTask[]) {
  return [...new Map([...older, ...newer].map(task => [task.id, task])).values()];
}

export function memberHistoryTasks({ latest, earlier }: MemberHistoryView) {
  const focused = latest.focusedTask;
  const absent = focused && !latest.tasks.some(task => task.id === focused.id) && !earlier.some(task => task.id === focused.id);
  return mergeTasks(absent ? [focused, ...earlier] : earlier, focused ? [...latest.tasks, focused] : latest.tasks);
}

export function updateMemberHistory(current: MemberHistoryView, latest: CollaborationMemberHistory): MemberHistoryView {
  // The unchanged receipt validates the same Host page but is not another empty page.
  if (latest.unchanged) return current;
  if (current.earlier.length === 0) return initialMemberHistory(latest);
  const present = new Set(latest.tasks.map(task => task.id));
  const overlap = current.latest.tasks.some(task => present.has(task.id));
  return { latest, earlier: mergeTasks(current.earlier, current.latest.tasks).filter(task => !present.has(task.id)),
    // A disjoint tail might have skipped unseen rows. Resume at its exact predecessor;
    // loaded records remain addressable, and page merges deduplicate any overlap.
    nextBefore: overlap ? current.nextBefore : latest.nextBefore ?? null };
}

export function appendMemberHistoryPage(current: MemberHistoryView, page: CollaborationMemberHistory, before: MemberHistoryCursor): MemberHistoryView {
  if (current.nextBefore?.createdSequence !== before.createdSequence || current.nextBefore.taskId !== before.taskId) return current;
  const freshIds = new Set(page.tasks.map(task => task.id));
  // Insert at the cursor or first overlap, not necessarily at the start: after
  // a disjoint head replacement we may be filling a gap newer than retained rows.
  const boundary = current.earlier.findIndex(task => task.id === before.taskId || freshIds.has(task.id));
  const at = boundary < 0 ? current.earlier.length : boundary;
  const earlier = [...current.earlier.slice(0, at), ...page.tasks, ...current.earlier.slice(at).filter(task => !freshIds.has(task.id))];
  return { ...current, earlier, nextBefore: page.nextBefore ?? null };
}
