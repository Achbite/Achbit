import type { ConversationCatalog, SessionProjection } from '@achbit/protocol';
import {
  attachConversationDirectoryIndex,
  createConversationProject as createProjectRequest,
  detachConversationDirectoryIndex,
  deleteConversationProject as deleteProjectRequest,
  deleteConversationSession as deleteSessionRequest,
  getConversationCatalog,
  watchConversationCatalog,
  getConversationCatalogManagement,
  updateConversationProject as updateProjectRequest,
  updateConversationSession as updateSessionRequest,
} from '../../services/localAgentApi';
import type { LocalAgentState, StoreAccess } from './types';
import { requiredSession, errorMessage } from './selectors';
import type { ProjectionCache } from './projectionCache';
import { retainReadRuns } from '../readRunMarkers';

interface CatalogOwner extends StoreAccess {
  subscribe(listener: (state: LocalAgentState, previous: LocalAgentState) => void): () => void;
  advanceView(): number;
  currentGeneration(): number;
  retireCommands(id: string): void;
  reconcileProject(id: string): Promise<void>;
}

type CatalogActions = Pick<LocalAgentState,
  | 'watchCatalog' | 'retryCatalogWatch' | 'refreshCatalog'
  | 'attachSessionDirectory' | 'detachSessionDirectory' | 'createProject'
  | 'updateProject' | 'addProjectWorkspace' | 'removeProjectWorkspace'
  | 'getProjectWorkspacePaths' | 'deleteProject' | 'updateSession'
  | 'deleteSession'
>;

/** Only this window's Host can publish a catalog, dismiss busy or retry its subscription. */
export function createCatalog(store: CatalogOwner, cache: ProjectionCache) {
  const { getState: get, setState: set, advanceView } = store;
  const { cacheProjection, observationAtRead } = cache;
  function retireSession(id: string) {
    cache.retireSession(id);
    store.retireCommands(id);
  }
  let retryCatalogObservation: (() => void) | null = null;
  let catalogVersion = 0;
  let catalogActivity = { operations: 0, writes: 0 };
  let deletionSelection: ConversationCatalog['sessions'][number] | undefined;

  function beginCatalogOperation() {
    const owner = catalogActivity;
    if (++owner.operations === 1) set({ catalogBusy: true, error: null, errorSource: null });
    return owner;
  }

  function endCatalogOperation(owner: typeof catalogActivity) {
    if (--owner.operations === 0 && owner === catalogActivity) set({ catalogBusy: false });
  }

  async function changeDirectory(operation: (id: string) => Promise<SessionProjection>) {
    const sessionId = requiredSession(get());
    const generation = store.currentGeneration();
    const owner = beginCatalogOperation();
    try {
      const observedAt = observationAtRead();
      const projection = await operation(sessionId);
      if (owner !== catalogActivity) throw new Error('host_instance_replaced');
      if (store.currentGeneration() !== generation || get().sessionId !== sessionId) throw new Error('conversation_session_changed');
      set(cacheProjection(projection, observedAt));
    } catch (error) {
      if (owner === catalogActivity && store.currentGeneration() === generation) {
        set({ error: errorMessage(error), errorSource: 'operation' });
      }
      throw error;
    } finally {
      endCatalogOperation(owner);
    }
  }

  async function mutateCatalog(
    operation: () => Promise<ConversationCatalog>,
    purpose?: 'createProject',
  ): Promise<void> {
    const version = catalogVersion;
    const owner = beginCatalogOperation();
    owner.writes++;
    let catalog: ConversationCatalog | undefined;
    try {
      catalog = await operation();
    } catch (error) {
      if (owner === catalogActivity) set({ error: errorMessage(error), errorSource: 'operation' });
      throw error;
    } finally {
      try {
        owner.writes--;
        if (owner === catalogActivity) {
          // Full snapshots carry no commit order. Read back after overlapping writes
          // or an uncertain receipt, without repeating the mutation.
          const crossedAnotherResult = version !== catalogVersion;
          catalogVersion++;
          if (owner.writes === 0 && catalog && !crossedAnotherResult) set({ catalog, catalogStatus: 'ready' });
          else if (owner.writes === 0 || (catalog && purpose === 'createProject')) await get().refreshCatalog();
        }
      } finally {
        endCatalogOperation(owner);
      }
    }
    if (owner !== catalogActivity) throw new Error('host_instance_replaced');
  }

  async function withProjectWorkspaces<T>(
    projectId: string,
    action: (paths: Awaited<ReturnType<LocalAgentState['getProjectWorkspacePaths']>>) => T | Promise<T>,
  ): Promise<T> {
    const owner = catalogActivity;
    const selected = get().catalog.projects.find(project => project.id === projectId);
    if (!selected) throw new Error('conversation_project_not_found');
    const management = await getConversationCatalogManagement();
    if (owner !== catalogActivity) throw new Error('host_instance_replaced');
    const project = management.projects.find(candidate => candidate.id === projectId);
    if (!project) throw new Error('conversation_project_not_found');
    const current = get().catalog.projects.find(candidate => candidate.id === projectId);
    if (current?.createdAt !== selected.createdAt || project.createdAt !== selected.createdAt) {
      throw new Error('conversation_project_changed');
    }
    const paths = project.workspaceBindings.map(({ workspaceId }) => {
      const record = management.workspaces.find(workspace => workspace.workspaceId === workspaceId);
      if (!record) throw new Error('conversation_workspace_record_missing');
      return { workspaceId, displayName: record.displayName, canonicalRoot: record.canonicalRoot };
    });
    return action(paths);
  }

  function requiredSummary(catalog: ConversationCatalog, sessionId: string) {
    const summary = catalog.sessions.find((session) => session.id === sessionId);
    if (!summary) throw new Error('conversation_session_not_found');
    return summary;
  }

  function resetHost() {
    catalogVersion++;
    catalogActivity = { operations: 0, writes: 0 };
    deletionSelection = undefined;
  }

  function publish(catalog: ConversationCatalog) {
    catalogVersion++;
    set({ catalog, catalogStatus: 'ready' });
  }

  function observeCatalog(state: LocalAgentState, previous: LocalAgentState) {
    if (state.sessionId !== previous.sessionId) deletionSelection = undefined;
    if (state.catalog !== previous.catalog) {
      // A catalog title change is not a new Session; deletion/recreation is. Its former
      // monotone sidebar revision cannot impose a minimum on a new incarnation either.
      const now = new Map(state.catalog.sessions.map(s => [s.id, s.createdAt]));
      const retired = new Set<string>();
      let remaining: LocalAgentState['sessionStatuses'] | undefined;
      for (const before of previous.catalog.sessions) {
        const id = before.id;
        if (now.has(id) && now.get(id) === before.createdAt) continue;
        retired.add(id);
        retireSession(id);
        if (get().sessionId === id) {
          if (!now.has(id) && deletionSelection?.id === id && deletionSelection.createdAt === before.createdAt) {
            const project = state.catalog.projects.find(item => item.id === before.projectId);
            get().startNewSession(project?.id);
            if (state.errorSource === 'operation') set({ error: state.error, errorSource: 'operation' });
          } else {
            advanceView();
            set({ projection: null, contextWindowReading: null, loading: false, loadingPurpose: null,
              submitting: false, messageSubmission: null, modelSettingsBusy: false, subagentSettingsBusy: false,
              error: 'conversation_session_not_found', errorSource: 'projection' });
          }
        }
        if (state.sessionStatuses[id]) {
          remaining ??= { ...state.sessionStatuses }; delete remaining[id];
        }
      }
      if (!catalogActivity.writes) deletionSelection = undefined;
      if (retired.size) {
        const { localInputs: inputs, readRunMarkers } = get();
        // An absent row may be archived. A new creation time confirms a different Session.
        const reads = retainReadRuns(readRunMarkers, id => !retired.has(id) || !now.has(id));
        if (reads !== readRunMarkers) set({ readRunMarkers: reads });
        const localInputs = inputs.filter(input => input.sessionId === null || !retired.has(input.sessionId));
        if (inputs.length !== localInputs.length) set({ localInputs });
      }
      if (remaining) set({ sessionStatuses: remaining });
    }
  }

  const actions: CatalogActions = {
    watchCatalog: () => {
      const connect = () => {
        const controller = new AbortController();
        let dirty = false, reading = false;
        const refreshChangedCatalog = async () => {
          if (reading || controller.signal.aborted || get().catalogBusy) return;
          reading = true;
          try {
            while (dirty && !controller.signal.aborted && !get().catalogBusy) {
              dirty = false;
              const readVersion = catalogVersion;
              try {
                const catalog = await getConversationCatalog(controller.signal);
                if (controller.signal.aborted) break;
                if (readVersion !== catalogVersion || get().catalogBusy) { dirty = true; continue; }
                catalogVersion += 1;
                set((state) => ({ catalog, catalogStatus: 'ready',
                  ...(state.errorSource === 'catalog' ? { error: null, errorSource: null } : {}) }));
              } catch (error) {
                if (controller.signal.aborted) return;
                if (readVersion !== catalogVersion || get().catalogBusy) { dirty = true; continue; }
                set({ catalogStatus: 'error', error: errorMessage(error), errorSource: 'catalog' });
              }
            }
          } finally { reading = false; }
        };
        const unsubscribe = store.subscribe((state, previous) => {
          if (previous.catalogBusy && !state.catalogBusy && dirty) void refreshChangedCatalog();
        });
        void watchConversationCatalog(controller.signal, () => {
          set({ catalogWatchError: null });
          dirty = true;
          void refreshChangedCatalog();
        }).catch(error => {
          if (!controller.signal.aborted) set({ catalogWatchError: errorMessage(error) });
        });
        return () => { controller.abort(); unsubscribe(); };
      };
      let dispose = connect();
      const retry = () => { dispose(); dispose = connect(); };
      retryCatalogObservation = retry;
      return () => {
        dispose();
        if (retryCatalogObservation === retry) retryCatalogObservation = null;
      };
    },

    retryCatalogWatch: () => { retryCatalogObservation?.(); },

    refreshCatalog: async () => {
      const readVersion = catalogVersion;
      try {
        const catalog = await getConversationCatalog();
        if (readVersion !== catalogVersion) return;
        catalogVersion += 1;
        set((state) => ({
          catalog,
          catalogStatus: 'ready',
          ...(state.errorSource === 'catalog' ? { error: null, errorSource: null } : {}),
        }));
      } catch (error) {
        if (readVersion !== catalogVersion) return;
        const state = get();
        if (state.catalogBusy && state.errorSource === 'operation') {
          set({ catalogStatus: 'error', error: `${state.error}\nconversation_catalog_refresh_failed:${errorMessage(error)}` });
        } else set({ catalogStatus: 'error', error: errorMessage(error), errorSource: 'catalog' });
      }
    },

    attachSessionDirectory: async (canonicalRoot) => {
      await changeDirectory(id => attachConversationDirectoryIndex(id, canonicalRoot));
    },

    detachSessionDirectory: async (workspaceId) => {
      await changeDirectory(id => detachConversationDirectoryIndex(id, workspaceId));
    },

    createProject: async (title, workspacePaths = []) => {
      // Folder selection looks up the new project immediately, even during another write.
      await mutateCatalog(() => createProjectRequest({ title, workspacePaths }), 'createProject');
    },

    updateProject: async (projectId, input) => {
      const owner = catalogActivity;
      let failure: unknown;
      try { await mutateCatalog(() => updateProjectRequest(projectId, input)); }
      catch (error) { failure = error; }
      if (owner !== catalogActivity) throw failure ?? new Error('host_instance_replaced');
      const sessionId = get().sessionId;
      if (input.workspacePaths !== undefined && sessionId
        && get().catalog.sessions.some(session => session.id === sessionId && session.projectId === projectId)) {
        const generation = store.currentGeneration();
        try { await store.reconcileProject(sessionId); }
        catch (error) {
          const message = `${failure ? `${errorMessage(failure)}; ` : ''}conversation_projection_reconcile_failed:${errorMessage(error)}`;
          if (generation === store.currentGeneration()) set({ error: message, errorSource: 'operation' });
          throw new Error(message);
        }
      }
      if (failure) throw failure;
    },

    addProjectWorkspace: (projectId, canonicalRoot) => withProjectWorkspaces(projectId, paths => {
      const roots = paths.map(path => path.canonicalRoot);
      if (!roots.includes(canonicalRoot)) roots.push(canonicalRoot);
      return get().updateProject(projectId, { workspacePaths: roots });
    }),

    removeProjectWorkspace: (projectId, workspaceId) => withProjectWorkspaces(projectId, paths => {
      const roots = paths.filter(path => path.workspaceId !== workspaceId).map(path => path.canonicalRoot);
      return get().updateProject(projectId, { workspacePaths: roots });
    }),

    getProjectWorkspacePaths: projectId => withProjectWorkspaces(projectId, paths => paths),

    deleteProject: async (projectId, allowHistorySharing) => {
      await mutateCatalog(() => deleteProjectRequest(projectId, undefined, allowHistorySharing));
      if (get().draftProjectId === projectId) get().startNewSession(null);
    },

    updateSession: async (sessionId, input) => {
      requiredSummary(get().catalog, sessionId);
      await mutateCatalog(() => updateSessionRequest(sessionId, input));
    },

    deleteSession: async (sessionId, source, inactivePreview) => {
      // Archived conversations deliberately do not appear in the sidebar catalog.
      const { catalog, sessionId: selected } = get();
      if (source === 'retryCleanup') {
        if (!catalog.deletionFailures?.some(item => item.sessionId === sessionId)) {
          throw new Error('session_delete_retry_unavailable');
        }
      } else {
        if (source !== 'archived') requiredSummary(catalog, sessionId);
        deletionSelection = catalog.sessions.find(item => item.id === selected);
      }
      await mutateCatalog(() => deleteSessionRequest(sessionId, undefined,
        source === 'retryCleanup' ? undefined : inactivePreview, source === 'archived' ? undefined : source));
      const listed = get().catalog.sessions.find(item => item.id === sessionId);
      if (listed && listed.createdAt !== catalog.sessions.find(item => item.id === sessionId)?.createdAt) return;
      set(state => Object.hasOwn(state.readRunMarkers, sessionId)
        ? { readRunMarkers: retainReadRuns(state.readRunMarkers, id => id !== sessionId) } : state);
      // Listed sessions (including removed family members) retire together on publication.
      if (source !== 'archived' || listed) return;
      retireSession(sessionId);
      set(state => ({ localInputs: state.localInputs.filter(input => input.sessionId !== sessionId) }));
      if (get().sessionId === sessionId) get().startNewSession();
    },
  };

  return { actions, resetHost, observeCatalog, publish, get version() { return catalogVersion; } };
}
