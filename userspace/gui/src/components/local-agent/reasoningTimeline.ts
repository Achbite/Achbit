import type { JsonObject } from '@achbit/protocol';

/** Identifiers and UTF-16 ranges only. Reasoning text never enters the transcript projection or row cache. */
export interface ReasoningSpan { runId: string; requestId: string; sequence: number; start: number; end?: number; after?: string }
export interface ReasoningSlot { sequence: number; requestId?: string; runId?: string; anchors: string[] }

export function reasoningSpans(items: readonly JsonObject[]): ReasoningSpan[] {
  const spans: ReasoningSpan[] = [];
  for (const item of items) {
    if (typeof item.runId !== 'string' || typeof item.providerRequestId !== 'string' || typeof item.sequence !== 'number'
      || (item.purpose !== undefined && item.purpose !== 'agent') || !Array.isArray(item.kinds) || !item.kinds.length) continue;
    const identity = { runId: item.runId, requestId: item.providerRequestId, sequence: item.sequence };
    // Older Hosts expose the whole turn as one page stream.
    if (!Array.isArray(item.spans)) { spans.push({ ...identity, start: 0 }); continue; }
    for (const s of item.spans) if (s && typeof s === 'object' && !Array.isArray(s)
      && typeof s.start === 'number' && typeof s.end === 'number' && s.start >= 0 && s.end > s.start) {
      spans.push({ ...identity, start: s.start, end: s.end, ...(typeof s.after === 'string' ? { after: s.after } : {}) });
    }
  }
  return spans;
}

/** Return gaps in the existing semantic timeline, never reorder its rows by commit time.
 * Native block identities win over settlement sequence (text can commit before settlement).
 * A reasoning-only turn has no row of its own; use the next journal event for those turns. */
export function reasoningPlacements(slots: readonly ReasoningSlot[], spans: readonly ReasoningSpan[]) {
  const turns = new Map<string, { first: number; after: Map<string, number> }>();
  const key = (run: string, request: string) => JSON.stringify([run, request]);
  slots.forEach((slot, i) => {
    if (!slot.runId || !slot.requestId) return;
    const id = key(slot.runId, slot.requestId);
    const turn = turns.get(id) ?? { first: i, after: new Map<string, number>() };
    for (const anchor of slot.anchors) turn.after.set(anchor, i + 1);
    turns.set(id, turn);
  });
  const events = slots.map(({ sequence }, index) => ({ sequence, index })).sort((a, b) => a.sequence - b.sequence);
  // After lower_bound, choose the earliest *display* slot among the remaining events.
  // A tool's journal sequence can precede the narrative displayed before it.
  for (let i = events.length - 2; i >= 0; i--) events[i]!.index = Math.min(events[i]!.index, events[i + 1]!.index);
  const gaps = new Map<number, ReasoningSpan[]>(), seen = new Set<string>();
  let cursor = 0;
  for (const span of [...spans].sort((a, b) => a.sequence - b.sequence || a.start - b.start)) {
    const id = JSON.stringify([span.runId, span.requestId, span.start]);
    if (seen.has(id)) continue;
    seen.add(id);
    while (cursor < events.length && events[cursor]!.sequence < span.sequence) cursor++;
    const turn = turns.get(key(span.runId, span.requestId));
    const gap = (span.after ? turn?.after.get(span.after) : undefined) ?? turn?.first ?? events[cursor]?.index ?? slots.length;
    const group = gaps.get(gap);
    if (group) group.push(span); else gaps.set(gap, [span]);
  }
  return gaps;
}

export const reasoningKey = (span: ReasoningSpan) => `reasoning:${JSON.stringify([span.runId, span.requestId, span.start])}`;
