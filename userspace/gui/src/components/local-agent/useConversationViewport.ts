import { registerInterfaceReloadView, restoredInterfaceView } from '../../services/interfaceReload';
import type React from 'react';
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { SessionProjection } from '@achbit/protocol';
import { readPosition } from '../../state/readingPosition';
import { ConversationAnchors, firstReadingAnchor } from './conversationAnchors';

const LATEST_TOLERANCE = 2;
const scrollRange = (body: HTMLElement) => Math.max(0, body.scrollHeight - body.clientHeight);
const tailDistance = (body: HTMLElement) => Math.max(0, scrollRange(body) - Math.max(0, body.scrollTop));
function rowSequence(node: HTMLElement | undefined) {
  const value = node?.closest<HTMLElement>('[data-transcript-sequence]')?.dataset.transcriptSequence;
  return value === undefined ? undefined : Number(value);
}

interface SessionViewport {
  mode: 'following' | 'detached';
  scrollTop: number;
  visibleOffset?: number;
  anchor?: { key: string; offset: number; rowKey?: string };
}

interface ConversationViewportInput {
  sessionId: string | null;
  loading: boolean;
  projection: Pick<SessionProjection, 'sessionId' | 'timeline'> | null;
  createdAt?: string;
  rememberAnchor?(sessionId: string, anchor: { key: string; offset: number } | null, sequence?: number): void;
  presentationLayoutKey: string;
  localTail?: string;
  assistantDraftLayoutKey: string;
  timelineExtentKey: string;
}

export function useConversationViewport({ projection, ...input }: ConversationViewportInput) {
  return useReadingViewport({ ...input, surface: !!projection && projection.sessionId === input.sessionId,
    contentRevision: projection, initialPosition: 'saved' });
}

type ReadingViewportInput = Pick<ConversationViewportInput, 'sessionId' | 'loading'> &
  Partial<Omit<ConversationViewportInput, 'sessionId' | 'loading' | 'projection'>> & {
    surface: boolean; contentRevision?: unknown; initialPosition: 'saved' | 'latest' | 'addressed';
  };

export function useReadingViewport({
  sessionId,
  loading,
  surface,
  contentRevision,
  initialPosition,
  createdAt,
  rememberAnchor,
  presentationLayoutKey,
  assistantDraftLayoutKey,
  localTail,
  timelineExtentKey,
}: ReadingViewportInput) {
  const [followingLatest, setFollowingLatest] = useState(true);
  const [showJumpToLatest, setShowJumpToLatest] = useState(false);
  const messageEndRef = useRef<HTMLDivElement | null>(null);
  const bodyRef = useRef<HTMLDivElement | null>(null);
  const transcriptRef = useRef<HTMLDivElement | null>(null);
  const activeViewRef = useRef<string | null>(sessionId);
  const rememberView = initialPosition === 'saved';
  const sessionViewportsRef = useRef(new Map<string, SessionViewport>(rememberView
    ? restoredInterfaceView<[string, SessionViewport][]>('conversationViewports', []) : []));
  const pendingViewportRestoreRef = useRef<string | null>(null);
  // Explicit navigation and disk restoration retain their row until the next reader gesture.
  const placedFor = useRef<string | null>(null);
  if (rememberView && sessionId && !sessionViewportsRef.current.has(sessionId)) {
    const anchor = readPosition(sessionId, createdAt);
    if (anchor) {
      placedFor.current = sessionId;
      sessionViewportsRef.current.set(sessionId, { mode: 'detached', scrollTop: 0, anchor });
    }
  }
  const followingLatestRef = useRef(true);
  const gesture = useRef<{ direction: 'up' | 'down'; edge: number } | null>(null);
  const measureJump = useCallback(() => {
    const body = bodyRef.current;
    setShowJumpToLatest(!followingLatestRef.current && !!body && body.clientHeight > 0 && tailDistance(body) > LATEST_TOLERANCE);
  }, []);
  // Every programmatic write records its actual, browser-clamped position.
  const observedScrollTopRef = useRef(0);
  const scrollFrameRef = useRef<number | null>(null);
  const touchYRef = useRef<number | null>(null);
  const mouseScrollTop = useRef<number | null>(null);
  const anchors = useRef(new ConversationAnchors()).current;
  useLayoutEffect(() => { anchors.invalidate(); });
  const capturePosition = useCallback((): Pick<SessionViewport, 'scrollTop' | 'anchor'> => {
    const body = bodyRef.current;
    if (!body) return { scrollTop: observedScrollTopRef.current };
    return { scrollTop: body.scrollTop, anchor: anchors.capture(body) };
  }, [anchors]);
  useEffect(() => rememberView ? registerInterfaceReloadView('conversationViewports', () => {
    const id = activeViewRef.current;
    const body = bodyRef.current;
    // Don't replace a known reading position with placeholder geometry on
    // interface reload. This check never controls visibility or interaction.
    if (id && body && pendingViewportRestoreRef.current === null && anchors.read(body).nodes.length) {
      sessionViewportsRef.current.set(id, { mode: followingLatestRef.current ? 'following' : 'detached', ...capturePosition() });
    }
    return [...sessionViewportsRef.current];
  }) : undefined, [rememberView, anchors, capturePosition]);
  const writeScrollTop = useCallback((top: number) => {
    const body = bodyRef.current;
    if (!body) return;
    const target = Math.max(0, Math.min(top, body.scrollHeight - body.clientHeight));
    if (Math.abs(body.scrollTop - target) > 0.5) {
      if (gesture.current?.direction === 'down') gesture.current = null;
      body.scrollTop = target;
    }
    observedScrollTopRef.current = body.scrollTop;
    if (!followingLatestRef.current) measureJump();
  }, [measureJump]);
  const restorePosition = useCallback((saved: SessionViewport) => {
    const body = bodyRef.current;
    if (!body) return;
    const anchor = saved.anchor;
    const node = anchor ? anchors.read(body).byKey.get(anchor.key) : undefined;
    if (!node || node.hidden || !anchor) { writeScrollTop(saved.scrollTop); return; }
    const view = body.getBoundingClientRect();
    const drift = anchors.displacement(node, anchor, view);
    const target = body.scrollTop + drift;
    writeScrollTop(target);
    if (anchors.hasBlock(anchor) && activeViewRef.current) {
      // Keep the row fallback accurate if this document is later evicted or reloaded.
      const actual = node.getBoundingClientRect().top - view.top;
      if (Math.abs(actual - anchor.offset) > 0.5) {
        anchor.offset = actual;
        rememberAnchor?.(activeViewRef.current, anchor, rowSequence(node));
      }
      return;
    }
    const offset = anchor.offset + target - observedScrollTopRef.current;
    if (saved.visibleOffset !== undefined && Math.abs(offset - saved.visibleOffset) > 0.5 && activeViewRef.current) {
      saved.visibleOffset = offset;
      rememberAnchor?.(activeViewRef.current, { key: anchor.key, offset }, rowSequence(node));
    }
  }, [anchors, writeScrollTop, rememberAnchor]);
  // A delayed Markdown parse can add thousands of lines above the visible row in
  // the same frame as a wheel event. Preserve only that row's displacement. A new
  // answer below it must not move the reader or consume a pending gesture.
  const historyRounding = useRef(0);
  const beforeHistoryLayout = useCallback(() => {
    const body = bodyRef.current;
    if (!body || !sessionId || activeViewRef.current !== sessionId || pendingViewportRestoreRef.current) return;
    const view = body.getBoundingClientRect();
    const row = firstReadingAnchor(anchors.read(body).nodes, view.top, view.bottom);
    if (!row) return;
    const offset = row.getBoundingClientRect().top - historyRounding.current;
    return () => {
      if (body !== bodyRef.current || !body.contains(row) || activeViewRef.current !== sessionId) return;
      const drift = row.getBoundingClientRect().top - offset;
      const top = body.scrollTop;
      if (drift) body.scrollTop = top + drift;
      const shift = body.scrollTop - top;
      // Fractional line heights accumulate across a burst, even with integer scrollTop.
      historyRounding.current = Math.abs(drift - shift) < 1 ? drift - shift : 0;
      observedScrollTopRef.current += shift;
      if (gesture.current) gesture.current.edge += shift;
    };
  }, [anchors, sessionId]);

  const applyLatestFollowMode = useCallback((following: boolean) => {
    gesture.current = null;
    followingLatestRef.current = following;
    setFollowingLatest(following);
    measureJump();
  }, [measureJump]);

  const setLatestFollowMode = useCallback((following: boolean) => {
    placedFor.current = null;
    applyLatestFollowMode(following);
    const activeSessionId = activeViewRef.current;
    if (activeSessionId && pendingViewportRestoreRef.current !== activeSessionId) {
      const position = capturePosition();
      observedScrollTopRef.current = position.scrollTop;
      sessionViewportsRef.current.set(activeSessionId, {
        mode: following ? 'following' : 'detached',
        ...position,
      });
      if (following) rememberAnchor?.(activeSessionId, null);
      else if (position.anchor) rememberAnchor?.(activeSessionId, position.anchor,
        rowSequence(anchors.read(bodyRef.current!).byKey.get(position.anchor.key)));
    }
  }, [applyLatestFollowMode, capturePosition, rememberAnchor, anchors]);

  // Reflow can clamp native scrollTop to the end before the resize observer
  // runs. Resolve the same block before interpreting that clamp as reader input.
  const restoreReflow = useCallback(() => {
    const body = bodyRef.current, id = activeViewRef.current;
    if (!body || !id || pendingViewportRestoreRef.current || followingLatestRef.current) return false;
    const saved = sessionViewportsRef.current.get(id);
    if (!saved?.anchor || !anchors.reflowed(saved.anchor, body)) return false;
    restorePosition(saved);
    return true;
  }, [anchors, restorePosition]);

  const resumeAtTail = useCallback(() => {
    const body = bodyRef.current;
    if (followingLatestRef.current || !body || body.clientHeight <= 0) return false;
    // A native scroll can reach its tail before streamed output grows it in the same frame.
    const reachedGestureEdge = gesture.current?.direction === 'down' && body.scrollTop > observedScrollTopRef.current
      && Math.abs(body.scrollTop - gesture.current.edge) <= LATEST_TOLERANCE;
    if (!reachedGestureEdge && tailDistance(body) > LATEST_TOLERANCE) return false;
    // Preserve a deliberately addressed row through temporary scroll clamping.
    // An outer reader gesture releases it; a transcript that fits has no history below.
    if (placedFor.current !== null && (initialPosition === 'addressed' || scrollRange(body) > LATEST_TOLERANCE)) return false;
    setLatestFollowMode(true);
    if (reachedGestureEdge) writeScrollTop(body.scrollHeight);
    return true;
  }, [setLatestFollowMode, writeScrollTop, initialPosition]);

  const readerLeftTail = useCallback(() => {
    const body = bodyRef.current, start = gesture.current;
    if (start?.direction !== 'up' || !body || tailDistance(body) <= LATEST_TOLERANCE
      || Math.min(start.edge, scrollRange(body)) - body.scrollTop <= 0.5) return false;
    setLatestFollowMode(false);
    return true;
  }, [setLatestFollowMode]);

  const anchorDisclosure = useCallback((node: HTMLElement) => {
    const body = bodyRef.current;
    const id = activeViewRef.current;
    const key = node.dataset.conversationDisclosure ?? node.dataset.conversationAnchor;
    if (!body || !id || !key) return;
    placedFor.current = null;
    anchors.invalidate();
    applyLatestFollowMode(false);
    observedScrollTopRef.current = body.scrollTop;
    // The clicked disclosure owns this layout change, not the answer below it.
    // Retain the anchor through virtual-row measurements until the reader moves.
    const anchor = { key, offset: node.getBoundingClientRect().top - body.getBoundingClientRect().top,
      rowKey: node.dataset.conversationAnchor ?? node.parentElement?.closest<HTMLElement>('[data-conversation-anchor]')?.dataset.conversationAnchor };
    sessionViewportsRef.current.set(id, { mode: 'detached', scrollTop: body.scrollTop, anchor });
    rememberAnchor?.(id, { key, offset: anchor.offset }, rowSequence(node));
  }, [anchors, applyLatestFollowMode, rememberAnchor]);

  // Only a reader action can leave follow mode. Layout can clamp scrollTop more
  // than once before an observer runs (composer replacement, then text growth).
  // Once detached, consume native movement before restoring the reading anchor,
  // including keyboard/inertial movement whose scroll callback has not arrived.
  const sampleReaderPosition = useCallback(() => {
    const body = bodyRef.current;
    const activeSessionId = activeViewRef.current;
    // Check the actual end before the unchanged-position fast path: the browser
    // can clamp exactly to the new maximum without another scroll event.
    if (readerLeftTail() || resumeAtTail()) return true;
    // During process restoration the new WebView can clamp and scroll while rows mount.
    // Reader input releases this anchor. Ordinary detached scrolling keeps its native momentum.
    if (placedFor.current === activeSessionId || !body || !activeSessionId || followingLatestRef.current || pendingViewportRestoreRef.current !== null) return false;
    measureJump();
    const floor = scrollRange(body);
    const expectedTop = Math.min(observedScrollTopRef.current, floor);
    if (Math.abs(body.scrollTop - expectedTop) <= 0.5) {
      observedScrollTopRef.current = body.scrollTop;
      return false;
    }
    const following = floor - body.scrollTop <= LATEST_TOLERANCE;
    setLatestFollowMode(following);
    return true;
  }, [setLatestFollowMode, readerLeftTail, resumeAtTail, measureJump]);

  const placeFollowing = useCallback(() => {
    const body = bodyRef.current;
    if (!body || readerLeftTail()) return;
    if (tailDistance(body) > LATEST_TOLERANCE) gesture.current = null;
    writeScrollTop(body.scrollHeight);
  }, [writeScrollTop, readerLeftTail]);

  // Layout observers, including virtual rows, share this one position owner.
  // Ordinary React renders do not restore a previously saved reading position.
  const preserveReadingPosition = useCallback(() => {
    if (activeViewRef.current !== sessionId || pendingViewportRestoreRef.current !== null) return;
    if (restoreReflow() || resumeAtTail()) return;
    if (placedFor.current && placedFor.current === activeViewRef.current) {
      const saved = sessionViewportsRef.current.get(placedFor.current);
      if (saved) restorePosition(saved);
      else measureJump();
      return;
    }
    if (scrollFrameRef.current !== null) return;
    scrollFrameRef.current = window.requestAnimationFrame(() => {
      scrollFrameRef.current = null;
      if (activeViewRef.current !== sessionId || pendingViewportRestoreRef.current !== null || sampleReaderPosition()) return;
      if (followingLatestRef.current) {
        placeFollowing();
        return;
      }
      const saved = activeViewRef.current ? sessionViewportsRef.current.get(activeViewRef.current) : undefined;
      if (saved?.mode === 'detached') { restorePosition(saved); resumeAtTail(); }
    });
  }, [placeFollowing, restorePosition, restoreReflow, resumeAtTail, sampleReaderPosition, sessionId, measureJump]);
  const scheduleScrollToLatest = useCallback(() => {
    if (followingLatestRef.current && pendingViewportRestoreRef.current === null) preserveReadingPosition();
  }, [preserveReadingPosition]);

  useLayoutEffect(() => {
    pendingViewportRestoreRef.current = sessionId;
    mouseScrollTop.current = null;
    if (activeViewRef.current !== sessionId) {
      if (placedFor.current !== sessionId) placedFor.current = null;
      if (scrollFrameRef.current !== null) {
        window.cancelAnimationFrame(scrollFrameRef.current);
        scrollFrameRef.current = null;
      }
      activeViewRef.current = sessionId;
      historyRounding.current = 0;
      const saved = sessionId ? sessionViewportsRef.current.get(sessionId) : undefined;
      applyLatestFollowMode(saved?.mode !== 'detached');
    }
  }, [applyLatestFollowMode, sessionId]);

  useLayoutEffect(() => {
    if (!sessionId || !loading || surface) return;
    if (pendingViewportRestoreRef.current === sessionId) return;
    if (scrollFrameRef.current !== null) {
      window.cancelAnimationFrame(scrollFrameRef.current);
      scrollFrameRef.current = null;
    }
    pendingViewportRestoreRef.current = sessionId;
  }, [loading, surface, sessionId]);

  useLayoutEffect(() => {
    if (!sessionId || !surface) return;
    const body = bodyRef.current;
    if (!body) return;
    if (!rememberView) {
      sessionViewportsRef.current.delete(sessionId);
      placedFor.current = initialPosition === 'addressed' ? sessionId : null;
    }
    const saved = sessionViewportsRef.current.get(sessionId);
    const following = initialPosition !== 'addressed' && saved?.mode !== 'detached';
    applyLatestFollowMode(following);
    // Position the available rows once. Later virtual-row and rich-content
    // resizes use the ordinary anchor owner, which yields to reader input.
    pendingViewportRestoreRef.current = null;
    anchors.invalidate();
    if (following) placeFollowing();
    else if (saved) { restorePosition(saved); resumeAtTail(); }
  }, [sessionId, surface, initialPosition, rememberView, applyLatestFollowMode, anchors, restorePosition, placeFollowing, resumeAtTail]);

  // New output follows the tail only while the reader is following.
  useLayoutEffect(() => {
    if ((surface || (!sessionId && localTail)) && pendingViewportRestoreRef.current === null
      && (followingLatestRef.current || resumeAtTail())) placeFollowing();
  }, [contentRevision, surface, sessionId, localTail, assistantDraftLayoutKey, presentationLayoutKey, followingLatest, placeFollowing, resumeAtTail, timelineExtentKey]);

  useEffect(() => {
    const body = bodyRef.current;
    const transcript = transcriptRef.current;
    if (typeof ResizeObserver === 'undefined' || !body || !transcript) return undefined;
    const observer = new ResizeObserver(() => {
      if (followingLatestRef.current && pendingViewportRestoreRef.current === null) placeFollowing();
      else preserveReadingPosition();
    });
    observer.observe(transcript);
    observer.observe(body);
    return () => observer.disconnect();
  }, [placeFollowing, preserveReadingPosition, sessionId, surface]);

  useEffect(() => () => {
    if (scrollFrameRef.current !== null) window.cancelAnimationFrame(scrollFrameRef.current);
  }, []);

  useEffect(() => {
    const release = () => {
      mouseScrollTop.current = null;
    };
    window.addEventListener('pointerup', release);
    window.addEventListener('pointercancel', release);
    return () => {
      window.removeEventListener('pointerup', release);
      window.removeEventListener('pointercancel', release);
    };
  }, []);

  const scrollToLatest = useCallback(() => {
    setLatestFollowMode(true);
    placeFollowing();
  }, [setLatestFollowMode, placeFollowing]);

  // A list can consume the key before the body sees it. Capture the resulting
  // reading position synchronously, before a pending follow frame can undo it.
  const revealReadingTarget = useCallback((target: HTMLElement, endOfTranscript: boolean) => {
    const body = bodyRef.current;
    if (!body || !body.contains(target)) return;
    if (endOfTranscript) {
      scrollToLatest();
      return;
    }
    const before = body.scrollTop;
    target.scrollIntoView({ block: 'nearest', inline: 'nearest', behavior: 'instant' });
    if (body.scrollTop !== before) setLatestFollowMode(tailDistance(body) <= LATEST_TOLERANCE);
  }, [scrollToLatest, setLatestFollowMode]);

  const scrollToAnchor = useCallback((key: string, offset = 12) => {
    const body = bodyRef.current;
    if (!body) return;
    const node = anchors.read(body).byKey.get(key);
    if (!node) return;
    const target = node.getClientRects().length ? node : node.closest('.conversation-round');
    if (!target) return;
    applyLatestFollowMode(false);
    const targetTop = body.scrollTop + target.getBoundingClientRect().top - body.getBoundingClientRect().top;
    writeScrollTop(targetTop - offset);
    // Anchor the addressed message, not the last few pixels of the preceding row.
    // Offscreen placeholders above the jump may resolve or change height next frame.
    if (activeViewRef.current) {
      placedFor.current = activeViewRef.current;
      // A short page can clamp the jump. Keep the row where the reader first sees it when more content arrives.
      const visibleOffset = targetTop - observedScrollTopRef.current;
      const anchor = { key, offset: visibleOffset };
      sessionViewportsRef.current.set(activeViewRef.current, { mode: 'detached', scrollTop: body.scrollTop, anchor, visibleOffset });
      rememberAnchor?.(activeViewRef.current, anchor, rowSequence(node));
    }
  }, [anchors, applyLatestFollowMode, rememberAnchor, writeScrollTop]);

  const innerConsumesScroll = (target: EventTarget | null, direction: number) => {
    const body = bodyRef.current;
    for (let node = target as HTMLElement | null; node && node !== body; node = node.parentElement) {
      if (node.scrollHeight <= node.clientHeight) continue;
      const style = window.getComputedStyle(node);
      if (!['auto', 'scroll'].includes(style.overflowY)) continue;
      if (['contain', 'none'].includes(style.overscrollBehaviorY)) return true;
      if (direction < 0 ? node.scrollTop > 0 : node.scrollHeight - node.clientHeight - node.scrollTop > 0) return true;
    }
    return false;
  };

  const beginReading = () => {
    gesture.current = null;
    const body = bodyRef.current;
    if (!body || !followingLatestRef.current || pendingViewportRestoreRef.current !== null
      || scrollRange(body) <= LATEST_TOLERANCE) return;
    // Intent alone cannot create a bookmark. Passive input may arrive before or
    // after the compositor moves; compare its position to the last real tail.
    gesture.current = { direction: 'up', edge: Math.min(scrollRange(body), Math.max(body.scrollTop, observedScrollTopRef.current)) };
    readerLeftTail();
  };

  const readerGesture = (direction: number) => {
    placedFor.current = null;
    if (direction < 0) beginReading();
    else if (direction > 0) {
      const body = bodyRef.current;
      gesture.current = body && !followingLatestRef.current ? { direction: 'down', edge: scrollRange(body) } : null;
      // Pushing against the bottom need not generate a scroll event.
      resumeAtTail();
    }
  };

  // The change list floats in a sibling of the scroll port, so the browser
  // cannot chain a wheel gesture from its edge into the transcript.
  function scrollFromAccessory(event: WheelEvent) {
    const body = bodyRef.current;
    if (!body || body.inert || !body.clientHeight || pendingViewportRestoreRef.current !== null) return;
    const unit = event.deltaMode === 1 ? Number.parseFloat(getComputedStyle(body).lineHeight) || 16
      : event.deltaMode === 2 ? body.clientHeight : 1;
    readerGesture(event.deltaY);
    body.scrollTop += event.deltaY * unit;
  }

  function finishTouch() {
    touchYRef.current = null;
  }
  const bodyHandlers: React.HTMLAttributes<HTMLDivElement> = {
    tabIndex: 0,
    onClick: (event) => {
      // Native fragment navigation needs to release a pinned message or leave the tail.
      if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
      const link = event.target instanceof Element && event.target.closest('a[data-footnote-ref], a[data-footnote-backref]');
      if (link) readerGesture(link.hasAttribute('data-footnote-ref') ? 1 : -1);
    },
    onWheel: (event) => {
      if (event.defaultPrevented || event.ctrlKey) return;
      if (!event.deltaY || innerConsumesScroll(event.target, event.deltaY)) return;
      readerGesture(event.deltaY);
    },
    onTouchStart: (event) => { touchYRef.current = event.touches.length === 1 ? event.touches[0].clientY : null; },
    onTouchMove: (event) => {
      const y = event.touches.length === 1 ? event.touches[0].clientY : null;
      if (!event.defaultPrevented && y !== null && touchYRef.current !== null) {
        const direction = Math.sign(touchYRef.current - y);
        if (direction && !innerConsumesScroll(event.target, direction)) readerGesture(direction);
      }
      touchYRef.current = y;
    },
    onTouchEnd: finishTouch,
    onTouchCancel: finishTouch,
    onKeyDown: (event) => {
      if (event.defaultPrevented || (event.target as HTMLElement).closest('input, textarea, select, [contenteditable="true"]')) return;
      let direction: number;
      if (event.key === ' ') direction = event.shiftKey ? -1 : 1;
      else if (['ArrowUp', 'PageUp', 'Home'].includes(event.key)) direction = -1;
      else if (['ArrowDown', 'PageDown', 'End'].includes(event.key)) direction = 1;
      else return;
      if (innerConsumesScroll(event.target, direction) || (event.key === ' ' && event.target !== event.currentTarget)) return;
      readerGesture(direction);
    },
    onPointerDown: (event) => {
      if (event.target === event.currentTarget && event.pointerType === 'mouse' && event.button === 0) {
        mouseScrollTop.current = event.currentTarget.scrollTop;
      }
    },
    onScroll: (event) => {
      const body = event.currentTarget;
      if (event.target !== body || (loading && !surface)) return;
      if (restoreReflow()) return;
      const previous = mouseScrollTop.current;
      // Scroll chaining from an iframe moves this body without a bubbling
      // wheel event. The native scroll can precede any sandbox message. Only
      // count actual movement beyond a layout clamp, never hover or growth.
      if (previous === null && !gesture.current && pendingViewportRestoreRef.current === null
        && (followingLatestRef.current || placedFor.current !== null)) {
        const range = scrollRange(body);
        const delta = body.scrollTop - Math.min(observedScrollTopRef.current, range);
        if (delta < -0.5 || (placedFor.current !== null && delta > 0.5)) {
          // WebKit may deliver a wheel before pointer entry. In that case
          // require a visible frame and an unchanged, previously reached end.
          const fromEnd = followingLatestRef.current && Math.abs(observedScrollTopRef.current - range) <= 0.5;
          const view = body.getBoundingClientRect();
          for (const frame of body.querySelectorAll('.interactive-preview--inline iframe')) {
            const rect = frame.getBoundingClientRect();
            if (rect.bottom <= view.top || rect.top >= view.bottom || !rect.height) continue;
            if (fromEnd || frame.closest('[data-frame-hovered]') || frame.matches(':hover')) {
              readerGesture(delta);
              break;
            }
          }
        }
      }
      if (previous !== null && body.scrollTop !== previous) {
        mouseScrollTop.current = body.scrollTop;
        if (Math.abs(body.scrollTop - observedScrollTopRef.current) > 0.5) {
          placedFor.current = null;
          if (body.scrollTop < previous) beginReading();
        }
      }
      if (readerLeftTail()) return;
      if (followingLatestRef.current) scheduleScrollToLatest();
      else if (placedFor.current === activeViewRef.current) preserveReadingPosition();
      else sampleReaderPosition();
    },
  };

  const saved = sessionId ? sessionViewportsRef.current.get(sessionId) : undefined;
  const openingAnchor = saved?.mode === 'detached' ? saved.anchor?.rowKey ?? saved.anchor?.key : undefined;
  const reading = useMemo(() => ({
    bodyRef, transcriptRef, messageEndRef, anchors, followingLatest, openingAnchor, beforeHistoryLayout,
    setLatestFollowMode, anchorDisclosure, scrollToLatest, scrollToAnchor, revealReadingTarget, preserveReadingPosition,
  }), [anchors, followingLatest, openingAnchor, beforeHistoryLayout, setLatestFollowMode, anchorDisclosure, scrollToLatest, scrollToAnchor, revealReadingTarget, preserveReadingPosition]);
  return { ...reading, reading, bodyHandlers, scrollFromAccessory, showJumpToLatest: surface && showJumpToLatest };
}

export type ConversationViewport = ReturnType<typeof useConversationViewport>;
