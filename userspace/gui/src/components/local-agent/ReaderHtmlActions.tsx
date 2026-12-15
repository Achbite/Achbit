import { useLayoutEffect, useRef, useState } from 'react';
import { Button, UiIcon } from '../../ui-components';
import { t, type UiLanguage } from '../../i18n';
import { hasNativeBrowser } from '../../services/nativeBrowser';
import { useConversationHost } from './ConversationHost';

export interface DocumentSourceView {
  visible: boolean;
  toggle(): void;
}

// Inline previews and the component showcase have no Reader tab.
export function useDocumentSource(view?: DocumentSourceView): [boolean, () => void] {
  const [local, setLocal] = useState(false);
  return view ? [view.visible, view.toggle] : [local, () => setLocal(value => !value)];
}

export interface ReaderBrowserActions {
  active: boolean;
  canReview: boolean;
  openBrowser(path: string, startReview: boolean): void;
}

export type ArchivedPage = {
  sessionId: string;
  reference: { workspaceId: string; logicalPath: string };
  blob: Blob;
};

// Native local navigation reads the workspace, whereas a delivery stays pinned.
// Never silently annotate another revision of the file at the same path.
export async function matchesDelivery(delivery: Blob, current: Blob) {
  if (delivery.size !== current.size) return false;
  const [a, b] = await Promise.all([delivery.arrayBuffer(), current.arrayBuffer()]);
  const bytes = new Uint8Array(b);
  return new Uint8Array(a).every((byte, index) => byte === bytes[index]);
}

export function ReaderHtmlActions({ active, canReview, openBrowser, language, resolve, archive }: ReaderBrowserActions & {
  language: UiLanguage; resolve(): Promise<string>; archive?: ArchivedPage;
}) {
  const host = useConversationHost();
  const chinese = language === 'zh-CN';
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const pending = useRef<AbortController | null>(null);
  useLayoutEffect(() => {
    setBusy(false); setError('');
    return () => { pending.current?.abort(); pending.current = null; };
  }, [active, archive?.blob]);
  if (!hasNativeBrowser()) return null;
  const open = async (review: boolean) => {
    if (!active || pending.current) return;
    const controller = new AbortController();
    pending.current = controller;
    setBusy(true); setError('');
    try {
      const path = await resolve();
      controller.signal.throwIfAborted();
      if (archive) {
        const file = await host.resources.readResourceBlob(archive.sessionId, archive.reference, 'document', controller.signal);
        if (!await matchesDelivery(archive.blob, file)) throw new Error(chinese
          ? '文件已更新。请从文件树打开新版，或下载当前版本。'
          : 'The file changed. Open the latest version from the file tree or download this version.');
      }
      if (!controller.signal.aborted) openBrowser(path, review);
    } catch (reason) {
      if (!controller.signal.aborted) setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      if (pending.current === controller) { pending.current = null; setBusy(false); }
    }
  };
  const annotate = t(language, 'reader.annotation.annotation');
  const browse = chinese ? '在浏览器中打开' : 'Open in browser';
  return <div className="reader-html-actions">
    {canReview && <Button size="compact" aria-label={annotate} title={chinese ? '在内置浏览器中标注' : 'Annotate in the built-in browser'}
      disabled={busy} onClick={() => void open(true)}><UiIcon name="compose" size={14} /><span>{annotate}</span></Button>}
    <Button size="compact" aria-label={browse} title={browse} disabled={busy} onClick={() => void open(false)}>
      <UiIcon name="browser" size={14} /><span>{browse}</span>
    </Button>
    {error && <small role="alert" className="content-image-error">{error}</small>}
  </div>;
}
