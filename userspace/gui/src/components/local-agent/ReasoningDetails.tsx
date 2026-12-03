import { DisclosureSummary } from '../../ui-components';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import { t } from '../../i18n';
import { useUiLanguage } from '../../useUiLanguage';
import React, { useEffect, useState } from 'react';
import { useConversationHost } from './ConversationHost';
import type { JsonObject } from '@achbit/protocol';
import { useConversationRowState } from './ConversationVirtualRow';
import { reasoningKey, reasoningSpans, type ReasoningSpan } from './reasoningTimeline';

// One metadata index for the displayed session, not the same session-wide read per round.
// Refresh on timeline/turn transitions (not token deltas). Earlier pages share the first
// page's journal cut, so overlapping live updates cannot duplicate or reorder the index.
export function useReasoningHistory(sessionId: string | undefined, timelineTip: string | undefined, turnId: string | undefined, runStatus: string | undefined) {
  const { readConversation } = useConversationHost();
  const [depth, setDepth] = useState({ sessionId, pages: 1 });
  const pages = depth.sessionId === sessionId ? depth.pages : 1;
  const [index, setIndex] = useState<{ sessionId: string; spans: ReasoningSpan[]; earlier: boolean; error?: string }>();
  useEffect(() => {
    if (!sessionId) { setIndex(undefined); return; }
    const controller = new AbortController();
    void (async () => {
      let before: number | undefined, revision: number | undefined;
      const spans: ReasoningSpan[] = [];
      for (let i = 0; i < pages; i++) {
        const result = await readConversation(sessionId, { view: 'reasoning', limit: 50,
          ...(before !== undefined ? { before, throughSequence: revision } : {}) }, controller.signal);
        if (controller.signal.aborted) return;
        spans.push(...reasoningSpans(result.items));
        revision = result.revision;
        before = result.nextBefore ?? undefined;
        if (before === undefined) break;
      }
      setIndex({ sessionId, spans, earlier: before !== undefined });
    })().catch((error: unknown) => { if (!controller.signal.aborted) setIndex({ sessionId, spans: [], earlier: false, error: String(error) }); });
    return () => controller.abort();
  }, [readConversation, sessionId, pages, timelineTip, turnId, runStatus]);
  return { index: sessionId && index?.sessionId === sessionId ? index : undefined,
    loadEarlier: () => setDepth({ sessionId, pages: pages + 1 }) };
}

function ReasoningPage({ sessionId, requestId, live = false, start = 0, end, identity }: {
  sessionId: string; requestId: string; live?: boolean; start?: number; end?: number; identity: ReturnType<typeof useUiOwner>;
}) {
  const language = useUiLanguage();
  const { readConversation } = useConversationHost();
  const [page, setPage] = useState<JsonObject | null>(null);
  const [offset, setOffset] = useConversationRowState(`reasoning:${requestId}:${start}:offset`, start);
  const [error, setError] = useState('');
  useEffect(() => {
    setPage(null); setError('');
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    const load = async () => {
      try {
        const result = await readConversation(sessionId, { view: 'reasoning', providerRequestId: requestId, offset }, controller.signal);
        if (!controller.signal.aborted) { setPage(result.items[0] ?? null); setError(''); }
      } catch (error) { if (!controller.signal.aborted) setError(String(error)); }
      if (live && !controller.signal.aborted) timer = setTimeout(() => void load(), 1000);
    };
    void load();
    return () => { controller.abort(); clearTimeout(timer); };
  }, [readConversation, sessionId, requestId, live, offset]);
  if (error) return <p role="alert">{error}</p>;
  if (!page) return <span>{t(language, 'agent.reasoning.loading')}</span>;
  let remaining = end === undefined ? Infinity : end - offset;
  const next = typeof page.nextOffset === 'number' && (end === undefined || page.nextOffset < end) ? page.nextOffset : null;
  return <section data-reasoning-request={requestId}>
    {Array.isArray(page.parts) && page.parts.map((part, i) => {
      if (remaining <= 0 || !part || typeof part !== 'object' || Array.isArray(part) || typeof part.content !== 'string') return null;
      const text = part.content.slice(0, remaining);
      remaining -= text.length;
      return <section key={i}><small>{t(language, part.kind === 'summary' ? 'agent.reasoning.summary' : 'agent.reasoning.text')}</small><pre>{text}</pre></section>;
    })}
    {Array.isArray(page.parts) && !page.parts.length && <span>{t(language, 'agent.reasoning.empty')}</span>}
    {page.truncated === true && (live || next !== null) && <small>{t(language, live ? 'agent.reasoning.recent' : 'agent.reasoning.truncated')}</small>}
    {!live && offset > start && <button {...identity.action('start', 'click', { requestId, start: String(start) })} type="button" onClick={() => setOffset(start)}>{t(language, 'agent.reasoning.start')}</button>}
    {!live && next !== null && <button {...identity.action('next', 'click', { requestId, start: String(start) })} type="button" onClick={() => setOffset(next)}>{t(language, 'agent.reasoning.next')}</button>}
  </section>;
}

/** A single native disclosure per contiguous timeline segment. Mount only opened pages;
 * the virtual row retains presentation (never Host content), including independent cursors. */
export function ReasoningDetails({ sessionId, requestId, spans, live = false, summary }: {
  sessionId: string; requestId: string; spans?: ReasoningSpan[]; live?: boolean; summary?: React.ReactNode;
}) {
  const identity = useUiOwner('conversation.reasoning', undefined, { sessionId, requestId });
  const language = useUiLanguage();
  const [open, setOpen] = useConversationRowState(`reasoning:${requestId}:open`, false);
  const [limit, setLimit] = useConversationRowState('reasoning:visible-spans', 6);
  return <details className="conversation-reasoning" open={open} onToggle={event => setOpen(event.currentTarget.open)}>
    <DisclosureSummary {...identity.action('toggle', 'click')}>{summary ?? t(language, live ? 'agent.reasoning.running' : 'agent.reasoning.view')}</DisclosureSummary>
    {open && <div className="conversation-reasoning-body" tabIndex={0}>
      {spans ? spans.slice(0, limit).map(s => <ReasoningPage key={reasoningKey(s)} identity={identity} sessionId={sessionId} requestId={s.requestId} start={s.start} end={s.end} />)
        : <ReasoningPage identity={identity} sessionId={sessionId} requestId={requestId} live={live} />}
      {spans && spans.length > limit && <button type="button" onClick={() => setLimit(n => n + 6)}>{t(language, 'agent.reasoning.next')}</button>}
    </div>}
  </details>;
}
