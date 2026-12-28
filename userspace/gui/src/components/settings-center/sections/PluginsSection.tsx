import { PluginFailure } from './PluginFailure';
import { useRemoteConnectionId } from '../../../state/appStatusStore';
import { ConfirmRemoval } from '../ConfirmRemoval';
import PluginMarketplace from './PluginMarketplace';
import GitHubPluginAccount from './GitHubPluginAccount';
import { patchMcpServer } from '../../../services/apiClient';
import { manageLocalPlugin } from '../../../services/pluginManagement';
import { displayState, nativeIdFor, nativePlugins, pdfReaderUri, registrations as nativeRegistrations, type NativeId, type NativeRegistration } from '../../../services/managedNative';
import { useManagedNative } from './useManagedNative';
import { NativeFeedback, NativeManagement } from './ManagedNative';
import { fetchInstalledMarketplacePlugins, type InstalledPluginIdentity } from '../../../services/pluginMarketplace';
import { watchServicePlugins, type ServicePluginStatus } from '../../../services/servicePlugins';
import { openExternalUrl } from '../../../services/runtimeAdapter';
import { Button, DisclosureSummary, IconButton, SegmentedControl, ModalDialog, ToggleSwitch } from '../../../ui-components';
import { localizePlugin, pluginSearchTerms, uiPluginText } from '../../../pluginLocalization';
import { useUiLanguage } from '../../../useUiLanguage';
import { useSettingsSearchEntries } from '../settingsSearch';
import { useInterfaceReloadGuard } from '../../../services/interfaceReload';
import { Activity, useEffect, useMemo, useRef, useState } from 'react';
import type { PluginCatalogItem } from '@achbit/protocol';
import { normalizeUiLanguage, t, activeT } from '../../../i18n';
import { getPluginCatalog } from '../../../services/localAgentApi';
import { useLocalAgentStore } from '../../../state/localAgentStore';
import { useSettingsStore } from '../../../state/settingsStore';
import { useUiPlugins } from '../../../ui-plugins/UiPlugins';
import { inspectLocalPlugin, installLocalPlugin, type LocalPluginInspection } from '../../../ui-plugins/source';
import { UiPluginShowcase } from '../../../ui-plugins/UiPluginShowcase';
import { errorText, type UiPluginEntry } from '../../../ui-plugins/runtime';
import AchbitShellIcon from '../../shared/AchbitShellIcon';
import ProjectFolderDialog from '../../workspace-open-dialog/ProjectFolderDialog';
import { captureFocusReturn, returnInteractionFocus, useInteractionFocus, type FocusReturn } from '../../shared/interactionFocus';

type Source = {
  id?: string;
  path?: string;
  name?: string;
  description?: string;
  command?: string;
  args?: string;
  enabled?: boolean;
  transport?: string;
};
type Item = {
  id: string;
  name: string;
  description: string;
  enabled: boolean;
  key: string;
  sourceId: string;
  path?: string;
  managementTarget?: string;
  error?: string;
  status: string;
  kind: 'ui' | 'tool' | 'guidance' | 'service';
  display?: UiPluginEntry;
  service?: ServicePluginStatus;
  source?: Source;
  native?: NativeRegistration;
};
function sourceList(value: unknown): Source[] {
  const decoded: unknown = JSON.parse(String(value ?? '[]'));
  if (!Array.isArray(decoded) || decoded.some((item) => !item || typeof item !== 'object'))
    throw new Error(activeT('settings.plugins.invalidSources'));
  return decoded;
}
const filename = (path: string) => path.split(/[\\/]/u).filter(Boolean).at(-1) ?? path;
const registrationTarget = (kind: LocalPluginInspection['kind'], id: string | undefined, path: string | undefined) =>
  id ? `${kind}:${id}` : path;
const managedSettings = { guidance: 'skills.mounts', cli: 'plugins.sources', service: 'plugins.services', ui: 'workbench.uiPlugins' };

function nativeFailure(entry: NativeRegistration) {
  const status = displayState(entry);
  return status === 'damaged' || status === 'runtimeUnavailable' ? 'settings.native.state.' + status : undefined;
}

/** Inventory reads the existing settings owners and live display registry; saving does not invent runtime state. */
export interface PluginsView { tab: 'all' | 'enabled' | 'discover'; search: string }

interface PluginProps { active?: boolean; view: PluginsView; setView(view: PluginsView): void }

export default function PluginsSection(props: PluginProps) {
  const connectionId = useRemoteConnectionId();
  return <HostPlugins key={connectionId} {...props} />;
}

function HostPlugins({ active = true, view, setView }: PluginProps) {
  const { tab, search } = view;
  const settings = useSettingsStore((state) => state.effectiveSettings);
  const patch = useSettingsStore((state) => state.patchUserSetting);
  const language = normalizeUiLanguage(settings['workbench.language']),
    chinese = language === 'zh-CN';
  const ui = useUiPlugins();
  const [services, setServices] = useState<ServicePluginStatus[]>([]);
  const [serviceError, setServiceError] = useState<string | null>(null);
  // The existing Host settings stream publishes a fresh catalog even when
  // an installed reader changed version without changing its public URI.
  const published = useLocalAgentStore(state => state.pluginCatalog);
  const observed = useRef(published);
  const [catalog, setCatalog] = useState<PluginCatalogItem[]>();
  const [registrations, setRegistrations] = useState<InstalledPluginIdentity[]>([]);
  const [registrationError, setRegistrationError] = useState<string | null>(null);
  const [metadata, setMetadata] = useState<Record<string, LocalPluginInspection>>({});
  const [metadataErrors, setMetadataErrors] = useState<Record<string, string>>({});
  const [error, setError] = useState<string | null>(null),
    [itemErrors, setItemErrors] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false),
    [revision, setRevision] = useState(0);
  const [manageTarget, setManageTarget] = useState<InstalledPluginIdentity | null>(null);
  const [expanded, setExpanded] = useState<string | null>(null),
    [choosing, setChoosing] = useState(false);
  const [candidate, setCandidate] = useState<LocalPluginInspection | null>(null);
  const [updating, setUpdating] = useState<Item | null>(null);
  const installOrigin = useRef<HTMLElement | null>(null);
  const addButton = useRef<HTMLButtonElement>(null);
  const readButton = useRef<HTMLButtonElement>(null);
  const interaction = useInteractionFocus();
  const inspectionTrigger = useRef<FocusReturn | null>(null);
  useEffect(() => {
    if (!candidate && !busy && inspectionTrigger.current) {
      if (interaction) interaction.restore(inspectionTrigger.current);
      else returnInteractionFocus(inspectionTrigger.current, true);
      inspectionTrigger.current = null;
    }
  }, [candidate, busy]);
  const [manualPath, setManualPath] = useState('');
  const [connection, setConnection] = useState<Source | null>(null);
  // Rows unmount while filtering or switching connections. Keep each draft,
  // its expected server and the departure guard together for this Host.
  const [edits, setEdits] = useState<Map<string, { item: Item; draft: Source }>>(() => new Map());
  const pending = [...edits.values()].map(({ item, draft }) => draft.name?.trim() || item.name);
  if (connection && Object.values(connection).some(Boolean)) {
    pending.push(connection.name?.trim() || t(language, 'settings.plugins.addConnection'));
  }
  useInterfaceReloadGuard(pending.length > 0, pending.join(' · ') || t(language, 'settings.plugins.addConnection'), busy && Boolean(connection || edits.size));
  const updateDraft = (item: Item, draft?: Source | null) => {
    setEdits(current => {
      const next = new Map(current);
      if (draft && (['name', 'description', 'command', 'args'] as const).some(key => (draft[key] ?? '') !== (item.source?.[key] ?? ''))) {
        next.set(item.id, { item, draft });
      } else next.delete(item.id);
      return next;
    });
  };
  const clearItemError = (id: string) => setItemErrors(old => {
    if (!old[id]) return old;
    const next = { ...old };
    delete next[id];
    return next;
  });
  const config = useMemo(() => {
    try {
      return { ui: sourceList(settings['workbench.uiPlugins']), error: null };
    } catch (reason) {
      return { ui: [], error: errorText(reason) };
    }
  }, [settings['workbench.uiPlugins']]);
  useEffect(() => {
    const controller = new AbortController();
    setError(null);
    const next = observed.current === published ? getPluginCatalog(controller.signal) : Promise.resolve(published);
    observed.current = published;
    void next
      .then(async value => {
        if (controller.signal.aborted) return;
        setCatalog(value.plugins);
        const hasMounts = value.plugins.some(plugin => !plugin.enabled && plugin.management?.key === 'skills.mounts');
        const records = hasMounts ? await fetchInstalledMarketplacePlugins(controller.signal)
          .catch(reason => {
            if (!controller.signal.aborted) setRegistrationError(errorText(reason));
            return null;
          }) : [];
        if (!controller.signal.aborted) {
          setRegistrations(records ?? []);
          if (records) setRegistrationError(null);
        }
      })
      .catch((reason) => {
        if (!controller.signal.aborted) setError(errorText(reason));
      });
    return () => controller.abort();
  }, [
    settings['skills.mounts'],
    settings['mcp.servers'],
    settings['plugins.sources'],
    settings['plugins.disabled'],
    published, revision,
  ]);
  useEffect(() => {
    const controller = new AbortController();
    void watchServicePlugins(controller.signal, (value) => {
      setServices(value);
      setServiceError(null);
    }).catch((reason) => {
      if (!controller.signal.aborted) setServiceError(errorText(reason));
    });
    return () => controller.abort();
  }, [settings['plugins.services'], revision]);
  useEffect(() => {
    const controller = new AbortController();
    for (const source of config.ui) {
      if (!source.path) continue;
      const path = source.path;
      void inspectLocalPlugin(path, controller.signal)
        .then((value) => {
          if (!controller.signal.aborted) {
            setMetadata((old) => ({ ...old, [path]: value }));
            setMetadataErrors((old) => {
              const next = { ...old };
              delete next[path];
              return next;
            });
          }
        })
        .catch((reason) => {
          if (!controller.signal.aborted)
            setMetadataErrors((old) => ({ ...old, [path]: errorText(reason) }));
        });
    }
    return () => controller.abort();
  }, [config, revision]);
  const refreshInstallation = async () => {
    await useSettingsStore.getState().loadUserSettings();
    const settingsError = useSettingsStore.getState().errorMessage;
    setRevision(value => value + 1);
    await useLocalAgentStore.getState().refreshPluginCatalog();
    const state = useLocalAgentStore.getState();
    if (state.errorSource === 'pluginCatalog' && state.error) throw new Error(state.error);
    setCatalog(state.pluginCatalog.plugins);
    if (settingsError) throw new Error(settingsError);
  };
  const native = useManagedNative(refreshInstallation, published);
  const entries = nativeRegistrations(native.host);
  const byUri = new Map<string, NativeRegistration>(entries.map(entry => [nativePlugins[entry.registrationId].uri, entry]));
  const [marketRequest, setMarketRequest] = useState<{ id: NativeId }>();
  const openMarket = (id: NativeId) => {
    setMarketRequest({ id });
    setView({ tab: 'discover', search: '' });
  };
  const items: Item[] = (catalog ?? [])
    .filter(plugin => plugin.management && byUri.get(plugin.uri)?.state !== 'removed')
    .map((plugin) => localizePlugin(plugin, language))
    .map((plugin) => {
      const owner = plugin.management!;
      let source: Source | undefined;
      try {
        if (owner.key !== 'plugins.disabled')
          source = sourceList(settings[owner.key]).find((item) => item.id === owner.id);
      } catch {
        /* The directory reports malformed settings. */
      }
      // Disabled mounts can lose their display name in the runtime catalog.
      // A live mount may expose several Skills. Keep their individual names.
      const mount = !plugin.enabled && owner.key === 'skills.mounts'
        ? registrations.find(r => r.registrationId === 'guidance:' + owner.id && r.path === owner.path)
        : undefined;
      const entry = byUri.get(plugin.uri);
      const enabled = entry?.enabled ?? plugin.enabled;
      return {
        id: plugin.uri,
        name: mount?.name ?? plugin.displayName,
        description: mount?.description ?? plugin.shortDescription,
        enabled,
        key: owner.key,
        sourceId: owner.id,
        path: owner.path,
        managementTarget: owner.key === 'skills.mounts' ? registrationTarget('guidance', owner.id, owner.path)
          : owner.key === 'plugins.sources' ? registrationTarget('cli', owner.id, owner.path) : undefined,
        native: entry,
        error: entry?.runtimeError ?? entry?.error ?? (entry?.state === 'bundled' ? entry.bundledError : null)
          ?? (plugin.error ? `${plugin.error.code}: ${plugin.error.message}` : undefined),
        status: enabled ? (plugin.available ? t(language, 'settings.plugins.chooseReady') : t(language, 'settings.plugins.unavailable')) : t(language, 'settings.plugins.disabled'),
        kind: owner.key === 'skills.mounts' || plugin.contributionKind === 'skill' ? 'guidance' : 'tool',
        source,
      };
    });
  for (const entry of entries) {
    const { slug, uri } = nativePlugins[entry.registrationId];
    const failure = nativeFailure(entry);
    if (!failure || items.some(item => item.id === uri)) continue;
    items.push({ id: uri, sourceId: uri, kind: 'tool', key: 'plugins.disabled', native: entry,
      name: t(language, 'plugins.builtin.' + slug + '.name'), description: t(language, 'plugins.builtin.' + slug + '.description'),
      enabled: entry.enabled, status: t(language, failure),
      error: entry.runtimeError ?? entry.error ?? entry.bundledError ?? t(language, 'settings.plugins.unavailable') });
  }
  // A settings event can change or remove the connection while its draft is open.
  for (const edit of edits.values()) {
    const index = items.findIndex(item => item.id === edit.item.id);
    if (index < 0) items.push(edit.item);
    else items[index] = edit.item;
  }
  for (const source of config.ui) {
    const path = source.path ?? '',
      entry = ui.entries.find((item) => item.path === path),
      info = metadata[path];
    items.push({
      id: 'ui:' + path,
      name: uiPluginText(language, entry?.manifest ?? info, 'name') ?? filename(path),
      description:
        uiPluginText(language, entry?.manifest, 'description') ?? uiPluginText(language, info, 'description') ?? t(language, 'settings.plugins.description'),
      enabled: source.enabled === true,
      key: 'workbench.uiPlugins',
      sourceId: path,
      path,
      managementTarget: registrationTarget('ui', source.id, path),
      error: entry?.error ?? metadataErrors[path],
      status:
        entry?.status === 'error'
          ? t(language, 'settings.plugins.failed')
          : !source.enabled
            ? t(language, 'settings.plugins.disabled')
            : entry?.status === 'active'
              ? t(language, 'settings.plugins.loaded')
              : entry?.status === 'loading'
                ? t(language, 'settings.plugins.updating')
                : t(language, 'settings.plugins.waiting'),
      kind: 'ui',
      display: entry,
      source,
    });
  }
  for (const service of services) {
    items.push({
      id: `service:${service.id}`, name: service.name, description: service.description,
      enabled: service.enabled, key: 'plugins.services', sourceId: service.id, path: service.path,
      managementTarget: registrationTarget('service', service.id, service.path),
      error: service.error ?? undefined, kind: 'service', service,
      status: service.status === 'starting' ? (t(language, 'settings.pluginsSection.starting'))
        : service.status === 'running' ? (t(language, 'settings.pluginsSection.running'))
        : service.status === 'failed' ? t(language, 'settings.plugins.failed')
        : service.enabled ? (t(language, 'settings.pluginsSection.stopped')) : t(language, 'settings.plugins.disabled'),
    });
  }
  const mountIds = new Map<string, Set<string>>();
  for (const item of items) {
    if (item.key !== 'skills.mounts' || !item.path) continue;
    const ids = mountIds.get(item.path) ?? new Set<string>();
    ids.add(item.sourceId);
    mountIds.set(item.path, ids);
  }
  useSettingsSearchEntries('plugins', [
    { id: 'plugin-marketplace', title: t(language, 'settings.plugins.market.discover'), category: 'plugins' },
    ...items.map(item => ({ id: `plugin-${item.id}`, title: item.name, keywords: [item.description, pluginSearchTerms(item.id)].join(' '), category: 'plugins' })),
  ]);
  const removed = tab !== 'all' ? [] : entries.filter(entry => {
    const { slug, uri } = nativePlugins[entry.registrationId];
    return entry.state === 'removed' && [pluginSearchTerms(uri), entry.registrationId,
      t(language, 'plugins.builtin.' + slug + '.name'), t(language, 'plugins.builtin.' + slug + '.description')]
      .join(' ').toLowerCase().includes(search.trim().toLowerCase());
  });
  // PDF exporters can match the search without providing a reader.
  const legacyPdfSearch = native.host === null && tab === 'all' && search.trim().toLowerCase() === 'pdf'
    && !error && catalog && !catalog.some(plugin => plugin.uri === pdfReaderUri || plugin.activationMediaTypes.includes('application/pdf'));
  const loading = catalog === undefined && !error;
  const shown = items.filter(
    (item) =>
      (tab !== 'enabled' || item.enabled) &&
      `${item.name} ${item.description} ${item.sourceId} ${pluginSearchTerms(item.id)}`
        .toLowerCase()
        .includes(search.trim().toLowerCase()),
  );
  useEffect(() => {
    if (tab !== 'all' || !manageTarget) return;
    const family = items.filter(item => item.key === managedSettings[manageTarget.kind]);
    const exact = manageTarget.registrationId ? family.filter(item => item.managementTarget === manageTarget.registrationId) : [];
    const matches = exact.length ? exact : family.filter(item => item.path === manageTarget.path
      && (!manageTarget.registrationId || item.managementTarget === item.path));
    if (!matches.length) return;
    if (new Set(matches.map(item => item.managementTarget)).size === 1) {
      const item = matches[0]!;
      setExpanded(item.id);
      reveal.current = item.id;
    }
    setManageTarget(null);
  }, [tab, manageTarget, items]);
  const reveal = useRef<string | null>(null);
  useEffect(() => {
    if (!reveal.current || tab !== 'all') return;
    const row = document.getElementById('setting-plugin-' + reveal.current);
    if (!row) return;
    row.scrollIntoView({ block: 'center' });
    row.focus({ preventScroll: true });
    reveal.current = null;
  }, [tab, expanded, catalog, native.host]);
  const changeConnection = async (expected: Source | null, replacement: Source | null) => {
    const result = await patchMcpServer(expected, replacement);
    if (result.error === 'mcp_server_changed') {
      await refreshInstallation();
      throw new Error(t(language, expected && [...edits.values()].some(edit => edit.item.source === expected)
        ? 'settings.plugins.connectionConflict' : 'settings.plugins.connectionChanged'));
    }
    if (!result.ok) throw new Error(result.message ?? t(language, 'settings.plugins.notSaved'));
  };
  const save = async (item: Item, enabled: boolean, remove = false, replacement?: Source) => {
    setBusy(true);
    clearItemError(item.id);
    try {
      if (item.key === 'mcp.servers' || item.managementTarget) {
        if (item.managementTarget) {
          await manageLocalPlugin(remove ? 'remove' : enabled ? 'enable' : 'disable', item.managementTarget);
        } else {
          if (!item.source) throw new Error(t(language, 'settings.plugins.connectionChanged'));
          const next = remove ? null : replacement ?? { ...item.source, enabled };
          await changeConnection(item.source, next);
          const edit = edits.get(item.id);
          if (edit) {
            // A successful toggle changes the baseline switch, not the fields being edited.
            if (!replacement && next) updateDraft({ ...item, source: next, enabled }, { ...edit.draft, enabled });
            else updateDraft(item);
          }
        }
        if (remove) setExpanded(current => current === item.id ? null : current);
        await refreshInstallation();
        return;
      }
      const current = useSettingsStore.getState().effectiveSettings[item.key];
      let value: unknown;
      if (item.key === 'plugins.disabled') {
        const disabled: unknown = JSON.parse(String(current ?? '[]'));
        if (!Array.isArray(disabled) || !disabled.every((value) => typeof value === 'string'))
          throw new Error(t(language, 'settings.plugins.invalidDisabled'));
        value = enabled
          ? disabled.filter((id) => id !== item.sourceId)
          : [...new Set([...disabled, item.sourceId])];
      } else {
        const list = sourceList(current),
          matches = (source: Source) =>
            item.kind === 'ui' ? source.path === item.path : source.id === item.sourceId;
        value = remove
          ? list.filter((source) => !matches(source))
          : list.map((source) =>
              matches(source) ? { ...source, enabled } : source,
            );
      }
      if (!(await patch(item.key, JSON.stringify(value))))
        throw new Error(useSettingsStore.getState().errorMessage ?? t(language, 'settings.plugins.notSaved'));
      if (remove) setExpanded(null);
      setRevision((value) => value + 1);
      void useLocalAgentStore.getState().refreshPluginCatalog();
    } catch (reason) {
      setItemErrors((old) => ({ ...old, [item.id]: errorText(reason) }));
    } finally {
      setBusy(false);
    }
  };
  const inspect = async (path: string) => {
    const trigger = choosing ? (installOrigin.current?.isConnected ? installOrigin.current : addButton.current) : readButton.current;
    inspectionTrigger.current = interaction ? interaction.capture(trigger) : captureFocusReturn(trigger);
    setChoosing(false);
    setBusy(true);
    setError(null);
    try {
      setCandidate(await inspectLocalPlugin(path));
    } catch (reason) {
      setUpdating(null);
      setError(errorText(reason));
    } finally {
      setBusy(false);
    }
  };
  const add = async () => {
    if (!candidate) return;
    setBusy(true);
    setError(null);
    try {
      if (updating?.managementTarget) await manageLocalPlugin('update', updating.managementTarget, candidate.manifestPath);
      else await installLocalPlugin(candidate.manifestPath);
      await refreshInstallation();
      setUpdating(null);
      setCandidate(null);
      setManualPath('');
    } catch (reason) {
      setError(errorText(reason));
    } finally {
      setBusy(false);
    }
  };
  const addConnection = async (source: Source) => {
    setBusy(true);
    setError(null);
    try {
      const entry = { ...source, id: crypto.randomUUID(), transport: 'stdio', enabled: true };
      await changeConnection(null, entry);
      setConnection(null);
      await refreshInstallation();
    } catch (reason) {
      setError(errorText(reason));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="plugin-manager">
      <header className="plugin-manager__heading">
        <div>
          <h2 className="settings-title">{t(language, 'settings.pluginsSection.plugins')}</h2>
        </div>
        {tab !== 'discover' && <Button variant="secondary" className="plugin-manager__add"
          ref={addButton}
          disabled={busy}
          onClick={event => { installOrigin.current = event.currentTarget; setUpdating(null); setChoosing(true); }}
        >
          <AchbitShellIcon name="plus" />
          {t(language, 'settings.pluginsSection.add')}
        </Button>}
      </header>
      <div className="plugin-manager__toolbar">
        <SegmentedControl className="plugin-manager__nav" aria-label={t(language, 'settings.plugins.market.sections')}>
          {(['all', 'enabled'] as const).map(key => (
            <Button key={key} aria-pressed={tab === key} onClick={() => setView({ tab: key, search })}>
              {t(language, 'settings.plugins.views.' + key)}{' '}
              <small>{catalog === undefined ? '…' : key === 'all' ? items.length : items.filter(item => item.enabled).length}</small>
            </Button>
          ))}
          <Button id="setting-plugin-marketplace" aria-pressed={tab === 'discover'} onClick={() => setView({ tab: 'discover', search })}>
            {t(language, 'settings.plugins.market.discover')}
          </Button>
        </SegmentedControl>
        {tab !== 'discover' && <div className="plugin-manager__tools">
          <label>
            <AchbitShellIcon name="search" />
            <input
              placeholder={t(language, 'settings.pluginsSection.searchPlugins')}
              aria-label={t(language, 'settings.pluginsSection.searchPlugins')}
              value={search}
              onChange={(event) => setView({ tab, search: event.target.value })}
            />
          </label>
          <IconButton icon="refresh"
            title={t(language, 'settings.plugins.refresh')}
            aria-label={t(language, 'settings.plugins.refresh')}
            onClick={() => {
              setRevision((value) => value + 1);
              if (!native.busy) native.reload();
              ui.refresh?.();
            }}
          />
        </div>}
      </div>
      <NativeFeedback manager={native} language={language} />
      <PluginMarketplace marketRequest={marketRequest} active={tab === 'discover'} language={language}
        native={native} onInstalled={refreshInstallation} manageNative={id => {
          const { uri } = nativePlugins[id];
          setManageTarget(null);
          setExpanded(uri);
          reveal.current = uri;
          setView({ tab: 'all', search: '' });
        }} onManage={target => {
        setExpanded(null);
        setManageTarget(target);
        setView({ tab: 'all', search: '' });
      }} />
      <div hidden={tab === 'discover'}>
      {(error || config.error || ui.connectionError) && (
        <p role="alert" className="settings-error">
          {error ?? config.error ?? ui.connectionError}
        </p>
      )}
      {registrationError && <p role="alert" className="settings-error">{registrationError}</p>}
      {loading && <p role="status">{t(language, 'settings.plugins.loadingInstalled')}</p>}
      {legacyPdfSearch && <p role="status" className="settings-plugin-empty">{t(language, 'settings.pdf.legacyHost')}</p>}
      {removed.map(entry => {
        const { slug, uri } = nativePlugins[entry.registrationId];
        return <section key={uri} id={'setting-plugin-' + uri} tabIndex={-1}>
          <strong>{t(language, 'plugins.builtin.' + slug + '.name')}</strong>
          <NativeManagement language={language} manager={native} entry={entry} openMarket={openMarket} />
        </section>;
      })}
      <div className="plugin-manager__list">
        {shown.map((item) => (
          <section id={`setting-plugin-${item.id}`} tabIndex={-1} className="plugin-manager__item" key={item.id}>
            <div className="plugin-manager__row">
              <span className="plugin-manager__icon">
                <AchbitShellIcon
                  name={
                    item.kind === 'ui'
                      ? 'extension'
                      : item.kind === 'guidance'
                        ? 'artifact'
                        : 'tool'
                  }
                />
              </span>
              <button
                className="plugin-manager__summary"
                aria-expanded={expanded === item.id}
                onClick={() => setExpanded(expanded === item.id ? null : item.id)}
              >
                <strong>{item.name}</strong>
                <span>{item.description}{item.key === 'skills.mounts' && item.path && (mountIds.get(item.path)?.size ?? 0) > 1 ? ' · ' + item.sourceId : ''}</span>
              </button>
              <span
                className={
                  'plugin-manager__status' +
                  (item.error
                    ? ' plugin-manager__status--error'
                    : item.enabled
                      ? ' plugin-manager__status--enabled'
                      : '')
                }
                title={item.error ?? item.status}
                aria-label={item.error ? t(language, 'settings.plugins.failed') : item.status}
              />
              <ToggleSwitch
                  aria-label={`${t(language, 'settings.pluginsSection.enable')} ${item.name}`}
                  checked={item.enabled}
                  disabled={busy || (!!nativeIdFor(item.id) && native.host === undefined) ||
                    (!!item.native && (native.busy || displayState(item.native) === 'damaged' ||
                      (!!item.native.runtimeError && !item.enabled)))}
                  onChange={event => item.native
                    ? native.review(event.currentTarget, item.native.registrationId, event.target.checked ? 'enable' : 'disable')
                    : void save(item, event.target.checked)}
              />
              <IconButton icon={expanded === item.id ? 'chevronDown' : 'chevronRight'}
                className="reader-icon-button"
                aria-label={t(language, 'settings.plugins.details', { name: item.name })}
                aria-expanded={expanded === item.id}
                onClick={() => setExpanded(expanded === item.id ? null : item.id)}
               />
            </div>
            {(item.error || itemErrors[item.id]) && (item.native
              ? <PluginFailure language={language} summary={t(language, nativeFailure(item.native) ?? 'settings.plugins.failed')}
                  detail={itemErrors[item.id] ?? item.error} />
              : <p role="alert" className="settings-error">{itemErrors[item.id] ?? item.error}</p>)}
            {expanded === item.id && (
              <div className="plugin-manager__detail">
                {!(item.native && item.error) && <dl>
                  <dt>{t(language, 'settings.plugins.status')}</dt>
                  <dd>{item.status}</dd>
                </dl>}
                {item.native && <NativeManagement language={language} manager={native} entry={item.native} openMarket={openMarket} />}
                {item.service && (
                  <div className="plugin-manager__service">
                    {item.service.baseUrl && <dl><dt>{t(language, 'settings.pluginsSection.serviceURL')}</dt><dd><code>{item.service.baseUrl}</code></dd></dl>}
                    <div className="settings-actions">
                    {item.service.pageUrl && <button className="settings-button" onClick={() => void openExternalUrl(item.service!.pageUrl!).catch(reason => setItemErrors(old => ({ ...old, [item.id]: errorText(reason) })))}>{t(language, 'settings.pluginsSection.openPluginPage')}</button>}
                    {item.service.baseUrl && <button className="settings-button" onClick={() => void navigator.clipboard.writeText(item.service!.baseUrl!).catch(reason => setItemErrors(old => ({ ...old, [item.id]: errorText(reason) })))}>{t(language, 'settings.pluginsSection.copyServiceURL')}</button>}
                    </div>
                    <details className="settings-disclosure"><DisclosureSummary>{t(language, 'settings.pluginsSection.pluginDataLocation')}</DisclosureSummary><code>{item.service.stateDirectory}</code></details>
                  </div>
                )}
                {item.path && (
                  <details className="settings-disclosure">
                    <DisclosureSummary>{t(language, 'settings.plugins.location')}</DisclosureSummary>
                    <div className="plugin-manager__location">
                      <code>{item.path}</code>
                      <button
                        className="settings-button"
                        onClick={() =>
                          void navigator.clipboard
                            .writeText(item.path!)
                            .catch((reason) =>
                              setItemErrors((old) => ({ ...old, [item.id]: errorText(reason) })),
                            )
                        }
                      >
                        {t(language, 'settings.plugins.copy')}
                      </button>
                    </div>
                  </details>
                )}
                {item.id === 'plugin://github@first-party' && item.enabled && (
                  <Activity mode={active && tab !== 'discover' ? 'visible' : 'hidden'}>
                    <GitHubPluginAccount chinese={chinese} />
                  </Activity>
                )}
                {item.key === 'mcp.servers' && item.source && (
                  <PluginConnectionForm
                    source={item.source}
                    draft={edits.get(item.id)?.draft ?? item.source}
                    setDraft={draft => {
                      if (!draft) clearItemError(item.id);
                      updateDraft(item, draft);
                    }}
                    busy={busy}
                    save={(source) => void save(item, item.enabled, false, source)}
                  />
                )}
                <div className="settings-actions">
                  {item.managementTarget && (
                    <button className="settings-button" disabled={busy}
                      onClick={event => { installOrigin.current = event.currentTarget; setUpdating(item); setChoosing(true); }}>
                      {t(language, 'settings.pluginsSection.update')}
                    </button>
                  )}
                  {item.kind === 'ui' && (
                    <button
                      className="settings-button"
                      disabled={busy || !item.enabled}
                      onClick={() => ui.refresh?.(item.path)}
                    >
                      {t(language, 'settings.plugins.reload')}
                    </button>
                  )}
                  {item.key !== 'plugins.disabled' && (
                    <ConfirmRemoval key={item.key === 'mcp.servers' ? JSON.stringify(item.source) : undefined}
                      language={language} label={t(language,'settings.plugins.remove')} name={item.name}
                      disabled={busy} remove={()=>save(item,false,true)}/>
                  )}
                </div>
                {item.display?.manifest && item.enabled && (
                  <details className="settings-disclosure">
                    <DisclosureSummary>{t(language, 'settings.plugins.showcase')}</DisclosureSummary>
                    <UiPluginShowcase key={item.display.path} language={language} entry={item.display} />
                  </details>
                )}
              </div>
            )}
          </section>
        ))}
      </div>
      {serviceError && <p role="alert" className="settings-error">{serviceError}</p>}
      {!shown.length && !removed.length && !legacyPdfSearch && !loading && !error && !registrationError && !serviceError &&
        !config.error && !ui.connectionError && native.transfer.phase !== 'error' && (
        <p className="settings-plugin-empty">
          {t(language, 'settings.pluginsSection.noMatchingPlugins')}
        </p>
      )}
      <details className="settings-disclosure plugin-manager__manual">
        <DisclosureSummary>{t(language, 'settings.pluginsSection.enterALocation')}</DisclosureSummary>
        <form
          onSubmit={(event) => {
            event.preventDefault();
            void inspect(manualPath.trim());
          }}
        >
          <input
            aria-label={t(language, 'settings.plugins.locationLabel')}
            value={manualPath}
            onChange={(event) => setManualPath(event.target.value)}
          />
          <button ref={readButton} className="settings-button" disabled={busy || !manualPath.trim()}>
            {t(language, 'settings.plugins.read')}
          </button>
        </form>
      </details>
      <details className="settings-disclosure plugin-manager__manual">
        <DisclosureSummary>{t(language, 'settings.pluginsSection.connectExternalTools')}</DisclosureSummary>
        {connection ? (
          <>
            <PluginConnectionForm
              draft={connection}
              setDraft={setConnection}
              busy={busy}
              save={(source) => void addConnection(source)}
            />
            <button className="settings-button" disabled={busy} onClick={() => setConnection(null)}>
              {t(language, 'settings.plugins.cancel')}
            </button>
          </>
        ) : (
          <button
            className="settings-button"
            disabled={busy}
            onClick={() => setConnection({ name: '', description: '', command: '', args: '' })}
          >
            {t(language, 'settings.plugins.addConnection')}
          </button>
        )}
      </details>
      {candidate && (
        <ModalDialog className="plugin-import-overlay" busy={busy} onClose={() => { setCandidate(null); setUpdating(null); }} aria-label={updating ? (t(language, 'settings.pluginsSection.updatePlugin')) : (t(language, 'settings.pluginsSection.installPlugin'))}>
          <section className="plugin-import">
            <h3>{updating ? (t(language, 'settings.pluginsSection.updatePlugin')) : (t(language, 'settings.pluginsSection.installPlugin'))}</h3>
            <strong>{uiPluginText(language, candidate, 'name')}</strong>
            <p>{uiPluginText(language, candidate, 'description')}</p>
            <p>{t(language, updating ? 'settings.pluginsSection.keepData' : 'settings.pluginsSection.installHere')}</p>
            <details className="settings-disclosure">
              <DisclosureSummary>{t(language, 'settings.plugins.location')}</DisclosureSummary>
              <code>{candidate.path}</code>
            </details>
            {error && (
              <p role="alert" className="settings-error">
                {error}
              </p>
            )}
            <div className="settings-actions">
              <Button
                disabled={busy}
                onClick={() => { setCandidate(null); setUpdating(null); }}
              >
                {t(language, 'settings.plugins.cancel')}
              </Button>
              <Button variant="primary"
                disabled={busy}
                onClick={() => void add()}
              >
                {updating ? (t(language, 'settings.pluginsSection.updateAction')) : t(language, 'settings.plugins.addEnable')}
              </Button>
            </div>
          </section>
        </ModalDialog>
      )}
      {choosing && (
        <ProjectFolderDialog
          language={language}
          selectionMode="path"
          title={t(language, 'settings.pluginsSection.chooseSource')}
          filters={[{ name: t(language, 'settings.pluginsSection.plugins'), extensions: ['zip', 'json', 'md'] }]}
          onCancel={() => { setChoosing(false); setUpdating(null); }}
          onSelect={(path) => void inspect(path)}
        />
      )}
      </div>
    </div>
  );
}
function PluginConnectionForm({
  source,
  draft,
  setDraft,
  busy,
  save,
}: {
  source?: Source;
  draft: Source;
  setDraft(source: Source | null): void;
  busy: boolean;
  save(source: Source): void;
}) {
  const language = useUiLanguage();
  const dirty = source ? draft !== source : Object.values(draft).some(Boolean);
  return (
    <form
      className="plugin-connection"
      onSubmit={(event) => {
        event.preventDefault();
        save(draft);
      }}
    >
      {(['name', 'command', 'args'] as const).map((key) => (
        <label key={key}>
          {key === 'name' ? t(language, 'settings.plugins.name') : key === 'command' ? t(language, 'settings.plugins.command') : t(language, 'settings.plugins.args')}
          <input
            readOnly={busy}
            required={key !== 'args'}
            value={draft[key] ?? ''}
            onChange={(event) => setDraft({ ...draft, [key]: event.target.value })}
          />
        </label>
      ))}
      <label>
        {t(language, 'settings.plugins.capabilities')}
        <textarea
          readOnly={busy}
          value={draft.description ?? ''}
          placeholder={t(language, 'settings.plugins.capabilitiesPlaceholder')}
          onChange={(event) => setDraft({ ...draft, description: event.target.value })}
        />
      </label>
      <div className="settings-actions">
        <Button type="submit" size="compact" variant="secondary" disabled={busy || !draft.name?.trim() || !draft.command?.trim() || !dirty}>
          {t(language, source ? 'settings.plugins.save' : 'settings.plugins.connect')}
        </Button>
        {source && dirty && <Button type="button" size="compact" disabled={busy} onClick={() => setDraft(null)}>
          {t(language, 'settings.edit.discard')}
        </Button>}
      </div>
    </form>
  );
}
