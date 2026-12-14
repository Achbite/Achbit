import { useEffect, useRef, useState } from 'react';
import { historySettings, taskNotes, type NoteSelection, type TaskNoteState } from '../../../../services/conversationHistory';
import { forgetTaskNote, loadEarlierNotes } from './taskNotePages';

const readSettings = (signal: AbortSignal) => historySettings({ action: 'settings' }, signal);
const readNotes = (signal: AbortSignal) => taskNotes({ action: 'status' }, signal);

// Each endpoint can become ready independently. Its own result controls polling
// so the faster read never cancels its sibling or masks its error.
function useStatus<T>(read: (signal: AbortSignal) => Promise<T>, pending: (value: T) => boolean, busy: boolean) {
  const [data, setData] = useState<T>();
  const [error, setError] = useState('');
  const request = useRef<AbortController | null>(null);
  const poll = data !== undefined && pending(data);
  useEffect(() => {
    if (busy || error || (data !== undefined && !poll)) return;
    const controller = new AbortController();
    request.current = controller;
    const load = () => {
      void read(controller.signal).then(value => {
        if (!controller.signal.aborted) setData(value);
      }).catch(reason => {
        if (!controller.signal.aborted) setError(reason instanceof Error ? reason.message : String(reason));
      });
    };
    const timer = poll ? window.setTimeout(load, 2000) : undefined;
    if (!poll) load();
    return () => { window.clearTimeout(timer); controller.abort(); };
  }, [busy, data, error, poll, read]);
  function accept(value: T) {
    setError('');
    setData(value);
  }
  return { data, accept, setData, error, retry: () => setError(''), cancel: () => request.current?.abort() };
}

export function useHistorySettings() {
  const [busy, setBusy] = useState(false);
  const history = useStatus(readSettings, state => state.indexing, busy);
  const summaries = useStatus(readNotes, state => !!state.initializing, busy);
  const { data: settings, accept: setSettings } = history;
  const { data: notes, accept: setNotes } = summaries;
  const [choice, setChoice] = useState<number>();
  const [error, setError] = useState('');
  const [pageError, setPageError] = useState('');
  // undefined means closed, null means global, any string is one chat.
  const [confirmationScope, setConfirmationScope] = useState<string | null>();
  const readError = Array.from(new Set([history.error, summaries.error].filter(Boolean))).join(' · ');
  const retryReads = () => { history.retry(); summaries.retry(); };
  const change = async (fn: () => Promise<void>, report = setError) => {
    if (busy) return;
    history.cancel();
    summaries.cancel();
    setBusy(true); setError(''); setPageError('');
    try { await fn(); setConfirmationScope(undefined); }
    catch (e) { report(String(e)); }
    finally { setBusy(false); }
  };
  function applySharing(enabled: boolean, sessionId?: string) {
    void change(async () => {
      setSettings(await historySettings({ action: 'configure', enabled, sessionId }));
      setChoice(undefined);
      if (!enabled) summaries.setData(previous => previous && ({
        ...previous, nextCursor: null, notes: sessionId ? previous.notes.filter(note => note.sessionId !== sessionId) : [],
      }));
      setConfirmationScope(undefined);
      setNotes(await taskNotes({ action: 'status' }));
    });
  }
  function share(enabled: boolean, sessionId?: string) {
    // The recent notes page cannot prove that the affected scope is empty.
    if (enabled) applySharing(true, sessionId);
    else setConfirmationScope(sessionId ?? null);
  }
  function configureNotes(selection?: NoteSelection) {
    void change(async () => {
      setNotes(await taskNotes({ action: 'configure', enabled: !!selection, selection }));
      setChoice(undefined);
    });
  }
  function confirmDisable() {
    if (confirmationScope !== undefined) applySharing(false, confirmationScope ?? undefined);
  }
  async function showNotes(result: TaskNoteState) {
    setNotes(result);
    // A pending selection indexes one particular ranking. A refreshed list of
    // models must not silently transfer confirmation to a different connection.
    if (result.choices !== notes?.choices) setChoice(undefined);
    if (result.epoch !== notes?.epoch) setSettings(await historySettings({ action: 'settings' }));
  }
  return {
    settings, notes, choice, setChoice, busy, error, readError, retryReads, pageError, confirmationScope, share, configureNotes, confirmDisable,
    cancelDisable: () => setConfirmationScope(undefined),
    rebuildIndex: () => change(async () => setSettings(await historySettings({ action: 'rebuild' }))),
    refreshNotes: () => change(async () => showNotes(await taskNotes({ action: 'status' }))),
    loadEarlier: () => change(async () => {
      if (notes) await showNotes(await loadEarlierNotes(notes));
    }, setPageError),
    forgetNote: (sessionId: string, runId: string) => change(async () => {
      if (notes) await showNotes(await forgetTaskNote(notes, sessionId, runId));
    }),
  };
}
