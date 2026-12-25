import { useEffect, useState } from 'react';
import { isRemoteHost } from '../../services/hostTarget';

/** A broken tunnel closes all event streams before the desktop monitor observes
 * the SSH exit. Give it one poll plus event delivery time to report the loss.
 * Independent stream failures still surface while the Host remains connected. */
export function useHostWatchError(error: string | null, connected: boolean): string | null {
  const remote = isRemoteHost();
  const [confirmed, setConfirmed] = useState<string | null>(null);
  useEffect(() => {
    setConfirmed(null);
    if (!remote || !connected || !error) return;
    const timer = window.setTimeout(() => setConfirmed(error), 1500);
    return () => window.clearTimeout(timer);
  }, [remote, connected, error]);
  return !remote || (connected && confirmed === error) ? error : null;
}
