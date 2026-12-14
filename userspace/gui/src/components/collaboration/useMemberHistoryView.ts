import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import type { CollaborationTask } from '@achbit/protocol';
import { readMemberHistory, type MemberHistoryTarget } from '../../services/collaboration';
import { ConversationRequestError } from '../../services/localAgentApi';
import { useLocalAgentStore, type LocalAgentState } from '../../state/localAgentStore';
import { appendMemberHistoryPage, changedEarlierTask, replaceEarlierTask, createMemberHistoryCache, initialMemberHistory, memberHistoryKey, updateMemberHistory, type MemberHistoryView } from './memberHistoryView';

const cache = createMemberHistoryCache();
const observations = useLocalAgentStore.getState().childOutputs;
let connection = 0;
// The delivery index already observes replacement and holes in this window's Host connection.
observations.subscribe(id => {
  if (id === null) { connection++; cache.clear(); }
});
function subscribeConnection(notify: () => void) {
  return observations.subscribe(id => { if (id === null) notify(); });
}
const connectionVersion = () => connection;

function scopedIncarnation(state: LocalAgentState, projectId: string | null, scopeSessionId: string | null) {
  if (state.catalogStatus !== 'ready' || !state.runtimeReady) return;
  const session = state.catalog.sessions.find(session => session.id === scopeSessionId);
  return session && (session.projectId ?? session.id) === projectId ? session.createdAt : undefined;
}

export function useProjectOwner(projectId: string | null, scopeSessionId: string | null) {
  const epoch = useSyncExternalStore(subscribeConnection, connectionVersion, connectionVersion);
  const incarnation = useLocalAgentStore(state => scopedIncarnation(state, projectId, scopeSessionId));
  return { epoch, incarnation };
}

export function useMemberHistoryOwner({ projectId, scopeSessionId, memberId }: MemberHistoryTarget) {
  const { epoch, incarnation } = useProjectOwner(projectId, scopeSessionId);
  return { epoch, incarnation, cacheKey: observations.connected && incarnation
    ? memberHistoryKey({ projectId, scopeSessionId, memberId }, incarnation, epoch) : undefined };
}

type Owner = ReturnType<typeof useMemberHistoryOwner>;

function lostScope(error: unknown) {
  return error instanceof ConversationRequestError &&
    (error.status === 401 || error.status === 403 || error.status === 404 || error.code === 'collaboration_command_rejected');
}

export function useMemberHistoryView({ projectId, scopeSessionId, memberId }: MemberHistoryTarget, active: boolean, owner: Owner,
  focusTaskId: string | undefined, resetDetails: () => void, summaries?: readonly CollaborationTask[]) {
  const [view, setView] = useState<MemberHistoryView | null>(null);
  const [checkedFocus, setCheckedFocus] = useState<string | null>();
  const [error, setError] = useState('');
  const [retry, setRetry] = useState(0);
  const [olderError, setOlderError] = useState('');
  const [readingEarlier, setReadingEarlier] = useState(false);
  const newest = useRef<AbortController | null>(null);
  const older = useRef<AbortController | null>(null);
  const { epoch, incarnation, cacheKey } = owner;
  const owns = useCallback((signal: AbortSignal) => !signal.aborted && epoch === connectionVersion() &&
    incarnation === scopedIncarnation(useLocalAgentStore.getState(), projectId, scopeSessionId), [epoch, incarnation, projectId, scopeSessionId]);
  const reject = useCallback((cause: unknown) => {
    if (cause instanceof ConversationRequestError && cause.status === 401) cache.clear();
    else if (cacheKey) cache.delete(cacheKey);
    newest.current?.abort();
    older.current?.abort();
    older.current = null;
    setReadingEarlier(false);
    setOlderError('');
    setView(null);
    resetDetails();
    setError(String(cause));
  }, [cacheKey, resetDetails]);

  useEffect(() => {
    if (!active) return;
    const controller = new AbortController();
    newest.current = controller;
    const signal = controller.signal;
    const retained = cacheKey && !focusTaskId ? cache.get(cacheKey) : undefined;
    let revision = retained?.revision;
    let timer: number | undefined;
    let initialized = false;
    setCheckedFocus(undefined);
    async function load() {
      if (!owns(signal)) return;
      try {
        const history = await readMemberHistory({ projectId, scopeSessionId, memberId }, signal, { focusTaskId, ifRevision: revision });
        if (!owns(signal)) return;
        if (history.unchanged) {
          if (!initialized && retained) setView(current => current ? updateMemberHistory(current, retained) : initialMemberHistory(retained));
          if (cacheKey && !focusTaskId) cache.confirm(cacheKey, history.revision);
        } else {
          setView(current => current ? updateMemberHistory(current, history) : initialMemberHistory(history));
          if (cacheKey && !focusTaskId) cache.set(cacheKey, history);
        }
        initialized = true;
        revision = history.revision;
        setCheckedFocus(focusTaskId ?? null);
        setError('');
        timer = window.setTimeout(load, 2500);
      } catch (cause) {
        if (owns(signal)) reject(cause);
      }
    }
    void load();
    return () => {
      controller.abort();
      window.clearTimeout(timer);
      if (newest.current === controller) newest.current = null;
    };
  }, [projectId, scopeSessionId, memberId, active, retry, focusTaskId, cacheKey, owns, reject]);
  useEffect(() => {
    setReadingEarlier(false);
    setOlderError('');
    return () => { older.current?.abort(); older.current = null; };
  }, [active, focusTaskId]);

  // Read one changed task at a time. Repeated snapshots for the same attempt
  // share the pending read. Its response may already be newer than the summary.
  const checked = useRef(new WeakMap<CollaborationTask, string>());
  const change = useMemo(() => changedEarlierTask(view, summaries, checked.current), [view, summaries]);
  const previous = change?.task;
  const revision = change?.revision;
  const [refreshError, setRefreshError] = useState('');
  const [refreshRetry, setRefreshRetry] = useState(0);
  useEffect(() => {
    setRefreshError('');
    if (!active || !previous || !revision || previous.id === focusTaskId) return;
    const controller = new AbortController();
    const signal = controller.signal;
    void readMemberHistory({ projectId, scopeSessionId, memberId }, signal, { focusTaskId: previous.id })
      .then(receipt => {
        if (!owns(signal)) return;
        const replacement = receipt.focusedTask ?? receipt.tasks.find(task => task.id === previous.id);
        if (!replacement) throw new Error('collaboration_member_history_mismatch');
        checked.current.set(replacement, revision);
        setView(current => current && replaceEarlierTask(current, previous, receipt));
      })
      .catch(cause => {
        if (!owns(signal)) return;
        if (lostScope(cause)) reject(cause);
        else setRefreshError(String(cause));
      });
    return () => controller.abort();
  }, [active, projectId, scopeSessionId, memberId, previous, revision, focusTaskId, refreshRetry, owns, reject]);

  async function loadEarlier() {
    const before = view?.nextBefore;
    if (!before || !active || older.current) return 0;
    const controller = new AbortController();
    const signal = controller.signal;
    older.current = controller;
    setReadingEarlier(true);
    setOlderError('');
    try {
      const page = await readMemberHistory({ projectId, scopeSessionId, memberId }, signal, { before });
      if (!owns(signal)) return 0;
      setView(current => current ? appendMemberHistoryPage(current, page, before) : null);
      return page.tasks.length;
    } catch (cause) {
      if (owns(signal)) {
        if (lostScope(cause)) reject(cause);
        else setOlderError(String(cause));
      }
      return 0;
    } finally {
      if (older.current === controller) { older.current = null; setReadingEarlier(false); }
    }
  }
  return { view, error, retry: () => { setError(''); setRetry(n => n + 1); },
    refreshError, retryRefresh: () => setRefreshRetry(n => n + 1),
    checkedFocus: checkedFocus === (focusTaskId ?? null), olderError, readingEarlier, loadEarlier };
}
