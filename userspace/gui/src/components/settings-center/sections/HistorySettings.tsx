import { useState } from 'react';
import { Button, NativeSelect, ToggleSwitch } from '../../../ui-components';
import { useLocalAgentStore } from '../../../state/localAgentStore';
import { openConversationMessage } from '../../../achbit-gui/openConversationMessage';
import { useHistorySettings } from './storage/useHistorySettings';
import './historySettings.css';

export function HistorySettings({ chinese: zh }: { chinese: boolean }) {
  const sessions = useLocalAgentStore(s => s.catalog.sessions);
  const [filter, setFilter] = useState('');
  const [page, setPage] = useState(0);
  const {
    settings, notes, choice, setChoice, busy, error, readError, retryReads, confirmationScope, share, configureNotes,
    confirmDisable, cancelDisable, rebuildIndex, refreshNotes, loadEarlier, pageError, forgetNote,
  } = useHistorySettings();
  const warning = (sessionId: string | null) => confirmationScope === sessionId && <div className="history-note-confirm">
    <span>{sessionId === null
      ? (zh ? '关闭互查将移除所有自动整理记录，保留原对话。' : 'Turning off lookup removes all summaries. The original chats are kept.')
      : (zh ? '关闭互查将移除此对话的自动整理记录，保留原对话。' : 'Turning off lookup removes this chat’s summaries. The original chat is kept.')}</span>
    <Button size="compact" disabled={busy} onClick={cancelDisable}>{zh ? '取消' : 'Cancel'}</Button>
    <Button size="compact" variant="danger" disabled={busy} onClick={confirmDisable}>{zh ? '确认关闭' : 'Turn off'}</Button>
  </div>;
  const query = filter.toLowerCase();
  const matching = sessions.filter(session => !query || session.title.toLowerCase().includes(query));
  const pick = () => setChoice(Math.max(0, notes?.choices.findIndex(modelChoice => modelChoice.selection.profileId === notes.selection?.profileId) ?? -1));
  const current = choice === undefined ? undefined : notes?.choices[choice];
  return <section className="settings-group history-settings">
    <h3 className="settings-card__title">{zh ? '记忆与上下文' : 'Memory and context'}</h3>
    <div className="settings-card settings-card__body">
      {readError && <div className="storage-row">
        <p className="settings-error" role="alert">{readError}</p>
        <Button size="compact" disabled={busy} onClick={retryReads}>{zh ? '重试' : 'Retry'}</Button>
      </div>}
      {!readError && (!settings || !notes) && <p role="status">{zh ? '正在读取设置…' : 'Loading settings…'}</p>}
      {error && <p className="settings-error" role="alert">{error}</p>}
      <div className="storage-row"><div><strong>{zh ? '跨会话检索' : 'Cross-chat lookup'}</strong>
        <p className="settings-field__description">{zh ? '仅在模型主动查阅时提供相关原文。同一项目内可互查，普通对话之间可互查。查到的原文可能发送给当前模型服务。'
          : 'The model can request history within one project or between independent chats. Retrieved excerpts may reach the current model service.'}</p></div>
        <ToggleSwitch aria-label={zh ? '跨会话检索' : 'Cross-chat lookup'} disabled={!settings || busy} checked={!!settings?.enabled}
          onChange={e => share(e.target.checked)} /></div>
      {warning(null)}
      {settings && <details><summary>{zh ? '管理对话权限' : 'Manage chat permissions'}</summary>
        <input type="search" value={filter} placeholder={zh ? '按标题筛选对话' : 'Filter by title'} aria-label={zh ? '按标题筛选对话' : 'Filter by title'}
          onChange={e => { setFilter(e.target.value); setPage(0); }} />
        {matching.slice(page, page + 12).map(s => <div key={s.id}>
          <div className="storage-row"><span>{s.title || s.id}</span>
            <ToggleSwitch aria-label={s.title || s.id} checked={!settings.disabledSessionIds.includes(s.id)}
              disabled={!settings.enabled || busy} onChange={e => share(e.target.checked,s.id)} /></div>{warning(s.id)}</div>)}
        {page > 0 && <Button onClick={() => setPage(page - 12)}>{zh ? '上一页' : 'Previous'}</Button>}
        {matching.length > page + 12 && <Button onClick={() => setPage(page + 12)}>{zh ? '下一页' : 'Next'}</Button>}
      </details>}
      <div className="storage-row"><div><strong>{zh ? '用户消息索引' : 'User message index'}</strong>
        <p className="settings-field__description">{settings && (zh ? '已索引 ' + settings.indexedMessages + ' 条消息' : settings.indexedMessages + ' messages indexed')}
          {settings?.indexing && (zh ? ' · 更新中' : ' · Indexing')}</p></div>
        <Button variant="secondary" disabled={!settings || busy || settings.indexing}
          onClick={rebuildIndex}>{zh ? '重建索引' : 'Rebuild'}</Button>
      </div>
      <div className="storage-row"><div><strong>{zh ? '自动整理近期任务' : 'Automatically summarize recent tasks'}</strong>
        <p className="settings-field__description">{zh ? '仅将近 30 天有工具执行、失败或编辑重发的任务片段发给确认的模型，产生额外用量。执行任务时暂停，等待回复、审批或定时唤醒时可继续。整理结果按需查阅。'
          : 'Sends excerpts from tasks with tools, failures or edited requests in the last 30 days to the confirmed model. Extra usage applies. Pauses during execution and can continue while waiting for replies, approvals or timers. Summaries are available on request.'}</p></div>
        <ToggleSwitch aria-label={zh ? '自动整理近期任务' : 'Automatically summarize recent tasks'} checked={!!notes?.enabled}
          disabled={!notes || notes.initializing || busy || (!settings?.enabled && !notes.enabled)} onChange={e => {
            if (e.target.checked) pick();
            else configureNotes();
          }}/>
      </div>
      {notes?.enabled && <div className="storage-row">
        <div>{notes.selection?.model} · {notes.choices.find(option => option.selection.route === notes.selection?.route)?.connection ?? notes.selection?.connectionId}
          {(!settings?.enabled || notes.paused) && <p role="status">{zh ? '已暂停，请检查互查权限和模型连接。' : 'Paused. Check lookup permissions and model connection.'} {notes.paused}</p>}
        </div>
        <Button disabled={busy || !settings?.enabled} variant="secondary" onClick={pick}>{zh ? '更换模型' : 'Change model'}</Button>
      </div>}
      {choice !== undefined && notes && <div className="history-note-confirm">
        {current ? <><p className="settings-field__description">{zh ? '按近 30 天的任务数排序。确认后固定模型与连接，后续不自动切换。'
          : 'Ranked by tasks in the last 30 days. Your selection stays fixed.'}</p>
          <NativeSelect aria-label={zh ? '整理模型' : 'Summary model'} value={choice} onChange={e => setChoice(Number(e.target.value))}>
            {notes.choices.map((modelChoice, index) => <option key={modelChoice.selection.profileId} value={index}>{modelChoice.selection.model} · {modelChoice.connection} · {modelChoice.runs} {zh ? '次' : 'runs'}</option>)}
          </NativeSelect></> : <span>{zh ? '请先配置可用的模型连接。' : 'Configure a model connection first.'}</span>}
        <Button disabled={busy} onClick={() => setChoice(undefined)}>{zh ? '取消' : 'Cancel'}</Button>
        <Button disabled={busy || !current || !settings?.enabled} variant="primary" onClick={() => { if (current) configureNotes(current.selection); }}>{zh ? '确认使用' : 'Confirm model'}</Button>
      </div>}
      {notes && <details><summary>{zh ? '已整理的任务' : 'Summarized tasks'} · {notes.notes.length}{notes.nextCursor && '+'}</summary>
        <Button size="compact" disabled={busy} onClick={refreshNotes}>{zh ? '刷新' : 'Refresh'}</Button>
        {notes.notes.map(n => <div className="history-note" key={JSON.stringify([n.sessionId, n.runId])}><small>{new Date(n.createdAt).toLocaleString()} · {n.model}</small>
          <p>{n.body}</p>
          <Button size="compact" onClick={() => openConversationMessage(n.sessionId, n.messageId)}>{zh ? '查看原文' : 'Open source'}</Button>
          <Button disabled={busy} size="compact" onClick={() => void forgetNote(n.sessionId, n.runId)}>{zh ? '移除' : 'Remove'}</Button>
        </div>)}
        {pageError && <p className="settings-error" role="alert">{pageError}</p>}
        {notes.nextCursor && <Button size="compact" variant="secondary" disabled={busy} onClick={loadEarlier}>
          {zh ? '加载更早' : 'Load earlier'}
        </Button>}
      </details>}
    </div>
  </section>;
}
