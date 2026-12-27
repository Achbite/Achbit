import React, { useId, useLayoutEffect, useRef, useState } from 'react';
import { useInteractionFocus } from '../shared/interactionFocus';
import { useDismissibleLayer } from '../shared/useDismissibleLayer';
import './settingsHelp.css';

type HelpAnchor = { kind: 'pointer'; x: number; y: number } | { kind: 'control'; rect: DOMRect };
type HelpSource = 'pointer' | 'focus' | 'keyboard' | 'activation' | 'layout' | 'lifecycle';
const pointerGap = 12;

interface HelpOptions {
  compact?: boolean;
  showOnClick?: boolean;
  above?: boolean;
  avoid?: React.RefObject<HTMLElement | null>;
  deferred?: boolean;
  label?: string;
  className?: string;
}

/** Pointer help keeps its opening position; keyboard help stays anchored to its control. */
export function useSettingsHelp(description: React.ReactNode, { compact = false, showOnClick = false, above = false, avoid, deferred = false, label, className = '' }: HelpOptions = {}) {
  const interaction = useInteractionFocus();
  const id = useId();
  const ref = useRef<HTMLSpanElement>(null);
  const trigger = useRef<HTMLElement>(null);
  const anchor = useRef<HelpAnchor | null>(null);
  const opening = useRef({ source: 'focus' as HelpSource, reason: 'focus' });
  const closing = useRef<{ source: HelpSource; reason: string } | null>(null);
  const crossingGap = useRef(false);
  const focused = useRef(false);
  const [open, setOpen] = useState(false);
  const ready = !!description;
  const hasHelp = deferred || ready;
  const close = (source: HelpSource, reason: string) => {
    crossingGap.current = false;
    focused.current = false;
    closing.current = { source, reason };
    setOpen(false);
  };
  // A pending path lookup has no visible layer to dismiss. Escape must still
  // reach the file list until the hint has actually appeared.
  useDismissibleLayer({ open: open && hasHelp, pending: !ready, roots: [trigger, ref], escapeCapture: true,
    onDismiss: reason => close(reason === 'escape' ? 'keyboard' : reason === 'focus-outside' ? 'focus' : 'pointer', reason) });
  const position = () => {
    const tooltip = ref.current;
    const target = anchor.current;
    if (!tooltip || !target) return;
    const box = tooltip.getBoundingClientRect();
    const margin = 8;
    let left: number;
    let top: number;
    if (above && trigger.current) {
      // Keep nearby sibling actions reachable. For a group longer than the pane,
      // the individual trigger is the only useful anchor.
      const group = deferred ? trigger.current.closest('[data-help-group]')?.getBoundingClientRect() : null;
      const rect = avoid?.current?.getBoundingClientRect()
        ?? (group && group.height <= window.innerHeight / 2 ? group : trigger.current.getBoundingClientRect());
      left = rect.left + (rect.width - box.width) / 2;
      if (deferred) {
        // Pin the near edge, not a height measured before the async content arrived.
        const spaceAbove = rect.top - margin, spaceBelow = window.innerHeight - rect.bottom - margin;
        // An avoided list opens upward from its trigger. The area below is the trigger itself.
        const up = !!avoid?.current || spaceAbove >= spaceBelow;
        tooltip.style.setProperty('--hint-room', `${Math.max(0, up ? spaceAbove : spaceBelow)}px`);
        tooltip.style.bottom = up ? `${window.innerHeight - rect.top}px` : 'auto';
        tooltip.style.top = up ? 'auto' : `${rect.bottom}px`;
        tooltip.style.left = `${Math.max(margin, Math.min(left, window.innerWidth - box.width - margin))}px`;
        return;
      }
      top = rect.top - box.height - 7;
      if (top < margin) top = rect.bottom + 7;
    } else if (target.kind === 'pointer') {
      left = target.x + pointerGap;
      top = target.y + pointerGap;
      if (left + box.width + margin > window.innerWidth) left = target.x - box.width - pointerGap;
      if (top + box.height + margin > window.innerHeight) top = target.y - box.height - pointerGap;
    } else {
      left = target.rect.left;
      top = target.rect.bottom + 6;
      if (top + box.height + margin > window.innerHeight) top = target.rect.top - box.height - 6;
    }
    tooltip.style.left = `${Math.max(margin, Math.min(left, window.innerWidth - box.width - margin))}px`;
    tooltip.style.top = `${Math.max(margin, Math.min(top, window.innerHeight - box.height - margin))}px`;
  };
  const show = (element: HTMLElement, next: HelpAnchor, source: HelpSource, reason: string) => {
    if (!hasHelp) return;
    trigger.current = element;
    anchor.current = next;
    crossingGap.current = false;
    focused.current = source === 'focus';
    opening.current = { source, reason };
    closing.current = null;
    // A sibling's blur and this focus can be batched into the same render.
    setOpen(true);
    if (open) position();
  };
  const checkPointer = (event: { relatedTarget: EventTarget | null; clientX: number; clientY: number }) => {
    if (focused.current) return;
    const tooltip = ref.current;
    if (tooltip && event.relatedTarget instanceof Node) {
      if (trigger.current?.contains(event.relatedTarget) || tooltip.contains(event.relatedTarget)) {
        crossingGap.current = false;
        return;
      }
      if (avoid?.current?.contains(event.relatedTarget)
        || (deferred && trigger.current?.closest('[data-help-group]')?.contains(event.relatedTarget))) {
        // Keep tracking when crossing a sibling or the list padding, neither of
        // which owns this trigger's leave event.
        crossingGap.current = true;
        return;
      }
      const rect = tooltip.getBoundingClientRect();
      // Keep the short gap traversable at any speed without putting a pointer-catching box over neighbors.
      if (event.clientX >= rect.left - pointerGap && event.clientX <= rect.right + pointerGap
        && event.clientY >= rect.top - pointerGap && event.clientY <= rect.bottom + pointerGap) {
        crossingGap.current = true;
        return;
      }
    }
    close('pointer', 'pointer-leave');
  };
  useLayoutEffect(() => {
    if (!open || !deferred) return;
    // Cancel pending path resolution too, even when the list is already at its edge.
    const wheel = (event: WheelEvent) => {
      if (!(event.target instanceof Node && ref.current?.contains(event.target))) close('layout', 'scroll');
    };
    window.addEventListener('wheel', wheel, { capture: true, passive: true });
    return () => window.removeEventListener('wheel', wheel, true);
  }, [open, deferred]);
  useLayoutEffect(() => {
    if (!hasHelp) { setOpen(false); return; }
    const tooltip = ref.current;
    if (!open || (!tooltip && !deferred)) return;
    tooltip?.showPopover();
    position();
    const bounds = deferred && tooltip ? new ResizeObserver(position) : null;
    const source = avoid?.current ?? trigger.current;
    if (source) bounds?.observe(source);
    if (tooltip) bounds?.observe(tooltip);
    if (!deferred) window.__ACHBIT_DEBUG_UI__?.observe?.('settings.help', 'help.opened', { instanceId: id, ...opening.current });
    const resize = () => close('layout', 'resize');
    const scroll = (event: Event) => {
      if (!tooltip?.contains(event.target instanceof Node ? event.target : null)
        && !(focused.current && !tooltip && trigger.current?.matches(':focus'))) close('layout', 'scroll');
    };
    const move = (event: MouseEvent) => {
      // Keyboard focus may stay on one control while the pointer requests a different hint.
      const other = deferred && event.target instanceof Element ? event.target.closest<HTMLElement>('[data-deferred-help]') : null;
      if (other && other.dataset.deferredHelp !== id) close('pointer', 'new-trigger');
      else if (crossingGap.current) checkPointer({ relatedTarget: event.target, clientX: event.clientX, clientY: event.clientY });
    };
    const leaveDocument = (event: MouseEvent) => {
      if (event.relatedTarget === null && !focused.current) close('pointer', 'pointer-leave');
    };
    const owner = (tooltip ?? trigger.current)!.ownerDocument;
    owner.addEventListener('mousemove', move, true);
    owner.addEventListener('mouseout', leaveDocument, true);
    window.addEventListener('resize', resize);
    window.addEventListener('scroll', scroll, true);
    return () => {
      owner.removeEventListener('mousemove', move, true);
      owner.removeEventListener('mouseout', leaveDocument, true);
      window.removeEventListener('resize', resize);
      window.removeEventListener('scroll', scroll, true);
      bounds?.disconnect();
      tooltip?.hidePopover();
      if (!deferred) window.__ACHBIT_DEBUG_UI__?.observe?.('settings.help', 'help.closed',
        { instanceId: id, ...(closing.current ?? { source: 'lifecycle', reason: 'surface-removed' }) });
    };
  }, [open, hasHelp, ready, deferred, id, avoid]);
  return {
    open, ref, dismiss: () => close('lifecycle', 'surface-removed'),
    helpId: ready ? id : undefined,
    helpEvents: {
      'data-escape-layer': open && ready ? 'open' : undefined,
      'data-deferred-help': deferred ? id : undefined,
      onMouseEnter: (event: Pick<React.MouseEvent<HTMLElement>, 'currentTarget' | 'clientX' | 'clientY'>) => {
        show(event.currentTarget, { kind: 'pointer', x: event.clientX, y: event.clientY }, 'pointer', 'pointer-enter');
      },
      onMouseLeave: checkPointer,
      ...(showOnClick ? { onClick: (event: React.MouseEvent<HTMLElement>) => {
        show(event.currentTarget, { kind: 'control', rect: event.currentTarget.getBoundingClientRect() }, 'activation', 'activate');
      } } : { onPointerDown: () => close('pointer', 'trigger-press') }),
      onFocus: (event: React.FocusEvent<HTMLElement>) => {
        if (interaction?.keyboard !== false) {
          show(event.currentTarget, { kind: 'control', rect: event.target.getBoundingClientRect() }, 'focus', 'focus');
        }
      },
      onBlur: (event: React.FocusEvent<HTMLElement>) => {
        if (!event.currentTarget.contains(event.relatedTarget)) {
          focused.current = false;
          close('focus', 'focus-outside');
        }
      },
    },
    help: ready && (!deferred || open) ? <span id={id} ref={ref} role="tooltip" aria-label={label} popover="manual" data-native-overlay={deferred || undefined}
      className={`settings-help-tooltip${compact ? ' settings-help-tooltip--compact' : ''}${above ? ' settings-help-tooltip--above' : ''}${className ? ' ' + className : ''}`}
      onMouseLeave={checkPointer} onPointerDown={event => event.stopPropagation()}
      onClick={event => { event.preventDefault(); event.stopPropagation(); }}>{description}</span> : null,
  };
}
