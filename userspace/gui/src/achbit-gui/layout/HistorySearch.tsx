import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react';
import { Button, CloseButton, IconButton, ModalDialog, NativeSelect, PanelHeader, UiIcon } from '../../ui-components';
import { t } from '../../i18n';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { searchHistory, type Hit, type SearchPage } from '../../services/conversationHistory';
import { openConversationMessage } from '../openConversationMessage';
import './historySearch.css';

export function HistorySearch({ chinese: zh, busy }: { chinese: boolean; busy: boolean }) {
  const [open, setOpen] = useState(false);
  const label = zh ? '搜索对话' : 'Search conversations';
  return <>
    <IconButton className="history-search-open" icon="search" aria-label={label} disabled={busy} onClick={() => setOpen(true)} />
    {open && <SearchDialog zh={zh} label={label} close={() => setOpen(false)} />}
  </>;
}

type SearchItem = Pick<Hit, 'title' | 'sessionId' | 'occurredAt' | 'archived'> & Partial<Pick<Hit, 'messageId' | 'failed' | 'snippet'>>;

function SearchDialog({ zh, label, close }: { zh: boolean; label: string; close(): void }) {
  const search = useRef<HTMLInputElement>(null);
  const results = useRef<HTMLDivElement>(null);
  const { projects, sessions } = useLocalAgentStore(s => s.catalog);
  const activeSession = useLocalAgentStore(s => s.sessionId);
  const [query, setQuery] = useState('');
  const [failed, setFailed] = useState(false);
  const [project, setProject] = useState('');
  // The Host may cut a page short to fit the response byte budget.
  const [pageStarts, setPageStarts] = useState([0]);
  const offset = pageStarts.at(-1)!;
  const [page, setPage] = useState<SearchPage>();
  const [error, setError] = useState('');
  const [version, setVersion] = useState(0);
  const term = query.trim();
  const all = zh ? '全部对话' : 'All chats';
  const failures = zh ? '有过失败' : 'Had failures';
  const help = zh ? '搜索你发过的消息、文件名或错误码' : 'Search your messages, filenames or error codes';
  const locale = zh ? 'zh-CN' : 'en-US';
  const unavailable = zh ? '项目不可用' : 'Project unavailable';
  const scope = project ? projects.find(p => p.id === project)?.title : all;
  const dates = useMemo(() => new Intl.DateTimeFormat(locale), [locale]);
  const indexing = zh ? '索引更新中' : 'Indexing';
  // The public catalog is already newest first. Only message search knows about past failures.
  const recent = useMemo(() => {
    if (failed || term) return [];
    const visible = new Set(projects.map(p => p.id));
    const items: SearchItem[] = [];
    for (const s of sessions) {
      if (project && s.projectId !== project) continue;
      if (s.projectId && !visible.has(s.projectId)) continue;
      items.push({ sessionId: s.id, title: s.title, occurredAt: s.updatedAt });
      if (items.length === 7) break;
    }
    return items;
  }, [sessions, projects, failed, project, term]);
  useEffect(() => {
    setPage(undefined); setError('');
    if (scope == null) { setError(unavailable); return; }
    if (!term) return;
    const controller = new AbortController();
    const timer = window.setTimeout(() => {
      void searchHistory(term, offset, failed, project, controller.signal)
        .then(result => { if (!controller.signal.aborted) setPage(result); })
        .catch(e => { if (!controller.signal.aborted) setError(String(e)); });
    }, 180);
    return () => { window.clearTimeout(timer); controller.abort(); };
  }, [term, failed, project, offset, version, scope, unavailable]);

  const items = term ? page?.hits : recent;
  const group = term ? (zh ? '匹配的消息' : 'Matching messages') : (zh ? '最近对话' : 'Recent chats');
  const empty = term ? (zh ? '没有匹配的消息' : 'No matching messages')
    : failed ? (zh ? '输入关键词，查找有过失败的对话' : 'Enter a keyword to find chats with failures') : help;
  const onKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    if (event.nativeEvent.isComposing || event.keyCode === 229 || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    const field = event.target === search.current;
    if (field && event.key === 'Escape') {
      // Native search controls otherwise consume the first Escape to clear the query.
      event.preventDefault();
      close();
      return;
    }
    if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
    const rows = Array.from(results.current?.querySelectorAll('button') ?? []);
    const index = rows.indexOf(event.target as HTMLButtonElement);
    if (!rows.length || (!field && index < 0)) return;
    event.preventDefault();
    if (event.key === 'ArrowDown') rows[Math.min(index + 1, rows.length - 1)].focus();
    else if (index === 0) search.current?.focus();
    else rows[field ? rows.length - 1 : index - 1].focus();
  };
  const goTo = (starts: number[]) => {
    search.current?.focus();
    setPageStarts(starts);
  };
  return <ModalDialog initialFocusRef={search} className="achbit-gui-text-dialog-backdrop" aria-label={label} onClose={close}>
    <section className="history-search-panel" onKeyDown={onKeyDown}>
      <PanelHeader>
        <label className="history-search-field"><UiIcon name="search" size={22} />
          <input type="search" aria-label={label} aria-description={help} title={help} ref={search}
            placeholder={zh ? label : 'Search chats'} value={query} onChange={e => { setQuery(e.target.value); setPageStarts([0]); }} />
        </label>
        {query && <Button size="compact" onClick={() => { setQuery(''); goTo([0]); }}>{zh ? '清空' : 'Clear'}</Button>}
        <CloseButton aria-label={zh ? '关闭' : 'Close'} onClick={close}/>
      </PanelHeader>
      <div className="history-search-results" ref={results} key={offset} role="group" aria-label={group}>
        {error ? <p role="alert">{error}</p> : !items ? <p role="status">{zh ? '搜索中…' : 'Searching…'}</p>
          : !items.length ? <p role="status">{empty}</p> : <>
            <h3>{group}</h3>
            {items.map(item => {
              const title = item.title.trim() || t(locale, 'agent.session.newTitle');
              const stamp = /^\d{13}$/u.test(item.occurredAt) ? Number(item.occurredAt) : Date.parse(item.occurredAt);
              return <Button key={item.sessionId + '/' + (item.messageId ?? '')}
                aria-current={!term && item.sessionId === activeSession ? 'page' : undefined}
                onClick={() => { close(); openConversationMessage(item.sessionId, item.messageId, item.archived ? title : undefined); }}>
                {item.failed && !failed ? <UiIcon name="warning" size={17} title={failures}/> : <UiIcon name="message" size={17}/>}
                <strong title={title}>{item.archived && (zh ? '已归档 · ' : 'Archived · ')}{title}</strong>
                <time>{Number.isFinite(stamp) ? dates.format(stamp) : item.occurredAt.slice(0, 10)}</time>
                {item.messageId && <span title={item.snippet}>{item.snippet}</span>}
              </Button>;
            })}
          </>}
      </div>
      <footer>
        <div className="history-search-filters">
          <label className="history-search-scope" data-active={!!project} title={scope}>
            <UiIcon name={project ? 'folder' : 'session'} size={16}/>
            <span aria-hidden="true">{scope ?? unavailable}</span>
            <UiIcon name="chevronDown" className="history-search-scope__arrow" size={14}/>
            <NativeSelect aria-label={zh ? '项目范围' : 'Project'} value={project} disabled={!project && !projects.length}
              onChange={e => { setProject(e.target.value); setPageStarts([0]); }}>
              <option value="">{all}</option>
              {scope == null && <option value={project} disabled>{unavailable}</option>}
              {projects.map(p => <option key={p.id} value={p.id}>{p.title}</option>)}
            </NativeSelect>
          </label>
          <Button aria-pressed={failed} onClick={() => { setFailed(!failed); setPageStarts([0]); }}>
            <UiIcon name={failed ? 'check' : 'warning'} size={16}/>{failures}
          </Button>
        </div>
        {page?.indexing && <Button className="history-search-refresh" size="compact" aria-label={zh ? '索引更新中 · 刷新' : 'Indexing · Refresh'}
          title={zh ? '刷新' : 'Refresh'} onClick={() => { search.current?.focus(); setVersion(v => v + 1); }}>
          <UiIcon name="refresh" size={16}/><span>{indexing}</span>
        </Button>}
        {offset > 0 && <IconButton icon="chevronLeft" aria-label={zh ? '上一页' : 'Previous'} onClick={() => goTo(pageStarts.slice(0, -1))}/>}
        {page?.nextOffset != null && <IconButton icon="chevronRight" aria-label={zh ? '下一页' : 'Next'} onClick={() => goTo([...pageStarts, page.nextOffset!])}/>}
      </footer>
    </section>
  </ModalDialog>;
}
