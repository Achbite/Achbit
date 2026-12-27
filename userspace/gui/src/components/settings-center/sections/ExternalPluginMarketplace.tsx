import { PluginFailure } from './PluginFailure';
import { useContext, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { t, type UiLanguage } from '../../../i18n';
import { adaptationMessage, fetchExternalDirectory, type ExternalDirectory, type ExternalListing, type ExternalSource } from '../../../services/externalPluginMarketplace';
import { marketplacePageSize as pageSize } from '../../../services/pluginMarketplace';
import { inspectExternalPlugin, type PluginAssessment } from '../../../services/pluginCompatibility';
import { registerInterfaceReloadGuard } from '../../../services/interfaceReload';
import MarketplacePages from './MarketplacePages';
import { Button, ModalDialog, NativeSelect, UiIcon } from '../../../ui-components';
import { AgentSetupConversationContext } from '../../collaboration/agentSetupConversation';
import { saveNativePluginText } from '../../../services/runtimeAdapter';
import { downloadBlob } from '../../local-agent/ConversationHost';
import { matchesSettingsQuery } from '../settingsSearch';

interface Props {
  language: UiLanguage;
  source: ExternalSource;
  link(url: string, title: string): ReactNode;
}

type Result = { directory: ExternalDirectory } | { error: string };

function AdaptationDialog({ language, entry, assessment, close }: {
  language: UiLanguage; entry: ExternalListing; assessment?: PluginAssessment; close(): void;
}) {
  const conversations = useContext(AgentSetupConversationContext);
  const [draft, setDraft] = useState(() => ({
    requestId: crypto.randomUUID(),
    message: assessment ? t(language, 'settings.plugins.market.snapshotRequest', {
      id: entry.id, revision: assessment.revision, files: assessment.files,
    }) : adaptationMessage(language, entry),
  }));
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const sending = useRef(false);
  const accepted = useRef(false);
  const snapshotLanguage = useRef(language);
  const title = t(language, 'settings.plugins.market.chatTitle', { name: entry.id });
  useLayoutEffect(() => registerInterfaceReloadGuard(() => accepted.current ? null : { label: title, busy: sending.current }), [title]);
  const send = async () => {
    if (sending.current || !conversations || !draft.message.trim()) return;
    sending.current = true;
    setBusy(true);
    setError('');
    try {
      await conversations.start({ ...draft, pluginId: entry.id, snapshot: assessment?.snapshot, snapshotLanguage: snapshotLanguage.current }, () => { accepted.current = true; });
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
      <label>{assessment ? t(language, 'settings.plugins.market.snapshotDraft', { files: assessment.files })
        : t(language, 'settings.plugins.market.draft')}
        <textarea autoFocus rows={9} value={draft.message} disabled={busy} onChange={event => {
          setError('');
          setDraft({ requestId: crypto.randomUUID(), message: event.target.value });
        }} />
      </label>
      {error && <PluginFailure language={language} summary={t(language, 'settings.plugins.market.sendFailed')} detail={error} />}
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

function ExternalListingRow({ item, language, link }: Pick<Props, 'language' | 'link'> & { item: ExternalListing }) {
  const [editing, setEditing] = useState(false);
  const [assessment, setAssessment] = useState<PluginAssessment>();
  const [skillPath, setSkillPath] = useState('');
  const skill = assessment?.portableSkills.find(file => file.path === skillPath) ?? assessment?.portableSkills[0];
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const pending = useRef<AbortController | null>(null);
  useEffect(() => () => pending.current?.abort(), []);
  const inspect = async () => {
    if (pending.current) return;
    const controller = new AbortController();
    pending.current = controller;
    setBusy(true);
    setError('');
    try {
      const result = await inspectExternalPlugin(item, controller.signal);
      if (!controller.signal.aborted) setAssessment(result);
    } catch (cause) {
      if (!controller.signal.aborted) setError(String(cause));
    } finally {
      if (!controller.signal.aborted) setBusy(false);
      pending.current = null;
    }
  };
  const save = async (text: string, filename: 'SKILL.md' | 'achbit-plugin-source.txt') => {
    setError('');
    try {
      if (await saveNativePluginText(filename, text)) return;
      downloadBlob(new Blob([text], { type: 'text/plain;charset=utf-8' }), filename);
    } catch (cause) {
      setError(String(cause));
    }
  };
  const label = (key: string) => t(language, 'settings.plugins.market.' + key);
  const source = item.download;
  const location = source?.kind === 'github' ? 'GitHub · ' + [source.repo, source.path].filter(Boolean).join('/') + (source.ref ? '@' + source.ref : '')
    : source?.kind === 'npm' ? `npm · ${source.name}@${source.version}` : undefined;
  return <article aria-label={item.name} className="plugin-market__entry plugin-market__external">
    <span className="plugin-market__icon"><UiIcon name="extension" size={19} /></span>
    <div className="plugin-market__copy">
      <h3>{item.name}</h3>
      <p className="plugin-market__description">{language === 'zh-CN' ? item.descriptionZhCN ?? item.description : item.description}</p>
      <div className="plugin-market__meta">{item.format} · {item.version ?? label('unknownVersion')} · {item.license ?? label('unknownLicense')} · {link(item.source, label('origin'))}</div>
      <div className="plugin-market__meta">{location ? label('downloadFrom') + ' · ' + location : label('referenceOnly')}</div>
    </div>
    <div className="plugin-market__action">
      {!assessment && <Button size="compact" disabled={busy} onClick={() => setEditing(true)}>{label('adapt')}</Button>}
      {source && !assessment && <Button variant="secondary" size="compact" disabled={busy} aria-busy={busy} onClick={() => void inspect()}>
        {label(busy ? 'inspecting' : error ? 'retry' : 'inspect')}
      </Button>}
    </div>
    {assessment && <div className="plugin-market__details plugin-market__assessment">
      <strong role="status">{label('level.' + (assessment.level === 'rewrite' ? 'adapt' : assessment.level))}</strong>
      {assessment.level === 'rewrite' && <div>{label('level.rewrite')}</div>}
      <div>{label('basis')} · {assessment.reasons.join(' · ') || label('noEvidence')}</div>
      <div>{t(language, 'settings.plugins.market.files', { count: assessment.files })} · <code>{assessment.revision}</code></div>
      {assessment.partial && <strong>{label('partial')}</strong>}
      <div>{label('reviewScope')} {label('copyright')}</div>
      {assessment.portableSkills.length > 1 && <label>{label('selectSkill')}
        <NativeSelect aria-label={label('selectSkill')} value={skill?.path} onChange={event => setSkillPath(event.target.value)}>
          {assessment.portableSkills.map(file => <option value={file.path} key={file.path}>{file.path}</option>)}
        </NativeSelect>
      </label>}
      <div className="settings-actions">
        <Button size="compact" variant="secondary" onClick={() => save(assessment.snapshot, 'achbit-plugin-source.txt')}>{label('saveSnapshot')}</Button>
        {skill && <Button size="compact" variant="secondary" onClick={() => save(skill.text, 'SKILL.md')}>{label('exportSkill')}</Button>}
        <Button size="compact" variant="secondary" onClick={() => setEditing(true)}>{label('adaptSnapshot')}</Button>
      </div>
    </div>}
    {error && <PluginFailure language={language} summary={label(assessment ? 'saveFailed' : 'inspectFailed')} detail={error} />}
    {editing && <AdaptationDialog language={language} entry={item} assessment={assessment} close={() => setEditing(false)} />}
  </article>;
}

export default function ExternalPluginMarketplace({ language, source, link }: Props) {
  const github = source === 'github';
  const [input, setInput] = useState('');
  const [request, setRequest] = useState({ query: '', page: 1 });
  const [result, setResult] = useState<Result>();
  const [filter, setFilter] = useState('');
  const [localPage, setLocalPage] = useState(1);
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
      <PluginFailure language={language} summary={label('failed')} detail={result.error} />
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
    {shown.map(item => <ExternalListingRow key={JSON.stringify([item.id, item.source, item.version, item.download])}
      item={item} language={language} link={link} />)}
    <MarketplacePages language={language} page={page} total={pages} changePage={changePage} />
  </>;
}
