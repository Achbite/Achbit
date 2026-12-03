import type { JsonObject, SessionEvent } from '@achbit/protocol';

const WINDOW = 8 * 1024;
type Part = { kind: 'text' | 'summary'; content: string };

// A display window, independent of the Provider replay data and journal.
export class LiveReasoning {
  private requestId = '';
  private runId = '';
  private parts: Part[] = [];
  private lengths = { text: 0, summary: 0 };
  private truncated = false;
  reset(): void { this.requestId = this.runId = ''; this.parts = []; this.lengths = { text: 0, summary: 0 }; this.truncated = false; }
  append(requestId: string, runId: string, text: string, kind: Part['kind']): void {
    if (requestId !== this.requestId || runId !== this.runId) { this.reset(); this.requestId = requestId; this.runId = runId; }
    if (!text) return;
    const last = this.parts.at(-1);
    if (last?.kind === kind) last.content += text;
    else this.parts.push({ kind, content: text });
    this.lengths[kind] += text.length;
    if (this.lengths[kind] <= WINDOW / 2) return;
    this.truncated = true;
    for (const part of this.parts) {
      if (part.kind !== kind) continue;
      let cut = Math.min(part.content.length, this.lengths[kind] - WINDOW / 2);
      if (/^[\uDC00-\uDFFF]/u.test(part.content.slice(cut, cut + 1))) cut++;
      part.content = part.content.slice(cut);
      this.lengths[kind] -= cut;
      if (this.lengths[kind] <= WINDOW / 2) break;
    }
    this.parts = this.parts.filter(part => part.content.length);
  }
  read(requestId: string): JsonObject {
    const matches = this.requestId === requestId;
    return { providerRequestId: requestId, runId: matches ? this.runId : null, live: true,
      parts: matches ? this.parts.map(part => ({ ...part })) : [], truncated: matches && this.truncated, nextOffset: null };
  }
}

export function reasoningReadItem(
  event: Extract<SessionEvent, { type: 'provider.turn.settled' }>, offset: number | null,
): JsonObject {
  const parts: Part[] = [];
  // List reads carry placement and UTF-16 ranges only. The actual text remains a named, bounded read.
  const spans: Array<{ start: number; end: number; after?: string }> = [];
  let total = 0, after: string | undefined, lastReasoningAfter: string | undefined;
  const append = (kind: Part['kind'], content: string) => {
    if (!content) return;
    parts.push({ kind, content });
    if (offset === null) {
      const last = spans.at(-1);
      if (last && last.after === after) last.end += content.length;
      else spans.push({ start: total, end: total + content.length, ...(after ? { after } : {}) });
    }
    total += content.length;
  };
  if (event.payload.outcome === 'completed') {
    for (const block of event.payload.orderedOutputBlocks ?? []) {
      if (block.kind !== 'reasoning') {
        after = block.kind === 'narrative' ? `narrative:${block.narrativeId}`
          : block.kind === 'finalMessage' ? `message:${block.messageId}`
          : block.kind === 'providerHosted' ? `activity:${block.activityId}` : `call:${block.callId}`;
        continue;
      }
      lastReasoningAfter = after;
      const content = block.item.content;
      if (Array.isArray(content)) for (const item of content) {
        if (item && typeof item === 'object' && !Array.isArray(item)
          && item.type === 'reasoning_text' && typeof item.text === 'string') {
          append('text', item.text);
        }
      }
      const summary = block.item.summary;
      if (Array.isArray(summary)) for (const item of summary) {
        if (item && typeof item === 'object' && !Array.isArray(item)
          && item.type === 'summary_text' && typeof item.text === 'string') {
          append('summary', item.text);
        }
      }
    }
    if (!parts.some((part) => part.kind === 'text') && event.payload.reasoningContent) {
      after = lastReasoningAfter;
      append('text', event.payload.reasoningContent);
    }
  }
  const identity = { sequence: event.sequence, providerRequestId: event.payload.providerRequestId,
    runId: event.runId, kinds: [...new Set(parts.map(part => part.kind))], live: false };
  let skip = offset ?? 0;
  let remaining = WINDOW;
  const page: Part[] = [];
  for (const part of parts) {
    if (skip >= part.content.length) { skip -= part.content.length; continue; }
    if (skip > 0 && /[\uDC00-\uDFFF]/u.test(part.content[skip])) throw new Error('reasoning_offset_not_utf16_boundary');
    let content = part.content.slice(skip, skip + remaining);
    if (/[\uD800-\uDBFF]$/u.test(content)) content = content.slice(0, -1);
    page.push({ kind: part.kind, content });
    remaining -= content.length;
    skip = 0;
    if (remaining <= 1) break;
  }
  const end = (offset ?? 0) + page.reduce((sum, part) => sum + part.content.length, 0);
  return { ...identity, ...(offset === null ? { purpose: event.payload.purpose, spans } : { parts: page }),
    truncated: end < total, nextOffset: end < total ? end : null };
}
