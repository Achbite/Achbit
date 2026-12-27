import { PluginFailure } from './PluginFailure';
import { useEffect, useRef, useState, type ReactNode } from 'react';
import { t, type UiLanguage } from '../../../i18n';
import { Button, DisclosureSummary, IconButton, NativeSelect, SegmentedControl, UiIcon } from '../../../ui-components';
import type { ExternalSource } from '../../../services/externalPluginMarketplace';
import { nativePlugins, type NativeId } from '../../../services/managedNative';
import { NativeMarket, NativeMarketEntry, useReleaseSelections } from './ManagedNative';
import type { ManagedNative } from './useManagedNative';
import ExternalPluginMarketplace from './ExternalPluginMarketplace';
import MarketplacePages from './MarketplacePages';
import {
  fetchDesktopMarketplace, matchesMarketplaceReceipt, fetchInstalledMarketplacePlugins, fetchPluginMarketplace, installMarketplacePlugin,
  PLUGIN_MARKETPLACE_REPOSITORY_URL, type MarketplaceTag, type PluginMarketplaceEntry,
} from '../../../services/pluginMarketplace';
import { openExternalUrl } from '../../../services/runtimeAdapter';
import { marketplaceView, tagLabel, type Directory } from './marketplaceView';
import { useAutoDismiss } from '../../shared/useAutoDismiss';

type Kind = PluginMarketplaceEntry['kind'];
type Installed = Awaited<ReturnType<typeof fetchInstalledMarketplacePlugins>>[number];
type Operation = { phase: 'busy' } | { phase: 'error'; reason: 'activationFailed' | 'refreshFailed' | 'installFailed'; message?: string };
type Catalog = { phase: 'loading'; data?: Directory } | { phase: 'ready'; data: Directory }
  | { phase: 'failed'; message: string; data?: Directory };
const kinds = ['all', 'ui', 'guidance', 'cli', 'service'] as const;
const icons = { ui: 'extension', guidance: 'artifact', cli: 'terminal', service: 'network' } as const;

interface Props {
  active: boolean;
  language: UiLanguage;
  onInstalled(): Promise<void>;
  native: ManagedNative;
  marketRequest?: { id: NativeId };
  manageNative(id: NativeId): void;
  onManage(installation: Installed | null): void;
}

export default function PluginMarketplace({ active, language, onInstalled, onManage, native, manageNative, marketRequest }: Props) {
  const [source, setSource] = useState<'achbit' | ExternalSource>('achbit');
  const official = active && source === 'achbit';
  const [catalog, setCatalog] = useState<Catalog>({ phase: 'loading' });
  const selections = useReleaseSelections();
  const [installed, setInstalled] = useState<Installed[]>([]);
  const [inventoryError, setInventoryError] = useState('');
  const [inventoryLoading, setInventoryLoading] = useState(true);
  const [revision, setRevision] = useState(0);
  const [inventoryRevision, setInventoryRevision] = useState(0);
  const [query, setQuery] = useState('');
  const [kind, setKind] = useState<Kind | 'all'>('all');
  const [tags, setTags] = useState<string[]>([]);
  const [expanded, setExpanded] = useState(false);
  const search = useRef<HTMLInputElement>(null);
  const [verified, setVerified] = useState(false);
  const [page, setPage] = useState(1);
  useEffect(() => {
    if (!marketRequest) return;
    setSource('achbit');
    setQuery(nativePlugins[marketRequest.id].query);
    setKind('all');
    setTags([]);
    setVerified(false);
    setPage(1);
  }, [marketRequest]);
  const [linkError, setLinkError] = useState('');
  const [lastInstalled, setLastInstalled] = useState<string | null>(null);
  useAutoDismiss(lastInstalled, () => setLastInstalled(null));
  const [operations, setOperations] = useState<Record<string, Operation | undefined>>({});
  const pending = useRef(new Set<string>());
  const inventoryGeneration = useRef(0);
  const label = (key: string, vars?: Record<string, string>) => t(language, 'settings.plugins.market.' + key, vars);

  useEffect(() => {
    if (!official) { setCatalog({ phase: 'loading' }); return; }
    const controller = new AbortController();
    const { signal } = controller;
    // Keep the results visible but prevent new installations during a refresh.
    setCatalog(previous => ({ phase: 'loading', data: previous.data }));
    let legacy = false;
    async function load() {
      const directory = await fetchDesktopMarketplace(signal);
      if (directory || signal.aborted) return directory;
      legacy = true;
      // An older Host loads native releases independently of the public index.
      setCatalog({ phase: 'loading', data: { entries: [] } });
      return { entries: await fetchPluginMarketplace(signal) };
    }
    void load().then(data => {
      if (data && !signal.aborted) setCatalog({ phase: 'ready', data });
    }).catch((error: unknown) => {
      if (!signal.aborted) setCatalog({ phase: 'failed', message: String(error), data: legacy ? { entries: [] } : undefined });
    });
    return () => controller.abort();
  }, [official, revision, native.marketRevision]);

  useEffect(() => {
    if (!official) return;
    const controller = new AbortController();
    const change = inventoryGeneration.current;
    setInventoryError('');
    setInventoryLoading(true);
    void fetchInstalledMarketplacePlugins(controller.signal).then(items => {
      if (!controller.signal.aborted && change === inventoryGeneration.current) setInstalled(items);
    }).catch((error: unknown) => {
      if (!controller.signal.aborted && change === inventoryGeneration.current) setInventoryError(String(error));
    }).finally(() => { if (!controller.signal.aborted && change === inventoryGeneration.current) setInventoryLoading(false); });
    return () => controller.abort();
  }, [official, revision, inventoryRevision]);

  const install = async (entry: PluginMarketplaceEntry, key: string) => {
    if (pending.current.has(key)) return;
    pending.current.add(key);
    let installedOnHost = false;
    setOperations(current => ({ ...current, [key]: { phase: 'busy' } }));
    try {
      const { plugin, application } = await installMarketplacePlugin(entry);
      installedOnHost = true;
      setInstalled(current => [...current.filter(item => item.registrationId && plugin.registrationId
        ? item.registrationId !== plugin.registrationId : item.kind !== plugin.kind || item.path !== plugin.path), plugin]);
      const failure = application.status === 'failed'
        ? { phase: 'error' as const, reason: 'activationFailed' as const, message: application.error || undefined } : undefined;
      await onInstalled();
      setOperations(current => ({ ...current, [key]: failure }));
      setLastInstalled(failure ? null : key);
    } catch (error) {
      setOperations(current => ({ ...current, [key]: { phase: 'error', reason: installedOnHost ? 'refreshFailed' : 'installFailed', message: String(error) } }));
    } finally {
      pending.current.delete(key);
      inventoryGeneration.current++;
      setInventoryLoading(true);
      setInventoryRevision(value => value + 1);
    }
  };
  if (!active) return null;

  const link = (url: string, text: ReactNode, className = 'plugin-market__link', description?: string) => (
    <a className={className} href={url} title={description} aria-label={description} target="_blank" rel="noreferrer" onClick={event => {
      event.preventDefault();
      setLinkError('');
      void openExternalUrl(url).catch(error => setLinkError(String(error)));
    }}>{text}</a>
  );
  const directory = catalog.data;
  const modern = directory && 'native' in directory;
  const wrongTarget = !!(modern && native.host && directory.target !== native.host.target);
  const view = marketplaceView(directory ?? { entries: [] }, directory && !wrongTarget ? native.host : null,
    { language, kind, tags, query, verified, page });
  const selected = (id: string) => tags.includes(id);
  const filtered = !!(tags.length || verified || query || kind !== 'all');
  const reset = () => {
    setTags([]);
    setQuery('');
    setVerified(false);
    setKind('all');
    setPage(1);
    search.current?.focus();
  };
  const topicText = (labels?: MarketplaceTag[]) => labels?.map(tag => tagLabel(tag, language)).join(' · ');
  const loading = catalog.phase === 'loading';
  const ready = catalog.phase === 'ready' && !wrongTarget;
  const refresh = () => {
    if (wrongTarget && !native.busy && native.transfer.phase !== 'confirm') {
      setCatalog({ phase: 'loading' });
      native.reload();
    }
    setLastInstalled(null);
    setOperations(current => Object.fromEntries(Object.entries(current).filter(([, op]) => op?.phase === 'busy')));
    setRevision(value => value + 1);
  };
  return <section className="plugin-market" aria-label={label('discover')}>
    <label className="plugin-market__source">{label('directory')}
      <NativeSelect aria-label={label('directory')} value={source} onChange={event => {
        setLinkError('');
        setSource(event.target.value as typeof source);
      }}>
        <option value="achbit">Achbit</option>
        <option value="github">{label('github')}</option>
        <option value="pi">Pi · npm</option>
        <option value="dsh">DeepSeek Harness · GitHub</option>
      </NativeSelect>
      <span className="plugin-market__meta">{label(source === 'achbit' ? 'reviewed' : 'unreviewed')}</span>
    </label>
    {linkError && <PluginFailure language={language} summary={label('linkFailed')} detail={linkError} />}
    {source !== 'achbit' ? <ExternalPluginMarketplace key={source} source={source} language={language} link={link} /> : <>
    <div className="plugin-market__tools">
      <label className="plugin-market__search"><UiIcon name="search" size={16} />
        <input ref={search} type="search" aria-label={label('search')} placeholder={label('search')} value={query} onChange={event => { setQuery(event.target.value); setPage(1); }} />
      </label>
      <label className="plugin-market__verified"><input type="checkbox" checked={verified} onChange={event => { setVerified(event.target.checked); setPage(1); }} />{label('verifiedOnly')}</label>
      <IconButton icon="refresh" size="compact" aria-label={t(language, 'settings.plugins.refresh')} onClick={refresh} />
      {link(PLUGIN_MARKETPLACE_REPOSITORY_URL + '/blob/main/' + (language === 'zh-CN' ? 'CONTRIBUTING.zh-CN.md' : 'CONTRIBUTING.md'), label('contribute'))}
    </div>
    <div className="plugin-market__filters">
      <SegmentedControl className="plugin-market__categories" aria-label={label('categories')}>
        {kinds.map(value => <Button key={value} size="compact" aria-pressed={kind === value} onClick={() => { setKind(value); setPage(1); }}>{label('category.' + value)}</Button>)}
      </SegmentedControl>
      {ready && <span role="status" className="plugin-market__meta">{label('results', { count: String(view.total) })}</span>}
      {filtered && <Button size="compact" onClick={reset}>{label('reset')}</Button>}
    </div>
    {!!view.tags.length && directory && !wrongTarget && <div role="group" className="plugin-market__tags" aria-label={label('tags')}>
      {view.tags.map(({ count, ...tag }, index) => (expanded || index < 8 || selected(tag.id)) &&
        <Button size="compact" key={tag.id} aria-pressed={selected(tag.id)} aria-label={tagLabel(tag, language)}
          variant={selected(tag.id) ? 'primary' : 'secondary'}
          disabled={!count && !selected(tag.id)} onClick={() => {
            setTags(previous => previous.includes(tag.id) ? previous.filter(id => id !== tag.id) : [...previous, tag.id]);
            setPage(1);
          }}>
          {selected(tag.id) && <UiIcon name="check" size={12} />}
          <span>{tagLabel(tag, language)}</span><span className="plugin-market__count">{count}</span>
        </Button>)}
      {view.tags.length > 8 && <Button size="compact" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
        {label(expanded ? 'lessTags' : 'moreTags')}
      </Button>}
    </div>}
    {inventoryError && <PluginFailure language={language} summary={label('inventoryFailed')} detail={inventoryError} />}
    {loading && <p role="status">{label('loading')}</p>}
    {(catalog.phase === 'failed' || wrongTarget) && <div>
      <PluginFailure language={language} summary={label(wrongTarget ? 'targetChanged' : 'failed')}
        detail={catalog.phase === 'failed' ? catalog.message : undefined} />
      <Button onClick={refresh}>{label('retry')}</Button>
    </div>}
    {!wrongTarget && (modern ? view.native.map(({ entry, listing }) =>
      <NativeMarketEntry selections={selections} key={JSON.stringify([directory.target, entry.registrationId, entry.version])}
        entry={entry} language={language} manager={native} manage={manageNative}
        versions={listing?.versions} topics={topicText(listing?.tags)} failed={!ready} />)
      : !!view.native.length && <NativeMarket selections={selections} key={native.host?.target} entries={view.native.map(row => row.entry)}
        revision={revision} language={language} manager={native} manage={manageNative} />)}
    {ready && !view.total && <p role="status" className="settings-plugin-empty">{label(filtered ? 'noMatch' : 'empty')}</p>}
    {!wrongTarget && view.entries.map(entry => {
      const key = entry.kind + ':' + (entry.install?.manifestId ?? entry.id);
      const manifestId = entry.install?.manifestId;
      const matches = installed.filter(item => item.kind === entry.kind && item.id === manifestId);
      const verifiedMatches = matches.filter(item => matchesMarketplaceReceipt(item, entry));
      const local = verifiedMatches[0] ?? matches[0];
      const operation = operations[key];
      const busy = operation?.phase === 'busy';
      const download = link(entry.downloadUrl, label('download'));
      return <article key={entry.id} aria-label={entry.name} className="plugin-market__entry">
        <span className="plugin-market__icon" aria-hidden="true"><UiIcon name={icons[entry.kind]} size={19} /></span>
        <div className="plugin-market__copy">
          <div className="plugin-market__title">
            <h3>{entry.name}</h3>
            <span className="plugin-market__topics">{[label(entry.kind), topicText(entry.tags)].filter(Boolean).join(' · ')}</span>
          </div>
          <p className="plugin-market__description">{language === 'zh-CN' ? entry.descriptionZhCN ?? entry.description : entry.description}</p>
          <div className="plugin-market__meta">{entry.author} · {/^v\d/i.test(entry.version) ? entry.version : 'v' + entry.version}</div>
        </div>
        <div className="plugin-market__action">
          {busy ? <Button variant="outline" size="compact" disabled aria-busy="true">{label('installing')}</Button>
            : local ? <Button variant="secondary" size="compact" disabled={!ready || inventoryLoading || !!inventoryError} onClick={() => onManage(verifiedMatches.length === 1 || matches.length === 1 ? local : null)}>{label('manage')}</Button>
            : entry.install ? <Button variant="outline" size="compact" disabled={!ready || inventoryLoading || !!inventoryError} onClick={() => void install(entry, key)}>{label('install')}</Button>
            : link(entry.downloadUrl, label('downloadShort'), 'plugin-market__download')}
        </div>
        {local && !verifiedMatches.length && !inventoryLoading && !inventoryError &&
          <p className="plugin-market__details">{label('localOnly')}</p>}
        {lastInstalled === key && verifiedMatches.length > 0 && !inventoryLoading && !inventoryError && <p role="status" className="plugin-market__success">{label('installed')}</p>}
        {operation?.phase === 'error' && <PluginFailure language={language} summary={label(operation.reason)} detail={operation.message} />}
        <details className="plugin-market__details">
          <DisclosureSummary>{label('details')}</DisclosureSummary>
          <dl>
            <dt>{label('source')}</dt><dd>{link(entry.sourceUrl, <code>{entry.sourceCommit.slice(0, 12)}</code>, undefined, label('source') + ' ' + entry.sourceCommit)}</dd>
            <dt>{label('license')}</dt><dd>{link(entry.licenseUrl, entry.licenseName)} · {label(entry.licenseKind)}</dd>
            {entry.verification && <><dt>{label('verification')}</dt><dd>{entry.verification.kind === 'publisher' ? label('publisher')
              : label('installation', { platform: entry.verification.platform!, version: entry.version })}
              {entry.verification.evidenceUrl && <> · {link(entry.verification.evidenceUrl, label('evidence'))}</>}
            </dd></>}
            <dt>{label('package')}</dt><dd>{download}</dd>
          </dl>
        </details>
      </article>;
    })}
    {ready && <MarketplacePages language={language} page={view.page} total={view.pageCount} changePage={setPage} />}
    </>}
  </section>;
}
