import { useMemo } from 'react';
import { useLocalAgentStore } from './localAgentStore';

/** Prefer the newest revision observed by the open Session or the catalog subscriber. */
export function useSessionStatuses() {
  const projection = useLocalAgentStore(state => state.projection);
  const observed = useLocalAgentStore(state => state.sessionStatuses);
  return useMemo(() => {
    if (!projection || (observed[projection.sessionId]?.revision ?? -1) > projection.revision) return observed;
    return { ...observed, [projection.sessionId]: {
      sessionId: projection.sessionId, revision: projection.revision, run: projection.run,
    } };
  }, [observed, projection]);
}
