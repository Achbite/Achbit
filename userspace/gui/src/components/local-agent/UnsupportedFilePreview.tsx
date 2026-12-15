import { useEffect, useRef, useState } from 'react';
import type { ArtifactProjection } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import { Button } from '../../ui-components';
import { downloadBlob, useConversationHost } from './ConversationHost';
import { resourceFilename } from './resourceLinks';

/** Rendering or restoring this view never launches a file manager or fetches archive bytes. */
export function UnsupportedFilePreview({ language, sessionId, archive, resolve }: {
  language: UiLanguage; sessionId: string | null; archive?: ArtifactProjection; resolve(): Promise<string>;
}) {
  const host = useConversationHost();
  const pending = useRef<AbortController | null>(null);
  const [busy, setBusy] = useState(false), [error, setError] = useState('');
  useEffect(() => () => pending.current?.abort(), []);
  const download = archive?.contentMode === 'fixed' && !!sessionId;
  const reveal = !archive && host.locatePath;
  const act = async () => {
    if (pending.current) return;
    const controller = new AbortController(); pending.current = controller;
    setBusy(true); setError('');
    try {
      if (download) {
        const blob = await host.readArtifact(sessionId, archive.artifactId, controller.signal);
        if (!controller.signal.aborted) await (host.saveDocument ?? downloadBlob)(blob, resourceFilename(archive.logicalPath || archive.label));
      } else {
        const path = await resolve();
        if (!controller.signal.aborted) await (reveal || host.copyText)(path);
      }
    } catch (reason) { if (!controller.signal.aborted) setError(String(reason)); }
    finally { pending.current = null; if (!controller.signal.aborted) setBusy(false); }
  };
  return <div><p role="status">{t(language, 'reader.unsupportedPreview')}</p>
    <Button aria-busy={busy} disabled={busy} onClick={() => void act()}>{t(language, download ? 'reader.downloadArchive' : reveal ? 'reader.revealFile' : 'reader.copyFileLocation')}</Button>
    {error && <p role="alert" className="local-agent__resource-error">{error}</p>}
  </div>;
}
