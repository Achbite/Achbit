import { useLayoutEffect, useRef, useState } from 'react';
import { useDismissibleLayer } from '../shared/useDismissibleLayer';

/** Keep appearance controls aligned to the right edge of the current value. */
export function useAppearancePopover(matchTriggerWidth = false) {
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (!open || !menu.current || !trigger.current) return;
    const popup = menu.current;
    const anchor = trigger.current.getBoundingClientRect();
    // The top layer escapes card overflow and settings scroll-container clipping.
    popup.style.maxHeight = '';
    popup.showPopover();
    const margin = 8;
    const gap = 5;
    const width = Math.min(300, matchTriggerWidth ? anchor.width : Math.max(240, anchor.width), window.innerWidth - margin * 2);
    popup.style.width = `${width}px`;
    const height = Math.min(320, popup.scrollHeight + 2);
    const below = Math.max(0, window.innerHeight - anchor.bottom - gap - margin);
    const above = Math.max(0, anchor.top - gap - margin);
    const opensAbove = below < height && above > below;
    const maxHeight = Math.min(320, opensAbove ? above : below);
    popup.style.maxHeight = `${maxHeight}px`;
    popup.style.left = `${Math.max(margin, Math.min(anchor.right - width, window.innerWidth - width - margin))}px`;
    popup.style.top = `${opensAbove ? anchor.top - gap - Math.min(height, maxHeight) : anchor.bottom + gap}px`;
    const dismissOnLayoutChange = (event: Event) => {
      // Scrolling the option list itself keeps it open; moving its anchor dismisses it.
      if (event.target instanceof Node && popup.contains(event.target)) return;
      setOpen(false);
    };
    window.addEventListener('resize', dismissOnLayoutChange);
    window.addEventListener('scroll', dismissOnLayoutChange, true);
    return () => {
      if (popup.matches(':popover-open')) popup.hidePopover();
      window.removeEventListener('resize', dismissOnLayoutChange);
      window.removeEventListener('scroll', dismissOnLayoutChange, true);
    };
  }, [open, matchTriggerWidth]);
  useDismissibleLayer({ open, roots: [root, menu], trigger, onDismiss: () => setOpen(false) });
  return { root, trigger, menu, open, setOpen };
}
