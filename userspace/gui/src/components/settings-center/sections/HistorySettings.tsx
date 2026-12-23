import { t } from '../../../i18n';
import { useState } from 'react';
import { Button, DisclosureSummary, NativeSelect, ToggleSwitch } from '../../../ui-components';
import { useLocalAgentStore } from '../../../state/localAgentStore';
import { openConversationMessage } from '../../../achbit-gui/openConversationMessage';
import { useHistorySettings } from './storage/useHistorySettings';
import './historySettings.css';

export function HistorySettings({ chinese: zh }: { chinese: boolean }) {
  const language = zh ? 'zh-CN' : 'en-US';
  const sessions = useLocalAgentStore(s => s.catalog.sessions);
  const [filter, setFilter] = useState('');
  const [page, setPage] = useState(0);
  const {
    settings, notes, choice, setChoice, busy, error, readError, retryReads, confirmationScope, share, configureNotes,
    confirmDisable, cancelDisable, rebuildIndex, refreshNotes, loadEarlier, pageError, forgetNote,
  } = useHistorySettings();
  const warning = (sessionId: string | null) => confirmationScope === sessionId && <div className="history-note-confirm">
    <span>{sessionId === null
      ? (t(language, 'settings.historySettings.clearSummaries'))
      : (t(language, 'settings.historySettings.excludeChat'))}</span>
    <Button size="compact" disabled={busy} onClick={cancelDisable}>{t(language, 'settings.historySettings.cancel')}</Button>
    <Button size="compact" variant="danger" disabled={busy} onClick={confirmDisable}>{t(language, 'settings.historySettings.turnOff')}</Button>
  </div>;
  const query = filter.toLowerCase();
  const matching = sessions.filter(session => !query || session.title.toLowerCase().includes(query));
  const pick = () => setChoice(Math.max(0, notes?.choices.findIndex(modelChoice => modelChoice.selection.profileId === notes.selection?.profileId) ?? -1));
  const current = choice === undefined ? undefined : notes?.choices[choice];
  return <section className="settings-group history-settings">
    <h3 className="settings-card__title">{t(language, 'settings.historySettings.memoryAndContext')}</h3>
    <div className="settings-card settings-card__body">
      {readError && <div className="storage-row">
        <p className="settings-error" role="alert">{readError}</p>
        <Button size="compact" disabled={busy} onClick={retryReads}>{t(language, 'settings.historySettings.retry')}</Button>
      </div>}
      {!readError && (!settings || !notes) && <p role="status">{t(language, 'settings.historySettings.loadingSettings')}</p>}
      {error && <p className="settings-error" role="alert">{error}</p>}
      <div className="storage-row"><div><strong>{t(language, 'settings.historySettings.crossChatLookup')}</strong>
        <p className="settings-field__description">{t(language, 'settings.historySettings.historyScope')}</p></div>
        <ToggleSwitch aria-label={t(language, 'settings.historySettings.crossChatLookup')} disabled={!settings || busy} checked={!!settings?.enabled}
          onChange={e => share(e.target.checked)} /></div>
      {warning(null)}
      {settings && <details><DisclosureSummary>{t(language, 'settings.historySettings.manageChatPermissions')}</DisclosureSummary>
        <input type="search" value={filter} placeholder={t(language, 'settings.historySettings.filterByTitle')} aria-label={t(language, 'settings.historySettings.filterByTitle')}
          onChange={e => { setFilter(e.target.value); setPage(0); }} />
        {matching.slice(page, page + 12).map(s => <div key={s.id}>
          <div className="storage-row"><span>{s.title || s.id}</span>
            <ToggleSwitch aria-label={s.title || s.id} checked={!settings.disabledSessionIds.includes(s.id)}
              disabled={!settings.enabled || busy} onChange={e => share(e.target.checked,s.id)} /></div>{warning(s.id)}</div>)}
        {page > 0 && <Button onClick={() => setPage(page - 12)}>{t(language, 'settings.historySettings.previous')}</Button>}
        {matching.length > page + 12 && <Button onClick={() => setPage(page + 12)}>{t(language, 'settings.historySettings.next')}</Button>}
      </details>}
      <div className="storage-row"><div><strong>{t(language, 'settings.historySettings.userMessageIndex')}</strong>
        <p className="settings-field__description">{settings && (t(language, 'settings.storage.indexed', { count: settings.indexedMessages }))}
          {settings?.indexing && (t(language, 'settings.historySettings.indexing'))}</p></div>
        <Button variant="secondary" disabled={!settings || busy || settings.indexing}
          onClick={rebuildIndex}>{t(language, 'settings.historySettings.rebuild')}</Button>
      </div>
      <div className="storage-row"><div><strong>{t(language, 'settings.historySettings.summarizeTasks')}</strong>
        <p className="settings-field__description">{t(language, 'settings.historySettings.summarySource')}</p></div>
        <ToggleSwitch aria-label={t(language, 'settings.historySettings.summarizeTasks')} checked={!!notes?.enabled}
          disabled={!notes || notes.initializing || busy || (!settings?.enabled && !notes.enabled)} onChange={e => {
            if (e.target.checked) pick();
            else configureNotes();
          }}/>
      </div>
      {notes?.enabled && <div className="storage-row">
        <div>{notes.selection?.model} · {notes.choices.find(option => option.selection.route === notes.selection?.route)?.connection ?? notes.selection?.connectionId}
          {(!settings?.enabled || notes.paused) && <p role="status">{t(language, 'settings.historySettings.paused')} {notes.paused}</p>}
        </div>
        <Button disabled={busy || !settings?.enabled} variant="secondary" onClick={pick}>{t(language, 'settings.historySettings.changeModel')}</Button>
      </div>}
      {choice !== undefined && notes && <div className="history-note-confirm">
        {current ? <><p className="settings-field__description">{t(language, 'settings.historySettings.rankedByTasksInTheLast')}</p>
          <NativeSelect aria-label={t(language, 'settings.historySettings.summaryModel')} value={choice} onChange={e => setChoice(Number(e.target.value))}>
            {notes.choices.map((modelChoice, index) => <option key={modelChoice.selection.profileId} value={index}>{modelChoice.selection.model} · {modelChoice.connection} · {modelChoice.runs} {t(language, 'settings.historySettings.runs')}</option>)}
          </NativeSelect></> : <span>{t(language, 'settings.historySettings.missingConnection')}</span>}
        <Button disabled={busy} onClick={() => setChoice(undefined)}>{t(language, 'settings.historySettings.cancel')}</Button>
        <Button disabled={busy || !current || !settings?.enabled} variant="primary" onClick={() => { if (current) configureNotes(current.selection); }}>{t(language, 'settings.historySettings.confirmModel')}</Button>
      </div>}
      {notes && <details><DisclosureSummary>{t(language, 'settings.historySettings.summarizedTasks')} · {notes.notes.length}{notes.nextCursor && '+'}</DisclosureSummary>
        <Button size="compact" disabled={busy} onClick={refreshNotes}>{t(language, 'settings.historySettings.refresh')}</Button>
        {notes.notes.map(n => <div className="history-note" key={JSON.stringify([n.sessionId, n.runId])}><small>{new Date(n.createdAt).toLocaleString()} · {n.model}</small>
          <p>{n.body}</p>
          <Button size="compact" onClick={() => openConversationMessage(n.sessionId, n.messageId)}>{t(language, 'settings.historySettings.openSource')}</Button>
          <Button disabled={busy} size="compact" onClick={() => void forgetNote(n.sessionId, n.runId)}>{t(language, 'settings.historySettings.remove')}</Button>
        </div>)}
        {pageError && <p className="settings-error" role="alert">{pageError}</p>}
        {notes.nextCursor && <Button size="compact" variant="secondary" disabled={busy} onClick={loadEarlier}>
          {t(language, 'settings.historySettings.loadEarlier')}
        </Button>}
      </details>}
    </div>
  </section>;
}
