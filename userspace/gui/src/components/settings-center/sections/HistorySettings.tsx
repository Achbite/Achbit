import { useEffect, useState } from 'react';
import { Button, NativeSelect, ToggleSwitch } from '../../../ui-components';
import { useLocalAgentStore } from '../../../state/localAgentStore';
import { historySettings, taskNotes, type HistorySettingsState, type TaskNoteState } from '../../../services/conversationHistory';
import { openConversationMessage } from '../../../achbit-gui/openConversationMessage';
import './historySettings.css';

export function HistorySettings({ chinese: zh }: { chinese: boolean }) {
  const sessions = useLocalAgentStore(s => s.catalog.sessions);
  const [state, set] = useState<HistorySettingsState>();
  const [notes, setNotes] = useState<TaskNoteState>();
  const [choice, setChoice] = useState<number>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [filter, setFilter] = useState('');
  const [page, setPage] = useState(0);
  const [confirm, setConfirm] = useState<string>();
  useEffect(() => {
    const c = new AbortController();
    const fail = (e: unknown) => { if (!c.signal.aborted) setError(String(e)); };
    void historySettings({ action: 'settings' }, c.signal).then(set).catch(fail);
    void taskNotes({ action: 'status' }, c.signal).then(setNotes).catch(fail);
    return () => c.abort();
  }, []);
  useEffect(() => {
    if ((!state?.indexing && !notes?.initializing) || busy) return;
    const c = new AbortController();
    const timer = window.setTimeout(() => {
      if (notes?.initializing) void taskNotes({ action: 'status' }, c.signal).then(setNotes)
        .catch(e => { if (!c.signal.aborted) setError(String(e)); });
      void historySettings({ action: 'settings' }, c.signal).then(set)
      .catch(e => { if (!c.signal.aborted) setError(String(e)); }); }, 2000);
    return () => { window.clearTimeout(timer); c.abort(); };
  }, [state, notes?.initializing, busy]);
  const change = async (fn: () => Promise<void>) => {
    if (busy) return;
    setBusy(true); setError('');
    try { await fn(); setConfirm(undefined); }
    catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  };
  function share(enabled: boolean, sessionId?: string) {
    const key = sessionId ?? '*';
    if (!enabled && notes?.notes.some(n => !sessionId || n.sessionId === sessionId) && confirm !== key) {
      setConfirm(key); return;
    }
    void change(async () => {
      set(await historySettings({ action: 'configure', enabled, sessionId }));
      setNotes(await taskNotes({ action: 'status' }));
    });
  }
  const warning = (key: string) => confirm === key && <div className="history-note-confirm">
    <span>{zh ? '关闭互查将移除相关自动整理记录，原对话保留。' : 'This removes related summaries. The original chats are kept.'}</span>
    <Button size="compact" disabled={busy} onClick={() => setConfirm(undefined)}>{zh ? '取消' : 'Cancel'}</Button>
    <Button size="compact" variant="danger" disabled={busy} onClick={() => share(false, key === '*' ? undefined : key)}>{zh ? '确认关闭' : 'Turn off'}</Button>
  </div>;
  const matching = sessions.filter(s => !filter || s.title.toLowerCase().includes(filter.toLowerCase()));
  const pick = () => setChoice(Math.max(0, notes?.choices.findIndex(c => c.selection.profileId === notes.selection?.profileId) ?? -1));
  const current = choice === undefined ? undefined : notes?.choices[choice];
  return <section className="settings-group history-settings">
    <h3 className="settings-card__title">{zh ? '记忆与上下文' : 'Memory and context'}</h3>
    <div className="settings-card settings-card__body">
      {error && <p className="settings-error" role="alert">{error}</p>}
      <div className="storage-row"><div><strong>{zh ? '跨会话检索' : 'Cross-chat lookup'}</strong>
        <p className="settings-field__description">{zh ? '仅在模型主动查阅时提供相关原文。同一项目内可互查，普通对话之间可互查。查到的原文可能发送给当前模型服务。'
          : 'The model can request history within one project or between independent chats. Retrieved excerpts may reach the current model service.'}</p></div>
        <ToggleSwitch aria-label={zh ? '跨会话检索' : 'Cross-chat lookup'} disabled={!state || busy} checked={!!state?.enabled}
          onChange={e => share(e.target.checked)} /></div>
      {warning('*')}
      {state && <details><summary>{zh ? '管理对话权限' : 'Manage chat permissions'}</summary>
        <input type="search" value={filter} placeholder={zh ? '按标题筛选对话' : 'Filter by title'} aria-label={zh ? '按标题筛选对话' : 'Filter by title'}
          onChange={e => { setFilter(e.target.value); setPage(0); }} />
        {matching.slice(page, page+12).map(s => <div key={s.id}>
          <div className="storage-row"><span>{s.title || s.id}</span>
            <ToggleSwitch aria-label={s.title || s.id} checked={!state.disabledSessionIds.includes(s.id)}
              disabled={!state.enabled || busy} onChange={e => share(e.target.checked,s.id)} /></div>{warning(s.id)}</div>)}
        {page > 0 && <Button onClick={() => setPage(page-12)}>{zh ? '上一页' : 'Previous'}</Button>}
        {matching.length > page+12 && <Button onClick={() => setPage(page+12)}>{zh ? '下一页' : 'Next'}</Button>}
      </details>}
      <div className="storage-row"><div><strong>{zh ? '用户消息索引' : 'User message index'}</strong>
        <p className="settings-field__description">{state && (zh ? '已索引 ' + state.indexedMessages + ' 条消息' : state.indexedMessages + ' messages indexed')}
          {state?.indexing && (zh ? ' · 更新中' : ' · Indexing')}</p></div>
        <Button variant="secondary" disabled={!state || busy || state.indexing}
          onClick={() => void change(async () => set(await historySettings({ action: 'rebuild' })))}>{zh ? '重建索引' : 'Rebuild'}</Button>
      </div>
      <div className="storage-row"><div><strong>{zh ? '自动整理近期任务' : 'Automatically summarize recent tasks'}</strong>
        <p className="settings-field__description">{zh ? '空闲时，仅将近 30 天有工具执行、失败或编辑重发的任务片段发给确认的模型。会产生额外用量，整理结果仅按需查阅。'
          : 'When idle, sends excerpts from tasks with tools, failures or edited requests in the last 30 days to the confirmed model. Extra usage applies. Summaries are available on request.'}</p></div>
        <ToggleSwitch aria-label={zh ? '自动整理近期任务' : 'Automatically summarize recent tasks'} checked={!!notes?.enabled}
          disabled={!notes || notes.initializing || busy || (!state?.enabled && !notes.enabled)} onChange={e => {
            if (e.target.checked) pick();
            else void change(async () => { setNotes(await taskNotes({ action: 'configure', enabled: false })); setChoice(undefined); });
          }}/>
      </div>
      {notes?.enabled && <div className="storage-row">
        <div>{notes.selection?.model} · {notes.choices.find(c=>c.selection.route===notes.selection?.route)?.connection ?? notes.selection?.connectionId}
          {(!state?.enabled || notes.paused) && <p role="status">{zh ? '已暂停，请检查互查权限和模型连接。' : 'Paused. Check lookup permissions and model connection.'} {notes.paused}</p>}
        </div>
        <Button disabled={busy || !state?.enabled} variant="secondary" onClick={pick}>{zh ? '更换模型' : 'Change model'}</Button>
      </div>}
      {choice !== undefined && notes && <div className="history-note-confirm">
        {current ? <><p className="settings-field__description">{zh ? '按近 30 天的任务数排序。确认后固定模型与连接，后续不自动切换。'
          : 'Ranked by tasks in the last 30 days. Your selection stays fixed.'}</p>
          <NativeSelect aria-label={zh ? '整理模型' : 'Summary model'} value={choice} onChange={e=>setChoice(Number(e.target.value))}>
            {notes.choices.map((c,i)=><option key={c.selection.profileId} value={i}>{c.selection.model} · {c.connection} · {c.runs} {zh ? '次' : 'runs'}</option>)}
          </NativeSelect></> : <span>{zh ? '请先配置可用的模型连接。' : 'Configure a model connection first.'}</span>}
        <Button disabled={busy} onClick={()=>setChoice(undefined)}>{zh ? '取消' : 'Cancel'}</Button>
        <Button disabled={busy || !current || !state?.enabled} variant="primary" onClick={() => void change(async () => {
          setNotes(await taskNotes({action: 'configure', enabled: true, selection: current!.selection})); setChoice(undefined);
        })}>{zh ? '确认使用' : 'Confirm model'}</Button>
      </div>}
      {notes && <details><summary>{zh ? '已整理的任务' : 'Summarized tasks'} · {notes.notes.length}</summary>
        <Button size="compact" disabled={busy} onClick={() => void change(async () => setNotes(await taskNotes({ action:'status' })))}>{zh ? '刷新' : 'Refresh'}</Button>
        {notes.notes.map(n => <div className="history-note" key={n.sessionId+'/'+n.runId}><small>{new Date(n.createdAt).toLocaleString()} · {n.model}</small>
          <p>{n.body}</p>
          <Button size="compact" onClick={() => openConversationMessage(n.sessionId, n.messageId)}>{zh ? '查看原文' : 'Open source'}</Button>
          <Button disabled={busy} size="compact" onClick={() => void change(async () => setNotes(await taskNotes({action:'forget', sessionId:n.sessionId,runId:n.runId})))}>{zh ? '移除' : 'Remove'}</Button>
        </div>)}
      </details>}
    </div>
  </section>;
}
