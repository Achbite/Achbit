import { createContext, useContext } from 'react';

const controls = 'button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), a[href], summary, [tabindex="0"]';
const actions = 'button, summary, a[href], [role="button"], [role="tab"]';

export function isInteractionAction(element: HTMLElement) {
  return element.matches(actions);
}

function isTextEditor(element: Element | null) {
  return element instanceof HTMLElement && (element.isContentEditable || element.matches('textarea')
    || (element.matches('input') && !element.matches('[type="radio"], [type="range"], [type="checkbox"]')));
}

export interface FocusReturn {
  target: HTMLElement | null;
  previous: Element | null;
}

export function captureFocusReturn(target?: HTMLElement | null): FocusReturn {
  const previous = document.activeElement;
  return { target: target ?? (previous instanceof HTMLElement ? previous : null), previous };
}

export function finishPointerFocus(element: HTMLElement, pointer: boolean) {
  if (pointer && element.ownerDocument.activeElement === element) element.blur();
}

/** Do not take focus back from a control the user reached while an editor was closing. */
export function returnInteractionFocus(origin: FocusReturn, keyboard: boolean) {
  const active = document.activeElement;
  if (active !== document.body && active !== origin.previous && active !== origin.target && active?.isConnected) return;
  if (keyboard) {
    if (origin.target?.isConnected && !origin.target.matches(':disabled')) origin.target.focus({ preventScroll: true });
  } else if (active instanceof HTMLElement) {
    finishPointerFocus(active, true);
  }
}

/** One interaction policy for controls, search targets and portalled editors. */
export function createInteractionFocus() {
  let keyboard = true;
  let pointerTarget: HTMLElement | null = null;
  let revealed: HTMLElement | null = null;
  const clearReveal = () => {
    revealed?.removeAttribute('data-settings-revealed');
    revealed = null;
  };
  return {
    get keyboard() { return keyboard; },
    pointerDown(target: EventTarget | null) {
      keyboard = false;
      pointerTarget = target instanceof Element ? target.closest<HTMLElement>(controls) : null;
      clearReveal();
    },
    keyDown(key: string) {
      if (['Shift', 'Control', 'Alt', 'Meta'].includes(key)) return;
      clearReveal();
      // Dismissing a pointer-opened layer is not keyboard navigation.
      if (key === 'Escape') return;
      keyboard = true;
      pointerTarget = null;
    },
    capture(target?: HTMLElement | null) {
      return captureFocusReturn(target ?? (keyboard ? null : pointerTarget));
    },
    restore(origin: FocusReturn) { returnInteractionFocus(origin, keyboard); },
    reveal(element: HTMLElement) {
      clearReveal();
      revealed = element;
      element.setAttribute('data-settings-revealed', '');
      element.scrollIntoView({ block: 'center' });
      // Search location is visual state. Only keyboard navigation transfers focus.
      if (keyboard) (element.matches(controls) ? element : element.querySelector<HTMLElement>(controls) ?? element).focus({ preventScroll: true });
    },
    clearReveal,
  };
}

/** Capture at the document so portals and a focused body share the same policy. */
export function installInteractionFocus(owner: Document, interaction: ReturnType<typeof createInteractionFocus>) {
  // Focus can also move on mount, on dialog dismissal and on a pointer click
  // in an editor. None of those asks for keyboard navigation feedback.
  owner.body.setAttribute('data-quiet-focus', '');
  let frame: number | null = null;
  const cancelFocusFrame = () => {
    if (frame !== null) owner.defaultView?.cancelAnimationFrame(frame);
    frame = null;
  };
  // Mouse movement can retire keyboard hints after Escape without blurring
  // the real focus target or changing how an open layer will restore it.
  let readingPointer = false;
  const mouseInput = (event: PointerEvent) => {
    if (readingPointer || event.pointerType !== 'mouse') return;
    readingPointer = true;
    owner.body.setAttribute('data-reading-pointer', '');
  };
  const clearReadingPointer = () => {
    if (!readingPointer) return;
    readingPointer = false;
    owner.body.removeAttribute('data-reading-pointer');
  };
  const pointerDown = (event: PointerEvent) => {
    cancelFocusFrame();
    mouseInput(event);
    owner.body.setAttribute('data-quiet-focus', '');
    interaction.pointerDown(event.target);
    const active = owner.activeElement;
    if (!(active instanceof HTMLElement) || !isInteractionAction(active)
      || !(event.target instanceof Element) || active.contains(event.target)) return;
    // Let native focus transfer run first. Blank-space selection protection can cancel it.
    // Only release the old action if it still owns focus; editors and newer focus are untouched.
    frame = owner.defaultView?.requestAnimationFrame(() => {
      frame = null;
      if (!interaction.keyboard) finishPointerFocus(active, true);
    }) ?? null;
  };
  const keyDown = (event: KeyboardEvent) => {
    cancelFocusFrame();
    if (event.isComposing || event.keyCode === 229) return;
    interaction.keyDown(event.key);
    if (interaction.keyboard) clearReadingPointer();
    const active = owner.activeElement;
    const arrow = event.key.startsWith('Arrow');
    const controlKey = arrow || ['Enter', ' ', 'Home', 'End', 'PageUp', 'PageDown'].includes(event.key);
    if (event.key === 'Tab' || (controlKey && !isTextEditor(active))) {
      owner.body.removeAttribute('data-quiet-focus');
    } else if (arrow && owner.body.hasAttribute('data-quiet-focus')) {
      // A search field can handle an arrow by focusing a result after document capture.
      // Check before paint; moving the caret or just dismissing the field stays quiet.
      frame = owner.defaultView?.requestAnimationFrame(() => {
        frame = null;
        const next = owner.activeElement;
        if (event.defaultPrevented && next && next !== active && next !== owner.body) {
          owner.body.removeAttribute('data-quiet-focus');
        }
      }) ?? null;
    }
    if (event.key !== 'Escape' || interaction.keyboard || !(active instanceof HTMLElement)
      || !isInteractionAction(active)) return;
    // Let the layer handle Escape before releasing a surviving pointer trigger.
    // Editing controls and genuine keyboard focus keep their normal lifetime.
    frame = owner.defaultView?.requestAnimationFrame(() => {
      frame = null;
      if (!interaction.keyboard) finishPointerFocus(active, true);
    }) ?? null;
  };
  owner.addEventListener('pointermove', mouseInput, true);
  owner.addEventListener('pointerdown', pointerDown, true);
  owner.addEventListener('keydown', keyDown, true);
  return () => {
    owner.removeEventListener('pointermove', mouseInput, true);
    clearReadingPointer();
    owner.body.removeAttribute('data-quiet-focus');
    owner.removeEventListener('pointerdown', pointerDown, true);
    owner.removeEventListener('keydown', keyDown, true);
    cancelFocusFrame();
    interaction.clearReveal();
  };
}

/** Return from a closing layer without taking focus from another control. */
export function returnFocusTo(target: HTMLElement | null | undefined, interaction: ReturnType<typeof createInteractionFocus> | null, closing: HTMLElement | null | undefined) {
  if (!target) return;
  const active = document.activeElement;
  returnInteractionFocus({ target, previous: active && closing?.contains(active) ? active : null }, interaction?.keyboard ?? true);
}

/** Pointer-opened panels own neutral focus; only keyboard intent selects a control. */
export function focusOpenedPanel(panel: HTMLElement, preferred: HTMLElement | null, interaction: ReturnType<typeof createInteractionFocus> | null) {
  const target = interaction?.keyboard && preferred && !preferred.matches(':disabled') ? preferred : panel;
  // WebKit can draw a native ring on the whole programmatically focused panel.
  if (interaction?.keyboard) panel.removeAttribute('data-neutral-focus');
  else panel.setAttribute('data-neutral-focus', '');
  target.focus({ preventScroll: true });
}

export const InteractionFocusContext = createContext<ReturnType<typeof createInteractionFocus> | null>(null);
export const useInteractionFocus = () => useContext(InteractionFocusContext);


/** A content viewer starts at its scrollable content, not an unrelated toolbar action. */
export function showContentDialog(dialog: HTMLDialogElement, content: HTMLElement | null) {
  dialog.showModal();
  // Scrollable viewers remain in the tab order after their initial focus.
  content?.setAttribute('data-viewer-focus', '');
  content?.focus({ preventScroll: true });
}
