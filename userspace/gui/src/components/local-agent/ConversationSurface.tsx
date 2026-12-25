import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode, type RefObject } from 'react';
import { t, type UiLanguage } from '../../i18n';
import { IconButton, UiIcon } from '../../ui-components';
import { usePreviewMove, type PreviewPoint } from '../shared/usePreviewMove';
import { readViewState, saveViewState } from './readerState';

interface ConversationSurfaceProps {
  floatingFor: string | null;
  title: string;
  language: UiLanguage;
  input: RefObject<HTMLTextAreaElement | null>;
  nativePage: boolean;
  hasDraft: boolean;
  attachmentCount: number;
  needsReply: boolean;
  modelRequest?: number;
  whenVisible?: ReactNode;
  leaveMember?(): void;
  children: ReactNode;
}

// The anchor is relative to the work area so moving the sidebar or resizing the window keeps it in reach.
function useChatAnchor() {
  const launcher = useRef<HTMLButtonElement>(null);
  const [anchor, setAnchor] = useState<CSSProperties>();
  function center() {
    const el = launcher.current;
    return el && { left: el.offsetLeft + el.offsetWidth / 2, top: el.offsetTop + el.offsetHeight / 2 };
  }
  function move({ left, top }: PreviewPoint) {
    const bounds = launcher.current?.offsetParent;
    if (!bounds?.clientWidth || !bounds.clientHeight) return;
    const percent = (value: number, extent: number) => Math.max(0, Math.min(100, value * 100 / extent)) + '%';
    setAnchor({ '--chat-x': percent(left, bounds.clientWidth), '--chat-y': percent(top, bounds.clientHeight) } as CSSProperties);
  }
  const drag = usePreviewMove(center, move);
  function nudge(key: string) {
    const point = center();
    if (!point) return false;
    switch (key) {
      case 'Home': setAnchor(undefined); return true;
      case 'ArrowLeft': point.left -= 16; break;
      case 'ArrowRight': point.left += 16; break;
      case 'ArrowUp': point.top -= 16; break;
      case 'ArrowDown': point.top += 16; break;
      default: return false;
    }
    move(point);
    return true;
  }
  return { launcher, anchor, drag, nudge };
}

/** Keep a single transcript and editor mounted across split, full Reader and minimized views. */
export function ConversationSurface({ floatingFor, title, language, input, nativePage, hasDraft, attachmentCount,
  needsReply, modelRequest, leaveMember, whenVisible, children }: ConversationSurfaceProps) {
  const [openedFor, setOpenedFor] = useState<string | null>(null);
  const panel = useRef<HTMLDivElement>(null);
  const minimize = useRef<HTMLButtonElement>(null);
  const { launcher, anchor, drag, nudge } = useChatAnchor();
  const focusNext = useRef<'launcher' | 'input' | null>(null);
  const panelId = useId();
  const floating = floatingFor !== null;
  const open = floating && openedFor === floatingFor;

  // Member inspection opens automatically. Keep the member visible on first entry unless the main chat needs attention.
  const openByDefault = !leaveMember || needsReply || hasDraft || attachmentCount > 0;
  const previous = useRef({ view: null as string | null, attachmentCount, needsReply, modelRequest });
  useLayoutEffect(() => {
    const last = previous.current;
    previous.current = { view: floatingFor, attachmentCount, needsReply, modelRequest };
    if (last.view !== floatingFor) {
      setOpenedFor(floatingFor && readViewState(floatingFor + ':chat-open', openByDefault) ? floatingFor : null);
    } else if (floatingFor && (attachmentCount > last.attachmentCount || (needsReply && !last.needsReply)
      || (modelRequest && last.modelRequest !== modelRequest))) {
      setOpenedFor(floatingFor);
    }
  }, [floatingFor, attachmentCount, needsReply, openByDefault, modelRequest]);

  useLayoutEffect(() => {
    if (open && focusNext.current === 'input') {
      const target = input.current && !input.current.disabled ? input.current : minimize.current;
      target?.focus({ preventScroll: true });
    } else if (!open && focusNext.current === 'launcher') {
      launcher.current?.focus({ preventScroll: true });
    }
    focusNext.current = null;
  }, [input, launcher, open]);

  // Only explicit actions change the preference. A new approval or attachment can reveal the chat temporarily.
  const chooseChatVisibility = useCallback((visible: boolean) => {
    if (!floatingFor) return;
    focusNext.current = visible ? 'input' : 'launcher';
    setOpenedFor(visible ? floatingFor : null);
    saveViewState(floatingFor + ':chat-open', visible);
  }, [floatingFor]);

  useEffect(() => {
    if (!open) return;
    // Composer menus and decision controls handle Escape in their owning element or document first.
    const escape = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented || event.repeat || event.isComposing
        || !(event.target instanceof Node) || !panel.current?.contains(event.target)) return;
      event.preventDefault();
      chooseChatVisibility(false);
    };
    window.addEventListener('keydown', escape);
    return () => window.removeEventListener('keydown', escape);
  }, [open, chooseChatVisibility]);

  return <>
    <div className={`local-agent__chat-surface${floating ? ' local-agent__chat-surface--floating' : ''}`}
      id={panelId} ref={panel} role={floating ? 'dialog' : undefined}
      style={floating ? anchor : undefined} data-native-overlay={open ? 'chat' : undefined}
      aria-label={floating ? t(language, 'agent.conversation.main') : undefined} inert={floating && !open}>
      {floating && <header className="local-agent__chat-heading">
        <UiIcon name="message" /><strong>{title}</strong>
        <IconButton icon="minus" size="compact" ref={minimize} aria-label={t(language, 'agent.conversation.minimize')} onClick={() => chooseChatVisibility(false)} />
      </header>}
      {(!floating || open) && whenVisible}
      {children}
    </div>
    {floating && !open && <IconButton ref={launcher} icon="message" className="local-agent__chat-launcher"
      aria-label={t(language, 'agent.conversation.open')} aria-haspopup="dialog" aria-controls={panelId} aria-expanded={false}
      style={anchor} data-native-page={nativePage || undefined} data-native-overlay={nativePage ? 'chat' : undefined} {...drag.handlers}
      onClick={event => {
        if (event.detail && drag.moved.current) return;
        chooseChatVisibility(true);
      }} onKeyDown={event => {
        if (event.defaultPrevented || event.nativeEvent.isComposing || event.altKey || event.ctrlKey || event.metaKey) return;
        if (nudge(event.key)) event.preventDefault();
        if (event.key === 'Escape' && leaveMember && !event.repeat) {
          event.preventDefault();
          leaveMember();
        }
      }} />}
  </>;
}
