import React, { useLayoutEffect, useRef } from 'react';
import { createPortal } from 'react-dom';
import './modalDialog.css';
import { captureFocusReturn, focusOpenedPanel, returnInteractionFocus, useInteractionFocus } from '../components/shared/interactionFocus';

/** The native top layer owns focus containment, nested dialogs and background inertness. */
export default function ModalDialog({ children, onClose, initialFocusRef, returnFocusRef, busy = false, className = '', ...label }: {
  children: React.ReactNode;
  onClose: () => void;
  initialFocusRef?: React.RefObject<HTMLElement | null>;
  returnFocusRef?: React.RefObject<HTMLElement | null>;
  busy?: boolean;
  className?: string;
  'aria-label'?: string;
  'aria-labelledby'?: string;
}) {
  const interaction = useInteractionFocus();
  // Capture before children with autoFocus mount, including mouse triggers on macOS.
  const origin = useRef(interaction ? interaction.capture(returnFocusRef?.current) : captureFocusReturn(returnFocusRef?.current));
  const ref = useRef<HTMLDialogElement>(null);
  const state = useRef({ onClose, busy });
  state.current = { onClose, busy };
  useLayoutEffect(() => {
    const dialog = ref.current!;
    dialog.showModal();
    // Child refs are attached before the layout effect. A closed dialog cannot receive focus.
    const field = initialFocusRef?.current;
    if (field && dialog.contains(field)) field.focus({ preventScroll: true });
    const active = dialog.ownerDocument.activeElement;
    if (active !== field && interaction?.keyboard === false && active instanceof HTMLElement
      && active.matches('button, summary, a[href], select, input[type="checkbox"], input[type="radio"], input[type="range"], [role="button"], [role="tab"]')) {
      focusOpenedPanel(dialog, null, interaction);
    }
    return () => {
      dialog.close();
      // A removed menu item cannot receive native focus. The old button may still be
      // active inside the closing dialog until React unmounts the portal.
      const remaining = dialog.ownerDocument.activeElement;
      if (remaining instanceof HTMLElement && dialog.contains(remaining)) remaining.blur();
      if (interaction) interaction.restore(origin.current);
      else returnInteractionFocus(origin.current, true);
    };
  }, []);
  // Only a primary press and release on the backdrop may dismiss the dialog.
  const backdropPointer = useRef<number | null>(null);
  const dismiss = () => { if (!state.current.busy) state.current.onClose(); };
  return createPortal(<dialog ref={ref} {...label} className={`app-modal ${className}`} aria-modal="true" tabIndex={-1}
    onCancel={(event) => { event.preventDefault(); event.stopPropagation(); dismiss(); }}
    onKeyDown={(event) => { event.stopPropagation(); }}
    onPointerDown={event => {
      backdropPointer.current = !busy && event.isPrimary && event.button === 0
        && event.target === event.currentTarget ? event.pointerId : null;
    }}
    onPointerCancel={() => { backdropPointer.current = null; }}
    onPointerUp={event => {
      if (event.pointerId !== backdropPointer.current || event.target !== event.currentTarget || event.button !== 0) {
        backdropPointer.current = null;
      }
    }}
    onClick={event => {
      const outside = backdropPointer.current !== null && event.button === 0 && event.target === event.currentTarget;
      backdropPointer.current = null;
      if (outside) dismiss();
    }}>
    {children}
  </dialog>, document.body);
}
