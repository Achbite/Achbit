import { useId, useLayoutEffect, useRef, useState } from 'react';
import type { ConversationProject, ConversationSessionSummary } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import { UiIcon } from '../../ui-components';
import { nextEnabledIndex } from '../../components/shared/keyboardNavigation';
import { sessionMoveImpact, useOwnedCollaboration } from './SessionMoveDialog';

interface Props {
  session: ConversationSessionSummary;
  projects: ConversationProject[];
  language: UiLanguage;
  move(id: string | null): Promise<void>;
  confirm(id: string | null): void;
  close(): void;
}

export function SessionMoveMenu(props: Props) {
  const [mode, setMode] = useState<'closed' | 'pointer' | 'keyboard'>('closed');
  const trigger = useRef<HTMLButtonElement>(null);
  const id = useId();
  const open = mode !== 'closed';
  const label = t(props.language, 'achbitGui.session.move').replace(/(?:…|\.\.\.)$/, '');
  return <div className="achbit-move-branch" onBlur={event => {
    if (event.relatedTarget && !event.currentTarget.contains(event.relatedTarget)) setMode('closed');
  }} onPointerLeave={event => {
    const next = event.relatedTarget;
    if (next instanceof Element && event.currentTarget.parentElement?.contains(next)
      && !event.currentTarget.contains(next)) setMode('closed');
  }} onKeyDown={event => {
    if (open && (event.key === 'ArrowLeft' || event.key === 'Escape')) {
      event.preventDefault();
      event.stopPropagation();
      setMode('closed');
      trigger.current?.focus();
    }
  }}>
    <button ref={trigger} type="button" role="menuitem" aria-haspopup="menu" aria-expanded={open} aria-controls={open ? id : undefined}
      onPointerEnter={event => { if (event.pointerType === 'mouse') setMode('pointer'); }}
      onClick={event => setMode(event.detail === 0 ? 'keyboard' : 'pointer')}
      onKeyDown={event => {
        if (event.key !== 'ArrowRight') return;
        event.preventDefault();
        setMode('keyboard');
      }}>
      <UiIcon name="folder" size={15}/>{label}<UiIcon className="achbit-move-chevron" name="chevronRight" size={13}/>
    </button>
    {open && trigger.current && <Destinations {...props} id={id} label={label} anchor={trigger.current} keyboard={mode === 'keyboard'}/>}
  </div>;
}

function Destinations({ session, projects, language, move, confirm, close, id, label, anchor, keyboard }: Props & {
  id: string; label: string; anchor: HTMLButtonElement; keyboard: boolean;
}) {
  const menu = useRef<HTMLDivElement>(null);
  const pending = useRef(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const { view, readError, reload } = useOwnedCollaboration(session);
  useLayoutEffect(() => {
    const pane = menu.current!;
    const parent = anchor.closest('[role="menu"]')!;
    const position = () => {
      const box = parent.getBoundingClientRect();
      const row = anchor.getBoundingClientRect();
      const bounds = pane.getBoundingClientRect();
      const left = box.right + bounds.width + 6 <= innerWidth ? box.right - 1 : box.left - bounds.width + 1;
      pane.style.left = Math.max(6, Math.min(left, innerWidth - bounds.width - 6)) + 'px';
      pane.style.top = Math.max(6, Math.min(row.top - 5, innerHeight - bounds.height - 6)) + 'px';
    };
    position();
    const observer = new ResizeObserver(position);
    observer.observe(pane);
    observer.observe(parent);
    window.addEventListener('resize', position);
    window.addEventListener('scroll', position, true);
    return () => {
      observer.disconnect();
      window.removeEventListener('resize', position);
      window.removeEventListener('scroll', position, true);
    };
  }, [anchor]);
  useLayoutEffect(() => {
    if (keyboard && (view || readError)) menu.current?.querySelector<HTMLButtonElement>('button:not(:disabled)')?.focus();
  }, [keyboard, view, readError]);

  async function choose(destination: string | null) {
    const current = session.projectId ?? null;
    if (pending.current || current === destination || (!view && !readError)) return;
    if (!view || sessionMoveImpact(view, current ?? session.id, session.id).linked) {
      confirm(destination);
      return;
    }
    pending.current = true;
    setSaving(true);
    setError('');
    try {
      await move(destination);
      close();
    } catch (cause) {
      pending.current = false;
      setSaving(false);
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  }
  const choices = [{ id: null, title: t(language, 'achbitGui.session.independent') }, ...projects];
  return <div ref={menu} role="menu" id={id} aria-label={label} aria-busy={(!view && !readError) || saving}
    className="achbit-gui-session-context-menu achbit-move-list" onKeyDown={event => {
      if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
      event.preventDefault();
      event.stopPropagation();
      const items = [...event.currentTarget.querySelectorAll<HTMLButtonElement>('button:not(:disabled)')];
      const next = nextEnabledIndex(items.map(() => true), items.indexOf(document.activeElement as HTMLButtonElement), event.key);
      items[next]?.focus();
    }}>
    {choices.map(choice => {
      const current = (session.projectId ?? null) === choice.id;
      return <button key={choice.id ?? ''} type="button" role="menuitemradio" aria-checked={current}
        disabled={current || saving || (!view && !readError)} onClick={() => void choose(choice.id)}>
        <span>{choice.title}</span>{current && <UiIcon name="check" size={14}/>}
      </button>;
    })}
    {readError && <small role="alert">{readError}<button type="button" role="menuitem" onClick={reload}>{t(language, 'collaboration.retry')}</button></small>}
    {error && <small role="alert">{error}</small>}
  </div>;
}
