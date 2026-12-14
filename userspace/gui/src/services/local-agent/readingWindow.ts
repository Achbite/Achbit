import type { ConversationReadingWindow } from '@achbit/protocol';
import { isTimelineItem, isQueuedInput, timelineReferencesAreValid } from './projection';
import { isWorkspaceBindings } from './catalog';
import { isProjectionMessage, isNarrative, isAssistantDraft } from './messages';
import { isInteraction, isApproval, isPlanProjection, isPendingPlan } from './decisions';
import { isRun, isModelSettings, isRunTiming } from './run';
import { isActivity, isFileChange, isArtifact, isLocalAgentError } from './activities';
import {
  isNullable,
  isArrayOf,
  isExactRecord,
  isIdentifier,
  isStreamId,
  isNaturalNumber,
  isPositiveNaturalNumber,
  isRecord,
} from './shape';

export function validateTranscriptPage(sessionId: string, response: import('@achbit/protocol').ConversationReadResult) {
  const page = response.transcript;
  if (!page || page.sessionId !== sessionId || page.revision !== response.revision || !isPositiveNaturalNumber(page.start)
    || !isPositiveNaturalNumber(page.end) || page.start > page.end || page.end > page.revision
    || !(page.previous === null || isPositiveNaturalNumber(page.previous) && page.previous < page.start)
    || !(page.next === null || isPositiveNaturalNumber(page.next) && page.next === page.end + 1)
    || !isArrayOf(page.navigation, n => isRecord(n) && isIdentifier(n.key) && isPositiveNaturalNumber(n.sequence) && typeof n.label === 'string'))
    throw new Error('conversation_transcript_range_invalid');
  const c = page.content;
  if (!c || c.sessionId !== sessionId || c.revision !== page.revision || !isArrayOf(c.timeline,isTimelineItem)
    || !isArrayOf(c.messages,isProjectionMessage) || !isArrayOf(c.narratives,isNarrative) || !isArrayOf(c.activities,isActivity)
    || !isArrayOf(c.interactions,isInteraction) || !isArrayOf(c.plans,isPlanProjection) || !isArrayOf(c.artifacts,isArtifact)
    || !isWorkspaceBindings(c.workspaceBindings) || c.runTimings !== undefined && !isArrayOf(c.runTimings,isRunTiming)
    || c.fileChangeRounds !== undefined && !isArrayOf(c.fileChangeRounds,r => isRecord(r) && isIdentifier(r.runId) && isArrayOf(r.recordIds,isIdentifier)))
    throw new Error('conversation_transcript_content_invalid');
  if (!isArrayOf(page.fileChangeDetails, d => isRecord(d) && isIdentifier(d.runId) && isIdentifier(d.activityId)
    && isRecord(d.tool) && isIdentifier(d.tool.recordId) && isArrayOf(d.tool.fileChanges, isFileChange)))
    throw new Error('conversation_transcript_content_invalid');
  if (!timelineReferencesAreValid(c.timeline, c.messages, c.narratives, c.plans, c.activities)) throw new Error('conversation_transcript_content_invalid');
  const live = page.current;
  if (!live && page.next === null) throw new Error('conversation_transcript_run_invalid');
  if (live && (live.sessionId !== sessionId || live.revision !== page.revision || !isNullable(live.run,isRun)
    || !isNullable(live.modelSettings,isModelSettings) || !isNullable(live.terminalError,isLocalAgentError)
    || !isNullable(live.pendingPlan,isPendingPlan) || !isNullable(live.pendingApproval,isApproval)
    || !isNullable(live.pendingInteraction,isInteraction) || !isNullable(live.assistantDraft,isAssistantDraft)
    || !isArrayOf(live.queuedInputs,isQueuedInput))) throw new Error('conversation_transcript_run_invalid');
}

// Exact UTF-8 size of this plain JSON value, stopping at the negotiated bound. Do not
// stringify/clone an oversized body (including nested attachments) just to reject it.
function fitsReadingWindow(value: unknown): boolean {
  let left = 256 * 1024;
  const text = (s: string) => {
    left -= s.length + 2;
    for (let i = 0; left >= 0 && i < s.length; i++) {
      const c = s.charCodeAt(i);
      if (c < 32) left -= c === 8 || c === 9 || c === 10 || c === 12 || c === 13 ? 1 : 5;
      else if (c === 34 || c === 92 || c >= 128 && c < 2048) left--;
      else if (c >= 0xd800 && c <= 0xdfff) {
        const next = s.charCodeAt(i+1);
        if (c < 0xdc00 && next >= 0xdc00 && next <= 0xdfff) { left -= 2; i++; } else left -= 5;
      } else if (c >= 2048) left -= 2;
    }
  };
  const visit = (x: unknown) => {
    if (typeof x === 'string') return text(x);
    if (!x || typeof x !== 'object') { left -= String(x).length; return; }
    left -= 2; let first = true;
    for (const key in x) {
      if (left < 0) break;
      if (!first) left--; first = false;
      if (!Array.isArray(x)) { text(key); left--; }
      visit((x as Record<string, unknown>)[key]);
    }
  };
  visit(value); return left >= 0;
}

/** A new wire view, not the old journal excerpt. Decode every canonical message using the
 * same validator as /projection. Only the explicit discriminator denotes a normal fallback. */
export function decodeRevisionWindow(data: unknown, throughSequence: number, anchorKey: string | undefined, limit: number): ConversationReadingWindow {
  if (!isExactRecord(data, ['sessionId', 'revision', 'view', 'items', 'nextBefore', 'readingWindow'])
    || !Array.isArray(data.items) || data.items.length || data.nextBefore !== null) throw new Error('conversation_read_window_invalid');
  if (data.revision !== throughSequence) throw new Error('conversation_read_window_revision_mismatch');
  const w = data.readingWindow;
  if (isExactRecord(w, ['kind']) && w.kind === 'requiresProjection') return { kind: 'requiresProjection' };
  if (!isExactRecord(w, ['kind', 'anchorKey', 'rows', 'navigation', 'startIndex', 'totalRows']) || w.kind !== 'ready'
    || !isStreamId(w.anchorKey) || !isNaturalNumber(w.startIndex) || !isPositiveNaturalNumber(w.totalRows)
    || !Array.isArray(w.rows) || !w.rows.length || w.rows.length > limit || w.totalRows > throughSequence || w.startIndex > w.totalRows - w.rows.length
    || !isExactRecord(w.navigation, ['keys', 'labels']) || !isArrayOf(w.navigation.keys, isStreamId)
    || !isArrayOf(w.navigation.labels, (x): x is string => typeof x === 'string') || w.navigation.keys.length !== w.navigation.labels.length
    || w.navigation.keys.length > Math.min(4096, w.totalRows) || new Set(w.navigation.keys).size !== w.navigation.keys.length) throw new Error('conversation_read_window_invalid');
  const keys = new Set<string>(), timelines = new Set<string>(), messages = new Set<string>();
  const rows: Extract<ConversationReadingWindow, { kind: 'ready' }>['rows'] = [];
  for (const r of w.rows) {
    if (!isExactRecord(r, ['key', 'timelineId', 'sequence', 'message'], ['streamId']) || !isStreamId(r.key) || !isIdentifier(r.timelineId)
      || !isPositiveNaturalNumber(r.sequence) || r.sequence > throughSequence || !isProjectionMessage(r.message)
      || r.message.sequence !== r.sequence || (r.message.role !== 'user' && r.message.role !== 'assistant') || r.message.replyToInteraction
      || (r.message.role === 'assistant' ? !isStreamId(r.streamId) || r.key !== r.streamId : r.streamId !== undefined || r.key !== r.message.messageId)
      || keys.has(r.key) || timelines.has(r.timelineId) || messages.has(r.message.messageId)) throw new Error('conversation_read_window_invalid');
    keys.add(r.key); timelines.add(r.timelineId); messages.add(r.message.messageId);
    rows.push({ key: r.key, timelineId: r.timelineId, sequence: r.sequence, ...(typeof r.streamId === 'string' ? { streamId: r.streamId } : {}), message: r.message });
  }
  if (!keys.has(w.anchorKey) || (anchorKey === undefined ? w.startIndex + rows.length !== w.totalRows || w.anchorKey !== rows.at(-1)!.key : w.anchorKey !== anchorKey)) throw new Error('conversation_read_window_anchor_mismatch');
  if (!fitsReadingWindow(data)) throw new Error('conversation_read_window_invalid');
  const nav = new Map(w.navigation.keys.map((key, i) => [key, i])); let previous = -1;
  for (const row of rows) {
    const index = nav.get(row.key);
    if (row.message.role === 'user') {
      if (index === undefined || index <= previous) throw new Error('conversation_read_window_invalid');
      previous = index;
    } else if (index !== undefined) throw new Error('conversation_read_window_invalid');
  }
  return { kind: 'ready', anchorKey: w.anchorKey, startIndex: w.startIndex, totalRows: w.totalRows, rows,
    navigation: { keys: w.navigation.keys, labels: w.navigation.labels } };
}
