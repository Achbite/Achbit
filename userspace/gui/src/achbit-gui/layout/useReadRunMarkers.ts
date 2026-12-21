import { useEffect } from 'react';
import type { ConversationSessionStatus, SessionProjection } from '@achbit/protocol';
import { useLocalAgentStore } from '../../state/localAgentStore';

export function runReadMarker(run: ConversationSessionStatus['run']): string | null {
  return run && ['completed', 'cancelled', 'failed', 'releaseFailed', 'indeterminate'].includes(run.status)
    ? `${run.runId}:${run.status}`
    : null;
}

/** Local reading state only; the Session run and its terminal status stay intact. */
export function useReadRunMarkers(projection: Pick<SessionProjection, 'sessionId' | 'run'> | null, visible: boolean) {
  const readRuns = useLocalAgentStore(state => state.readRunMarkers);
  const markRunRead = useLocalAgentStore(state => state.markRunRead);
  const sessionId = projection?.sessionId;
  const marker = runReadMarker(projection?.run ?? null);

  useEffect(() => {
    if (!visible || !sessionId || !marker) return;
    const markRead = () => {
      if (document.visibilityState !== 'visible') return;
      markRunRead(sessionId, marker);
    };
    markRead();
    document.addEventListener('visibilitychange', markRead);
    return () => document.removeEventListener('visibilitychange', markRead);
  }, [sessionId, marker, visible, markRunRead]);

  return readRuns;
}
