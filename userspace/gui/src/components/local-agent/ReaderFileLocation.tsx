import { t, type UiLanguage } from '../../i18n';
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { useDismissibleLayer } from '../shared/useDismissibleLayer';
import { Button, UiIcon } from '../../ui-components';

/** A transient disclosure: opening may resolve a path, but only Copy writes the clipboard. */
export function ReaderFileLocation({ active, language, resolve, copy }: {
  active: boolean; language: UiLanguage; resolve(): Promise<string>; copy(path: string): Promise<void>;
}) {
  const root = useRef<HTMLDetailsElement>(null), trigger = useRef<HTMLElement>(null);
  const generation = useRef(0);
  const [open, setOpen] = useState(false), [path, setPath] = useState(''), [error, setError] = useState('');
  const close = useCallback(() => { generation.current++; if (root.current) root.current.open = false; }, []);
  useDismissibleLayer({ open: active && open, roots: [root], trigger, onDismiss: close });
  useLayoutEffect(() => { if (!active) close(); }, [active, close]);
  useEffect(() => {
    const doc = root.current?.ownerDocument, win = doc?.defaultView;
    if (!open || !active || !doc || !win) return;
    // Pointer events from a sandboxed document never bubble into the Reader. Observe only
    // the outer frame's focus, not its contents, and let the original click go through.
    let timer: number | undefined;
    const frameFocus = () => {
      win.clearTimeout(timer);
      timer = win.setTimeout(() => { if (doc.activeElement?.tagName === 'IFRAME') close(); }, 0);
    };
    win.addEventListener('blur', frameFocus);
    return () => { win.removeEventListener('blur', frameFocus); win.clearTimeout(timer); };
  }, [open, active, close]);
  const current = (id: number) => id === generation.current && root.current?.open;
  const label = t(language, 'preview.location');
  return <details ref={root} className="reader-location" data-native-overlay onToggle={event => {
    const id = ++generation.current, next = event.currentTarget.open;
    setOpen(next); setError(''); setPath('');
    if (next && active) void resolve().then(value => { if (current(id)) setPath(value); }, reason => { if (current(id)) setError(String(reason)); });
  }}>
    <summary ref={trigger} className="ac-button ac-icon-button" aria-label={label} title={label}><UiIcon name="info" /></summary>
    <div className="reader-location-detail" data-native-overlay={open || undefined}>
      {error ? <span role="alert">{error}</span> : <code>{path || (t(language, 'preview.reading'))}</code>}
      {path && !error && <Button onClick={() => {
        const id = generation.current;
        void copy(path).catch(reason => { if (current(id)) setError(String(reason)); });
      }}>{t(language, 'preview.copyLocation')}</Button>}
    </div>
  </details>;
}
