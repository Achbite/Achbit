import { t, type UiLanguage } from '../../i18n';
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type MouseEvent } from 'react';
import { createPortal } from 'react-dom';
import { Button, ContextMenu, IconButton, UiIcon } from '../../ui-components';
import { clearReadingSelection, readingTextFragments } from '../shared/textSelection';
import { useDismissibleLayer } from '../shared/useDismissibleLayer';
import { useConversationHost } from './ConversationHost';
import { nextPanelId } from './panelId';
import type { TextReview } from './textReview';
import { followReviewAnchor, type ReviewAnchor } from './selectionReviewPosition';
import './selectionReview.css';

type Target = { session: string; anchor: ReviewAnchor; note: TextReview } & (
  { editing: false; x: number; y: number } | { editing: true }
);
const selectionRoot = '.local-agent__message-text, [data-review-path]';

function selectedPassage(event: MouseEvent, language: UiLanguage) {
  const target = event.target;
  if (!(target instanceof Element) || target.closest('textarea, input, button, dialog, [role="menu"]')) return null;
  const root = target.closest<HTMLElement>(selectionRoot);
  const selection = window.getSelection();
  if (!root || !selection || selection.rangeCount !== 1 || selection.isCollapsed) return null;
  const range = selection.getRangeAt(0);
  if (!root.contains(range.commonAncestorContainer)) return null;
  // A pre-existing selection elsewhere in the same answer must not take over a link menu.
  if ((event.clientX || event.clientY) && !Array.from(range.getClientRects()).some(r =>
    r.left - 3 <= event.clientX && r.right + 3 >= event.clientX && r.top - 3 <= event.clientY && r.bottom + 3 >= event.clientY)) return null;
  const file = root.dataset.reviewPath;
  const location = file || root.closest<HTMLElement>('[data-message-id]')?.dataset.messageId;
  const excerpt = selection.toString();
  if (!location || !excerpt.trim()) return null;
  const note: TextReview = { id: nextPanelId('excerpt'), location, source: file ? 'file' : 'message',
    title: file?.split(/[\\/]/).at(-1) || (t(language, 'preview.excerpt')), excerpt, comment: '' };
  const initial = range.getBoundingClientRect();
  const anchor = { range: range.cloneRange(), surface: root, initial, pointerY: event.clientY || initial.top };
  return { note, anchor };
}

// One owner from the context menu through the editor. Never clear a newer
// selection made while a draft was still open, including after a failed submit.
function highlightPassage(anchor: ReviewAnchor) {
  if ('row' in anchor) return;
  const { range, surface } = anchor;
  const doc = surface.ownerDocument;
  const releaseSelection = () => {
    const selection = doc.getSelection();
    if (!selection || selection.rangeCount !== 1 || selection.isCollapsed) return;
    const current = selection.getRangeAt(0);
    if (range.compareBoundaryPoints(Range.START_TO_START, current) === 0
      && range.compareBoundaryPoints(Range.END_TO_END, current) === 0) {
      selection.removeAllRanges();
      clearReadingSelection(doc);
    }
  };
  if (typeof Highlight === 'undefined' || !CSS.highlights) return releaseSelection;

  const name = 'achbit-review-passage';
  const text = range.toString();
  const mark = new Highlight(...readingTextFragments(range));
  CSS.highlights.set(name, mark);
  releaseSelection();
  const clear = () => {
    watch.disconnect();
    if (CSS.highlights.get(name) === mark) CSS.highlights.delete(name);
  };
  // A live Range can move onto different text on a retry or resource reload.
  // Keep the captured excerpt for the draft, but do not paint a new passage.
  const watch = new MutationObserver(() => {
    if (range.collapsed || !surface.contains(range.commonAncestorContainer) || range.toString() !== text) clear();
  });
  watch.observe(surface, { subtree: true, characterData: true, childList: true });
  return clear;
}

export function useSelectionReview(session: string | null, language: UiLanguage, add: (note: TextReview) => void,
  report: (error: string) => void) {
  const host = useConversationHost();
  const [current, setCurrent] = useState<Target | null>(null);
  const target = current?.session === session ? current : null;
  useEffect(() => { setCurrent(null); }, [session]);
  const anchor = target?.anchor;
  useLayoutEffect(() => anchor && highlightPassage(anchor), [anchor]);
  // A retiring menu's focus listener must not dismiss its successor.
  const close = () => setCurrent(active => active === target ? null : active);
  function capture(event: MouseEvent) {
    if (!session) return;
    const selection = selectedPassage(event, language);
    if (!selection) return;
    event.preventDefault();
    event.stopPropagation();
    const { initial } = selection.anchor;
    setCurrent({ session, ...selection, editing: false, x: event.clientX || initial.left, y: event.clientY || initial.bottom });
  }
  const edit = useCallback((note: TextReview, row: HTMLElement) => {
    if (session) setCurrent({ session, anchor: { row: row.getBoundingClientRect() }, note, editing: true });
  }, [session]);
  const label = t(language, 'preview.annotate');
  const layer = target && (target.editing
    ? <ReviewEditor key={target.note.id} target={target} language={language} close={close} add={add} />
    : <ContextMenu x={target.x} y={target.y} label={t(language, 'preview.selected')} className="selection-review-menu"
        avoid={'range' in target.anchor ? target.anchor.initial : undefined} onClose={close}>
        <Button role="menuitem" onClick={() => setCurrent({ ...target, editing: true })}><UiIcon name="compose"/>{label}</Button>
        <Button role="menuitem" onClick={() => { void host.copyText(target.note.excerpt).catch(e => report(String(e))); close(); }}>
          <UiIcon name="copy"/>{t(language, 'preview.copy')}</Button>
      </ContextMenu>);
  return { capture, edit, layer };
}

function fitComment(input: HTMLTextAreaElement) {
  input.style.height = 'auto';
  input.style.height = input.scrollHeight + 'px';
}

function ReviewEditor({ target, language, close, add }: {
  target: Target; language: UiLanguage; close(): void; add(note: TextReview): void;
}) {
  const panel = useRef<HTMLFormElement>(null);
  const field = useRef<HTMLTextAreaElement>(null);
  const composing = useRef(false);
  const [comment, setComment] = useState(target.note.comment);
  const [error, setError] = useState('');
  const label = t(language, 'preview.annotation');
  useDismissibleLayer({ open: true, roots: [panel], onDismiss: reason => {
    if (reason === 'escape' || !comment.trim() || comment === target.note.comment) close();
  } });
  useLayoutEffect(() => { if (field.current) fitComment(field.current); }, [comment]);
  useLayoutEffect(() => {
    const stop = followReviewAnchor(panel.current!, target.anchor);
    const focus = requestAnimationFrame(() => field.current?.focus({ preventScroll: true }));
    return () => { cancelAnimationFrame(focus); stop(); };
  }, [target.anchor]);
  return createPortal(<form role="dialog" aria-label={label} ref={panel} className="selection-review-editor" data-native-overlay
    onSubmit={e => {
      e.preventDefault();
      if (composing.current || !comment.trim()) return;
      try { add({ ...target.note, comment: comment.trim() }); close(); }
      catch (e) { setError(e instanceof Error ? e.message : String(e)); }
    }}>
    <textarea ref={field} rows={1} aria-label={label} value={comment}
      placeholder={t(language, 'preview.comment')} onChange={e => setComment(e.target.value)}
      onCompositionStart={() => { composing.current = true; }}
      onCompositionEnd={() => { composing.current = false; }}
      onKeyDown={e => {
        if (composing.current || e.nativeEvent.isComposing || e.nativeEvent.keyCode === 229) {
          e.stopPropagation();
          return;
        }
        if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
          e.preventDefault();
          if (!e.repeat) panel.current?.requestSubmit();
        }
      }} />
    <IconButton icon="close" aria-label={t(language, 'preview.cancel')} aria-keyshortcuts="Escape" onClick={close} />
    <IconButton icon="arrowUp" type="submit" disabled={!comment.trim()} variant="primary"
      aria-keyshortcuts="Control+Enter Meta+Enter"
      aria-label={target.note.comment ? (t(language, 'preview.update')) : (t(language, 'preview.add'))} />
    {error && <p role="alert">{error}</p>}
  </form>, document.body);
}
