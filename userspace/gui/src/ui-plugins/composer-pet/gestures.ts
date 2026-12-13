export type Grab = [number, number];
export type Reaction = 'pat' | 'greet' | 'hop' | 'land';
export type DesktopMotion = {
  move(grab: Grab, dropped: boolean): void;
  cancelMove(): void;
  react(reaction: Reaction): void;
};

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
