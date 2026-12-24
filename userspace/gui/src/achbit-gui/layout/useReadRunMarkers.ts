import { useEffect } from 'react';
import type { SessionProjection } from '@achbit/protocol';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { runReadMarker } from '../../state/readRunMarkers';

/** Local reading state only; the Session run and its terminal status stay intact. */
export function ReadRunMarker({ projection, bounds }: {
  projection: Pick<SessionProjection, 'sessionId' | 'run'>;
  bounds: HTMLElement | null;
}) {
  const markRunRead = useLocalAgentStore(state => state.markRunRead);
  const sessionId = projection.sessionId;
  const marker = runReadMarker(projection.run);

  useEffect(() => {
    if (!marker || !bounds) return;
    let resize: ResizeObserver | undefined;
    const markRead = () => {
      if (document.visibilityState !== 'visible' || !bounds.isConnected) return;
      // The narrow project workspace covers the chat. Closing it or widening the window restores the chat area.
      if (getComputedStyle(bounds).visibility !== 'visible') {
        if (!resize) {
          resize = new ResizeObserver(markRead);
          resize.observe(bounds);
        }
        return;
      }
      resize?.disconnect();
      resize = undefined;
      markRunRead(sessionId, marker);
    };
    markRead();
    document.addEventListener('visibilitychange', markRead);
    return () => {
      resize?.disconnect();
      document.removeEventListener('visibilitychange', markRead);
    };
  }, [sessionId, marker, markRunRead, bounds]);

  return null;
}
