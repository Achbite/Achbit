import { whenPreviewVisible } from './visibleImageReads';
import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import type { FilesystemReference } from '@achbit/protocol';
import { Button, DisclosureSummary, IconButton, UiIcon } from '../../ui-components';
import { t, type UiLanguage } from '../../i18n';
import { useConversationHost, type ConversationHost } from './ConversationHost';
import { useConversationRowState } from './ConversationVirtualRow';
import { ImageReview } from './ImageReview';
import { loadComposerImage } from './ComposerImageAttachment';
import { browserAnnotationCapture, browserAnnotationComment } from './browserReview';
import { FileAttachmentCard } from './FileAttachmentCard';
import { isImageAttachment, retainedAttachment } from './attachmentPreview';

type Identity = Readonly<Record<`data-ui-${string}`, string>>;
const isAnnotation = (reference: FilesystemReference) => reference.kind === 'file'
  && reference.source === 'pastedText' && ['浏览器批注', 'Browser annotation', '文件批注', 'File annotation', '对话批注', 'Conversation annotation'].includes(reference.displayName);

type AttachmentImage = { kind: 'text' } | { kind: 'image'; url: string; comment?: string; release?(): void };

/** Read through the message's resource handles, never through the quoted capture path. */
export async function loadMessageAttachmentImage(sessionId: string, reference: FilesystemReference,
  references: FilesystemReference[], host: ConversationHost, signal: AbortSignal): Promise<AttachmentImage> {
  signal.throwIfAborted();
  let capture = reference;
  let comment: string | undefined;
  if (isAnnotation(reference)) {
    if (!['浏览器批注', 'Browser annotation'].includes(reference.displayName)) return { kind: 'text' };
    const text = await host.resources.readResourceReference(sessionId,
      { workspaceId: reference.workspaceId, logicalPath: reference.logicalPath }, signal);
    signal.throwIfAborted();
    const associated = browserAnnotationCapture(text.content, references);
    if (!associated) return { kind: 'text' };
    capture = associated;
    comment = browserAnnotationComment(text.content);
  }
  return { kind: 'image', comment, ...await loadComposerImage({ sessionId, workspaceId: capture.workspaceId, logicalPath: capture.logicalPath }, host, signal) };
}

function AttachmentPreview({ sessionId, reference, references, language, label, identity, onOpen }: {
  sessionId: string; reference: FilesystemReference; references: FilesystemReference[]; language: UiLanguage;
  label?: string; identity: Identity; onOpen(): void;
}) {
  const host = useConversationHost();
  const key = JSON.stringify([sessionId, reference,
    label ? references.filter(isImageAttachment) : null]);
  // Retain only the failed read, not blobs/permissions. Scrolling a virtual row back
  // into view must not retry a stale path or interrupt the current composer.
  const [failure, setFailure] = useConversationRowState<{ key: string; reason: string } | null>(`attachment:${reference.referenceId}:failure`, null);
  const error = failure?.key === key ? failure.reason : undefined;
  const [result, setResult] = useState<{ key: string; image: AttachmentImage } | null>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (error !== undefined || !trigger.current) return;
    const controller = new AbortController();
    let release: (() => void) | undefined;
    const unobserve = whenPreviewVisible(trigger.current, () => loadMessageAttachmentImage(sessionId, reference, references, host, controller.signal).then(image => {
      if (controller.signal.aborted) { if (image.kind === 'image') image.release?.(); return; }
      if (image.kind === 'image') release = image.release;
      setResult({ key, image });
    }).catch(reason => {
      if (!controller.signal.aborted) {
        setResult(null); setFailure({ key, reason: reason instanceof Error ? reason.message : String(reason) });
      }
    }));
    return () => { unobserve(); controller.abort(); release?.(); };
    // Streaming and unrelated projection updates must not restart resource reads.
  }, [host, key, error, setFailure]);
  const current = result?.key === key ? result : null;
  const className = label ? 'local-agent__message-note' : 'local-agent__message-image';
  const loaded = current?.image.kind === 'image' ? current.image : undefined;
  const url = loaded?.url;
  const decodeError = () => { setResult(null); setFailure({ key, reason: t(language, 'content.image.decodeError') }); };
  const note = label ? <>
    {url ? <img className="annotation-thumbnail" src={url} alt="" decoding="async" onError={decodeError} />
      : <UiIcon name="compose" size={12} />}
    <span>{label}</span>
  </> : undefined;
  if (current?.image?.kind === 'text') return <Button {...identity} size="compact" className={className}
    title={reference.displayName} onClick={onOpen}>{note}</Button>;
  if (error !== undefined) return <details className="local-agent__attachment-unavailable">
    <DisclosureSummary title={reference.displayName}>{label ?? reference.displayName} · {t(language, 'conversation.messageAttachments.previewUnavailable')}</DisclosureSummary>
    <p>{error}</p>
    <Button size="compact" onClick={() => setFailure(null)}>{t(language, 'conversation.messageAttachments.retryPreview')}</Button>
    <Button {...identity} size="compact" onClick={onOpen}>{t(language, 'conversation.messageAttachments.openOriginalReference')}</Button>
  </details>;
  // The visibility queue has already scheduled the read. Decode immediately, even in a narrow rail.
  const preview = <ImageReview lightbox triggerRef={trigger} triggerIdentity={identity} source={url} alt={label ?? reference.displayName}
    className={className} title={label ?? reference.displayName} onError={decodeError}
    renderCaption={label ? close => <>
      {loaded?.comment && <span dir="auto">{loaded.comment}</span>}
      <Button {...identity} size="compact" onClick={() => { close(); onOpen(); }}>
        {t(language, 'conversation.messageAttachments.openOriginalReference')}
      </Button>
    </> : undefined}>
    {note ?? (url ? <img src={url} alt={reference.displayName} decoding="async" onError={decodeError} /> : <UiIcon name="artifact" size={14} />)}
  </ImageReview>;
  return note ? preview : <div className="local-agent__message-image-slot">{preview}</div>;
}

function AttachmentRail({ language, children }: { language: UiLanguage; children: ReactNode }) {
  const viewport = useRef<HTMLDivElement>(null);
  const [edges, setEdges] = useState({ left: false, right: false });
  useLayoutEffect(() => {
    const track = viewport.current!;
    const update = () => {
      const left = track.scrollLeft > 1, right = track.scrollWidth - track.clientWidth - track.scrollLeft > 1;
      setEdges(old => old.left === left && old.right === right ? old : { left, right });
    };
    // At either end, leave the wheel to the transcript. Never steal a pinch or horizontal gesture.
    const wheel = (e: WheelEvent) => {
      if (e.defaultPrevented || e.ctrlKey || e.shiftKey || !e.cancelable || Math.abs(e.deltaX) >= Math.abs(e.deltaY)) return;
      if (e.target instanceof Element && e.target.closest('dialog, details[open]')) return;
      if (e.deltaY < 0 ? track.scrollLeft <= 1 : track.scrollLeft + track.clientWidth >= track.scrollWidth - 1) return;
      e.preventDefault();
      track.scrollLeft += e.deltaY * (e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? track.clientWidth : 1);
    };
    const observer = new ResizeObserver(update);
    observer.observe(track);
    observer.observe(track.firstElementChild!);
    track.addEventListener('scroll', update);
    track.addEventListener('wheel', wheel, { passive: false });
    update();
    return () => {
      observer.disconnect();
      track.removeEventListener('scroll', update);
      track.removeEventListener('wheel', wheel);
    };
  }, []);
  const step = (direction: number) => {
    const track = viewport.current!;
    track.scrollBy({ left: direction * Math.max(64, track.clientWidth * .75) });
  };
  return <div className="local-agent__attachment-rail">
    <div ref={viewport} className="local-agent__attachment-scroll" onKeyDown={event => {
      if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
      if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
      const track = event.currentTarget, target = event.target as Element;
      if (target.closest('dialog, details')) return;
      const actions = [...track.querySelectorAll<HTMLButtonElement>('button:enabled:not(dialog *, details *)')];
      const index = actions.findIndex(button => button === target);
      if (index < 0) return;
      const next = event.key === 'Home' ? 0 : event.key === 'End' ? actions.length - 1 : index + (event.key === 'ArrowLeft' ? -1 : 1);
      event.preventDefault();
      const button = actions[next];
      if (button) {
        button.focus({ preventScroll: true });
        button.scrollIntoView({ block: 'nearest', inline: 'nearest' });
      } else if (event.key === 'ArrowRight' || event.key === 'ArrowLeft') {
        step(event.key === 'ArrowLeft' ? -1 : 1);
      }
    }}>
      <div className="local-agent__message-attachments">{children}</div>
    </div>
    {edges.left && <IconButton size="compact" variant="secondary" icon="chevronLeft" className="local-agent__rail-back"
      aria-label={t(language, 'conversation.messageAttachments.previous')} onClick={() => step(-1)} />}
    {edges.right && <IconButton size="compact" variant="secondary" icon="chevronRight" className="local-agent__rail-next"
      aria-label={t(language, 'conversation.messageAttachments.next')} onClick={() => step(1)} />}
  </div>;
}

export function MessageAttachments({ sessionId, references, language, onOpen, onError, identity }: {
  sessionId: string; references: FilesystemReference[]; language: UiLanguage; identity(reference: FilesystemReference): Identity;
  onOpen(reference: FilesystemReference): Promise<void>; onError(error: string): void;
}) {
  const annotations = references.filter(isAnnotation);
  return <AttachmentRail language={language}>
    {references.map(reference => {
      const open = () => { void onOpen(reference).catch(error => onError(String(error))); };
      const annotation = isAnnotation(reference);
      return annotation || isImageAttachment(reference)
        ? <AttachmentPreview key={reference.referenceId} sessionId={sessionId} reference={reference} references={references}
            label={annotation ? `${t(language, 'conversation.messageAttachments.annotation')} ${annotations.indexOf(reference) + 1}` : undefined}
            language={language} identity={identity(reference)} onOpen={open} />
        : <FileAttachmentCard compact key={reference.referenceId} attachmentId={reference.referenceId} kind={reference.kind} name={reference.displayName}
            source={retainedAttachment(sessionId, reference)} mediaType={reference.mediaType} byteLength={reference.byteLength}
            language={language} openIdentity={identity(reference)} onClick={open} />;
    })}
  </AttachmentRail>;
}
