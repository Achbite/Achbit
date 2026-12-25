import type { ConversationSessionStatus } from '@achbit/protocol';
import { isRemoteHost, remoteHostLabel } from '../services/hostTarget';

// Local and SSH windows share the desktop origin, but have different Session inventories.
const localKey = 'achbit.gui.read-run-markers';
const key = isRemoteHost() ? `${localKey}:ssh:${remoteHostLabel()}` : localKey;

export function runReadMarker(run: ConversationSessionStatus['run']): string | null {
  return run && ['completed', 'cancelled', 'failed', 'releaseFailed', 'indeterminate'].includes(run.status)
    ? `${run.runId}:${run.status}`
    : null;
}

export function readStoredRuns(): Record<string, string> {
  try {
    const value: unknown = JSON.parse(localStorage.getItem(key) ?? '{}');
    if (!value || typeof value !== 'object' || Array.isArray(value)) return {};
    return Object.fromEntries(Object.entries(value).filter((entry): entry is [string, string] => (
      typeof entry[1] === 'string' && entry[1].length > 0
    )));
  } catch {
    return {};
  }
}

export function storeReadRuns(markers: Record<string, string>) {
  try {
    if (Object.keys(markers).length) localStorage.setItem(key, JSON.stringify(markers));
    else localStorage.removeItem(key);
  } catch {
    // Reading indicators remain usable in this window when storage is unavailable.
  }
}

export function retainReadRuns(markers: Record<string, string>, keep: (id: string) => boolean) {
  let next: Record<string, string> | undefined;
  for (const id of Object.keys(markers)) {
    if (keep(id)) continue;
    next ??= { ...markers };
    delete next[id];
  }
  return next ?? markers;
}
