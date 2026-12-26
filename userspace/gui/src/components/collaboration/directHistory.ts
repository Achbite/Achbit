import { useCallback, useEffect, useRef, useState } from 'react';
import { directChat, type DirectChatHistory, type DirectChatSession } from '../../services/directChat';

/** Pages are chronological. A new tail may overlap loaded history, or skip it entirely after a long absence. */
export function mergeDirectHistory(session: DirectChatSession, current: DirectChatHistory | null,
  page: DirectChatHistory, before?: string): DirectChatHistory {
  if (session.sessionId !== page.sessionId || session.projectId !== page.projectId || session.memberId !== page.memberId
    || ((session.detached || current?.detached) && !page.detached)
    || session.registrationId !== page.registrationId || session.registrationRevision !== page.registrationRevision) {
    throw Error('direct_chat_target_changed');
  }
  if (before) {
    if (!current || current.turns[0]?.turnId !== before) throw Error('direct_chat_cursor_invalid');
    const seen = new Set(current.turns.map(turn => turn.turnId));
    if (page.turns.some(turn => seen.has(turn.turnId))) throw Error('direct_chat_cursor_invalid');
    return { ...current, detached: page.detached, turns: [...page.turns, ...current.turns], hasEarlier: page.hasEarlier };
  }
  if (!current || !page.hasEarlier) return page;
  const start = current.turns.findIndex(turn => turn.turnId === page.turns[0]?.turnId);
  if (start < 0) return page;
  return { ...page, turns: [...current.turns.slice(0, start), ...page.turns], hasEarlier: current.hasEarlier };
}

export function useDirectHistory(session: DirectChatSession) {
  const [history, setHistory] = useState<DirectChatHistory | null>(null);
  const [error, setError] = useState('');
  const [reading, setReading] = useState(false);
  const current = useRef<DirectChatHistory | null>(null);
  const request = useRef<AbortController | null>(null);
  const read = useCallback(async (before?: string) => {
    request.current?.abort();
    const controller = new AbortController();
    request.current = controller;
    setReading(true);
    setError('');
    try {
      const page = await directChat.read(session.sessionId, controller.signal, before);
      if (controller.signal.aborted) return;
      current.current = mergeDirectHistory(session, current.current, page, before);
      setHistory(current.current);
    } catch (cause) {
      if (!controller.signal.aborted) setError(String(cause));
    } finally {
      if (!controller.signal.aborted) setReading(false);
    }
  }, [session]);

  useEffect(() => {
    void read();
    return () => request.current?.abort();
  }, [read]);

  const running = history?.turns.find(turn => turn.status === 'running' || turn.status === 'stopping');
  useEffect(() => {
    if (!running || reading || error) return;
    const timer = window.setTimeout(() => void read(), 1250);
    return () => window.clearTimeout(timer);
  }, [running, reading, error, read]);
  return { history, running, reading, read, error };
}
