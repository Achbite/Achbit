import { t } from '../../i18n';
import { useEffect, useLayoutEffect, useState, type RefObject } from 'react';
import { createPortal } from 'react-dom';
import { IconButton, UiIcon } from '../../ui-components';
import { useDismissibleLayer } from '../shared/useDismissibleLayer';
import { useConversationHost } from './ConversationHost';
import { loadComposerImage } from './ComposerImageAttachment';
import type { ComposerState } from './composerSubmission';
import './annotationList.css';

type Draft = ComposerState['pastedTexts'][number];

function CaptureThumbnail({ path }: { path: string }) {
  const host = useConversationHost();
  const [url, setUrl] = useState<string>();
  useEffect(() => {
    const controller = new AbortController();
    let release: (() => void) | undefined;
    void loadComposerImage({ path }, host, controller.signal).then(image => {
      if (controller.signal.aborted) { image.release?.(); return; }
      release = image.release;
      setUrl(image.url);
    }).catch(() => { /* The comment and original region remain available without a thumbnail. */ });
    return () => { controller.abort(); release?.(); };
  }, [host, path]);
  return url ? <img src={url} alt="" onError={() => setUrl(undefined)} /> : <UiIcon name="browser" size={16} />;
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
  useDismissibleLayer({ open: true, escapeCapture: true, roots: [list, trigger], trigger, onDismiss: onClose });
  useLayoutEffect(() => {
    const panel = list.current!, button = trigger.current!;
    const align = () => {
      const rect = button.getBoundingClientRect();
      const above = rect.top - 14, below = innerHeight - rect.bottom - 14;
      const up = above >= Math.min(240, below);
      panel.style.left = Math.max(8, Math.min(rect.left, innerWidth - panel.offsetWidth - 8)) + 'px';
      panel.style.maxHeight = Math.min(360, Math.max(above, up ? 0 : below)) + 'px';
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
  }, [trigger, list]);
  return createPortal(<ol className="annotation-list" id={id} ref={list} tabIndex={-1}
    aria-label={t(language, 'conversation.annotationList.draftAnnotations')} data-native-overlay>
    {notes.map((note, i) => {
      const page = note.browserReview;
      return <li key={note.inputId}>
        <div className="annotation-list__heading">
          <span>{i + 1}</span>
          {page?.screenshot && <CaptureThumbnail key={page.screenshot} path={page.screenshot} />}
          <span className="annotation-list__kind">{annotationKind(note, zh)}</span>
          <IconButton size="compact" icon="compose" aria-label={t(language, 'conversation.annotationList.editAnnotation', { index: i + 1 })}
            onClick={e => onEdit(note, e.currentTarget.closest<HTMLElement>('.annotation-list__heading')!)} />
          <IconButton size="compact" icon="trash" aria-label={t(language, 'conversation.annotationList.removeAnnotation', { index: i + 1 })}
            onClick={() => {
              if (notes.length > 1) list.current?.focus({ preventScroll: true });
              onRemove(note.inputId);
            }} />
        </div>
        <p>{note.textReview?.comment ?? page?.annotation.comment}</p>
      </li>;
    })}
  </ol>, document.body);
}
