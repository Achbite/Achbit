import { t } from '../../../i18n';
import { useEffect, useEffectEvent, useRef, useState } from 'react';
import { Button, DisclosureSummary, ModalDialog, UiIcon } from '../../../ui-components';
import { clearPackageCache, storageCounts, storageOverview, storageSessions, type ChatCounts, type StorageFilter, type StorageOverview } from '../../../services/storageManagement';
import { StorageMaintenance } from './storage/StorageMaintenance';
import { HistorySettings } from './HistorySettings';
import { useUiOwner } from '../../../ui-ownership/useUiOwner';
import { SessionManager } from './StorageSessions';
import { bytes, failure } from './storage/storageFormat';
import { useLocalAgentStore } from '../../../state/localAgentStore';
import { readStorageWhenReady } from '../../../services/storageRead';
import './dataStorage.css';

const conversationCategories = [
  ['sessions', 'settings.dataStorage.messages'], ['attachments', 'settings.dataStorage.attachmentsAndFiles'],
  ['index', 'settings.dataStorage.searchIndex'], ['memory', 'settings.dataStorage.taskNotes'],
] as const;
const issues: Record<string, string> = {
  changed: 'settings.dataStorage.directoryReplaced', unfinished: 'settings.dataStorage.creationInterrupted',
  missing: 'settings.dataStorage.missingDirectory', unclaimed: 'settings.dataStorage.unclaimed',
  statistics: 'settings.dataStorage.breakdownUnavailable', unreadable: 'settings.dataStorage.unreadable',
  link: 'settings.dataStorage.linkSkipped',
};

function StorageUsage({ summary, chinese: zh }: { summary: StorageOverview; chinese: boolean }) {
  const language = zh ? 'zh-CN' : 'en-US';
  const data = summary.storage;
  const size = (key: string) => data.categories[key] ?? 0;
  const conversations = conversationCategories.reduce((total, [key]) => total + size(key), 0);
  const groups = [
    ['sessions', t(language, 'settings.dataStorage.chatData'), conversations],
    ['outputs', t(language, 'settings.dataStorage.toolOutputs'), size('outputs')],
    ['workdirs', t(language, 'settings.dataStorage.workspaces'), size('workdirs')],
    ['cache', t(language, 'settings.dataStorage.sharedCache'), size('cache')],
    ['other', t(language, 'settings.dataStorage.logsAndOther'), size('other')],
  ] as const;
  const folderNames: Record<string, string> = {
    data: t(language, 'settings.storage.folder.data'),
    cache: t(language, 'settings.storage.folder.cache'),
    logs: t(language, 'settings.storage.folder.logs'),
    temp: t(language, 'settings.storage.folder.temp'),
    config: t(language, 'settings.storage.folder.config'),
  };
  const stats = [
    [t(language, 'settings.dataStorage.chats'), summary.main], [t(language, 'settings.dataStorage.branches'), summary.branches],
    [t(language, 'settings.dataStorage.userMessages'), summary.messages], [t(language, 'settings.dataStorage.childAgents'), summary.agents],
    [t(language, 'settings.dataStorage.runs'), summary.runs],
  ] as const;
  return <section className="storage-usage" aria-label={t(language, 'settings.dataStorage.storageUsage')}>
    <div className="storage-distribution" aria-hidden="true">
      {groups.map(([key, , value]) => <span key={key} data-kind={key} style={{ flexGrow: value }} />)}
    </div>
    <dl className="storage-legend">
      {groups.map(([key, label, value]) => <div key={key} data-kind={key}>
        <dt><i aria-hidden="true" />{label}</dt><dd>{bytes(value)}</dd>
      </div>)}
    </dl>
    <details>
      <DisclosureSummary>{t(language, 'settings.dataStorage.toolOutputBreakdown')}</DisclosureSummary>
      <dl className="storage-breakdown">
        <div><dt>{t(language, 'settings.dataStorage.rawModelTraffic')}</dt><dd>{bytes(data.providerArchiveBytes)}</dd></div>
        <div><dt>{t(language, 'settings.dataStorage.fileChangeSnapshots')}</dt><dd>{bytes(data.fileChangeBytes)}</dd></div>
        <div><dt>{t(language, 'settings.dataStorage.otherOutputs')}</dt><dd>{bytes(Math.max(0, size('outputs') - data.providerArchiveBytes - data.fileChangeBytes))}</dd></div>
      </dl>
      <p className="settings-field__description">{t(language, 'settings.dataStorage.toolOutputOwnership')}</p>
    </details>
    <details>
      <DisclosureSummary>{t(language, 'settings.dataStorage.chatDataBreakdown')}</DisclosureSummary>
      <dl className="storage-breakdown">{conversationCategories.map(([key, name]) => <div key={key}>
        <dt>{t(language, name)}</dt><dd>{bytes(size(key))}</dd>
      </div>)}</dl>
    </details>
    <details>
      <DisclosureSummary>{t(language, 'settings.dataStorage.storageByFolder')}</DisclosureSummary>
      {data.folders.map(folder => <div className="storage-row" key={folder.name}>
        <div><strong>{folderNames[folder.name] ?? folder.name}</strong><p className="settings-field__description">{folder.path}</p></div>
        <span>{bytes(folder.bytes)}</span>
      </div>)}
      <p className="settings-field__description">{t(language, 'settings.storage.logicalSize', { size: bytes(data.logicalBytes) })}</p>
      <p className="settings-field__description">{t(language, 'settings.storage.shared', { size: bytes(data.sharedBytes), rebuildable: bytes(data.rebuildableBytes) })}</p>
    </details>
    <details>
      <DisclosureSummary>{t(language, 'settings.dataStorage.activityAndUsage')}</DisclosureSummary>
      <dl className="storage-totals">{stats.map(([label, value]) => <div key={label}>
        <dt>{label}</dt><dd>{value.toLocaleString()}</dd>
      </div>)}</dl>
      {summary.indexing > 0 && <p className="settings-field__description">{t(language, 'settings.dataStorage.partialMessageCount')}</p>}
      <p className="settings-field__description">{t(language, 'settings.dataStorage.recordedModelUsage')} · {summary.usage.reported.toLocaleString()} / {summary.usage.calls.toLocaleString()} {t(language, 'settings.dataStorage.requests')} · {t(language, 'settings.dataStorage.input')} {summary.usage.input?.toLocaleString() ?? '—'} · {t(language, 'settings.dataStorage.output')} {summary.usage.output?.toLocaleString() ?? '—'} tokens</p>
    </details>
    {data.issueCount > 0 && <details>
      <DisclosureSummary>{t(language, 'settings.dataStorage.needsReview')} · {data.issueCount.toLocaleString()}</DisclosureSummary>
      <p className="settings-field__description">{t(language, 'settings.dataStorage.preservedItems')}</p>
      {data.issues.map((issue, index) => <div className="storage-issue" key={index}>
        <strong>{Object.hasOwn(issues, issue.kind) ? t(language, issues[issue.kind]) : issue.kind}</strong><span>{issue.path}</span>
      </div>)}
    </details>}
  </section>;
}

export default function DataStorage({ chinese: zh, active }: { chinese: boolean; active: boolean }) {
  const language = zh ? 'zh-CN' : 'en-US';
  const identity = useUiOwner('storage');
  const ready = useLocalAgentStore(state => state.runtimeReady);
  const startupError = useLocalAgentStore(state => state.errorSource === 'initialization' ? state.error : null);
  const [countError, setCountError] = useState('');
  const countRequest = useRef<AbortController | null>(null);
  const [summary, setSummary] = useState<StorageOverview | null>(null);
  const [counts, setCounts] = useState<ChatCounts>();
  const [revision, setRevision] = useState(0);
  const [estimate, setEstimate] = useState<{ total: number; privateBytes: number }>();
  const [stale, setStale] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [filter, setFilter] = useState<StorageFilter | null>(null);
  const [preview, setPreview] = useState<StorageOverview['storage'] | null>(null);
  const [checked, setChecked] = useState(false);
  const [clearing, setClearing] = useState(false);
  const [cleared, setCleared] = useState(false);
  const scanRequest = useRef<AbortController | null>(null);
  useEffect(() => {
    if (!active || !ready) return;
    const controller = new AbortController();
    countRequest.current = controller;
    setCountError('');
    storageCounts(controller.signal).then(data => {
      if (!controller.signal.aborted) setCounts(data);
    }).catch(reason => { if (!controller.signal.aborted) setCountError(failure(reason, zh)); });
    return () => controller.abort();
  }, [active, ready, zh, revision]);
  // Only entry and the refresh action start a walk. Count updates, locale
  // changes and closing a dialog must not start another one.
  const scanOnEntry = useEffectEvent(() => { void scan(); });
  useEffect(() => {
    if (!active || !ready) { setBusy(false); return; }
    scanOnEntry();
    return () => {
      scanRequest.current?.abort();
      scanRequest.current = null;
    };
  }, [active, ready]);

  async function scan() {
    if (!active || !ready || scanRequest.current || clearing) return;
    const controller = new AbortController();
    scanRequest.current = controller;
    setBusy(true); setError('');
    try {
      const fresh = await readStorageWhenReady(storageOverview, controller.signal);
      if (controller.signal.aborted) return;
      countRequest.current?.abort();
      setCountError('');
      setSummary(fresh); setStale(false); setCleared(false); setEstimate(undefined);
      setCounts({ sessions: fresh.main + fresh.branches, branches: fresh.branches, archived: fresh.archived, pending: fresh.pending });
      const { total, privateBytes } = await storageSessions({ filter: 'inactive', sort: 'largest', inactiveDays: 30, query: '' }, null, controller.signal);
      if (!controller.signal.aborted) setEstimate({ total, privateBytes });
    } catch (reason) {
      if (!controller.signal.aborted) setError(failure(reason, zh));
    } finally {
      if (scanRequest.current === controller) {
        scanRequest.current = null;
        setBusy(false);
      }
    }
  }
  async function clear() {
    if (!preview?.cachePreview || !checked || clearing) return;
    setClearing(true); setError('');
    try {
      await clearPackageCache(preview.cachePreview);
      setCleared(true);
    } catch (reason) {
      setError(failure(reason, zh));
    } finally {
      setStale(true); setPreview(null); setClearing(false);
    }
  }
  const storage = summary?.storage;
  const manage = (key: StorageFilter, label: string, description: string, review = false) =>
    <div className="storage-row">
      <div><strong>{label}</strong><p className="settings-field__description">{description}</p></div>
      <Button variant="secondary" {...identity.action('manage.' + key, 'click')} aria-label={t(language, review ? 'settings.dataStorage.reviewLabel' : 'settings.dataStorage.manageLabel', { label })}
        disabled={!ready || clearing} onClick={() => setFilter(key)}>{t(language, review ? 'settings.dataStorage.reviewAction' : 'settings.dataStorage.manageAction')}</Button>
    </div>;
  const inactive = estimate && !stale ? (t(language, 'settings.storage.inactive', { count: estimate.total, size: bytes(estimate.privateBytes) }))
    : (t(language, 'settings.dataStorage.inactiveChatsHint'));

  return <div className="storage-page">
    <h2 className="settings-title">{t(language, 'settings.dataStorage.dataStorage')}</h2>
    <section className="storage-scan">
      <div className="storage-heading">
        <h3>{storage ? (t(language, 'settings.dataStorage.achbitUses')) + bytes(storage.totalBytes) : (t(language, 'settings.dataStorage.deviceStorage'))}</h3>
        <Button variant={storage ? 'secondary' : 'primary'} {...identity.action('scan', 'click')} disabled={!ready || busy || clearing} onClick={() => void scan()}>
          <UiIcon name={storage ? 'refresh' : 'search'} size={14} />
          {busy ? (t(language, 'settings.dataStorage.scanning')) : storage ? (t(language, 'settings.dataStorage.scanAgain')) : (t(language, 'settings.dataStorage.scanStorage'))}
        </Button>
      </div>
      {busy ? <div className="storage-progress" role="status">
        <progress aria-label={t(language, 'settings.dataStorage.scanningStorage')} />
        <p className="settings-field__description">{t(language, 'settings.dataStorage.scanningHint')}</p>
      </div> : !storage ? <p className="settings-field__description">{t(language, 'settings.dataStorage.scanHint')}</p>
        : stale && <p className="settings-field__description" role="status">{t(language, 'settings.dataStorage.staleScan')}</p>}
      {active && !ready && (startupError ? <p role="alert" className="settings-error">{startupError}</p>
        : <p role="status">{t(language, 'settings.dataStorage.starting')}</p>)}
      {error && <p role="alert" className="settings-error">{error}</p>}
    </section>
    {summary && storage && <>
      <StorageUsage summary={summary} chinese={zh} />
      <section className="settings-group">
        <h3 className="settings-card__title">{t(language, 'settings.dataStorage.freeUpSpace')}</h3>
        <div className="settings-card settings-card__body">
          {storage.databases && <StorageMaintenance databases={storage.databases} identity={identity} language={language}
            active={active && ready} disabled={!ready || clearing || busy || stale} setClearing={setClearing}
            refresh={() => { setStale(true); void scan(); }} />}
          <div className="storage-row">
            <div><strong>{cleared ? (t(language, 'settings.dataStorage.cacheCleared')) : (t(language, 'settings.dataStorage.removableCache')) + ' · ' + bytes(storage.reclaimableBytes)}</strong>
              <p className="settings-field__description">{t(language, 'settings.dataStorage.packageRemovalScope')}</p>
            </div>
            <Button variant="secondary" {...identity.action('cache.review', 'click')} disabled={!ready || busy || clearing || cleared || !storage.cachePreview}
              onClick={() => { setPreview(storage); setChecked(false); }}>{t(language, 'settings.dataStorage.reviewAction')}</Button>
          </div>
          {manage('inactive', t(language, 'settings.dataStorage.inactiveChats'), inactive, true)}
        </div>
      </section>
    </>}
    <section className="settings-group">
      <h3 className="settings-card__title">{t(language, 'settings.dataStorage.chatManagement')}</h3>
      <div className="settings-card settings-card__body">
        {ready && countError && <div className="storage-row">
          <p className="settings-error" role="alert">{countError}</p>
          <Button size="compact" onClick={() => setRevision(n => n + 1)}>{t(language, 'settings.dataStorage.retry')}</Button>
        </div>}
        {manage('all', t(language, 'settings.dataStorage.allChats'), counts ? (t(language, 'settings.storage.summary', { chats: counts.sessions - counts.branches, branches: counts.branches }))
          : (t(language, 'settings.dataStorage.manageChats')))}
        {manage('archived', (t(language, 'settings.dataStorage.archivedChats')) + (counts ? ' · ' + counts.archived : ''),
          t(language, 'settings.dataStorage.archivedChatsHint'))}
        {!!counts?.pending && manage('pending', (t(language, 'settings.dataStorage.pendingCleanup')) + ' · ' + counts.pending,
          t(language, 'settings.dataStorage.interruptedCleanup'), true)}
      </div>
    </section>
    {active && ready && <HistorySettings chinese={zh} />}
    {active && ready && filter && <SessionManager identity={identity} initial={filter} chinese={zh} scan={!summary ? { start: scan, busy, error } : undefined} onChange={removed => {
      scanRequest.current?.abort();
      scanRequest.current = null;
      setBusy(false);
      setRevision(n => n + 1);
      if (removed) setStale(true);
    }} onClose={() => setFilter(null)} />}
    {active && ready && preview && <ModalDialog className="storage-modal" aria-label={t(language, 'settings.dataStorage.clearCache')} busy={clearing} onClose={() => setPreview(null)}>
      <div className="storage-sheet storage-sheet--small">
        <h3>{t(language, 'settings.dataStorage.clearCache')}</h3>
        <label className="storage-cache-choice"><input type="checkbox" checked={checked} disabled={clearing}
          onChange={e => setChecked(e.target.checked)} />{t(language, 'settings.dataStorage.npmPipAndYarnCaches')} · {bytes(preview.reclaimableBytes)}</label>
        <p>{t(language, 'settings.dataStorage.downloadWarning')}</p>
        {preview.pendingCache > 0 && <p>{t(language, 'settings.dataStorage.resumeCleanup')} · {preview.pendingCache}</p>}
        <footer><Button disabled={clearing} onClick={() => setPreview(null)}>{t(language, 'settings.dataStorage.cancel')}</Button>
          <Button disabled={!checked || clearing} variant="danger" {...identity.action('cache.confirm', 'click')} onClick={() => void clear()}>{clearing ? (t(language, 'settings.dataStorage.clearing')) : (t(language, 'settings.dataStorage.clearCache'))}</Button></footer>
      </div>
    </ModalDialog>}
  </div>;
}
