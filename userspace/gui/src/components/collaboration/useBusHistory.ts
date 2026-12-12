import { useEffect, useMemo, useRef, useState } from 'react';
import type { CollaborationBusFilter, CollaborationEventsPage } from '@achbit/protocol';
import { collaboration } from '../../services/collaboration';

type Range = { start: number; end: number };
type History = { events: CollaborationEventsPage['events']; ranges: Range[]; before?: number };

/** A cursor covers the whole queried interval, including legitimately unused sequence numbers. */
export function includeBusPage(previous: History | undefined, page: CollaborationEventsPage, through: number): History {
  const start = page.hasEarlierEvents ? page.events[0]?.sequence ?? 0 : 0;
  if (!previous) return { events: page.events, ranges: [{ start, end: through }], before: start || undefined };

  const ranges: Range[] = [];
  for (const next of [...previous.ranges, { start, end: through }].sort((a, b) => a.start - b.start)) {
    const last = ranges.at(-1);
    if (last && next.start <= last.end + 1) last.end = Math.max(last.end, next.end);
    else ranges.push({ ...next });
  }
  const rows = new Map(previous.events.map(row => [row.sequence, row]));
  for (const row of page.events) rows.set(row.sequence, row);
  return { events: [...rows.values()].sort((a, b) => a.sequence - b.sequence), ranges, before: ranges.at(-1)?.start || undefined };
}

/** Keep the bounded live tail until the reader explicitly asks for history. An older read
 * and the next live snapshot can complete in either order. Neither cancels the other. */
export function useBusHistory(key: string, scope: {projectId: string; scopeSessionId: string} | undefined,
  latest: CollaborationEventsPage | null, active: boolean, filter?: CollaborationBusFilter) {
  const [retained, setRetained] = useState<{key: string; page: History}>();
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const request = useRef<AbortController | null>(null);
  const saved = retained?.key === key ? retained.page : undefined;
  const view = useMemo(() => {
    if (!latest) return;
    return saved && saved.ranges.at(-1)?.end === latest.throughSequence
      ? saved : includeBusPage(saved, latest, latest.throughSequence);
  }, [saved, latest]);
  useEffect(() => {
    setRetained(undefined);
    setError('');
  }, [key]);
  useEffect(() => {
    setLoading(false);
    return () => { request.current?.abort(); request.current = null; };
  }, [key, active]);

  async function loadEarlier() {
    if (!active || !scope || !view?.before || request.current) return;
    const before = view.before;
    const owner = new AbortController();
    request.current = owner;
    setLoading(true);
    setError('');
    try {
      const page = await collaboration.busPage(scope.projectId, scope.scopeSessionId, filter, owner.signal, before);
      // Pin the interval the reader requested. Derive the moving tail from latest
      // during render so incoming snapshots cannot grow the stored history.
      if (!owner.signal.aborted) setRetained({key, page: includeBusPage(view, page, before - 1)});
    } catch (cause) {
      if (!owner.signal.aborted) setError(String(cause));
    } finally {
      if (request.current === owner) { request.current = null; setLoading(false); }
    }
  }
  return { events: view?.events ?? [], more: !!view?.before, loadEarlier, loading, error };
}
