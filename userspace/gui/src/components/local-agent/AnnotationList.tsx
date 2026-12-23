import { t } from '../../i18n';
import { useEffect, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from 'react';
import { createPortal } from 'react-dom';
import { IconButton, UiIcon } from '../../ui-components';
import { useDismissibleLayer } from '../shared/useDismissibleLayer';
import { useConversationHost } from './ConversationHost';
import { loadComposerImage } from './ComposerImageAttachment';
import { whenPreviewVisible } from './visibleImageReads';
import type { ComposerState } from './composerSubmission';
import './annotationList.css';

type Draft = ComposerState['pastedTexts'][number];

function CaptureThumbnail({ path, expandLabel }: { path: string; expandLabel?: string }) {
  const host = useConversationHost();
  const slot = useRef<HTMLSpanElement>(null);
  const [capture, setCapture] = useState<{ host: typeof host; path: string; url: string }>();
  useEffect(() => {
    if (!slot.current) return;
    const controller = new AbortController();
    let release: (() => void) | undefined;
    const stop = whenPreviewVisible(slot.current, () => loadComposerImage({ path }, host, controller.signal).then(image => {
      if (controller.signal.aborted) { image.release?.(); return; }
      release = image.release;
      setCapture({ host, path, url: image.url });
    }).catch(() => { /* The original region and comment remain available. */ }));
    return () => { stop(); controller.abort(); release?.(); };
  }, [host, path]);
  if (capture?.host !== host || capture.path !== path) return <span ref={slot}><UiIcon name="browser" size={16} /></span>;
  const image = <img className="annotation-thumbnail" src={capture.url} alt="" onError={() => setCapture(undefined)} />;
  return expandLabel ? <details className="annotation-list__capture">
    <summary aria-label={expandLabel} title={expandLabel}>{image}</summary>
  </details> : image;
}

export function AnnotationIcon({ notes, children }: { notes: Draft[]; children: ReactNode }) {
  const captures = notes.flatMap(note => note.browserReview?.screenshot
    ? [{ key: note.inputId, path: note.browserReview.screenshot }] : []).slice(-2);
  if (!captures.length) return children;
  return <span className="annotation-stack" aria-hidden="true">
    {captures.map(({ key, path }) => <CaptureThumbnail key={key} path={path} />)}
  </span>;
}

function annotationKind(item: Draft, zh: boolean) {
  const language = zh ? 'zh-CN' : 'en-US';
  const page = item.browserReview?.annotation;
  if (page?.mode === 'region') return t(language, 'conversation.annotationList.region');
  if (page) return page.tag || (t(language, 'conversation.annotationList.page'));
  return item.textReview?.source === 'file' ? (t(language, 'conversation.annotationList.file')) : (t(language, 'conversation.annotationList.text'));
}

export function AnnotationList({ id, list, trigger, notes, chinese: zh, onClose, onEdit, onRemove }: {
  id: string;
  list: RefObject<HTMLOListElement | null>;
  trigger: RefObject<HTMLButtonElement | null>;
  notes: Draft[];
  chinese: boolean;
  onClose(): void;
  onEdit(item: Draft, row: HTMLElement): void;
  onRemove(id: string): void;
}) {
  const language = zh ? 'zh-CN' : 'en-US';
  const maxHeight = notes.some(note => note.browserReview?.screenshot) ? 440 : 360;
  useDismissibleLayer({ open: true, escapeCapture: true, roots: [list, trigger], trigger, onDismiss: onClose });
  useLayoutEffect(() => {
    const panel = list.current!, button = trigger.current!;
    const align = () => {
      const rect = button.getBoundingClientRect();
      const above = rect.top - 14, below = innerHeight - rect.bottom - 14;
      const up = above >= Math.min(240, below);
      panel.style.left = Math.max(8, Math.min(rect.left, innerWidth - panel.offsetWidth - 8)) + 'px';
      panel.style.maxHeight = Math.max(0, Math.min(maxHeight, up ? above : below)) + 'px';
      panel.style.bottom = up ? innerHeight - rect.top + 6 + 'px' : '';
      panel.style.top = up ? '' : rect.bottom + 6 + 'px';
    };
    align();
    panel.focus({ preventScroll: true });
    const observer = new ResizeObserver(align);
    observer.observe(button);
    observer.observe(panel);
    window.addEventListener('resize', align);
    window.addEventListener('scroll', align, true);
    return () => {
      observer.disconnect();
      window.removeEventListener('resize', align);
      window.removeEventListener('scroll', align, true);
    };
  }, [trigger, list, maxHeight]);
  return createPortal(<ol className="annotation-list" id={id} ref={list} tabIndex={-1} data-viewer-focus
    aria-label={t(language, 'conversation.annotationList.draftAnnotations')} data-native-overlay>
    {notes.map((note, i) => {
      const page = note.browserReview;
      return <li key={note.inputId}>
        <div className="annotation-list__heading">
          <span>{i + 1}</span>
          <span className="annotation-list__kind">{annotationKind(note, zh)}</span>
          <IconButton size="compact" icon="compose" aria-label={t(language, 'conversation.annotationList.editAnnotation', { index: i + 1 })}
            onClick={e => onEdit(note, e.currentTarget.closest<HTMLElement>('.annotation-list__heading')!)} />
          <IconButton size="compact" icon="trash" aria-label={t(language, 'conversation.annotationList.removeAnnotation', { index: i + 1 })}
            onClick={() => {
              if (notes.length > 1) list.current?.focus({ preventScroll: true });
              onRemove(note.inputId);
            }} />
        </div>
        {page?.screenshot && <CaptureThumbnail key={page.screenshot} path={page.screenshot}
          expandLabel={t(language, 'conversation.annotationList.toggleCapture')} />}
        <p>{note.textReview?.comment ?? page?.annotation.comment}</p>
      </li>;
    })}
  </ol>, document.body);
}
