import { useEffect, useLayoutEffect, useRef, useState, type MouseEvent } from 'react';
import { createPortal } from 'react-dom';
import { Button, ContextMenu, UiIcon } from '../../ui-components';
import { useDismissibleLayer } from '../shared/useDismissibleLayer';
import { useConversationHost } from './ConversationHost';
import { nextPanelId } from './panelId';
import type { TextReview } from './textReview';
import './selectionReview.css';

interface Target { session: string; x: number; y: number; note: TextReview; editing: boolean }
const selectionRoot = '.local-agent__message-text, [data-review-path]';

export function selectedPassage(event: MouseEvent, chinese: boolean): TextReview | null {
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
  return { id: nextPanelId('excerpt'), location, source: file ? 'file' : 'message',
    title: file?.split(/[\\/]/).at(-1) || (chinese ? '对话选段' : 'Conversation excerpt'), excerpt, comment: '' };
}

export function useSelectionReview(session: string | null, chinese: boolean, add: (note: TextReview) => void,
  report: (error: string) => void) {
  const host = useConversationHost();
  const [current, setCurrent] = useState<Target | null>(null);
  const target = current?.session === session ? current : null;
  useEffect(() => { setCurrent(null); }, [session]);
  // A retiring menu's focus listener must not dismiss its successor.
  const close = () => setCurrent(active => active === target ? null : active);
  function capture(event: MouseEvent) {
    if (!session) return;
    const note = selectedPassage(event, chinese);
    if (!note) return;
    event.preventDefault();
    event.stopPropagation();
    const rect = window.getSelection()?.getRangeAt(0).getBoundingClientRect();
    setCurrent({ session, note, editing: false, x: event.clientX || rect?.left || 8, y: event.clientY || rect?.bottom || 8 });
  }
  function edit(note: TextReview, anchor: HTMLElement) {
    const rect = anchor.getBoundingClientRect();
    if (session) setCurrent({ session, note, editing: true, x: rect.left, y: rect.top });
  }
  const label = chinese ? '添加批注' : 'Annotate selection';
  const layer = target && (target.editing
    ? <ReviewEditor key={target.note.id} target={target} chinese={chinese} close={close} add={add} />
    : <ContextMenu x={target.x} y={target.y} label={chinese ? '所选文字' : 'Selected text'} className="selection-review-menu" onClose={close}>
        <Button role="menuitem" onClick={() => setCurrent({ ...target, editing: true })}><UiIcon name="compose"/>{label}</Button>
        <Button role="menuitem" onClick={() => { void host.copyText(target.note.excerpt).catch(e => report(String(e))); close(); }}>
          <UiIcon name="copy"/>{chinese ? '复制' : 'Copy'}</Button>
      </ContextMenu>);
  return { capture, edit, layer };
}

function ReviewEditor({ target, chinese, close, add }: {
  target: Target; chinese: boolean; close(): void; add(note: TextReview): void;
}) {
  const panel = useRef<HTMLFormElement>(null);
  const [comment, setComment] = useState(target.note.comment);
  const [error, setError] = useState('');
  const label = chinese ? '批注' : 'Annotation';
  useDismissibleLayer({ open: true, roots: [panel], onDismiss: reason => {
    if (reason === 'escape' || !comment.trim() || comment === target.note.comment) close();
  } });
  useLayoutEffect(() => {
    const node = panel.current!;
    const align = () => {
      const { width, height } = node.getBoundingClientRect();
      node.style.left = Math.max(8, Math.min(target.x, window.innerWidth - width - 8)) + 'px';
      const top = target.y + height + 18 < window.innerHeight ? target.y + 10 : target.y - height - 10;
      node.style.top = Math.max(8, Math.min(top, window.innerHeight - height - 8)) + 'px';
    };
    align();
    const focus = requestAnimationFrame(() => node.querySelector('textarea')?.focus({ preventScroll: true }));
    const observer = new ResizeObserver(align);
    observer.observe(node);
    window.addEventListener('resize', align);
    return () => { window.removeEventListener('resize', align); cancelAnimationFrame(focus); observer.disconnect(); };
  }, [target]);
  return createPortal(<form role="dialog" aria-label={label} ref={panel} className="selection-review-editor" data-native-overlay
    onSubmit={e => {
      e.preventDefault();
      if (!comment.trim()) return;
      try { add({ ...target.note, comment: comment.trim() }); close(); }
      catch (e) { setError(e instanceof Error ? e.message : String(e)); }
    }}>
    <header><UiIcon name="compose"/>{label} · {target.note.title}</header>
    <blockquote>{target.note.excerpt}</blockquote>
    <textarea rows={3} aria-label={label} value={comment} placeholder={chinese ? '希望模型如何处理这段内容？' : 'What should the model do with this passage?'}
      onChange={e => setComment(e.target.value)} onKeyDown={e => {
        if (!e.nativeEvent.isComposing && (e.metaKey || e.ctrlKey) && e.key === 'Enter') { e.preventDefault(); panel.current?.requestSubmit(); }
      }} />
    {error && <p role="alert">{error}</p>}
    <footer><Button size="compact" onClick={close}>{chinese ? '取消' : 'Cancel'}</Button>
      <Button size="compact" type="submit" disabled={!comment.trim()} variant="primary">
        {target.note.comment ? (chinese ? '更新批注' : 'Update annotation') : (chinese ? '加入输入框' : 'Add to draft')}</Button></footer>
  </form>, document.body);
}
