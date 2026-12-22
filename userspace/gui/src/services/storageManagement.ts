import { readStorageWhenReady } from './storageRead';
import { getKernelApiBase } from './hostTarget';
import { ConversationRequestError, request } from './localAgentApi';

export type StorageSession = {
  id: string; title: string; project: string | null; touched: number;
  active: boolean; archived: boolean; pending: boolean; branch: boolean; branchDepth?: number;
  agents: number; privateBytes: number; sharedBytes: number; branches: number; inactivePreview?: string;
};
export type StorageFilter = 'all' | 'archived' | 'inactive' | 'pending';
export type StorageSort = 'recent' | 'oldest' | 'largest' | 'smallest';
export type StorageQuery = { filter: StorageFilter; sort: StorageSort; query: string; inactiveDays: number };
export type Page = { items: StorageSession[]; next: [number, string] | null; total: number; privateBytes: number };
export type ChatCounts = { sessions: number; branches: number; archived: number; pending: number };
export type DatabaseName = 'sessions' | 'tools' | 'usage' | 'catalog';
export type DatabaseSpace = { database: DatabaseName } & (
  | { error: string }
  | { fileBytes: number; usedBytes: number; freeBytes: number; maintenance: 'incremental' | 'rebuild' | null; preview: string | null }
);
export type ArchiveGroup = { sessionId: string; title: string; count: number; bytes: number; preview: string };
export type StorageOverview = {
  main: number; branches: number; agents: number; runs: number; archived: number;
  messages: number; indexing: number; pending: number; scannedAt: string;
  usage: { calls: number; reported: number; input: number | null; output: number | null };
  storage: {
    databases?: DatabaseSpace[];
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

export function inspectArchives() {
  return post<{ groups: ArchiveGroup[]; errors: string[] }>('/maintenance', { action: 'inspectArchives' });
}
export function compressArchives({ sessionId, preview }: ArchiveGroup) {
  return post<{ releasedBytes: number; count: number; skipped: number; error: string | null }>('/maintenance', { action: 'compress', sessionId, preview });
}
export function reclaimDatabase(database: DatabaseName, preview: string) {
  return post<{ releasedBytes: number; database: DatabaseSpace }>('/maintenance', { action: 'reclaim', database, preview });
}

const scans = new Map<string, Promise<StorageOverview>>();
export function storageCounts(signal: AbortSignal) {
  return readStorageWhenReady(() => request<ChatCounts>(path() + '/overview?light=true', { method: 'GET', signal }), signal);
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
  return readStorageWhenReady(() => post<Page>('/sessions', {
    filter, query, sort, after: after ?? undefined,
    light: light || undefined,
    inactiveDays: filter === 'inactive' ? inactiveDays : undefined,
  }, signal), signal);
}
export async function findArchivedSession(sessionId: string, signal?: AbortSignal) {
  const query = { filter: 'archived', sort: 'recent', query: '', light: true };
  const matches = (item: StorageSession) => item.id === sessionId && item.archived === true && !item.pending;
  try {
    const page = await post<Page>('/sessions', { ...query, sessionId }, signal);
    return page.items.find(matches);
  } catch (error) {
    // Legacy Hosts reject the new field during JSON decoding. Paginate their
    // lightweight archive list only for an explicit request to open a missing source.
    if (!(error instanceof ConversationRequestError) || error.status !== 422) throw error;
  }
  let after: Page['next'] = null;
  do {
    const page: Page = await post<Page>('/sessions', { ...query, after: after ?? undefined }, signal);
    const found = page.items.find(matches);
    if (found) return found;
    if (page.next && after && page.next[0] === after[0] && page.next[1] === after[1]) {
      throw new Error('storage_archive_cursor_unchanged');
    }
    after = page.next;
  } while (after);
  return undefined;
}
export async function changeArchive(sessionId: string, archived: boolean) {
  const receipt = await post<{sessionId: string; archived: boolean}>('/archive', { sessionId, archived });
  if (receipt.sessionId !== sessionId || receipt.archived !== archived) throw new Error('storage_archive_response_invalid');
  return receipt;
}
export function clearPackageCache(preview: string) {
  return post<{released: number}>('/clear-cache', { preview });
}

export function canCleanInactive(row: StorageSession) {
  return !row.pending && !row.active && !!row.inactivePreview?.trim();
}

export type Removal = { row: StorageSession; failed: false } | { row: StorageSession; failed: true; error: unknown };

function removalDepth(row: StorageSession) {
  // Older Hosts only distinguish roots and branches.
  return row.branchDepth ?? Number(!!row.branch);
}

/** Each removal is separately authorized. Keep earlier outcomes if a later chat changed. */
export async function removeInactiveChats(rows: StorageSession[],
  remove: (id: string, source: 'archived' | undefined, preview: string) => Promise<void>,
  progress: (completed: number) => void) {
  const results: Removal[] = [];
  // Prefer parents first. Removing a branch can invalidate its parent's preview.
  for (const row of [...rows].sort((a, b) => removalDepth(a) - removalDepth(b) || (b.branches ?? 0) - (a.branches ?? 0))) {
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
