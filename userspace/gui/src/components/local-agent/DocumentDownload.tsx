import { t, type UiLanguage } from '../../i18n';
import { useEffect, useRef, useState } from 'react';
import { IconButton, UiIcon } from '../../ui-components';
import { useConversationHost } from './ConversationHost';

/** The browser can download an object URL. Desktop owns its own Save As dialog. */
export function DocumentDownload({ blob, filename, language }: { blob: Blob; filename: string; language: UiLanguage }) {
  const { saveDocument } = useConversationHost();
  const name = filename.split(/[\\/]/).at(-1) || 'document';
  const label = t(language, 'preview.download');
  const [url, setUrl] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const pending = useRef(false);
  useEffect(() => {
    if (saveDocument) return;
    const href = URL.createObjectURL(blob);
    setUrl(href);
    return () => URL.revokeObjectURL(href);
  }, [blob, saveDocument]);
  if (!saveDocument) return <a className="ac-button ac-icon-button" href={url || undefined}
    download={name} aria-label={label} title={label}><UiIcon name="download" /></a>;
  const save = async () => {
    if (pending.current) return;
    pending.current = true;
    setBusy(true); setError('');
    try { await saveDocument(blob, name); }
    catch (reason) { setError(reason instanceof Error ? reason.message : String(reason)); }
    finally { pending.current = false; setBusy(false); }
  };
  return <span className="content-image-action">
    <IconButton icon="download" aria-label={label} disabled={busy} aria-busy={busy} onClick={() => void save()} />
    {error && <small className="content-image-error" role="alert">{t(language, 'preview.saveFailed')} · {error}</small>}
  </span>;
}
