import { useLayoutEffect, useRef, type ReactNode, type RefObject } from 'react';
import { createPortal } from 'react-dom';
import { captureFocusReturn, focusOpenedPanel, useInteractionFocus } from '../components/shared/interactionFocus';
import { useDismissibleLayer, type LayerDismissReason } from '../components/shared/useDismissibleLayer';
import { nextEnabledIndex } from '../components/shared/keyboardNavigation';

/** Pointer-anchored menus share viewport coordinates and render outside pane clipping. */
export function ContextMenu({ x, y, avoid, className, id, label, anchor, align = 'start', children, onClose }: {
  x: number; y: number; avoid?: DOMRectReadOnly; className: string; id?: string; label?: string; children: ReactNode;
  align?: 'start' | 'end'; anchor?: RefObject<HTMLElement | null>; onClose(reason: LayerDismissReason): void;
}) {
  const menu = useRef<HTMLDivElement>(null);
  const interaction = useInteractionFocus();
  const trigger = useRef((interaction ? interaction.capture() : captureFocusReturn()).target);
  // A focus return target may be the whole reading surface. Only an explicit anchor owns menu clicks.
  useDismissibleLayer({ open: true, roots: anchor ? [menu, anchor] : [menu], trigger: anchor ? undefined : trigger, onDismiss: onClose });
  useLayoutEffect(() => {
    if (menu.current) focusOpenedPanel(menu.current, menu.current.querySelector('button:not(:disabled)'), interaction);
  }, [interaction]);
  useLayoutEffect(() => {
    const element = menu.current!;
    const position = () => {
      const bounds = element.getBoundingClientRect();
      element.style.left = `${Math.max(8, Math.min(align === 'end' ? x - bounds.width : x, window.innerWidth - bounds.width - 8))}px`;
      const maxTop = window.innerHeight - bounds.height - 8;
      let top = y;
      if (avoid) {
        if (avoid.bottom + 6 <= maxTop) top = avoid.bottom + 6;
        else if (avoid.top - bounds.height - 6 >= 8) top = avoid.top - bounds.height - 6;
      }
      element.style.top = `${Math.max(8, Math.min(top, maxTop))}px`;
    };
    position();
    const observer = new ResizeObserver(position);
    observer.observe(element);
    window.addEventListener('resize', position);
    return () => { observer.disconnect(); window.removeEventListener('resize', position); };
  }, [x, y, avoid, align]);
  return createPortal(<div ref={menu} id={id} className={className} data-ui-component="ContextMenu" role="menu" aria-label={label} tabIndex={-1} data-native-overlay
    style={{ left: x, top: y }} onKeyDown={event => {
      if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
      const buttons = [...event.currentTarget.querySelectorAll<HTMLButtonElement>('button:not(:disabled)')]
        .filter(button => button.closest('[role="menu"]') === event.currentTarget);
      if (!buttons.length) return;
      event.preventDefault();
      const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
      const next = nextEnabledIndex(buttons.map(() => true), index, event.key);
      buttons[next]?.focus();
    }}>
    {children}
  </div>, document.body);
}
