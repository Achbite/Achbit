export type Grab = [number, number];
export type Reaction = 'pat' | 'greet' | 'hop' | 'land';
export type DesktopMotion = {
  move(grab: Grab, dropped: boolean): void;
  cancelMove(): void;
  react(reaction: Reaction): void;
};

// Only a dispatched move can leave the native window straddling two displays.
// A null grab parks that window without sampling a new pointer or saving a drop.
export function desktopDrag(
  send: (grab: Grab | null, dropped: boolean) => void,
  frames: Pick<Window, 'requestAnimationFrame' | 'cancelAnimationFrame'> = window,
): Pick<DesktopMotion, 'move' | 'cancelMove'> {
  let pending: number | undefined;
  let moved = false;
  function finish() {
    if (pending !== undefined) frames.cancelAnimationFrame(pending);
    pending = undefined;
    moved = false;
  }
  return {
    cancelMove() {
      if (moved) send(null, false);
      finish();
    },
    move(grab, dropped) {
      if (dropped) {
        finish();
        send(grab, true);
      } else if (pending === undefined) {
        pending = frames.requestAnimationFrame(() => {
          pending = undefined;
          moved = true;
          send(grab, false);
        });
      }
    },
  };
}

type Actions = {
  scratch(holding: boolean): void;
  travel(direction: number): void;
  drop(cancelled: boolean): void;
  tap(reaction: Reaction | 'play'): void;
};

export function tapReaction(count: number, heightFraction: number): Reaction | 'play' {
  if (count === 2) return 'play';
  if (heightFraction < .42) return 'pat';
  if (heightFraction > .68) return 'hop';
  return 'greet';
}

// WebKit can request a context menu on mouse-down. Opening AppKit's menu
// then consumes the release, so the next drag arrives without a pointerdown.
export function bindDesktopPetMenu(rail: HTMLElement, open: (x: number, y: number) => void) {
  const controller = new AbortController();
  const { signal } = controller;
  let press: { id: number; anchor?: [number, number] } | undefined;
  rail.addEventListener('pointerdown', event => {
    if (event.button !== 2 && !event.ctrlKey) return;
    rail.setPointerCapture(event.pointerId);
    press = { id: event.pointerId };
  }, { signal });
  rail.addEventListener('contextmenu', event => {
    event.preventDefault();
    if (press) press.anchor = [event.clientX, event.clientY];
    else open(event.clientX, event.clientY);
  }, { signal });
  const finish = (event: PointerEvent) => {
    if (event.pointerId !== press?.id) return;
    const { anchor } = press;
    press = undefined;
    if (event.type === 'pointerup' && anchor) open(...anchor);
  };
  rail.addEventListener('pointerup', finish, { signal });
  rail.addEventListener('pointercancel', finish, { signal });
  rail.addEventListener('lostpointercapture', finish, { signal });
  return () => controller.abort();
}

// Client coordinates move with a floating window. Measure intent in screen
// coordinates and keep the initial grab offset fixed for the whole gesture.
export function bindPetGestures(actor: HTMLElement, signal: AbortSignal, actions: Actions, desktop?: DesktopMotion) {
  let press: { start: PointerEvent; mode: 'pressed' | 'holding' | 'dragging'; lastX: number } | null = null;
  let consumed = false;
  let hold: ReturnType<typeof setTimeout> | undefined;

  function end(cancelled = false) {
    if (!press) return;
    clearTimeout(hold);
    const { mode, start } = press;
    press = null;
    consumed = cancelled || mode !== 'pressed';
    if (actor.hasPointerCapture(start.pointerId)) actor.releasePointerCapture(start.pointerId);
    if (mode === 'holding') actions.scratch(false);
    if (mode === 'dragging' && desktop) {
      if (cancelled) desktop.cancelMove();
      else desktop.move([start.clientX, start.clientY], true);
      actions.drop(cancelled);
    }
  }
  actor.addEventListener('pointerdown', event => {
    if (event.button === 2 || event.ctrlKey) { event.preventDefault(); end(true); return; }
    if (event.button !== 0 || !event.isPrimary) return;
    event.preventDefault();
    end(true);
    consumed = false;
    press = { start: event, mode: 'pressed', lastX: event.screenX };
    actor.setPointerCapture(event.pointerId);
    hold = setTimeout(() => {
      if (press?.mode !== 'pressed') return;
      press.mode = 'holding';
      actions.scratch(true);
    }, 470);
  }, { signal });
  actor.addEventListener('pointermove', event => {
    if (!press || press.start.pointerId !== event.pointerId) return;
    const { start, mode } = press;
    if (!desktop) {
      if (mode === 'pressed' && Math.hypot(event.clientX - start.clientX, event.clientY - start.clientY) > 12) end(true);
      return;
    }
    if (mode !== 'dragging' && Math.hypot(event.screenX - start.screenX, event.screenY - start.screenY) < 4) return;
    clearTimeout(hold);
    press.mode = 'dragging';
    actions.travel(Math.sign(event.screenX - press.lastX));
    press.lastX = event.screenX;
    desktop.move([start.clientX, start.clientY], false);
  }, { signal });
  actor.addEventListener('pointerup', event => { if (press?.start.pointerId === event.pointerId) end(); }, { signal });
  const cancel = () => end(true);
  actor.addEventListener('pointercancel', cancel, { signal });
  actor.addEventListener('lostpointercapture', cancel, { signal });
  actor.addEventListener('click', event => {
    if (consumed || event.button !== 0 || event.ctrlKey || event.detail > 2) return;
    const rect = actor.getBoundingClientRect();
    actions.tap(tapReaction(event.detail, desktop ? (event.clientY - rect.top) / rect.height : .5));
  }, { signal });
  return { cancel, pressed: () => !!press };
}
