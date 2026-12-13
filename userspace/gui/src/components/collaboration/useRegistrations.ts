import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import type { CollaborationRegistration, CollaborationAgentKind } from '@achbit/protocol';
import { collaboration } from '../../services/collaboration';

export const runnerNames: Record<CollaborationAgentKind, string> = {
  native: 'Achbit Runtime', pi: 'Pi CLI', dsh: 'DeepSeek Harness', codex: 'Codex CLI', custom: 'CLI · stdio',
};

export function useRegistrations(active: boolean) {
  const [entries, setEntries] = useState<CollaborationRegistration[]>([]);
  const [error, setError] = useState('');
  const [generation, setGeneration] = useState(0);
  const [loaded, setLoaded] = useState(false);
  useEffect(() => {
    if (!active) return;
    const controller = new AbortController();
    setError('');
    void collaboration.registrations(controller.signal).then(result => {
      if (!controller.signal.aborted) { setEntries(result.registrations); setLoaded(true); }
    }).catch(cause => { if (!controller.signal.aborted) setError(String(cause)); });
    return () => controller.abort();
  }, [active, generation]);
  return { entries, loaded, error, refresh: () => setGeneration(v => v + 1) };
}

// Keep the selected row visible when switching categories without scrolling the settings page.
export function useRegistryChoice(active: boolean, id?: string, filter?: string) {
  const choice = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    const item = choice.current;
    const list = item?.parentElement;
    if (!active || !item || !list || list.scrollHeight <= list.clientHeight) return;
    const row = item.getBoundingClientRect();
    const bounds = list.getBoundingClientRect();
    if (row.top < bounds.top) list.scrollTop += row.top - bounds.top;
    else if (row.bottom > bounds.bottom) list.scrollTop += row.bottom - bounds.bottom;
  }, [active, id, filter]);
  return choice;
}
