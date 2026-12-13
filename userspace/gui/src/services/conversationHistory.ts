import { readStorageWhenReady } from './storageRead';
import { request } from './localAgentApi';
import { getKernelApiBase } from './hostTarget';

export interface HistorySettingsState {
  enabled: boolean; disabledSessionIds: string[]; indexedMessages: number; indexing: boolean;
}
export interface Hit {
  title: string; sessionId: string; messageId: string; snippet: string; occurredAt: string; failed: boolean;
  archived?: boolean;
}
export interface SearchPage { hits: Hit[]; nextOffset?: number | null; indexing: boolean }
export interface NoteSelection { profileId: string; model: string; connectionId: string; route: string }
interface NoteCursor {
  epoch: number; createdAt: number; sessionId: string; runId: string;
}
interface TaskNotePage {
  epoch?: number; nextCursor?: NoteCursor | null;
  notes: Array<{ sessionId: string; runId: string; messageId: string; model: string; body: string; createdAt: number }>;
}
export interface TaskNoteState extends TaskNotePage {
  initializing?: boolean; enabled: boolean; selection: NoteSelection | null; paused: string | null;
  choices: Array<{ selection: NoteSelection; connection: string; name: string; runs: number }>;
}
function post<T>(path: string, body: object, signal?: AbortSignal) {
  return request<T>(getKernelApiBase() + '/conversation/' + path, { method: 'POST', signal, body: JSON.stringify(body) });
}
export function historySettings(body: { action: 'settings' | 'rebuild' } | { action: 'configure'; enabled: boolean; sessionId?: string }, signal?: AbortSignal) {
  const send = () => post<HistorySettingsState>('history', body, signal);
  return signal && body.action === 'settings' ? readStorageWhenReady(send, signal) : send();
}
export function taskNotes(body: { action: 'status' } | { action: 'configure'; enabled: boolean; selection?: NoteSelection } |
  { action: 'forget'; sessionId: string; runId: string }, signal?: AbortSignal) {
  const send = () => post<TaskNoteState>('task-notes', body, signal);
  return signal && body.action === 'status' ? readStorageWhenReady(send, signal) : send();
}
export function earlierTaskNotes(before: NoteCursor) {
  return post<TaskNotePage | TaskNoteState>('task-notes', { action: 'status', before });
}
export function searchHistory(query: string, offset: number, failed: boolean, projectId: string, signal: AbortSignal) {
  return post<SearchPage>('history', { action: 'search', query, offset, limit: 15,
    ...(failed ? { failed: true } : {}), ...(projectId ? { projectId } : {}) }, signal);
}
