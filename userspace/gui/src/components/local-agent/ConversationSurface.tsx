import { useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from 'react';
import { t, type UiLanguage } from '../../i18n';
import { IconButton, UiIcon } from '../../ui-components';

interface ConversationSurfaceProps {
  memberView: string | null;
  title: string;
  language: UiLanguage;
  input: RefObject<HTMLTextAreaElement | null>;
  leaveMember(): void;
  children: ReactNode;
}

/** Keep the conversation and its editor mounted while the member Reader owns the workspace. */
export function ConversationSurface({ memberView, title, language, input, leaveMember, children }: ConversationSurfaceProps) {
  const [openedFor, setOpenedFor] = useState<string | null>(null);
  const panel = useRef<HTMLDivElement>(null);
  const launcher = useRef<HTMLButtonElement>(null);
  const minimize = useRef<HTMLButtonElement>(null);
  const restoreLauncher = useRef(false);
  const panelId = useId();
  const floating = memberView !== null;
  const open = floating && openedFor === memberView;

  useLayoutEffect(() => {
    if (openedFor !== memberView) setOpenedFor(null);
    if (open) {
      const target = input.current && !input.current.disabled ? input.current : minimize.current;
      target?.focus({ preventScroll: true });
    } else if (restoreLauncher.current) {
      launcher.current?.focus({ preventScroll: true });
      restoreLauncher.current = false;
    }
  }, [input, memberView, open, openedFor]);

  function minimizeChat() {
    restoreLauncher.current = true;
    setOpenedFor(null);
  }

  useEffect(() => {
    if (!open) return;
    // Composer menus and decision controls handle Escape in their owning element or document first.
    const escape = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented || event.repeat || event.isComposing
        || !(event.target instanceof Node) || !panel.current?.contains(event.target)) return;
      event.preventDefault();
      minimizeChat();
    };
    window.addEventListener('keydown', escape);
    return () => window.removeEventListener('keydown', escape);
  }, [open]);

  return <>
    <div className={`local-agent__chat-surface${floating ? ' local-agent__chat-surface--floating' : ''}`}
      id={panelId} ref={panel} role={floating ? 'dialog' : undefined}
      aria-label={floating ? t(language, 'agent.conversation.main') : undefined} inert={floating && !open}>
      {floating && <header className="local-agent__chat-heading">
        <UiIcon name="session" /><strong>{title}</strong>
        <IconButton icon="minus" size="compact" ref={minimize} aria-label={t(language, 'agent.conversation.minimize')} onClick={minimizeChat} />
      </header>}
      {children}
    </div>
    {floating && !open && <IconButton ref={launcher} icon="session" className="local-agent__chat-launcher"
      aria-label={t(language, 'agent.conversation.open')} aria-haspopup="dialog" aria-controls={panelId} aria-expanded={false}
      onClick={() => setOpenedFor(memberView)} onKeyDown={event => {
        if (event.key === 'Escape' && !event.defaultPrevented && !event.repeat && !event.nativeEvent.isComposing) {
          event.preventDefault();
          leaveMember();
        }
      }} />}
  </>;
}
