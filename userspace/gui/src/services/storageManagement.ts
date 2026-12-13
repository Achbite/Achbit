import { getKernelApiBase } from './hostTarget';
import { request } from './localAgentApi';

export type StorageSession = {
  id: string; title: string; project: string | null; touched: number;
  active: boolean; archived: boolean; pending: boolean; branch: boolean;
  agents: number; privateBytes: number; sharedBytes: number; branches: number; inactivePreview?: string;
};
export type StorageFilter = 'all' | 'archived' | 'inactive' | 'pending';
export type StorageSort = 'recent' | 'oldest' | 'largest' | 'smallest';
export type StorageQuery = { filter: StorageFilter; sort: StorageSort; query: string; inactiveDays: number };
export type Page = { items: StorageSession[]; next: [number, string] | null; total: number; privateBytes: number };
export type ChatCounts = { sessions: number; branches: number; archived: number; pending: number };
export type StorageOverview = {
  main: number; branches: number; agents: number; runs: number; archived: number;
  messages: number; indexing: number; pending: number; scannedAt: string;
  usage: { calls: number; reported: number; input: number | null; output: number | null };
  storage: {
    totalBytes: number; logicalBytes: number; sharedBytes: number; reclaimableBytes: number;
    rebuildableBytes: number; pendingCache: number; cachePreview: string | null;
    providerArchiveBytes: number; fileChangeBytes: number;
    categories: Record<string, number>;
    folders: { name: string; path: string; bytes: number }[];
    issueCount: number; issues: { kind: string; path: string }[];
  };
};

const path = () => getKernelApiBase() + '/conversation/storage';
function post<T>(route: string, data: unknown, signal?: AbortSignal) {
  return request<T>(path() + route, { method: 'POST', body: JSON.stringify(data), signal });
}

const scans = new Map<string, Promise<StorageOverview>>();
export function storageCounts(signal: AbortSignal) {
  return request<ChatCounts>(path() + '/overview?light=true', { method: 'GET', signal });
}
export function storageOverview() {
  // Share an in-flight walk when a pane is re-opened, scoped to the current Host.
  const url = path() + '/overview';
  const prior = scans.get(url);
  if (prior) return prior;
  const result = request<StorageOverview>(url, { method: 'GET' }).finally(() => scans.delete(url));
  scans.set(url, result);
  return result;
}
export function storageSessions({ filter, query, sort, inactiveDays }: StorageQuery, after: Page['next'], signal: AbortSignal, light = false) {
  return post<Page>('/sessions', {
    filter, query, sort, after: after ?? undefined,
    light: light || undefined,
    inactiveDays: filter === 'inactive' ? inactiveDays : undefined,
  }, signal);
}
export function changeArchive(sessionId: string, archived: boolean) {
  return post<{sessionId: string; archived: boolean}>('/archive', { sessionId, archived });
}
export function clearPackageCache(preview: string) {
  return post<{released: number}>('/clear-cache', { preview });
}

export function canCleanInactive(row: StorageSession) {
  return !row.pending && !row.active && !!row.inactivePreview?.trim();
}

export type Removal = { row: StorageSession; failed: false } | { row: StorageSession; failed: true; error: unknown };

/** Each removal is separately authorized. Keep earlier outcomes if a later chat changed. */
export async function removeInactiveChats(rows: StorageSession[],
  remove: (id: string, source: 'archived' | undefined, preview: string) => Promise<void>,
  progress: (completed: number) => void) {
  const results: Removal[] = [];
  // Prefer parents first. Removing a branch can invalidate its parent's preview.
  for (const row of [...rows].sort((a, b) => Number(!!a.branch) - Number(!!b.branch) || (b.branches ?? 0) - (a.branches ?? 0))) {
    try {
      if (!canCleanInactive(row) || !row.inactivePreview) throw new Error('storage_inactive_preview_changed');
      await remove(row.id, row.archived ? 'archived' : undefined, row.inactivePreview);
      results.push({ row, failed: false });
    } catch (error) {
      results.push({ row, failed: true, error });
    }
    progress(results.length);
  }
  return results;
}
