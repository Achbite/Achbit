import type { CollaborationSnapshot } from '@achbit/protocol';
import { watchProject } from '../../services/collaboration';

type Observation = { snapshot: CollaborationSnapshot | null; error: string | null };
type Reader = { initializeTeam: boolean; publish(value: Observation): void };

// Per-window, per-Host incarnation. Only the scoped observation is shared.
// Activation remains conditional on a live planner, including after a reconnect.
const subscriptions = new Map<string, ReturnType<typeof projectSubscription>>();

function projectSubscription(projectId: string, session: string) {
  const readers = new Set<Reader>();
  let current: Observation | undefined;
  let controller: AbortController | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let retryDelay = 1000;
  function publish(value: Observation) {
    current = value;
    for (const reader of readers) reader.publish(value);
  }
  function stop() {
    clearTimeout(timer);
    controller?.abort();
  }
  function refresh() {
    if (!readers.size) return;
    stop();
    controller = new AbortController();
    const { signal } = controller;
    void watchProject(projectId, signal, snapshot => {
      retryDelay = 1000;
      publish({ snapshot, error: null });
    }, session, () => Array.from(readers).some(reader => reader.initializeTeam)).catch(cause => {
      if (signal.aborted) return;
      const rejected = cause?.status === 401 || cause?.status === 403 || cause?.status === 404
        || cause?.code === 'collaboration_command_rejected';
      publish({ snapshot: rejected ? null : current?.snapshot ?? null, error: String(cause?.message ?? cause) });
      if (rejected) return;
      timer = setTimeout(refresh, retryDelay);
      retryDelay = Math.min(30000, retryDelay * 2);
    });
  }
  function add(reader: Reader) {
    const joinsEmptyTeam = reader.initializeTeam && !current?.snapshot?.members.length
      && current && !Array.from(readers).some(r => r.initializeTeam);
    readers.add(reader);
    if (current) reader.publish(current);
    if (readers.size === 1 || joinsEmptyTeam) refresh();
  }
  return { add, refresh, remove(reader: Reader) {
    readers.delete(reader);
    if (!readers.size) stop();
    return !readers.size;
  } };
}

export function subscribeProject(projectId: string, session: string, owner: string, reader: Reader) {
  const key = JSON.stringify([projectId, session, owner]);
  const feed = subscriptions.get(key) ?? projectSubscription(projectId, session);
  subscriptions.set(key, feed);
  feed.add(reader);
  return { refresh: feed.refresh, unsubscribe() {
    if (feed.remove(reader) && subscriptions.get(key) === feed) subscriptions.delete(key);
  } };
}
