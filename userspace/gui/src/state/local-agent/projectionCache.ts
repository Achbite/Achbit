import { archivedMeasurements } from '../../services/desktopHistory';
import type { SessionProjection } from '@achbit/protocol';
import { useSettingsStore } from '../settingsStore';
import { normalizeUiLanguage } from '../../i18n';
import type { AgentFailureNotices } from '../agentFailureNotices';
import { runHandoffNotice } from '../handoffNotice';
import { reportedWindowRounds, sessionView, type CachedSessionView } from '../contextWindowReading';
import { uiEvents } from '../uiEvents';
import type { ChildDeliveryIndex } from '../../components/local-agent/childDeliveryIndex';
import { writePosition } from '../readingPosition';
import {
  ConversationRequestError,
  readMeasuredWindowHistory,
  getDesktopSessionProjection,
} from '../../services/localAgentApi';
import type { LocalAgentState, StoreAccess } from './types';
import { hasLiveContent, shouldApplyProjection, errorMessage } from './selectors';

interface ProjectionOwner extends StoreAccess {
  currentGeneration(): number;
  childOutputs: ChildDeliveryIndex;
  agentFailures: AgentFailureNotices;
  revokeReadAccess(error: Error): void;
}

/** One window owns its read queues, invalidation history and retained session views. */
export function createProjectionCache(store: ProjectionOwner) {
  const { childOutputs, agentFailures } = store;
  // A complete read that crosses a known Host gap can still be displayed immediately.
  let observationGap = 0;
  const needsRevalidation = new WeakSet<SessionProjection>();
  // A failed cold read has no projection to mark. Dismissing its banner must not authorize commands.
  let failedReadGeneration: number | undefined;
  function observeConnection(ready: boolean) {
    agentFailures.reset();
    if (childOutputs.connected) observationGap++;
    childOutputs.connection(ready);
  }
  function observationAtRead() {
    return observationGap && !childOutputs.connected ? null : observationGap;
  }
  // Draft deltas do not advance the journal revision. Serialize reads across
  // polling, navigation and command reconciliation so responses cannot rewind them.
  const projectionReadQueues = new Map<string, { tail?: Promise<void>; signal?: AbortSignal; changes: number }>();
  const projectionCache = new Map<string, CachedSessionView>();
  // The Host sends invalidations, not transcript deltas. Sample only visited live bodies,
  // batching bursts on one background lane. Foreground reads never queue behind another ID.
  const HIDDEN_READ_BATCH_MS = 150;
  const hiddenChanges = new Set<string>();
  let hiddenRead: { id: string; controller: AbortController; promise: Promise<CachedSessionView> } | undefined;
  let hiddenTimer: ReturnType<typeof setTimeout> | undefined;
  function scheduleHiddenRead() {
    if (hiddenRead || hiddenTimer !== undefined || !hiddenChanges.size) return;
    hiddenTimer = setTimeout(() => {
      hiddenTimer = undefined;
      for (const id of hiddenChanges) {
        hiddenChanges.delete(id);
        const state = store.getState();
        if (state.sessionId === id || !state.runtimeReady || !childOutputs.connected || !projectionCache.has(id)
          || !state.catalog.sessions.some(session => session.id === id)) continue;
        const controller = new AbortController();
        const flight = hiddenRead = { id, controller, promise: readSessionView(id, controller.signal) };
        const finish = () => {
          if (hiddenRead !== flight) return;
          hiddenRead = undefined;
          scheduleHiddenRead();
        };
        // The canonical reader handles access loss. A transient hidden failure does not
        // change the foreground error or retry without another change or navigation.
        void flight.promise.then(finish, finish);
        break;
      }
    }, HIDDEN_READ_BATCH_MS);
  }
  function queueHiddenChange(id: string) {
    hiddenChanges.add(id);
    scheduleHiddenRead();
  }
  function forgetProjection(id: string) {
    projectionCache.delete(id);
    hiddenChanges.delete(id);
    if (hiddenRead?.id === id) {
      hiddenRead.controller.abort();
      hiddenRead = undefined;
      scheduleHiddenRead();
    }
  }
  function retireSession(id: string) {
    writePosition(id, null);
    projectionReadQueues.delete(id);
    forgetProjection(id);
    uiEvents.clear(id);
  }
  function clearProjectionCache() {
    hiddenChanges.clear();
    clearTimeout(hiddenTimer);
    hiddenTimer = undefined;
    hiddenRead?.controller.abort();
    hiddenRead = undefined;
    projectionCache.clear();
  }
  function readOnSelection(id: string, signal: AbortSignal) {
    hiddenChanges.delete(id);
    const flight = hiddenRead;
    if (flight?.id !== id) return readSessionView(id, signal);
    // This same-session sample now belongs to navigation, including its cancellation.
    hiddenRead = undefined;
    scheduleHiddenRead();
    const abort = () => flight.controller.abort(signal.reason);
    signal.addEventListener('abort', abort, { once: true });
    return flight.promise.finally(() => signal.removeEventListener('abort', abort));
  }
  function invalidateProjection(id: string, keepLive: boolean) {
    const queue = projectionReadQueues.get(id);
    if (queue) queue.changes++;
    const cached = projectionCache.get(id)?.projection;
    const visible = store.getState().projection;
    if (visible?.sessionId === id) needsRevalidation.add(visible);
    if (keepLive && childOutputs.connected && cached && hasLiveContent(cached)) {
      needsRevalidation.add(cached);
      if (store.getState().sessionId !== id) queueHiddenChange(id);
    } else forgetProjection(id);
  }
  function cacheProjection(projection: SessionProjection, observedAt: number | null, selectedId = store.getState().sessionId): CachedSessionView {
    const cached = projectionCache.get(projection.sessionId);
    const active = store.getState();
    const previous = cached ?? (active.projection?.sessionId === projection.sessionId
      ? { projection: active.projection, contextWindowReading: active.contextWindowReading } : undefined);
    const view = previous && !shouldApplyProjection(previous.projection, projection) ? previous : sessionView(projection, previous);
    if (projection.sessionId === selectedId && observedAt === observationGap) {
      const language = normalizeUiLanguage(useSettingsStore.getState().effectiveSettings['workbench.language']);
      for (const notice of agentFailures.observe(view.projection, language)) uiEvents.publish(notice);
    }
    if (observedAt === observationGap) needsRevalidation.delete(view.projection);
    else needsRevalidation.add(view.projection);
    // A hidden update is not a visit: never promote it, or re-admit an evicted slot.
    if (!cached && projection.sessionId !== selectedId) return view;
    if (projection.sessionId === selectedId) projectionCache.delete(projection.sessionId);
    projectionCache.set(projection.sessionId, view);
    if (projectionCache.size > 6) {
      const oldest = [...projectionCache.keys()].find(id => id !== selectedId);
      if (oldest) forgetProjection(oldest);
    }
    return view;
  }
  function readSessionView(sessionId: string, signal?: AbortSignal, purpose: 'display' | 'addressedInput' = 'display'): Promise<CachedSessionView> {
    const previous = projectionReadQueues.get(sessionId);
    const queue = previous && !previous.signal?.aborted ? previous : { signal, changes: 0, tail: undefined };
    projectionReadQueues.set(sessionId, queue);
    const checkOwner = () => {
      signal?.throwIfAborted();
      if (projectionReadQueues.get(sessionId) !== queue) throw new Error('conversation_session_not_found');
    };
    const revisionFloor = () => {
      const { projection, sessionStatuses } = store.getState();
      return Math.max(sessionStatuses[sessionId]?.revision ?? 0, projectionCache.get(sessionId)?.projection.revision ?? 0,
        projection?.sessionId === sessionId ? projection.revision : 0);
    };
    const fetchView = async () => {
      checkOwner();
      // A run-addressed command is checked again by Session. Verify facts known at click/read time;
      // draft deltas arriving during the GET invalidate cache reuse, not this one command.
      const addressed = purpose === 'addressedInput', minimum = revisionFloor();
      let epoch = observationGap, observedAt = observationAtRead(), changes = queue.changes;
      let projection = await getDesktopSessionProjection(sessionId, signal);
      checkOwner();
      if (projection.revision < (addressed ? minimum : revisionFloor())
        || (addressed ? epoch !== observationGap : changes !== queue.changes)) {
        // Retry a stale page or a gap once. Background display reads also coalesce same-revision draft updates.
        changes = queue.changes;
        epoch = observationGap;
        observedAt = observationAtRead();
        projection = await getDesktopSessionProjection(sessionId, signal);
        checkOwner();
        if (projection.revision < (addressed ? minimum : revisionFloor())) throw new Error('session_projection_revision_behind');
        if (addressed && epoch !== observationGap) throw new Error('session_projection_not_verified');
      }
      const visible = store.getState().projection;
      const previous = projectionCache.get(sessionId)?.projection ?? (visible?.sessionId === sessionId ? visible : undefined);
      const current = cacheProjection(projection, observedAt);
      if (changes !== queue.changes || projection.revision < revisionFloor()) needsRevalidation.add(current.projection);
      else hiddenChanges.delete(sessionId); // This sample covers even a burst that crossed the first read.
      if (store.getState().sessionId !== sessionId) return current;
      failedReadGeneration = undefined;
      const notice = runHandoffNotice(previous, current.projection,
        store.getState().profiles.find(profile => profile.id === current.projection.contextHandoff?.profileId)?.name,
        normalizeUiLanguage(useSettingsStore.getState().effectiveSettings['workbench.language']));
      if (notice) uiEvents.publish(notice);
      return current;
    };
    const read = (queue.tail ? queue.tail.then(fetchView) : fetchView()).catch(error => {
      checkOwner();
      const visible = store.getState().projection;
      if (visible?.sessionId === sessionId) needsRevalidation.add(visible);
      const lostWindow = error instanceof ConversationRequestError && error.status === 401;
      const lostSession = error instanceof ConversationRequestError && (error.status === 403 || error.status === 404
        || error.code === 'conversation_session_not_found' || error.code === 'session_not_found');
      if (lostWindow) {
        clearProjectionCache();
        projectionReadQueues.clear();
        // A pending selection must neither republish its body nor mask the actual auth error.
        store.revokeReadAccess(error);
      } else if (lostSession) {
        forgetProjection(sessionId);
        projectionReadQueues.delete(sessionId);
      }
      if (lostWindow || store.getState().sessionId === sessionId) {
        failedReadGeneration = store.currentGeneration();
        store.setState({ ...(lostWindow || lostSession ? { projection: null, contextWindowReading: null } : {}),
          error: errorMessage(error), errorSource: 'projection' });
      } else if (lostSession) store.setState({}); // Retire the hidden DOM along with its cache entry.
      throw error;
    });
    const tail = queue.tail = read.then(() => undefined, () => undefined);
    void tail.then(() => {
      if (projectionReadQueues.get(sessionId) === queue && queue.tail === tail) projectionReadQueues.delete(sessionId);
    });
    return read;
  }
  // Historical recovery is separate from navigation/command completion: do not hold the
  // timeline, a new live reading, or another conversation behind this read-only lookup.
  let historyLookup: { key: string; controller: AbortController } | null = null;
  function observeMeasurement(state: LocalAgentState, previous: LocalAgentState) {
    if (state.projection === previous.projection && state.sessionId === previous.sessionId) return;
    // Only a decoded snapshot admitted to this view's cache can authorize a journal lookup.
    const admitted = state.sessionId ? projectionCache.get(state.sessionId) : undefined;
    const p = admitted && admitted.projection === state.projection ? admitted.projection : null;
    const rounds = p?.run && !p.contextUsage && !archivedMeasurements.has(p) ? reportedWindowRounds(p) : [];
    const newest = rounds[0];
    // Only new usage can yield a new reading. Draft deltas, tool progress, and starting
    // a successor with zero reports must neither cancel the lookup nor trigger another scan.
    const key = p && newest ? JSON.stringify([p.sessionId, p.contextHandoff?.historyThroughSequence ?? 0,
      newest.runId, newest.reportedCallCount]) : null;
    if (key && key === historyLookup?.key) return;
    historyLookup?.controller.abort();
    historyLookup = null;
    if (!key || !p) {
      if (state.errorSource === 'contextHistory') store.setState({ error: null, errorSource: null });
      return;
    }
    const controller = new AbortController();
    historyLookup = { key, controller };
    const after = state.contextWindowReading?.receipt?.sequence ?? 0;
    void readMeasuredWindowHistory(p, rounds, after, controller.signal).then(reading => {
      if (controller.signal.aborted) return;
      const current = store.getState();
      if (current.errorSource === 'contextHistory') store.setState({ error: null, errorSource: null });
      if (!reading || current.sessionId !== p.sessionId || current.projection?.contextUsage) return;
      const cached = projectionCache.get(p.sessionId);
      if (!cached || cached.projection !== current.projection) { historyLookup = null; return; }
      if (!reportedWindowRounds(cached.projection).some(round => round.runId === reading.usage.runId)
        || (cached.contextWindowReading?.receipt?.sequence ?? 0) >= reading.receipt.sequence) return;
      cached.contextWindowReading = reading;
      store.setState({ contextWindowReading: reading });
    }).catch(error => {
      if (!controller.signal.aborted) store.setState({ error: errorMessage(error), errorSource: 'contextHistory' });
    });
  }

  return {
    projectionCache, needsRevalidation, observeConnection, observationAtRead,
    readOnSelection, readSessionView, queueHiddenChange, invalidateProjection,
    retireSession, clearProjectionCache, cacheProjection, observeMeasurement,
    resetReadQueues: () => projectionReadQueues.clear(),
    get failedReadGeneration() { return failedReadGeneration; },
  };
}

export type ProjectionCache = ReturnType<typeof createProjectionCache>;
