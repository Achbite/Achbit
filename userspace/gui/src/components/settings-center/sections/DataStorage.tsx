import { useEffect, useEffectEvent, useRef, useState } from 'react';
import { Button, DisclosureSummary, ModalDialog, UiIcon } from '../../../ui-components';
import { clearPackageCache, storageCounts, storageOverview, storageSessions, type ChatCounts, type StorageFilter, type StorageOverview } from '../../../services/storageManagement';
import { HistorySettings } from './HistorySettings';
import { useUiOwner } from '../../../ui-ownership/useUiOwner';
import { SessionManager } from './StorageSessions';
import { bytes, failure } from './storage/storageFormat';
import { useLocalAgentStore } from '../../../state/localAgentStore';
import { readStorageWhenReady } from '../../../services/storageRead';
import './dataStorage.css';

const conversationCategories = [
  ['sessions', '对话记录', 'Messages'], ['attachments', '附件和交付文件', 'Attachments and files'],
  ['index', '历史索引', 'Search index'], ['memory', '近期任务', 'Task notes'],
] as const;
const issues: Record<string, [string, string]> = {
  changed: ['目录身份已变化', 'Directory replaced'], unfinished: ['创建未完成', 'Creation interrupted'],
  missing: ['已登记的目录缺失', 'Missing directory'], unclaimed: ['未确认归属', 'Unclaimed'],
  statistics: ['用量未拆分', 'Breakdown unavailable'], unreadable: ['无法读取', 'Unreadable'],
  link: ['已跳过链接', 'Link skipped'],
};

function StorageUsage({ summary, chinese: zh }: { summary: StorageOverview; chinese: boolean }) {
  const data = summary.storage;
  const size = (key: string) => data.categories[key] ?? 0;
  const conversations = conversationCategories.reduce((total, [key]) => total + size(key), 0);
  const groups = [
    ['sessions', zh ? '对话数据' : 'Chat data', conversations],
    ['outputs', zh ? '工具输出' : 'Tool outputs', size('outputs')],
    ['workdirs', zh ? '工作目录' : 'Workspaces', size('workdirs')],
    ['cache', zh ? '共享缓存' : 'Shared cache', size('cache')],
    ['other', zh ? '日志及其他' : 'Logs and other', size('other')],
  ] as const;
  const folderNames: Record<string, string> = zh
    ? { data: '应用数据', cache: '缓存', logs: '日志', temp: '临时文件', config: '配置' }
    : { data: 'App data', cache: 'Cache', logs: 'Logs', temp: 'Temporary files', config: 'Configuration' };
  const stats = [
    [zh ? '主对话' : 'Chats', summary.main], [zh ? '独立分支' : 'Branches', summary.branches],
    [zh ? '用户消息' : 'User messages', summary.messages], [zh ? '子代理' : 'Child agents', summary.agents],
    [zh ? '执行次数' : 'Runs', summary.runs],
  ] as const;
  return <section className="storage-usage" aria-label={zh ? '存储用量' : 'Storage usage'}>
    <div className="storage-distribution" aria-hidden="true">
      {groups.map(([key, , value]) => <span key={key} data-kind={key} style={{ flexGrow: value }} />)}
    </div>
    <dl className="storage-legend">
      {groups.map(([key, label, value]) => <div key={key} data-kind={key}>
        <dt><i aria-hidden="true" />{label}</dt><dd>{bytes(value)}</dd>
      </div>)}
    </dl>
    <details>
      <DisclosureSummary>{zh ? '工具输出明细' : 'Tool output breakdown'}</DisclosureSummary>
      <dl className="storage-breakdown">
        <div><dt>{zh ? '模型通信原始归档' : 'Raw model traffic'}</dt><dd>{bytes(data.providerArchiveBytes)}</dd></div>
        <div><dt>{zh ? '文件变更快照' : 'File change snapshots'}</dt><dd>{bytes(data.fileChangeBytes)}</dd></div>
        <div><dt>{zh ? '其他输出' : 'Other outputs'}</dt><dd>{bytes(Math.max(0, size('outputs') - data.providerArchiveBytes - data.fileChangeBytes))}</dd></div>
      </dl>
      <p className="settings-field__description">{zh ? '已计入工具输出，随所属对话一起管理。' : 'Included in tool outputs and managed with the associated chats.'}</p>
    </details>
    <details>
      <DisclosureSummary>{zh ? '对话数据明细' : 'Chat data breakdown'}</DisclosureSummary>
      <dl className="storage-breakdown">{conversationCategories.map(([key, name, en]) => <div key={key}>
        <dt>{zh ? name : en}</dt><dd>{bytes(size(key))}</dd>
      </div>)}</dl>
    </details>
    <details>
      <DisclosureSummary>{zh ? '各文件夹用量' : 'Storage by folder'}</DisclosureSummary>
      {data.folders.map(folder => <div className="storage-row" key={folder.name}>
        <div><strong>{folderNames[folder.name] ?? folder.name}</strong><p className="settings-field__description">{folder.path}</p></div>
        <span>{bytes(folder.bytes)}</span>
      </div>)}
      <p className="settings-field__description">{zh
        ? '文件大小合计 ' + bytes(data.logicalBytes) + '。数据库中的共享页和预留空间可能不会立即释放。'
        : 'Logical size ' + bytes(data.logicalBytes) + '. Shared and reserved database pages may remain allocated.'}</p>
      <p className="settings-field__description">{zh
        ? '共享 ' + bytes(data.sharedBytes) + ' · 可重建 ' + bytes(data.rebuildableBytes) + '。两项可能重叠，已计入总量。'
        : 'Shared ' + bytes(data.sharedBytes) + ' · Rebuildable ' + bytes(data.rebuildableBytes) + '. These may overlap and are included above.'}</p>
    </details>
    <details>
      <DisclosureSummary>{zh ? '会话统计与模型用量' : 'Chat activity and model usage'}</DisclosureSummary>
      <dl className="storage-totals">{stats.map(([label, value]) => <div key={label}>
        <dt>{label}</dt><dd>{value.toLocaleString()}</dd>
      </div>)}</dl>
      {summary.indexing > 0 && <p className="settings-field__description">{zh ? '消息索引正在更新，统计暂不完整。' : 'Message counts are partial while indexing.'}</p>}
      <p className="settings-field__description">{zh ? '已记录的模型用量' : 'Recorded model usage'} · {summary.usage.reported.toLocaleString()} / {summary.usage.calls.toLocaleString()} {zh ? '次请求' : 'requests'} · {zh ? '输入' : 'Input'} {summary.usage.input?.toLocaleString() ?? '—'} · {zh ? '输出' : 'Output'} {summary.usage.output?.toLocaleString() ?? '—'} tokens</p>
    </details>
    {data.issueCount > 0 && <details>
      <DisclosureSummary>{zh ? '需要核查' : 'Needs review'} · {data.issueCount.toLocaleString()}</DisclosureSummary>
      <p className="settings-field__description">{zh ? '这些项目不会自动删除。最多显示前 32 项。' : 'These items will not be removed automatically. Showing up to 32.'}</p>
      {data.issues.map((issue, index) => <div className="storage-issue" key={index}>
        <strong>{issues[issue.kind]?.[zh ? 0 : 1] ?? issue.kind}</strong><span>{issue.path}</span>
      </div>)}
    </details>}
  </section>;
}

export default function DataStorage({ chinese: zh, active }: { chinese: boolean; active: boolean }) {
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
      <Button variant="secondary" {...identity.action('manage.' + key, 'click')} aria-label={(review ? (zh ? '查看' : 'Review ') : (zh ? '管理' : 'Manage ')) + label}
        disabled={!ready || clearing} onClick={() => setFilter(key)}>{review ? (zh ? '查看' : 'Review') : (zh ? '管理' : 'Manage')}</Button>
    </div>;
  const inactive = estimate && !stale ? (zh
    ? '至少 30 天未更新 · ' + estimate.total + ' 个对话 · 私有文件 ' + bytes(estimate.privateBytes)
    : 'Idle for 30+ days · ' + estimate.total + ' chats · Private files ' + bytes(estimate.privateBytes))
    : (zh ? '查看至少 30 天未更新的对话和所属文件。' : 'Review chats idle for 30 days or more and their files.');

  return <div className="storage-page">
    <h2 className="settings-title">{zh ? '数据与存储' : 'Data & storage'}</h2>
    <section className="storage-scan">
      <div className="storage-heading">
        <h3>{storage ? (zh ? 'Achbit 占用 ' : 'Achbit uses ') + bytes(storage.totalBytes) : (zh ? '设备存储' : 'Device storage')}</h3>
        <Button variant={storage ? 'secondary' : 'primary'} {...identity.action('scan', 'click')} disabled={!ready || busy || clearing} onClick={() => void scan()}>
          <UiIcon name={storage ? 'refresh' : 'search'} size={14} />
          {busy ? (zh ? '扫描中…' : 'Scanning…') : storage ? (zh ? '重新扫描' : 'Scan again') : (zh ? '扫描空间' : 'Scan storage')}
        </Button>
      </div>
      {busy ? <div className="storage-progress" role="status">
        <progress aria-label={zh ? '扫描空间' : 'Scanning storage'} />
        <p className="settings-field__description">{zh ? '正在检查对话、工作目录和缓存…' : 'Checking chats, workspaces and caches…'}</p>
      </div> : !storage ? <p className="settings-field__description">{zh ? '查看对话、工作目录和缓存的占用，选择要清理的项目。扫描不会删除文件。'
        : 'Check the space used by chats, workspaces and caches. Scanning leaves all files intact.'}</p>
        : stale && <p className="settings-field__description" role="status">{zh ? '显示上次扫描的占用。重新扫描可更新数据。' : 'Showing previous usage. Scan again to update it.'}</p>}
      {active && !ready && (startupError ? <p role="alert" className="settings-error">{startupError}</p>
        : <p role="status">{zh ? '正在启动，稍后自动更新…' : 'Starting up. This page will update automatically…'}</p>)}
      {error && <p role="alert" className="settings-error">{error}</p>}
    </section>
    {summary && storage && <>
      <StorageUsage summary={summary} chinese={zh} />
      <section className="settings-group">
        <h3 className="settings-card__title">{zh ? '清理空间' : 'Free up space'}</h3>
        <div className="settings-card settings-card__body">
          <div className="storage-row">
            <div><strong>{cleared ? (zh ? '缓存已清理' : 'Cache cleared') : (zh ? '可清理缓存' : 'Removable cache') + ' · ' + bytes(storage.reclaimableBytes)}</strong>
              <p className="settings-field__description">{zh ? '仅清理可重新下载的依赖包，保留对话和工作文件。' : 'Remove downloaded packages only. Chats and working files are kept.'}</p>
            </div>
            <Button variant="secondary" {...identity.action('cache.review', 'click')} disabled={!ready || busy || clearing || cleared || !storage.cachePreview}
              onClick={() => { setPreview(storage); setChecked(false); }}>{zh ? '查看' : 'Review'}</Button>
          </div>
          {manage('inactive', zh ? '不活跃的对话' : 'Inactive chats', inactive, true)}
        </div>
      </section>
    </>}
    <section className="settings-group">
      <h3 className="settings-card__title">{zh ? '会话管理' : 'Chat management'}</h3>
      <div className="settings-card settings-card__body">
        {ready && countError && <div className="storage-row">
          <p className="settings-error" role="alert">{countError}</p>
          <Button size="compact" onClick={() => setRevision(n => n + 1)}>{zh ? '重试' : 'Retry'}</Button>
        </div>}
        {manage('all', zh ? '全部对话' : 'All chats', counts ? (zh
          ? (counts.sessions - counts.branches) + ' 个主对话 · ' + counts.branches + ' 个独立分支'
          : (counts.sessions - counts.branches) + ' chats · ' + counts.branches + ' branches')
          : (zh ? '搜索、归档或删除对话。' : 'Find, archive or delete chats.'))}
        {manage('archived', (zh ? '已归档的对话' : 'Archived chats') + (counts ? ' · ' + counts.archived : ''),
          zh ? '恢复或删除已归档的对话。' : 'Restore or delete archived chats.')}
        {!!counts?.pending && manage('pending', (zh ? '未完成的清理' : 'Pending cleanup') + ' · ' + counts.pending,
          zh ? '查看中断的清理任务并继续。' : 'Review interrupted cleanup jobs and resume them.', true)}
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
    {active && ready && preview && <ModalDialog className="storage-modal" aria-label={zh ? '清理缓存' : 'Clear cache'} busy={clearing} onClose={() => setPreview(null)}>
      <div className="storage-sheet storage-sheet--small">
        <h3>{zh ? '清理缓存' : 'Clear cache'}</h3>
        <label className="storage-cache-choice"><input type="checkbox" checked={checked} disabled={clearing}
          onChange={e => setChecked(e.target.checked)} />{zh ? 'npm、pip 和 Yarn 依赖缓存' : 'npm, pip and Yarn caches'} · {bytes(preview.reclaimableBytes)}</label>
        <p>{zh ? '下次安装依赖可能需要重新下载。保留运行中的任务、项目文件、对话、工具输出及未确认归属的数据。'
          : 'Packages may need to be downloaded again. Running tasks, project files, chats, tool outputs and unclaimed data are protected.'}</p>
        {preview.pendingCache > 0 && <p>{zh ? '继续上次中断的缓存清理' : 'Resume interrupted cache cleanup'} · {preview.pendingCache}</p>}
        <footer><Button disabled={clearing} onClick={() => setPreview(null)}>{zh ? '取消' : 'Cancel'}</Button>
          <Button disabled={!checked || clearing} variant="danger" {...identity.action('cache.confirm', 'click')} onClick={() => void clear()}>{clearing ? (zh ? '正在清理…' : 'Clearing…') : (zh ? '清理缓存' : 'Clear cache')}</Button></footer>
      </div>
    </ModalDialog>}
  </div>;
}
