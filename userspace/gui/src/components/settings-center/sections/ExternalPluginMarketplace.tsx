import { useContext, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { t, type UiLanguage } from '../../../i18n';
import { adaptationMessage, fetchExternalDirectory, type ExternalDirectory, type ExternalListing, type ExternalSource } from '../../../services/externalPluginMarketplace';
import { marketplacePageSize as pageSize } from '../../../services/pluginMarketplace';
import { registerInterfaceReloadGuard } from '../../../services/interfaceReload';
import MarketplacePages from './MarketplacePages';
import { Button, ModalDialog, UiIcon } from '../../../ui-components';
import { AgentSetupConversationContext } from '../../collaboration/agentSetupConversation';
import { matchesSettingsQuery } from '../settingsSearch';

interface Props {
  language: UiLanguage;
  source: ExternalSource;
  link(url: string, title: string): ReactNode;
}

type Result = { directory: ExternalDirectory } | { error: string };

function AdaptationDialog({ language, entry, close }: { language: UiLanguage; entry: ExternalListing; close(): void }) {
  const conversations = useContext(AgentSetupConversationContext);
  const [draft, setDraft] = useState(() => ({ requestId: crypto.randomUUID(), message: adaptationMessage(language, entry) }));
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const sending = useRef(false);
  const accepted = useRef(false);
  const title = t(language, 'settings.plugins.market.chatTitle', { name: entry.id });
  useLayoutEffect(() => registerInterfaceReloadGuard(() => accepted.current ? null : { label: title, busy: sending.current }), [title]);
  const send = async () => {
    if (sending.current || !conversations || !draft.message.trim()) return;
    sending.current = true;
    setBusy(true);
    setError('');
    try {
      await conversations.start({ ...draft, pluginId: entry.id }, () => { accepted.current = true; });
      close();
    } catch (cause) {
      accepted.current = false;
      setError(String(cause));
    } finally {
      sending.current = false;
      setBusy(false);
    }
  };
  return <ModalDialog className="plugin-import-overlay" aria-label={title} busy={busy} onClose={close}>
    <section className="plugin-import plugin-market__draft">
      <h3>{title}</h3>
      <label>{t(language, 'settings.plugins.market.draft')}
        <textarea autoFocus rows={9} value={draft.message} disabled={busy} onChange={event => {
          setError('');
          setDraft({ requestId: crypto.randomUUID(), message: event.target.value });
        }} />
      </label>
      {error && <p className="settings-error" role="alert">{error}</p>}
      {!conversations && <p role="status">{t(language, 'settings.plugins.market.unavailable')}</p>}
      <div className="settings-actions">
        <Button disabled={busy} onClick={close}>{t(language, 'settings.plugins.cancel')}</Button>
        <Button variant="primary" aria-busy={busy} disabled={!conversations || busy || !draft.message.trim()} onClick={() => void send()}>
          {t(language, 'settings.plugins.market.send')}
        </Button>
      </div>
    </section>
  </ModalDialog>;
}

export default function ExternalPluginMarketplace({ language, source, link }: Props) {
  const github = source === 'github';
  const [input, setInput] = useState('');
  const [request, setRequest] = useState({ query: '', page: 1 });
  const [result, setResult] = useState<Result>();
  const [filter, setFilter] = useState('');
  const [localPage, setLocalPage] = useState(1);
  const [editing, setEditing] = useState<ExternalListing>();
  const label = (key: string, vars?: Record<string, string>) => t(language, 'settings.plugins.market.' + key, vars);
  const ready = !github || !!request.query;

  useEffect(() => {
    if (!ready) return;
    const controller = new AbortController();
    void fetchExternalDirectory(source, request.query, request.page, controller.signal).then(directory => {
      if (!controller.signal.aborted) setResult({ directory });
    }).catch(error => {
      if (!controller.signal.aborted) setResult({ error: String(error) });
    });
    return () => controller.abort();
  }, [source, ready, request]);

  const load = (query: string, page: number) => {
    setResult(undefined);
    setRequest({ query, page });
    setFilter('');
    setLocalPage(1);
  };
  const directory = result && 'directory' in result ? result.directory : undefined;
  const rows = directory?.listings ?? [];
  const matches = github && filter ? rows.filter(item => matchesSettingsQuery(filter, item.name, item.id, item.description ?? '', item.descriptionZhCN ?? '')) : rows;
  const page = github ? localPage : request.page;
  const changePage = (target: number) => github ? setLocalPage(target) : load(request.query, target);
  const pages = Math.ceil((github ? matches.length : directory?.total ?? 0) / pageSize);
  const shown = github ? matches.slice((page - 1) * pageSize, page * pageSize) : matches;

  return <>
    <form className="plugin-market__tools" onSubmit={event => { event.preventDefault(); load(input.trim(), 1); }}>
      <label className="plugin-market__search"><UiIcon name="search" size={16} />
        <input type="search" maxLength={github ? 512 : 130} aria-label={label(github ? 'repository' : 'externalSearch')}
          placeholder={label(github ? 'repository' : 'externalSearch')} value={input} onChange={event => setInput(event.target.value)} />
      </label>
      <Button type="submit" variant="secondary" disabled={github && !input.trim()}>{label(github ? 'read' : 'find')}</Button>
    </form>
    <p className="plugin-market__meta">{label(github ? 'githubHint' : source + 'Hint')} {label('externalHint')}</p>
    {ready && !result && <p role="status">{label('loading')}</p>}
    {result && 'error' in result && <>
      <p role="alert" className="settings-error">{label('failed', { error: result.error })}</p>
      <Button onClick={() => load(request.query, request.page)}>{label('retry')}</Button>
    </>}
    {directory && github && <div className="plugin-market__tools">
      <strong className="plugin-market__meta">{request.query}</strong>
      <label className="plugin-market__search"><UiIcon name="search" size={16} />
        <input type="search" aria-label={label('filter')} placeholder={label('filter')} value={filter}
          onChange={event => { setFilter(event.target.value); setLocalPage(1); }} />
      </label>
    </div>}
    {directory && !shown.length && <p role="status" className="settings-plugin-empty">{label('noMatch')}</p>}
    {shown.map(item => <article key={item.id} aria-label={item.name} className="plugin-market__entry">
      <span className="plugin-market__icon"><UiIcon name="extension" size={19} /></span>
      <div className="plugin-market__copy">
        <h3>{item.name}</h3>
        <p className="plugin-market__description">{language === 'zh-CN' ? item.descriptionZhCN ?? item.description : item.description}</p>
        <div className="plugin-market__meta">{item.format} · {item.version ?? label('unknownVersion')} · {item.license ?? label('unknownLicense')} · {link(item.source, label('origin'))}</div>
      </div>
      <div className="plugin-market__action"><Button variant="secondary" size="compact" onClick={() => setEditing(item)}>{label('adapt')}</Button></div>
    </article>)}
    <MarketplacePages language={language} page={page} total={pages} changePage={changePage} />
    {editing && <AdaptationDialog language={language} entry={editing} close={() => setEditing(undefined)} />}
  </>;
}
