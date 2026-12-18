import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react';
import { Button, CloseButton, IconButton, ModalDialog, NativeSelect, PanelHeader, UiIcon } from '../../ui-components';
import { t } from '../../i18n';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { searchHistory, type Hit, type SearchPage } from '../../services/conversationHistory';
import { openConversationMessage } from '../openConversationMessage';
import './historySearch.css';

export function HistorySearch({ chinese: zh, busy }: { chinese: boolean; busy: boolean }) {
  const language = zh ? 'zh-CN' : 'en-US';
  const [open, setOpen] = useState(false);
  const label = t(language, 'workbench.historySearch.searchConversations');
  return <>
    <IconButton className="history-search-open" icon="search" aria-label={label} disabled={busy} onClick={() => setOpen(true)} />
    {open && <SearchDialog zh={zh} label={label} close={() => setOpen(false)} />}
  </>;
}

type SearchItem = Pick<Hit, 'title' | 'sessionId' | 'occurredAt' | 'archived'> & Partial<Pick<Hit, 'messageId' | 'failed' | 'snippet'>>;

function SearchDialog({ zh, label, close }: { zh: boolean; label: string; close(): void }) {
  const language = zh ? 'zh-CN' : 'en-US';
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
  const all = t(language, 'workbench.historySearch.allChats');
  const failures = t(language, 'workbench.historySearch.hadFailures');
  const help = t(language, 'workbench.historySearch.searchPlaceholder');
  const locale = zh ? 'zh-CN' : 'en-US';
  const unavailable = t(language, 'workbench.historySearch.projectUnavailable');
  const scope = project ? projects.find(p => p.id === project)?.title : all;
  const dates = useMemo(() => new Intl.DateTimeFormat(locale), [locale]);
  const indexing = t(language, 'workbench.historySearch.indexing');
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
  const group = term ? (t(language, 'workbench.historySearch.matchingMessages')) : (t(language, 'workbench.historySearch.recentChats'));
  const empty = term ? (t(language, 'workbench.historySearch.noMatchingMessages'))
    : failed ? (t(language, 'workbench.historySearch.emptySearch')) : help;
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
        {query && <Button size="compact" onClick={() => { setQuery(''); goTo([0]); }}>{t(language, 'workbench.historySearch.clear')}</Button>}
        <CloseButton aria-label={t(language, 'workbench.historySearch.close')} onClick={close}/>
      </PanelHeader>
      <div className="history-search-results" ref={results} key={offset} role="group" aria-label={group}>
        {error ? <p role="alert">{error}</p> : !items ? <p role="status">{t(language, 'workbench.historySearch.searching')}</p>
          : !items.length ? <p role="status">{empty}</p> : <>
            <h3>{group}</h3>
            {items.map(item => {
              const title = item.title.trim() || t(locale, 'agent.session.newTitle');
              const stamp = /^\d{13}$/u.test(item.occurredAt) ? Number(item.occurredAt) : Date.parse(item.occurredAt);
              return <Button key={item.sessionId + '/' + (item.messageId ?? '')}
                aria-current={!term && item.sessionId === activeSession ? 'page' : undefined}
                onClick={() => { close(); openConversationMessage(item.sessionId, item.messageId, item.archived ? title : undefined); }}>
                {item.failed && !failed ? <UiIcon name="warning" size={17} title={failures}/> : <UiIcon name="message" size={17}/>}
                <strong title={title}>{item.archived && (t(language, 'workbench.historySearch.archived'))}{title}</strong>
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
            <NativeSelect aria-label={t(language, 'workbench.historySearch.project')} value={project} disabled={!project && !projects.length}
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
        {page?.indexing && <Button className="history-search-refresh" size="compact" aria-label={t(language, 'workbench.historySearch.indexingRefresh')}
          title={t(language, 'workbench.historySearch.refresh')} onClick={() => { search.current?.focus(); setVersion(v => v + 1); }}>
          <UiIcon name="refresh" size={16}/><span>{indexing}</span>
        </Button>}
        {offset > 0 && <IconButton icon="chevronLeft" aria-label={t(language, 'workbench.historySearch.previous')} onClick={() => goTo(pageStarts.slice(0, -1))}/>}
        {page?.nextOffset != null && <IconButton icon="chevronRight" aria-label={t(language, 'workbench.historySearch.next')} onClick={() => goTo([...pageStarts, page.nextOffset!])}/>}
      </footer>
    </section>
  </ModalDialog>;
}
