import { useEffect, useId, useLayoutEffect, useRef, useState } from 'react';
import { Button, CloseButton, DisclosureSummary, IconButton, ModalDialog, NativeSelect, PanelHeader, RadioSegment, SegmentedControl } from '../../../ui-components';
import { canCleanInactive, changeArchive, removeInactiveChats, storageSessions } from '../../../services/storageManagement';
import type { Page, Removal, StorageFilter, StorageQuery, StorageSession, StorageSort } from '../../../services/storageManagement';
import type { useUiOwner } from '../../../ui-ownership/useUiOwner';
import { useLocalAgentStore } from '../../../state/localAgentStore';
import { focusOpenedPanel, returnFocusTo, useInteractionFocus } from '../../shared/interactionFocus';
import { useDismissibleLayer } from '../../shared/useDismissibleLayer';
import { bytes, failure } from './storageFormat';

const sorts: Record<StorageSort, [string, string]> = {
  recent: ['最近更新', 'Newest first'], oldest: ['最早更新', 'Oldest first'],
  largest: ['占用最大', 'Largest first'], smallest: ['占用最小', 'Smallest first'],
};
const filters: Record<StorageFilter, [string, string]> = {
  all: ['全部对话', 'All chats'], archived: ['已归档', 'Archived'],
  inactive: ['不活跃', 'Inactive'], pending: ['待清理', 'Pending cleanup'],
};

type StorageIdentity = ReturnType<typeof useUiOwner>;
type Scan = { start(): void; busy: boolean; error: string };
function ViewOptions({ identity, zh, view, update, busy, scan }: {
  identity: StorageIdentity; zh: boolean; view: StorageQuery; update(patch: Partial<StorageQuery>): void; busy: boolean; scan?: Scan;
}) {
  const id = useId();
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const interaction = useInteractionFocus();
  const title = zh ? '排序和筛选' : 'Sort and filter';
  const locale = zh ? 0 : 1;
  useDismissibleLayer({ open, roots: [panel, trigger], trigger, escapeCapture: true, onDismiss: () => setOpen(false) });
  useLayoutEffect(() => {
    if (open && panel.current) focusOpenedPanel(panel.current, panel.current.querySelector('input:checked'), interaction);
  }, [open, interaction]);
  return <>
    <IconButton icon="sort" {...identity.action('sort', 'click')} ref={trigger} disabled={busy}
      aria-label={title} aria-expanded={open} aria-controls={open ? id : undefined} onClick={() => setOpen(!open)} />
    {open && <div className="storage-options" id={id} ref={panel} data-native-overlay role="group" aria-label={title} tabIndex={-1}
      onKeyDown={e => {
        if (e.key !== 'Enter' || e.target instanceof HTMLButtonElement) return;
        e.preventDefault();
        returnFocusTo(trigger.current, interaction, panel.current);
        setOpen(false);
      }}>
      {(['sort', 'filter'] as const).map(key => {
        const heading = key === 'sort' ? (zh ? '排序' : 'Sort by') : (zh ? '筛选' : 'Filter');
        return <div key={key}><strong>{heading}</strong>
          <SegmentedControl role="radiogroup" aria-label={heading}>
            {Object.entries(key === 'sort' ? sorts : filters).map(([value, labels]) =>
              <RadioSegment key={value} value={value} name={id + key} checked={view[key] === value}
                disabled={!!scan && (value === 'largest' || value === 'smallest' || value === 'inactive')}
                onChange={() => update({ [key]: value })}
                onClick={e => { if (e.detail > 0) setOpen(false); }}>{labels[locale]}</RadioSegment>)}
          </SegmentedControl>
        </div>;
      })}
      {scan && <p>{zh ? '扫描后可按占用排序或查看不活跃的对话。' : 'Scan to sort by size or review inactive chats.'}
        <Button size="compact" variant="secondary" {...identity.action('scan.open', 'click')} disabled={scan.busy}
          onClick={() => { update({}); scan.start(); }}>
          {scan.busy ? (zh ? '扫描中…' : 'Scanning…') : (zh ? '扫描空间' : 'Scan storage')}
        </Button>
      </p>}
      {scan?.error && <p role="alert">{scan.error}</p>}
    </div>}
  </>;
}

function ConfirmRemoval({ identity, zh, rows, busy, completed, light, onClose, onRemove }: {
  identity: StorageIdentity; zh: boolean; rows: StorageSession[]; busy: boolean; completed: number; light: boolean; onClose(): void; onRemove(): void;
}) {
  const title = zh ? '确认删除' : 'Confirm deletion';
  const total = bytes(rows.reduce((n, row) => n + row.privateBytes, 0));
  const agents = rows.reduce((n, row) => n + row.agents, 0);
  const resume = rows.length === 1 && rows[0].pending;
  return <ModalDialog className="storage-modal storage-confirm" busy={busy} onClose={onClose} aria-label={title}>
    <div className="storage-sheet">
      <PanelHeader><h3>{title}</h3><CloseButton aria-label={zh ? '关闭' : 'Close'} onClick={onClose} disabled={busy} /></PanelHeader>
      <div className="storage-scroll">
        <p>{zh ? '永久删除 ' + rows.length + ' 个对话、' + agents + ' 个子代理及其附件和运行输出。执行删除时，私有工作目录及其中的全部内容都会被移除。'
          : 'Permanently remove the selected chats (' + rows.length + '), child agents (' + agents + '), attachments and run outputs. This deletes their private workspaces and everything in them at the time of deletion.'}</p>
        <p>{!light && (zh ? '预计释放 ' + total + '，实际释放量可能不同。' : 'Estimated space freed is ' + total + '. Actual space freed may vary. ')}
          {zh ? '保留共享文件及未选中的独立分支。' : 'Shared files and unselected branches are kept.'}</p>
        {rows.some(row => row.active) && <p>{zh ? '请先停止正在运行的任务，再删除对话。' : 'Stop running tasks before deleting the chat.'}</p>}
        {rows.map(row => <div className="storage-row" key={row.id}>
          <div><strong>{row.title}</strong>
            <p className="settings-field__description">{[
              row.project, (zh ? '子代理 ' : 'Child agents ') + row.agents,
              row.branches > 0 && (zh ? '直接分支 ' : 'Direct branches ') + row.branches,
              row.archived && (zh ? '已归档' : 'Archived'),
            ].filter(Boolean).join(' · ')}</p>
          </div>{!light && <span>{bytes(row.privateBytes)}</span>}
        </div>)}
      </div>
      <footer><Button disabled={busy} onClick={onClose}>{zh ? '取消' : 'Cancel'}</Button>
        <Button variant="danger" {...identity.action('remove.confirm', 'click')} disabled={busy} onClick={onRemove}>
          {busy ? (zh ? '正在清理 ' : 'Removing ') + completed + '/' + rows.length
            : resume ? (zh ? '继续清理' : 'Resume cleanup') : (zh ? '永久删除' : 'Delete permanently')}
        </Button></footer>
    </div>
  </ModalDialog>;
}

export function SessionManager({ identity, chinese: zh, initial, scan, onClose, onChange }: {
  identity: StorageIdentity; chinese: boolean; initial: StorageFilter; scan?: Scan; onClose(): void; onChange(removed: boolean): void;
}) {
  const [view, setView] = useState<StorageQuery>({ filter: initial, query: '', inactiveDays: 30, sort: 'recent' });
  const [search, setSearch] = useState(false);
  const [after, setAfter] = useState<Page['next']>(null);
  const [page, setPage] = useState<Page | null>(null);
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const [loading, setLoading] = useState(true);
  const [selected, setSelected] = useState<string[]>([]);
  const [confirm, setConfirm] = useState<StorageSession[] | null>(null);
  const [completed, setCompleted] = useState(0);
  const [results, setResults] = useState<Removal[]>([]);
  const [reload, setReload] = useState(0);
  const list = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const searchButton = useRef<HTMLButtonElement>(null);
  const interaction = useInteractionFocus();
  const searchId = useId();
  const light = !!scan;
  const inactive = view.filter === 'inactive';
  const chosen = page?.items.filter(row => selected.includes(row.id)) ?? [];

  useEffect(() => {
    const controller = new AbortController();
    setLoading(true);
    if (!after) {
      setPage(null);
      if (list.current) list.current.scrollTop = 0;
    }
    const timer = setTimeout(() => {
      storageSessions(view, after, controller.signal, light).then(next => {
        if (controller.signal.aborted) return;
        setPage(previous => after && previous ? { ...next, items: [...previous.items, ...next.items] } : next);
      }).catch(reason => { if (!controller.signal.aborted) setError(failure(reason, zh)); })
        .finally(() => { if (!controller.signal.aborted) setLoading(false); });
    }, view.query && !after ? 160 : 0);
    return () => { clearTimeout(timer); controller.abort(); };
  }, [view, after, reload, zh, light]);

  useEffect(() => {
    if (confirm || busy) return;
    const find = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing || !(e.metaKey || e.ctrlKey) || e.key.toLowerCase() !== 'f') return;
      e.preventDefault();
      setSearch(true);
      input.current?.select();
    };
    document.addEventListener('keydown', find, true);
    return () => document.removeEventListener('keydown', find, true);
  }, [confirm, busy]);
  useLayoutEffect(() => { if (search) input.current?.focus(); }, [search]);

  const update = (patch: Partial<StorageQuery>) => {
    setError(''); setAfter(null); setPage(null); setSelected([]); setResults([]);
    setView(previous => ({ ...previous, ...patch }));
  };
  const closeSearch = () => {
    returnFocusTo(searchButton.current, interaction, input.current);
    setSearch(false);
    if (view.query) update({ query: '' });
  };
  const act = async (rows: StorageSession[], remove: boolean) => {
    setError(''); setBusy(true); setCompleted(0); setResults([]);
    try {
      const store = useLocalAgentStore.getState();
      const row = rows[0];
      if (remove && inactive) setResults(await removeInactiveChats(rows, store.deleteSession, setCompleted));
      else if (remove) await store.deleteSession(row.id, row.archived ? 'archived' : undefined);
      else {
        await changeArchive(row.id, !row.archived);
        await store.refreshCatalog();
        if (!row.archived && useLocalAgentStore.getState().sessionId === row.id) store.startNewSession();
      }
    } catch (reason) {
      setError(failure(reason, zh));
    } finally {
      setConfirm(null); setBusy(false); setSelected([]); setAfter(null); setReload(value => value + 1); onChange(remove);
    }
  };
  const title = zh ? '管理对话' : 'Manage chats';
  const failed = results.filter(r => r.failed).length;
  return <ModalDialog className="storage-modal" onClose={onClose} busy={busy} aria-label={title}>
    <div className="storage-sheet storage-sheet--manager">
      <PanelHeader>
        <h3>{title}</h3>
        <div className="storage-actions">
          <ViewOptions identity={identity} zh={zh} scan={scan} busy={busy} view={view} update={update} />
          <IconButton icon="search" ref={searchButton} {...identity.action('search', 'click')} disabled={busy}
            aria-label={zh ? '搜索对话' : 'Search chats'} aria-expanded={search} aria-controls={search ? searchId : undefined}
            aria-keyshortcuts="Control+F Meta+F" onClick={() => search ? closeSearch() : setSearch(true)} />
          <CloseButton aria-label={zh ? '关闭' : 'Close'} onClick={onClose} disabled={busy}/>
        </div>
      </PanelHeader>
      {search && <input className="settings-field__input storage-search" type="search" id={searchId} ref={input}
        maxLength={120} value={view.query} disabled={busy} aria-label={zh ? '搜索对话标题或项目' : 'Search by chat title or project'}
        placeholder={zh ? '搜索对话标题或项目' : 'Search by chat title or project'}
        onKeyDown={e => { if (e.key === 'Escape' && !e.nativeEvent.isComposing) { e.preventDefault(); closeSearch(); } }}
        onChange={e => update({ query: e.target.value })} />}
      <div className="storage-summary">
        {inactive ? <NativeSelect className="settings-field__select" disabled={busy} aria-label={zh ? '不活跃时长' : 'Inactivity period'}
          value={view.inactiveDays} onChange={e => update({ inactiveDays: Number(e.target.value) })}>
          {[7, 30, 90, 180, 365].map(n => <option value={n} key={n}>{zh ? '至少 ' + n + ' 天未更新' : 'Idle for ' + n + '+ days'}</option>)}
        </NativeSelect> : <span>{filters[view.filter][zh ? 0 : 1]}</span>}
        {view.sort !== 'recent' && <span>{sorts[view.sort][zh ? 0 : 1]}</span>}
        {page && <span className="storage-summary-total">{zh ? '共 ' + page.total + ' 个' : page.total + ' chats'}
          {!light && (zh ? ' · 私有文件 ' : ' · Private files ') + bytes(page.privateBytes)}</span>}
      </div>
      {error && <div className="storage-feedback" role="alert">{error}
        <Button disabled={loading || busy} onClick={() => { setError(''); setReload(n => n + 1); }}>{zh ? '刷新' : 'Refresh'}</Button>
      </div>}
      {results.length > 0 && <details className="storage-feedback" open={failed > 0}>
        <DisclosureSummary>{zh ? '已删除 ' + (results.length - failed) + ' 个 · 未完成 ' + failed + ' 个' : (results.length - failed) + ' removed · ' + failed + ' not completed'}</DisclosureSummary>
        {results.map(result => <p key={result.row.id}>{result.row.title} · {result.failed ? failure(result.error, zh) : zh ? '已删除' : 'Removed'}</p>)}
      </details>}
      <div className="storage-scroll" ref={list} aria-busy={loading}>
        {page?.items.map(row => <div key={row.id} className="storage-row storage-entry">
          {inactive && <input type="checkbox" disabled={busy || !canCleanInactive(row)} checked={selected.includes(row.id)}
            aria-label={(zh ? '选择 ' : 'Select ') + row.title} onChange={e => {
              const checked = e.target.checked;
              setSelected(previous => checked ? [...previous, row.id] : previous.filter(id => id !== row.id));
            }} />}
          <div className="storage-description"><strong>{row.title}</strong>
            <p className="settings-field__description">{[
              row.project, row.branch && (zh ? '分支' : 'Branch'), row.archived && (zh ? '已归档' : 'Archived'),
              row.active && (zh ? '运行中' : 'Running'), new Date(row.touched).toLocaleDateString(zh ? 'zh-CN' : 'en-US'),
              row.agents > 0 && (zh ? '子代理 ' : 'Agents ') + row.agents, !light && bytes(row.privateBytes).replace(' ', '\u00a0'),
              inactive && !canCleanInactive(row) && (zh ? '无法核验，请刷新' : 'Refresh to verify'),
            ].filter(Boolean).join(' · ')}</p>
          </div>
          <div className="storage-actions">
            {!row.pending && <Button variant="secondary" size="compact" disabled={busy || (row.active && !row.archived)}
              onClick={() => void act([row], false)}>
              {row.archived ? (zh ? '恢复' : 'Restore') : (zh ? '归档' : 'Archive')}
            </Button>}
            <Button size="compact" disabled={busy || (inactive && !canCleanInactive(row))} onClick={() => setConfirm([row])}>
              {row.pending ? (zh ? '继续清理' : 'Resume cleanup') : (zh ? '删除' : 'Delete')}
            </Button>
          </div>
        </div>)}
        {loading && <p role="status">{zh ? '正在读取…' : 'Loading…'}</p>}
        {!loading && !error && !page?.items.length && <p className="settings-field__description">{zh ? '没有符合条件的对话' : 'No matching chats'}</p>}
        {page?.next && <Button disabled={loading || busy} onClick={() => setAfter(page.next)}>{zh ? '显示更多' : 'Show more'}</Button>}
      </div>
      {inactive && chosen.length > 0 && <footer>
        <span>{zh ? '已选 ' + chosen.length + ' 个' : chosen.length + ' selected'} · {bytes(chosen.reduce((n, row) => n + row.privateBytes, 0))}</span>
        <Button disabled={busy} onClick={() => setSelected([])}>{zh ? '取消选择' : 'Deselect'}</Button>
        <Button variant="secondary" {...identity.action('remove.review', 'click')} disabled={busy} onClick={() => setConfirm(chosen)}>{zh ? '检查并删除' : 'Review and delete'}</Button>
      </footer>}
    </div>
    {confirm && <ConfirmRemoval identity={identity} light={light} rows={confirm} busy={busy} completed={completed} zh={zh}
      onClose={() => setConfirm(null)} onRemove={() => void act(confirm, true)} />}
  </ModalDialog>;
}
