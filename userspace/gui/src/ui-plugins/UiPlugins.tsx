import { uiPluginText } from '../pluginLocalization';
import { completePluginInput, pluginHistorySource } from './activityInput';
import { useHistoryDetail } from '../components/local-agent/useHistoryDetail';
import { t } from '../i18n';
import { watchUserSettings, reportUiPlugins } from '../services/pluginManagement';
import { useLocalAgentStore } from '../state/localAgentStore';
import React, {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from 'react';
import { createPortal } from 'react-dom';
import { builtinRegionsPath, type UiSettingsContributionSlot } from './slots';
import { withBuiltinRegions } from './builtins';
import { useSettingsStore } from '../state/settingsStore';
import { createPluginScope, errorText, UiPluginRuntime, type UiPluginEntry } from './runtime';
import { decodePluginSources, reconnectPluginStream, watchUiPlugins } from './source';
import type {
  UiPluginInput,
  UiPluginModule,
  UiPluginSlot,
  UiPluginView,
  UiViewActions,
} from './types';
import { queryModelUsage, startModelAuth, getModelAuth, cancelModelAuth, logoutModelConnection, getModelQuota } from '../services/apiClient';
import type { ApiResponse } from '@achbit/protocol';
import { useUiOwner } from '../ui-ownership/useUiOwner';
import './uiPlugins.css';
function result<T>(response: ApiResponse<T>): T {
  if (!response.ok || response.data === undefined) throw new Error(response.message ?? response.error ?? 'Empty response');
  return response.data;
}


function insertStyle(css: string): () => void {
  const style = document.createElement('style');
  style.dataset.achbitUiPlugin = '';
  style.textContent = css;
  document.head.append(style);
  return () => style.remove();
}

async function importUiModule(source: string): Promise<UiPluginModule> {
  const url = URL.createObjectURL(new Blob([source], { type: 'text/javascript' }));
  try {
    return (await import(/* @vite-ignore */ url)).default;
  } finally {
    URL.revokeObjectURL(url);
  }
}

interface RuntimeContext {
  runtime: UiPluginRuntime;
  connectionError: string | null;
  refresh(path?: string): void;
  watchHost(signal: AbortSignal): Promise<void>;
}
const Context = createContext<RuntimeContext | null>(null);
const EMPTY: readonly UiPluginEntry[] = [];
const emptySnapshot = () => EMPTY;
const noSubscription = () => () => {};

export function UiPluginsProvider({ children }: { children: React.ReactNode }) {
  const encoded = String(
    useSettingsStore((state) => state.effectiveSettings['workbench.uiPlugins']) ?? '[]',
  );
  const usageEnabled = useSettingsStore(state => state.effectiveSettings['gui.usageWidget.enabled']) !== false;
  const runtime = useMemo(() => new UiPluginRuntime(importUiModule, insertStyle), []);
  const [connectionError, setConnectionError] = useState<string | null>(null);
  const [settingsError, setSettingsError] = useState<string | null>(null);
  const [watchError, setWatchError] = useState<string | null>(null);
  const [revision, setRevision] = useState(0);
  const watchHost = useCallback((signal: AbortSignal) => reconnectPluginStream(signal, async connected => {
    const attempt = new AbortController();
    const lease = AbortSignal.any([signal, attempt.signal]);
    const clientId = crypto.randomUUID();
    let ready = false;
    let pending = Promise.resolve();
    const publish = () => {
      const entries = runtime.getSnapshot();
      pending = pending.then(() => lease.aborted ? undefined : reportUiPlugins(clientId, entries, lease));
      return pending;
    };
    const unsubscribe = runtime.subscribe(() => {
      if (ready) void publish().catch(error => attempt.abort(error));
    });
    try {
      await watchUserSettings(clientId, lease, async () => {
        await useSettingsStore.getState().loadUserSettings();
        const error = useSettingsStore.getState().errorMessage;
        if (error) throw new Error(error);
        if (lease.aborted) return;
        await useLocalAgentStore.getState().refreshPluginCatalog();
        ready = true;
        await publish();
        connected();
      });
      if (attempt.signal.aborted) throw attempt.signal.reason;
    } catch (error) {
      throw attempt.signal.aborted ? attempt.signal.reason : error;
    } finally { unsubscribe(); attempt.abort(); }
  }, setSettingsError), [runtime, revision]);
  const refresh = useCallback(
    (path?: string) => {
      if (path)
        void runtime
          .retry(path)
          .catch((error) => setConnectionError(errorText(error)));
      else setRevision((value) => value + 1);
    },
    [runtime],
  );
  useEffect(() => {
    const controller = new AbortController();
    setConnectionError(null);
    setWatchError(null);
    try {
      const sources = decodePluginSources(encoded);
      const reportCurrentError = (error: unknown) => {
        if (!controller.signal.aborted) setConnectionError(errorText(error));
      };
      void runtime.select([...sources, { path: builtinRegionsPath, enabled: true }, { path: 'builtin:usage', enabled: usageEnabled }]).catch(reportCurrentError);
      if (sources.length === 0) {
        void runtime.replace(withBuiltinRegions([], usageEnabled)).catch(reportCurrentError);
      } else {
        void watchUiPlugins(sources, controller.signal, (files) => {
          if (!controller.signal.aborted) void runtime.replace(withBuiltinRegions(files, usageEnabled)).catch(reportCurrentError);
        }, error => { if (!controller.signal.aborted) setWatchError(error); }).catch(reportCurrentError);
      }
    } catch (error) {
      setConnectionError(errorText(error));
      void runtime.dispose().catch((error) => setConnectionError(errorText(error)));
    }
    return () => controller.abort();
  }, [encoded, revision, runtime, usageEnabled]);
  useEffect(
    () => () => {
      void runtime.dispose().catch(console.error);
    },
    [runtime],
  );
  return (
    <Context.Provider
      value={useMemo(
        () => ({ runtime, connectionError: settingsError ?? watchError ?? connectionError, refresh, watchHost }),
        [runtime, settingsError, watchError, connectionError, refresh, watchHost],
      )}
    >
      {children}
    </Context.Provider>
  );
}

export function useUiPlugins() {
  const context = useContext(Context);
  const entries = useSyncExternalStore(
    context?.runtime.subscribe ?? noSubscription,
    context?.runtime.getSnapshot ?? emptySnapshot,
    emptySnapshot,
  );
  return { entries, connectionError: context?.connectionError ?? null, refresh: context?.refresh, watchHost: context?.watchHost };
}

/** Only this mount is replaced. The React owner retains the draft, scroll and conversation. */
export function UiPluginSlotView({
  slot,
  input: requestedInput,
  children,
  pluginPath,
  onConnectionChanged,
  regions,
  actions,
  debugActions,
}: {
  slot: Exclude<UiPluginSlot, 'theme'>;
  input: UiPluginInput;
  children: React.ReactNode;
  pluginPath?: string;
  onConnectionChanged?(): Promise<void>;
  regions?: Record<string, React.ReactNode>;
  actions?: UiViewActions;
  debugActions?: import('../debug/registry').DebugActionStates;
}) {
  const context = useContext(Context);
  const { entries } = useUiPlugins();
  const entry = entries.find(
    (candidate) => candidate.status !== 'disabled' && candidate.manifest?.slots.includes(slot)
      && (!pluginPath || candidate.path === pluginPath)
      && (slot !== 'tool.result' || (requestedInput.kind === 'tool.result' && candidate.manifest.toolId === requestedInput.toolId))
      && (slot !== 'settings.connection.detail' || !candidate.manifest.adapterId || (requestedInput.kind === 'settings.connection' && candidate.manifest.adapterId === requestedInput.connection.adapterId)),
  );
  const installedRenderer = entry?.renderers.get(slot);
  // Legacy activity renderers can read any completed output synchronously. Share
  // a single complete snapshot only when such an installed renderer actually mounts.
  const source = installedRenderer && entry?.path !== builtinRegionsPath ? pluginHistorySource(requestedInput) : undefined;
  const full = useHistoryDetail(source);
  const compatible = useMemo(() => {
    if (!full.value) return { input: requestedInput };
    try { return { input: completePluginInput(requestedInput, full.value) }; }
    catch (error) { return { input: requestedInput, error: errorText(error) }; }
  }, [requestedInput, full.value]);
  const input = compatible.input;
  const pendingHistory = source && (!full.value || compatible.error);
  const renderer = pendingHistory ? undefined : installedRenderer;
  const container = useRef<HTMLDivElement>(null);
  const fallback = useRef<HTMLDivElement>(null);
  const mounted = useRef<UiPluginView | null>(null);
  const connectionChanged = useRef(onConnectionChanged); connectionChanged.current = onConnectionChanged;
  const latestInput = useRef(input);
  latestInput.current = input;
  const liveActions = useRef(actions); liveActions.current = actions;
  const liveDebugActions = useRef(debugActions); liveDebugActions.current = debugActions;
  const identity = useUiOwner(`region.${slot}`, {
    slot, pluginId: entry?.manifest?.id ?? null,
    read: () => latestInput.current,
    actions: () => (liveActions.current ?? {}) as Record<string, (...args: never[]) => unknown>,
    actionStates: () => liveDebugActions.current ?? {},
  });
  const debugId = identity.instanceId;
  const names = Object.keys(regions ?? {}).join('|');
  const regionHosts = useMemo(() => Object.fromEntries(context && typeof document !== 'undefined' && names ? names.split('|').map(name => {
    const host = document.createElement('div'); host.style.display = 'contents'; host.dataset.uiRegion = name;
    for (const [key, value] of Object.entries(identity.part(`region.${name}`))) host.setAttribute(key, value);
    return [name, host];
  }) : []), [names, debugId, slot]);
  const portals = Object.entries(regions ?? {}).flatMap(([name, child]) => regionHosts[name] ? [createPortal(child, regionHosts[name], name)] : []);
  const positions = useRef<Array<{ element: HTMLElement; top: number; left: number }>>([]);
  const retiredView = useRef<Promise<void>>(Promise.resolve());
  // Retire the old view's sign-out callback with the sign-in it was shown.
  const subscriptionBinding = input.kind === 'settings.connection' && entry?.manifest?.capabilities?.includes('connection.auth')
    ? input.connection.subscriptionBinding : undefined;
  useLayoutEffect(() => {
    // The portals keep their React identity through loading, failure and owner replacement.
    const home = fallback.current;
    if (home) for (const host of Object.values(regionHosts)) {
      if (host.parentNode !== home) home.append(host);
    }
    const root = container.current;
    if (!root || !entry || !renderer || !context) return;
    const scope = createPluginScope(insertStyle, (error) => context.runtime.report(entry, error));
    const previousView = retiredView.current;
    let disposal: Promise<void> | undefined;
    const dispose = () => {
      scope.abort();
      if (!disposal) {
        disposal = previousView.then(() => scope.dispose());
        // The retiring owner receives its error. Later views only wait for its cleanup to finish.
        retiredView.current = disposal.catch(() => {});
      }
      return disposal;
    };
    const detach = context.runtime.attachView(entry, dispose);
    const mount = async () => {
      // StrictMode and hot updates must finish the old view's effects before reusing its container.
      await previousView;
      if (scope.signal.aborted) return;
      try {
        const value = latestInput.current;
        const authFlows = new Set<string>();
        scope.onDispose(async () => { await Promise.all([...authFlows].map(async id => { result(await cancelModelAuth(id)); })); authFlows.clear(); });
        const requireFlow = (id: string) => { if (!authFlows.has(id)) throw new Error('Auth flow is outside this view scope.'); };
        const viewScope = {
          ...scope,
          ...((slot.startsWith('settings.') || slot === 'usage.widget') && entry.manifest?.capabilities?.includes('usage.read') ? {
            usage: { query: async (query: import('@achbit/protocol').UsageQuery, signal: AbortSignal) => result(await queryModelUsage(query, AbortSignal.any([scope.signal, signal]))) },
          } : {}),
          ...(slot === 'usage.widget' && entry.manifest?.capabilities?.includes('quota.read') ? {
            quota: { read: async (signal: AbortSignal) => {
              const current = latestInput.current;
              if (current.kind !== 'usage.widget' || !current.connection) throw new Error('No connection selected.');
              return result(await getModelQuota(current.connection.id, AbortSignal.any([scope.signal, signal])));
            } },
          } : {}),
          actions: Object.fromEntries(Object.keys(liveActions.current ?? {}).map(name => [name, (...args: unknown[]) => {
            if (scope.signal.aborted) throw new Error('View disposed.');
            const action = liveActions.current?.[name as keyof UiViewActions] as ((...args: unknown[]) => unknown) | undefined;
            if (!action) throw new Error('View action unavailable.');
            return action(...args);
          }])),
          regions: { mount: (name: string, target: HTMLElement) => {
            const host = regionHosts[name];
            if (!host || (target !== root && !root.contains(target))) throw new Error('Invalid UI region mount.');
            target.append(host);
          } },
          ...(slot === 'settings.connection.detail' && value.kind === 'settings.connection' && entry.manifest?.capabilities?.includes('connection.auth') ? {
            connection: {
              startLogin: async (method: 'browser' | 'deviceCode') => {
                if (scope.signal.aborted) throw new Error('View disposed.');
                const flow = result(await startModelAuth(value.connection.id, method));
                if (scope.signal.aborted) { result(await cancelModelAuth(flow.id)); throw new Error('View disposed.'); }
                authFlows.add(flow.id); return flow;
              },
              readLogin: async (id: string, signal: AbortSignal) => {
                requireFlow(id); const flow = result(await getModelAuth(id, AbortSignal.any([scope.signal, signal])));
                if (flow.status !== 'pending') { authFlows.delete(id); if (flow.status === 'complete') await connectionChanged.current?.(); }
                return flow;
              },
              cancelLogin: async (id: string) => { requireFlow(id); const flow = result(await cancelModelAuth(id)); authFlows.delete(id); return flow; },
              logout: async () => {
                if (scope.signal.aborted) throw new Error('View disposed.');
                const response = await logoutModelConnection(value.connection);
                if (response.ok || response.error === 'subscription_binding_changed') await connectionChanged.current?.();
                result(response);
              },
              readQuota: async (signal: AbortSignal) => result(await getModelQuota(value.connection.id, AbortSignal.any([scope.signal, signal]))),
            },
          } : {}),
        };
        const diagnostics = window.__ACHBIT_DEBUG_UI__;
        const debugStartedAt = diagnostics ? performance.now() : 0;
        try {
          const view = renderer(root, value, viewScope);
          if (!view || typeof view.update !== 'function' || typeof view.dispose !== 'function')
            throw new Error('UI renderer must return update and dispose functions.');
          scope.onDispose(() => view.dispose());
          mounted.current = view;
          // A successful replacement may deliberately omit a named child.
          if (home) for (const host of Object.values(regionHosts)) {
            if (host.parentNode === home) host.remove();
          }
        } catch (error) {
          diagnostics?.measure(debugId, 'plugin.mount', debugStartedAt, 'failed');
          throw error;
        }
        diagnostics?.measure(debugId, 'plugin.mount', debugStartedAt, 'completed');
        for (const position of positions.current) {
          position.element.scrollTop = position.top;
          position.element.scrollLeft = position.left;
        }
        positions.current = [];
      } catch (error) {
        void dispose().catch(console.error).finally(detach);
        root.replaceChildren();
        context.runtime.report(entry, error);
      }
    };
    void mount().catch(error => context.runtime.report(entry, error));
    return () => {
      positions.current = [];
      for (let element = root.parentElement; element; element = element.parentElement) {
        if (
          element.scrollHeight > element.clientHeight ||
          element.scrollWidth > element.clientWidth
        )
          positions.current.push({ element, top: element.scrollTop, left: element.scrollLeft });
      }
      mounted.current = null;
      void dispose()
        .catch((error) => context.runtime.report(entry, error))
        .finally(detach);
      root.replaceChildren();
    };
  }, [entry?.generation, renderer, context?.runtime, regionHosts, subscriptionBinding]);

  useLayoutEffect(() => {
    if (!mounted.current || !entry || !context) return;
    const diagnostics = window.__ACHBIT_DEBUG_UI__;
    const debugStartedAt = diagnostics ? performance.now() : 0;
    try {
      mounted.current.update(input);
      diagnostics?.measure(debugId, 'plugin.update', debugStartedAt, 'completed');
    } catch (error) {
      diagnostics?.measure(debugId, 'plugin.update', debugStartedAt, 'failed');
      context.runtime.report(entry, error);
    }
  }, [input, entry, context?.runtime]);

  const hasPortalHosts = Object.keys(regionHosts).length > 0;
  const localized = input.locale === 'zh-CN' ? 'zh-CN' : 'en-US';
  const historyError = pendingHistory && (full.error ?? compatible.error);
  return <>
    {hasPortalHosts && <div key="host-fallback" ref={fallback} style={{ display: 'contents' }} />}
    {renderer && entry && <div key={'renderer:' + entry.generation}
      {...identity.part('renderer')} className="ui-plugin-view" data-ui-plugin={entry.manifest?.id}
      data-ui-generation={entry.generation} ref={container} />}
    {!renderer && <>{children}{!hasPortalHosts && Object.values(regions ?? {})}</>}
    {portals}
    {historyError && <div role="alert">{historyError}{' '}
      <button type="button" onClick={source!.retry}>{t(localized, 'achbitGui.statusAction.retry')}</button>
    </div>}
    {entry?.status === 'error' && <div key="plugin-error" {...identity.part('error')} role="alert" className="ui-plugin-error">
      <strong>{uiPluginText(localized, entry.manifest, 'name')}</strong><pre>{entry.error}</pre>
      <button type="button" onClick={() => context?.refresh(entry.path)}>{t(localized, 'achbitGui.statusAction.retry')}</button>
    </div>}
    {entry?.status === 'loading' && <div key="plugin-loading" {...identity.part('loading')} className="ui-plugin-loading" role="status">
      {t(localized, 'conversation.uiPlugins.updatingDisplayPlugin')}
    </div>}
  </>;
}

function observeDisplayTheme(listener: () => void) {
  const observer = new MutationObserver(listener);
  observer.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });
  return () => observer.disconnect();
}
function displayTheme() {
  return document.documentElement.dataset.theme === 'dark' ? 'dark' : 'light';
}

/** Consume the shell's resolved appearance, including changes while following the system. */
export function useDisplayTheme(): string {
  return useSyncExternalStore(observeDisplayTheme, displayTheme, () => 'light');
}

/** Settings contributions compose in installation order instead of replacing built-in controls. */
export function UiSettingsContributions({ slot, input, onConnectionChanged }: {
  slot: UiSettingsContributionSlot;
  input: Extract<UiPluginInput, { kind: `settings.${string}` }>;
  onConnectionChanged?(): Promise<void>;
}) {
  const { entries } = useUiPlugins();
  return <>{entries.filter(entry => entry.status !== 'disabled' && entry.manifest?.slots.includes(slot)
    && (slot !== 'settings.connection.detail' || !entry.manifest?.adapterId || (input.kind === 'settings.connection' && entry.manifest.adapterId === input.connection.adapterId)))
    .map(entry => <section key={entry.path} className="ui-settings-contribution"><UiPluginSlotView slot={slot} input={input} pluginPath={entry.path} onConnectionChanged={onConnectionChanged}>{null}</UiPluginSlotView></section>)}</>;
}
