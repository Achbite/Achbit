import { takeRestoredInterfaceView } from '../services/interfaceReload';
import { create, type UseBoundStore, type StoreApi } from 'zustand';
import {
  type ConversationCatalog,
  type ConversationSessionStatus,
  type SessionModelSettings,
  type PluginCatalogProjection,
  type SessionProjection,
  CONVERSATION_COMMAND_VERSION,
  connectedModelReasoningEfforts,
  decodeAgentSettings,
} from '@achbit/protocol';
import { getLlmProfiles, patchLlmProfiles } from '../services/apiClient';
import { useSettingsStore } from './settingsStore';
import { normalizeUiLanguage } from '../i18n';
import { AgentFailureNotices } from './agentFailureNotices';
import { createDecisionActions } from './local-agent/decisionActions';
import { uiEvents } from './uiEvents';
import { ChildDeliveryIndex } from '../components/local-agent/childDeliveryIndex';
import { writePosition } from './readingPosition';
import { readStoredRuns, retainReadRuns, runReadMarker, storeReadRuns } from './readRunMarkers';
import { stillLocal } from './localInputs';
import {
  getConversationCatalog,
  getConversationStatuses,
  getPluginCatalog,
  getDesktopSessionProjection,
  submitLocalAgentCommand,
} from '../services/localAgentApi';
import type { LocalAgentState, StoreSet, StoreGet } from './local-agent/types';
import {
  reading,
  ready,
  subagentDefaults,
  projectModelSettings,
  commandRejectionMessage,
  initialProfileId,
  isLiveRun,
  hasLiveContent,
  nextId,
  errorMessage,
} from './local-agent/selectors';
import { createDraftSession } from './local-agent/draftSession';
import { createProjectionCache } from './local-agent/projectionCache';
import { createCommandQueue } from './local-agent/commandQueue';
import { createMessageSubmission } from './local-agent/messageSubmission';
import { createCatalog } from './local-agent/catalog';

const EMPTY_CATALOG: ConversationCatalog = { projects: [], sessions: [] };
const EMPTY_PLUGIN_CATALOG: PluginCatalogProjection = { revision: 'plugin-catalog:empty', plugins: [] };

export type { LocalAgentState } from './local-agent/types';
export { conversationOpening, subagentDefaults } from './local-agent/selectors';

export function createLocalAgentStore() {
  let initialization: Promise<void> | null = null;
  let executionReady: Promise<void> = Promise.resolve();
  async function waitForExecution(signal?: AbortSignal): Promise<void> {
    signal?.throwIfAborted();
    if (!signal) return executionReady;
    let abort: () => void = () => {};
    const cancelled = new Promise<never>((_, reject) => {
      abort = () => reject(signal.reason);
      signal.addEventListener('abort', abort, { once: true });
    });
    try { await Promise.race([executionReady, cancelled]); signal.throwIfAborted(); }
    finally { signal.removeEventListener('abort', abort); }
  }
  let generation = 0;
  let draftPreparationId: string | undefined;
  let draftPreparation: Promise<void> | null = null;
  let pluginCatalogRequest = 0;
  let viewReadController = new AbortController();
  const childOutputs = new ChildDeliveryIndex();
  const agentFailures = new AgentFailureNotices();
  function advanceView(): number {
    commands.resetSubmissions();
    draftPreparationId = undefined;
    draftPreparation = null;
    agentFailures.reset();
    viewReadController.abort();
    viewReadController = new AbortController();
    return ++generation;
  }
  let openingFlight: { sessionId: string; generation: number; readsProjection: boolean; promise: Promise<void> } | null = null;

  const access = {
    currentGeneration: () => generation,
    freshRun,
    getState: (): LocalAgentState => store.getState(),
    setState: (patch: Parameters<StoreSet>[0]) => store.setState(patch),
  };
  const cache = createProjectionCache({
    ...access, childOutputs, agentFailures,
    revokeReadAccess(error) {
      viewReadController.abort(error);
      viewReadController = new AbortController();
    },
  });
  const {
    observationAtRead, observeConnection, clearProjectionCache, projectionCache,
    invalidateProjection, needsRevalidation, cacheProjection, readSessionView,
    readOnSelection, queueHiddenChange,
  } = cache;
  const commands = createCommandQueue({
    ...access,
    get signal() { return viewReadController.signal; },
    get refresh() { return projectionRefreshFlight; },
  }, cache);
  const {
    beginSubmission, endSubmission, submitCommandAndReconcile,
  } = commands;
  const submitNewRun = createMessageSubmission({
    ...access,
    get draftPreparation() { return draftPreparation; },
    get draftPreparationId() { return draftPreparationId; },
  }, cache, commands);
  const catalogs = createCatalog({
    ...access, advanceView,
    retireCommands(id) {
      commands.retireSession(id);
      // A sidebar request spans every chat, including retired background IDs
      // that do not advance the visible view's generation.
      statusFlight = null;
    },
    subscribe: listener => store.subscribe(listener),
    reconcileProject: id => commands.reconcileProjectionAfterReply(id, 0, generation),
  }, cache);

  async function freshRun(id: string, addressedRunId?: string): Promise<SessionProjection | null> {
    const signal = viewReadController.signal;
    if (!store.getState().runtimeReady) await waitForExecution(signal);
    const previousInput = commands.pendingInput(id);
    if (previousInput) await previousInput;
    if (openingFlight?.sessionId === id && openingFlight.generation === generation) await openingFlight.promise;
    signal.throwIfAborted();
    const state = store.getState();
    if (state.sessionId !== id) throw new Error('conversation_session_changed');
    if (state.errorSource === 'projection' || cache.failedReadGeneration === generation || (state.projection && needsRevalidation.has(state.projection))) {
      const current = await readSessionView(id, signal, addressedRunId ? 'addressedInput' : 'display');
      signal.throwIfAborted();
      store.setState({ ...current, ...projectModelSettings(current.projection), error: null, errorSource: null });
      if (!addressedRunId && needsRevalidation.has(current.projection)) throw new Error('session_projection_not_verified');
      return current.projection;
    }
    return state.projection;
  }

  let projectionRefreshFlight: {
    sessionId: string | null;
    generation: number;
    promise: Promise<void>;
  } | null = null;

  let statusFlight: { owner: number; promise: Promise<ConversationSessionStatus[] | null> } | null = null;
  function observeStatuses(set: StoreSet, owner: number, signal: AbortSignal) {
    if (statusFlight?.owner === owner) return statusFlight.promise;
    const atRequest = store.getState().readRunMarkers;
    const promise: Promise<ConversationSessionStatus[] | null> = getConversationStatuses(signal).then(items => {
      if (generation !== owner || statusFlight?.promise !== promise) return null;
      set(state => {
        const sessionStatuses = Object.fromEntries(items.map(item => {
          const current = state.sessionStatuses[item.sessionId];
          return [item.sessionId, current && current.revision > item.revision ? current : item];
        }));
        // The Host includes archived conversations in statuses. The sidebar omits them.
        // A read made while this request was in flight may belong to a newer Session.
        let listed: Set<string> | undefined;
        const readRunMarkers = retainReadRuns(state.readRunMarkers, id => {
          if (Object.hasOwn(sessionStatuses, id) || atRequest[id] !== state.readRunMarkers[id]) return true;
          listed ??= new Set(state.catalog.sessions.map(session => session.id));
          return listed.has(id);
        });
        if (readRunMarkers === state.readRunMarkers && state.statusError === null
          && JSON.stringify(sessionStatuses) === JSON.stringify(state.sessionStatuses)) return state;
        return { sessionStatuses, readRunMarkers, statusError: null };
      });
      return items;
    }).catch(error => {
      if (generation === owner && statusFlight?.promise === promise) set({ sessionStatuses: {}, statusError: errorMessage(error) });
      return null;
    });
    statusFlight = { owner, promise };
    void promise.then(() => { if (statusFlight?.promise === promise) statusFlight = null; });
    return promise;
  }

  async function readPluginCatalog(set: StoreSet): Promise<void> {
    const request = ++pluginCatalogRequest;
    try {
      const pluginCatalog = await getPluginCatalog();
      if (request !== pluginCatalogRequest) return;
      set(state => ({
        pluginCatalog,
        ...(state.errorSource === 'pluginCatalog' ? { error: null, errorSource: null } : {}),
      }));
    } catch (error) {
      if (request === pluginCatalogRequest) throw error;
    }
  }

  async function refreshProfileConfiguration(set: StoreSet): Promise<void> {
    set(state => state.profileRead.phase === 'error' ? { profileRead: reading } : state);
    const owner = executionReady;
    const profileResult = await getLlmProfiles();
    if (owner !== executionReady) return;
    const data = profileResult.data;
    if (!profileResult.ok || !Array.isArray(data?.profiles)) {
      const message = profileResult.message ?? 'llm_profiles_unavailable';
      set(state => ({
        profileRead: state.profileRead.phase === 'ready' ? ready : { phase: 'error', message },
        error: message, errorSource: 'profiles',
      }));
      return;
    }
    const profiles = data.profiles;
    const defaultProfileId = initialProfileId(
      profiles,
      data.defaultProfileId,
    );
    set((state) => {
      const summary = state.sessionId
        ? state.catalog.sessions.find((session) => session.id === state.sessionId)
        : undefined;
      return {
        profiles,
        profileRead: ready,
        connections: data.connections ?? [],
        defaultProfileId,
        selectedProfileId: state.selectedProfileId ?? summary?.profileId ?? defaultProfileId,
        ...(!state.selectedProfileId && !state.sessionId ? {
          reasoningEffortOverride: profiles.find(profile => profile.id === defaultProfileId)?.reasoningEffort ?? null,
        } : {}),
        ...(state.errorSource === 'profiles' ? { error: null, errorSource: null } : {}),
      };
    });
  }

  const store: UseBoundStore<StoreApi<LocalAgentState>> = create<LocalAgentState>((set, get) => ({
    welcomeIndex: Math.floor(Math.random() * 4),
    sessionId: null,
    draftProjectId: null,
    independentDraftSessionId: null,
    preparedFromProjectId: null,
    draftCollaborationRole: 'standard',
    selectedProfileId: null,
    reasoningEffortOverride: null,
    modelSettingsBusy: false,
    draftSubagentSettings: null,
    subagentSettingsBusy: false,
    profiles: [],
    profileRead: reading,
    connections: [],
    defaultProfileId: null,
    catalog: EMPTY_CATALOG,
    catalogStatus: 'pending',
    catalogWatchError: null,
    sessionStatuses: {},
    readRunMarkers: readStoredRuns(),
    markRunRead: (id, marker) => set(state => {
      const { projection, readRunMarkers, sessionStatuses } = state;
      if (projection?.sessionId !== id || readRunMarkers[id] === marker || runReadMarker(projection.run) !== marker) return state;
      const status = sessionStatuses[id];
      if (status?.run && status.revision > projection.revision && status.run.runId !== projection.run?.runId) return state;
      return { readRunMarkers: { ...readRunMarkers, [id]: marker } };
    }),
    statusError: null,
    pluginCatalog: EMPTY_PLUGIN_CATALOG,
    projection: null,
    contextWindowReading: null,
    rememberReadingAnchor: (id, anchor, sequence) => {
      const state = get();
      const session = state.catalog.sessions.find(entry => entry.id === id);
      if (!session || state.sessionId !== id) return;
      if (!anchor) { writePosition(id, null); return; }
      // Named navigation and reading positions refer directly to the complete timeline.
      const seq = sequence ?? state.projection?.timeline.find(row => row.timelineId === anchor.key
        || 'streamId' in row && row.streamId === anchor.key || row.kind === 'message' && row.messageId === anchor.key)?.sequence;
      if (seq !== undefined) writePosition(id, { ...anchor, sequence: seq, createdAt: session.createdAt });
    },
    childOutputs,
    retainedProjections: () => Array.from(projectionCache.values(), view => view.projection),
    observeHistory: (event, id) => {
      const previousSize = projectionCache.size;
      if (event === 'change' && id) {
        childOutputs.changed(id);
        invalidateProjection(id, true);
        for (const [key, view] of projectionCache) {
          if (view.projection.agentChildren?.some(child => child.agentSessionId === id)
            || view.projection.agentContext?.ownerSessionId === id) invalidateProjection(key, false);
        }
      } else {
        if (childOutputs.connected || event === 'closed') {
          const current = get().projection;
          if (current) needsRevalidation.add(current);
          clearProjectionCache();
        }
        observeConnection(event === 'ready');
      }
      if (projectionCache.size !== previousSize) set({});
    },
    loading: false, loadingPurpose: null,
    submitting: false, messageSubmission: null, localInputs: [],
    catalogBusy: false,
    error: null,
    errorSource: null,

    runtimeReady: true,
    initialize: async (runtimeReady) => {
      if (initialization) return await initialization;
      if (runtimeReady) {
        // A replacement Host owns a fresh read boundary and its own busy count.
        catalogs.resetHost();
        commands.resetHost();
        observeConnection(false);
        cache.resetReadQueues();
        clearProjectionCache();
        set({ profileRead: reading, runtimeReady: false, catalogBusy: false, projection: null, contextWindowReading: null, sessionStatuses: {} });
        const gate: Promise<void> = runtimeReady.then(() => {
          if (executionReady === gate) set({ runtimeReady: true });
        }, error => {
          if (executionReady === gate) set({ runtimeReady: false, error: errorMessage(error), errorSource: 'initialization' });
          throw error;
        });
        executionReady = gate;
      }
      const currentGeneration = advanceView();
      initialization = (async () => {
        const readVersion = catalogs.version;
        set({ loading: true, loadingPurpose: 'initialization', catalogStatus: 'pending', error: null, errorSource: null,
          submitting: false, messageSubmission: null, modelSettingsBusy: false, subagentSettingsBusy: false });
        try {
          // The sidebar can select a Session while its first screen is being prepared.
          await Promise.all([
            getConversationCatalog().catch((error) => {
              if (readVersion === catalogs.version) set({ catalogStatus: 'error' });
              throw error;
            }).then(async (catalog) => {
              if (readVersion !== catalogs.version) catalog = get().catalog;
              else catalogs.publish(catalog);
              if (currentGeneration === generation) {
                set({ loading: false, loadingPurpose: null });
                const restored = takeRestoredInterfaceView<{ sessionId: string | null; draftProjectId: string | null } | null>('conversation', null);
                const selectedSessionId = get().sessionId ?? restored?.sessionId;
                if (selectedSessionId && !get().projection && catalog.sessions.some(item => item.id === selectedSessionId)) await get().activateSession(selectedSessionId);
                else if (!get().sessionId && restored?.draftProjectId && catalog.projects.some(item => item.id === restored.draftProjectId)) set({ draftProjectId: restored.draftProjectId });
              }
            }),
            executionReady.then(() => readPluginCatalog(set)),
            // Both the model catalog and the conversation reader are available at Host publication.
            refreshProfileConfiguration(set),
          ]);
          const profileRead = get().profileRead;
          if (profileRead.phase === 'error') set({ error: profileRead.message, errorSource: 'profiles' });
          // A selected history entry owns its first projection read. Do not queue
          // another full read of a child-bearing session behind that activation.
          if (!get().sessionId || (currentGeneration === generation && get().projection)) void get().refresh();

        } catch (error) {
          if (currentGeneration === generation) {
            set({
              loading: false, loadingPurpose: null,
              error: errorMessage(error),
              errorSource: 'initialization',
            });
          }
        }
      })();
      try {
        await initialization;
      } finally {
        initialization = null;
      }
    },

    refreshProfiles: async () => { await refreshProfileConfiguration(set); },

    ...catalogs.actions,

    refreshPluginCatalog: async () => {
      try { await readPluginCatalog(set); }
      catch (error) { set({ error: errorMessage(error), errorSource: 'pluginCatalog' }); }
    },

    startNewSession: (projectId = null) => {
      const draftGeneration = advanceView();
      const defaults = useSettingsStore.getState();
      set({
        messageSubmission: null, localInputs: get().localInputs.filter(input => input.sessionId !== null),
        welcomeIndex: get().sessionId === null ? get().welcomeIndex : Math.floor(Math.random() * 4),
        sessionId: null,
        projection: null,
        contextWindowReading: null,
        draftProjectId: projectId,
        independentDraftSessionId:null,
        preparedFromProjectId: null,
        draftCollaborationRole: 'standard',
        draftSubagentSettings: defaults.storePath && !defaults.errorMessage ? subagentDefaults(defaults.effectiveSettings) : null,
        subagentSettingsBusy: false,
        modelSettingsBusy: false,
        selectedProfileId: get().defaultProfileId,
        reasoningEffortOverride: get().profiles.find(profile => profile.id === get().defaultProfileId)?.reasoningEffort ?? null,
        loading: false, loadingPurpose: null,
        submitting: false,
        error: null,
        errorSource: null,
      });
      if (!get().draftSubagentSettings && get().runtimeReady) void defaults.loadUserSettings().then(() => {
        const loaded = useSettingsStore.getState();
        if (generation === draftGeneration && !get().sessionId && !get().draftSubagentSettings && !loaded.errorMessage) {
          set({ draftSubagentSettings: subagentDefaults(loaded.effectiveSettings) });
        }
      });
    },

    activateSession: async (sessionId) => {
      if (openingFlight?.sessionId === sessionId && openingFlight.generation === generation) return openingFlight.promise;
      if (get().sessionId === sessionId) {
        if (get().profileRead.phase === 'error') void get().refreshProfiles();
        const current = get().projection;
        if (current?.sessionId === sessionId && !needsRevalidation.has(current)) return;
      }
      const owner = advanceView();
      const signal = viewReadController.signal;
      let summary = get().catalog.sessions.find(s => s.id === sessionId);
      if (!summary) {
        set({ loading: true, loadingPurpose: 'session', error: null, errorSource: null,
          submitting: false, messageSubmission: null, modelSettingsBusy: false, subagentSettingsBusy: false });
        const version = catalogs.version;
        try {
          const catalog = await getConversationCatalog(signal);
          if (owner !== generation) return;
          if (catalogs.version === version) {
            catalogs.publish(catalog);
          }
        } catch (error) {
          if (owner !== generation) return;
          if (catalogs.version === version) {
            set({ loading: false, loadingPurpose: null, catalogStatus: 'error', error: errorMessage(error), errorSource: 'catalog' });
            return;
          }
        }
        summary = get().catalog.sessions.find(s => s.id === sessionId);
        if (!summary) {
          set({ loading: false, loadingPurpose: null, error: 'conversation_session_not_found', errorSource: 'catalog' });
          return;
        }
      }
      const cached = projectionCache.get(sessionId);
      const status = get().sessionStatuses[sessionId];
      const readsProjection = !cached || hasLiveContent(cached.projection) || needsRevalidation.has(cached.projection)
        || Boolean(status && (status.revision > cached.projection.revision || isLiveRun(status.run)));
      if (cached && readsProjection) needsRevalidation.add(cached.projection);
      if (cached) {
        projectionCache.delete(sessionId);
        projectionCache.set(sessionId, cached);
      }
      set({
        sessionId, projection: null, contextWindowReading: null, ...cached,
        localInputs: get().localInputs.filter(input => input.sessionId !== null),
        messageSubmission: null, draftProjectId: null, independentDraftSessionId:null, preparedFromProjectId: null, draftCollaborationRole: 'standard', selectedProfileId: summary.profileId ?? get().defaultProfileId, reasoningEffortOverride: null,
        ...projectModelSettings(cached?.projection ?? null),
        submitting: false, modelSettingsBusy: false, subagentSettingsBusy: false, loading: !cached, loadingPurpose: cached ? null : 'session',
        error: null, errorSource: null,
      });
      const open = async () => {
        if (!readsProjection) {
          if (cached) agentFailures.observe(cached.projection, normalizeUiLanguage(useSettingsStore.getState().effectiveSettings['workbench.language']));
          return;
        }
        if (!get().runtimeReady) await waitForExecution(signal);
        const view = await readOnSelection(sessionId, signal);
        if (owner === generation && get().sessionId === sessionId) {
          set({ ...view, ...projectModelSettings(view.projection), loading: false, loadingPurpose: null });
        }
      };
      const flight = { sessionId, generation: owner, readsProjection, promise: open() };
      openingFlight = flight;
      try { await flight.promise; } catch (error) {
        if (owner === generation) set({ loading: false, loadingPurpose: null, error: errorMessage(error), errorSource: 'projection' });
      } finally { if (openingFlight === flight) openingFlight = null; }
    },

    prepareDraftCollaboration: async () => {
      if (draftPreparation) return draftPreparation;
      const state = get();
      const projectId = state.draftProjectId;
      if (state.sessionId || state.draftCollaborationRole !== 'planner' || state.submitting
        || state.modelSettingsBusy || state.subagentSettingsBusy) throw new Error('collaboration_project_draft_unavailable');
      const owner = beginSubmission();
      const sessionId = draftPreparationId ??= state.independentDraftSessionId ?? nextId('session');
      const signal = viewReadController.signal;
      const prepare = async () => {
        const observedAt = observationAtRead();
        const profile = state.profiles.find(item => item.id === state.selectedProfileId);
        const effort = state.reasoningEffortOverride ?? (profile?.thinking !== 'disabled' ? profile?.reasoningEffort : undefined);
        let projection = await createDraftSession(state, state.selectedProfileId, effort, sessionId);
        signal.throwIfAborted();
        if (projection.collaborationRole !== 'planner' || projection.mode === 'minimal') {
          const reply = await submitLocalAgentCommand({ schemaVersion: CONVERSATION_COMMAND_VERSION,
            type: 'session.collaboration.set', sessionId, commandId: `command:prepare:${sessionId}`, role: 'planner' });
          if (reply.status === 'rejected') throw new Error(commandRejectionMessage(reply));
          projection = await getDesktopSessionProjection(sessionId, signal);
        }
        signal.throwIfAborted();
        const view = cacheProjection(projection, observedAt, sessionId);
        set({ ...view, sessionId, draftProjectId: null, preparedFromProjectId: projectId,
          draftCollaborationRole: 'standard', draftSubagentSettings: null });
        void get().refreshCatalog();
      };
      draftPreparation = prepare().finally(() => {
        if (generation === owner) draftPreparation = null;
        endSubmission(owner);
      });
      return draftPreparation;
    },

    setCollaborationRole: async (role) => {
      const { sessionId, draftProjectId, independentDraftSessionId, submitting } = get();
      if (!sessionId) {
        if (submitting) throw new Error('collaboration_project_draft_unavailable');
        // Reserve an identity locally so setup and the first message can share one Session.
        set({ draftCollaborationRole: role, independentDraftSessionId: !draftProjectId && role==='planner'
          ? independentDraftSessionId ?? nextId('session') : independentDraftSessionId });
        return;
      }
      await submitCommandAndReconcile({
        schemaVersion: CONVERSATION_COMMAND_VERSION, type: 'session.collaboration.set',
        sessionId, commandId: nextId('command'), role,
      });
      if (get().sessionId === sessionId) set({ draftCollaborationRole: 'standard' });
    },

    setMode: async (mode) => {
      const sessionId = get().sessionId;
      if (!sessionId) throw new Error('session_not_found');
      return submitCommandAndReconcile({
        schemaVersion: CONVERSATION_COMMAND_VERSION, type: 'session.mode.set',
        sessionId, commandId: nextId('command'), mode,
      });
    },
    selectModel: async (profileId, reasoningEffortOverride, onlyFor) => {
      if (onlyFor && (!onlyFor.sessionId || onlyFor.sessionId !== get().sessionId)) return false;
      const profile = get().profiles.find(profile => profile.id === profileId && profile.enabled);
      if (!profile || (profile.thinking !== 'disabled' && connectedModelReasoningEfforts(profile, get().connections).length > 0
        && !(reasoningEffortOverride ?? profile.reasoningEffort))) return false;
      return saveModelSettings(set, get, { profileId, reasoningEffortOverride }, !onlyFor);
    },
    setSubagentSettings: async patches => {
      const { sessionId, draftSubagentSettings, subagentSettingsBusy, submitting } = get();
      if (subagentSettingsBusy || submitting) throw new Error('subagent_settings_busy');
      const defaults = useSettingsStore.getState();
      const current = sessionId ? (await freshRun(sessionId))?.subagentSettings : draftSubagentSettings ?? subagentDefaults(defaults.effectiveSettings);
      if (!current) throw new Error('session_subagent_settings_unavailable');
      const settings = decodeAgentSettings({ ...current, ...patches });
      const owner = generation;
      set({ subagentSettingsBusy: true });
      try {
        if (sessionId) {
          await submitCommandAndReconcile({ schemaVersion: CONVERSATION_COMMAND_VERSION,
            type: 'session.subagent-settings.set', sessionId, commandId: nextId('command'), settings });
          await readNewConversationDefaults(set);
        } else {
          // Only explicit fields reach the global settings port. The draft itself keeps a complete copy.
          const activation = await defaults.patchUserSettingsBatch(Object.fromEntries(
            Object.entries(patches).map(([key, value]) => [`agent.subagents.${key}`, value])));
          if (!activation) throw new Error(useSettingsStore.getState().errorMessage ?? 'subagent_defaults_save_failed');
          if (generation === owner) set({ draftSubagentSettings: settings });
        }
        const readError = useSettingsStore.getState().errorMessage;
        if (readError) throw new Error(readError);
        if (generation === owner) set({ error: null, errorSource: null });
      } catch (error) {
        if (generation === owner) set({ error: errorMessage(error), errorSource: 'command' });
        throw error;
      } finally {
        if (generation === owner) set({ subagentSettingsBusy: false });
      }
    },

    refresh: async () => {
      if (!get().runtimeReady) return;
      const { sessionId } = get();
      const refreshGeneration = generation;
      const signal = viewReadController.signal;
      if (
        projectionRefreshFlight?.sessionId === sessionId
        && projectionRefreshFlight.generation === refreshGeneration
      ) {
        return await projectionRefreshFlight.promise;
      }

      const openingAtStart = openingFlight;
      const promise = (async () => {
        try {
          const items = await observeStatuses(set, refreshGeneration, signal);
          // A cold open owns its first read; refreshing sidebar status must not wait for that transport.
          if (!sessionId || generation !== refreshGeneration || (get().loading && !get().projection)) return;
          const opening = openingAtStart ?? openingFlight;
          if (opening?.readsProjection && opening.sessionId === sessionId && opening.generation === refreshGeneration) {
            await opening.promise;
            if (generation !== refreshGeneration) return;
            const p = get().projection;
            if (p && !needsRevalidation.has(p) && p.revision >= (get().sessionStatuses[sessionId]?.revision ?? 0)) return;
          }
          const cachedView = projectionCache.get(sessionId);
          const cached = cachedView?.projection;
          const status = items?.find((item) => item.sessionId === sessionId);
          if (cached && !needsRevalidation.has(cached) && !cached.agentContext && !cached.agentChildren?.length && get().errorSource !== 'projection' && status?.revision === cached.revision && !cached.assistantDraft
            && !isLiveRun(status.run)) {
            return;
          }
          const view = await readSessionView(sessionId, signal);
          if (generation !== refreshGeneration || get().sessionId !== sessionId) return;
          set((state) => {
            const apply = state.projection !== view.projection;
            if (!apply && state.errorSource !== 'projection') return state;
            return {
              ...(apply ? view : {}),
              ...projectModelSettings(apply ? view.projection : state.projection),
              ...(state.errorSource === 'projection'
                ? { error: null, errorSource: null }
                : {}),
            };
          });
        } catch (error) {
          if (generation === refreshGeneration && get().sessionId === sessionId) {
            set({ error: errorMessage(error), errorSource: 'projection' });
          }
        }
      })();
      projectionRefreshFlight = { sessionId, generation: refreshGeneration, promise };
      try {
        await promise;
      } finally {
        if (projectionRefreshFlight?.promise === promise) projectionRefreshFlight = null;
      }
    },

    sendMessage: async (
      text,
      filesystemPaths = [],
      pluginSelections = [],
      pastedTexts = [],
      onSessionCreated,
      pastedImages = [],
      planMode,
      retained = {},
    ) => {
      const trimmed = text.trim();
      const inputError = !trimmed && !pastedTexts.length && !pastedImages.length && !filesystemPaths.length && !retained.filesystemReferences?.length
        ? 'message_empty'
        : null;
      if (inputError) {
        set({ error: inputError, errorSource: 'command' });
        throw new Error(inputError);
      }
      return await submitNewRun(
        'message.submit',
        text,
        filesystemPaths,
        pluginSelections,
        pastedTexts,
        onSessionCreated,
        pastedImages,
        planMode,
        retained,
      );
    },

    focusContext: async (
      task,
      filesystemPaths = [],
      pluginSelections = [],
      pastedTexts = [],
      onSessionCreated,
      pastedImages = [],
      retained = {},
    ) => {
      if (!task.trim()) throw new Error('context_focus_task_empty');
      const { projection } = get();
      if (projection?.pendingPlan || projection?.pendingApproval || projection?.pendingInteraction) {
        throw new Error('context_focus_run_waiting');
      }
      return await submitNewRun(
        'context.focus',
        task,
        filesystemPaths,
        pluginSelections,
        pastedTexts,
        onSessionCreated,
        pastedImages,
        undefined,
        retained,
      );
    },

    continueRun: (sessionId, runId, text) => submitNewRun('message.submit', text, [], [], [], undefined, [], undefined,
      { afterRun: { sessionId, runId } }),

    ...createDecisionActions(access, commands),

    clearError: () => set({ error: null, errorSource: null }),
    clearInputError: submissionId => {
      const source = get().errorSource;
      if (submissionId && typeof source === 'object' && source?.kind === 'input' && source.submissionId === submissionId) {
        set({ error: null, errorSource: null });
      }
    },
  }));

  // An explicit edit on an existing Session publishes the whole tuple through the Host command.
  // Read both preference owners; never write a second time or change the currently displayed Session.
  async function readNewConversationDefaults(set: StoreSet): Promise<void> {
    const [models] = await Promise.all([getLlmProfiles(), useSettingsStore.getState().loadUserSettings()]);
    if (!models.ok || !models.data) throw new Error(models.message ?? models.error ?? 'llm_profiles_unavailable');
    set({ profiles: models.data.profiles, defaultProfileId: models.data.defaultProfileId ?? null });
    const error = useSettingsStore.getState().errorMessage;
    if (error) throw new Error(error);
  }

  async function saveModelSettings(set: StoreSet, get: StoreGet, settings: SessionModelSettings, remember = true): Promise<boolean> {
    if (get().modelSettingsBusy) return false;
    const sessionId = get().sessionId;
    const settingsGeneration = generation;
    set({ modelSettingsBusy: true });
    try {
      if (sessionId) {
        await submitCommandAndReconcile({
          schemaVersion: CONVERSATION_COMMAND_VERSION, type: 'session.model-settings.set',
          sessionId, commandId: nextId('command'), settings,
          ...(!remember && {rememberAsDefault:false}),
        });
        if (remember) await readNewConversationDefaults(set);
        return generation === settingsGeneration;
      }
      const profile = get().profiles.find(item => item.id === settings.profileId);
      if (!profile) throw new Error('llm_profile_unavailable');
      const remembered = { ...profile, reasoningEffort: profile.thinking === 'disabled'
        ? undefined : settings.reasoningEffortOverride ?? profile.reasoningEffort };
      const saved = await patchLlmProfiles({ profile: remembered, defaultProfileId: profile.id });
      if (!saved.ok || !saved.data) throw new Error(saved.message ?? saved.error ?? 'reasoning_preference_save_failed');
      set({ profiles: saved.data.profiles, defaultProfileId: saved.data.defaultProfileId ?? null });
      if (!sessionId && generation === settingsGeneration && !get().sessionId) {
        set({ selectedProfileId: settings.profileId, reasoningEffortOverride: settings.reasoningEffortOverride,
          error: null, errorSource: null });
      }
      return generation === settingsGeneration;
    } catch (error) {
      if (generation === settingsGeneration && get().sessionId === sessionId) set({ error: errorMessage(error), errorSource: 'command' });
      return false;
    } finally {
      if (generation === settingsGeneration) set({ modelSettingsBusy: false });
    }
  }

  store.subscribe((state, previous) => {
    if (state.readRunMarkers !== previous.readRunMarkers) storeReadRuns(state.readRunMarkers);
    if (previous.sessionId && state.sessionId !== previous.sessionId) {
      for (const event of uiEvents.snapshot()) {
        if (event.sessionId === previous.sessionId && event.key.startsWith('agent-failure:')) uiEvents.dismiss(event.id);
      }
    }
    if (previous.sessionId && state.sessionId !== previous.sessionId && childOutputs.connected) {
      // A change can precede the click that cancels its foreground refresh.
      const left = projectionCache.get(previous.sessionId)?.projection;
      if (left && hasLiveContent(left) && needsRevalidation.has(left)) queueHiddenChange(previous.sessionId);
    }
    if (state.projection !== previous.projection || state.localInputs !== previous.localInputs) {
      const localInputs = stillLocal(state.localInputs, state.projection);
      if (localInputs !== state.localInputs) store.setState({ localInputs });
    }
    catalogs.observeCatalog(state, previous);
    cache.observeMeasurement(state, previous);
  });
  return store;
}

export const useLocalAgentStore = createLocalAgentStore();
