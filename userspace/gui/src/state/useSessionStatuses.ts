import { useMemo } from 'react';
import type { ConversationSessionStatus } from '@achbit/protocol';
import { useLocalAgentStore } from './localAgentStore';

/** Prefer the newest revision observed by the open Session or the catalog subscriber. */
export function useSessionStatuses(enabled = true): Record<string, ConversationSessionStatus> {
  const projection = useLocalAgentStore(state => enabled ? state.projection : null);
  const observed = useLocalAgentStore(state => enabled ? state.sessionStatuses : undefined);
  return useMemo(() => {
    if (!observed) return {};
    if (!projection || (observed[projection.sessionId]?.revision ?? -1) > projection.revision) return observed;
    return { ...observed, [projection.sessionId]: {
      sessionId: projection.sessionId, revision: projection.revision, run: projection.run,
    } };
  }, [observed, projection]);
}
