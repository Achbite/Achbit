import { earlierTaskNotes, taskNotes, type TaskNoteState } from '../../../../services/conversationHistory';

export async function loadEarlierNotes(current: TaskNoteState) {
  if (!current.nextCursor) return current;
  const page = await earlierTaskNotes(current.nextCursor);
  // The Host restarts at page one when a different window changes sharing.
  if (page.epoch !== current.epoch || ('initializing' in page && page.initializing)) {
    return { ...current, ...page, nextCursor: page.nextCursor };
  }
  return { ...current, notes: [...current.notes, ...page.notes], nextCursor: page.nextCursor };
}

export async function forgetTaskNote(current: TaskNoteState, sessionId: string, runId: string) {
  const latest = await taskNotes({ action: 'forget', sessionId, runId });
  if (latest.initializing || latest.epoch !== current.epoch || current.epoch === undefined) return latest;
  // A dismissal returns the latest page. Removing just this row preserves the
  // reading position and the cursor even when this was the page's last item.
  return { ...current, notes: current.notes.filter(note => note.sessionId !== sessionId || note.runId !== runId) };
}
