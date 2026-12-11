import { useLayoutEffect, useRef, useState } from 'react';
import { useInterfaceReloadGuard } from '../../services/interfaceReload';

export function InlineSidebarTitle({ initial, label, creating, save, close }: {
  initial: string; label: string; creating: boolean; save(value: string): Promise<void>; close(): void;
}) {
  const field = useRef<HTMLInputElement>(null);
  const settled = useRef(false);
  const composing = useRef(false);
  const [value, setValue] = useState(initial);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  useInterfaceReloadGuard(value !== initial, label, saving);
  useLayoutEffect(() => {
    field.current?.focus({ preventScroll: true });
    field.current?.select();
  }, []);
  function finish(restore: boolean) {
    const row = field.current?.closest('[data-sidebar-id]') ??
      field.current?.closest('section') ?? null;
    close();
    if (restore && row) requestAnimationFrame(() => row.querySelector<HTMLButtonElement>('button:not(:disabled)')?.focus({preventScroll:true}));
  }
  function cancel(restore: boolean) {
    if (settled.current) return;
    settled.current = true;
    finish(restore);
  }
  async function commit(explicit: boolean) {
    if (settled.current || composing.current) return;
    const title = value.trim();
    if (!title || (title === initial && (!creating || !explicit))) { cancel(explicit); return; }
    settled.current = true;
    setSaving(true);
    try { await save(title); finish(explicit); }
    catch (cause) {
      settled.current = false;
      setSaving(false);
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  }
  return <span className="achbit-sidebar-edit">
    <input ref={field} aria-label={label} aria-invalid={Boolean(error)} maxLength={120}
      value={value} readOnly={saving} onChange={event => { setValue(event.target.value); setError(''); }}
      onCompositionStart={() => { composing.current = true; }}
      onCompositionEnd={() => { composing.current = false; }}
      onBlur={() => void commit(false)}
      onKeyDown={event => {
        if (composing.current || event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) return;
        if (event.key !== 'Escape' && event.key !== 'Enter') return;
        event.preventDefault(); event.stopPropagation();
        if (event.key === 'Escape') cancel(true); else void commit(true);
      }}/>
    {error && <small role="alert">{error}</small>}
  </span>;
}
