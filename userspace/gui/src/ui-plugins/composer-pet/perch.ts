import type { ComposerPetInput } from '../types';
import { activityBeat, ballPosition, clamp, motions, poseFrame, type PerchPose, type PetBaseline, type PetMotionId } from './motion';

export type PetState = Pick<ComposerPetInput, 'frame' | 'facing' | 'reducedMotion'> & { pose: PerchPose };
export const initialPetState: PetState = { pose: 'rest', frame: 0, facing: 'left', reducedMotion: false };

const perchPositionKey = 'achbit:composer-pet:position';
let windowPosition = .96;

function readPerchPosition() {
  try {
    const stored: unknown = JSON.parse(window.localStorage.getItem(perchPositionKey) ?? 'null');
    if (typeof stored === 'number' && Number.isFinite(stored) && stored >= 0 && stored <= 1) return stored;
  } catch { /* A storage-disabled window still remembers skin changes. */ }
  return windowPosition;
}

export function mountPerch(rail: HTMLElement, editor: HTMLElement, id: PetMotionId, show: (state: PetState) => void) {
  const callArea = rail.querySelector<HTMLElement>('.composer-pet__call-area')!;
  const actor = rail.querySelector<HTMLElement>('.composer-pet__actor')!;
  const ball = rail.querySelector<HTMLElement>('.composer-pet__ball')!;
  const controller = new AbortController();
  const { signal } = controller;
  const media = window.matchMedia('(prefers-reduced-motion: reduce)');
  const motion = motions[id];
  const now = () => performance.now();
  let width = 0, trackLeft = 0, trackWidth = 1;
  let position = readPerchPosition(), from = position, target = position, facing = -1;
  let savedPosition = position;
  let baseline: PetBaseline = 'rest';
  let pose: PerchPose = baseline, entered = now(), activity = entered, scratchEnds = 0;
  let composing = false;
  let typingHand = 1, lastStroke = -Infinity;
  const contactMs = 125;
  const typingLinger = motion.octopus ? 720 : 1900;
  let pinnedSleep = false, visible = true, disposed = false;
  let clock: ReturnType<typeof setTimeout> | undefined, hold: ReturnType<typeof setTimeout> | undefined;
  let callPress: PointerEvent | undefined;
  let press: { id: number; x: number; y: number } | null = null, consumed = false;
  let previous: PetState | undefined;
  const xAt = (fraction: number) => Math.round((trackLeft + fraction * trackWidth) / 2) * 2;
  function savePosition() {
    if (position === savedPosition) return;
    savedPosition = windowPosition = position;
    try { window.localStorage.setItem(perchPositionKey, JSON.stringify(position)); }
    catch { /* Keep the current position for the lifetime of this window. */ }
  }
  function setPose(next: PerchPose, at: number) {
    if (pose === 'travel' && next !== 'travel') savePosition();
    pose = next;
    entered = at;
  }

  function draw() {
    clearTimeout(clock);
    if (disposed || !visible || document.hidden || !width) return;
    const at = now(), reduced = media.matches;
    const age = at - entered;
    if (pose === 'travel') {
      const distance = Math.abs(target - from) * trackWidth;
      const progress = reduced || distance === 0 ? 1 : Math.min(1, age * motion.speed / 1000 / distance);
      position = from + (target - from) * progress;
      if (progress === 1 && (!reduced || age >= 450)) setPose(composing ? 'alert' : baseline, at);
    } else if (pose === 'happy' && at - activity >= 1900 || pose === 'alert' && !composing && at - activity >= typingLinger
      || pose === 'look' && age >= motion.look || pose === 'scratch' && at >= scratchEnds
      || pose === 'play' && age >= motion.play) setPose(composing ? 'alert' : baseline, at);
    if (pose === 'rest' && at - entered >= 9000) setPose('sleep', at);

    const ms = at - entered, x = xAt(position);
    let frame = poseFrame(id, pose, ms, reduced);
    if (motion.octopus && pose === 'alert') frame = reduced ? 0 : at < lastStroke + contactMs ? typingHand : 2;
    const lift = !reduced && pose === 'travel' && frame === 1 ? (id === 'huajuan' ? 4 : id === 'ahuang' ? 2 : 0) : 0;
    actor.style.left = x + 'px';
    actor.style.bottom = lift + 'px';
    ball.hidden = pose !== 'play';
    if (!ball.hidden) {
      const point = ballPosition(id, ms, reduced, x, width, facing);
      ball.style.left = Math.round(point.x / 2) * 2 - 5 + 'px';
      ball.style.bottom = Math.round(point.y / 2) * 2 - 5 + 'px';
    }
    const next: PetState = { pose, frame, facing: facing === -1 ? 'left' : 'right', reducedMotion: reduced };
    if (!previous || previous.pose !== pose || previous.frame !== frame || previous.facing !== next.facing || previous.reducedMotion !== reduced) {
      previous = next;
      show(next);
    }
    let delay = 55;
    if (pose === 'working' || pose === 'waiting') {
      if (reduced) return;
      const beat = activityBeat(id, pose);
      delay = beat - ms % beat;
    } else if (pose === 'rest') {
      const blink = ms % 3100;
      delay = Math.min(9000 - ms, reduced ? Infinity : (blink < 2920 ? 2920 : 3100) - blink);
    } else if (pose === 'sleep') {
      if (reduced) return;
      delay = 1050 - ms % 1050;
    } else if (motion.octopus && pose === 'alert') {
      const contactLeft = lastStroke + contactMs - at;
      if (!reduced && contactLeft > 0) delay = contactLeft;
      else if (composing) return;
      else delay = activity + typingLinger - at;
    } else if (reduced) {
      if (pose === 'scratch' && !Number.isFinite(scratchEnds) || pose === 'alert' && composing) return;
      const end = pose === 'scratch' ? scratchEnds : pose === 'play' ? entered + motion.play
        : pose === 'look' ? entered + motion.look : pose === 'travel' ? entered + 450 : activity + 1900;
      delay = end - at;
    }
    clock = setTimeout(draw, Math.max(16, delay));
  }
  function act(next: PerchPose, restart = true) {
    activity = now();
    pinnedSleep = next === 'sleep';
    if (pose !== next || restart) setPose(next, activity);
    draw();
  }
  function clearPress(cancelled = false) {
    clearTimeout(hold);
    if (!press) return;
    const pointerId = press.id;
    press = null;
    if (cancelled) consumed = true;
    if (actor.hasPointerCapture(pointerId)) actor.releasePointerCapture(pointerId);
    if (pose === 'scratch') { activity = now(); scratchEnds = activity + 720; draw(); }
  }
  actor.addEventListener('pointerdown', event => {
    // Keep the draft's caret on a secondary press too. contextmenu arrives after native focus changes.
    if (event.button === 2 || event.ctrlKey) { event.preventDefault(); clearPress(true); return; }
    if (event.button !== 0 || !event.isPrimary) return;
    event.preventDefault();
    clearPress(); consumed = false;
    press = { id: event.pointerId, x: event.clientX, y: event.clientY };
    actor.setPointerCapture(event.pointerId);
    hold = setTimeout(() => { consumed = true; scratchEnds = Infinity; act('scratch'); }, 470);
  }, { signal });
  actor.addEventListener('pointermove', event => {
    if (press && !consumed && press.id === event.pointerId && Math.hypot(event.clientX - press.x, event.clientY - press.y) > 12) clearPress(true);
  }, { signal });
  actor.addEventListener('pointerup', event => { if (press?.id === event.pointerId) clearPress(); }, { signal });
  actor.addEventListener('pointercancel', () => clearPress(true), { signal });
  actor.addEventListener('lostpointercapture', () => clearPress(true), { signal });
  actor.addEventListener('click', event => {
    if (event.button !== 0 || event.ctrlKey || consumed) return;
    if (event.detail === 2) {
      facing = position >= .5 ? -1 : 1;
      act('play');
    } else if (event.detail <= 1) act('happy');
  }, { signal });
  const follow = (event: PointerEvent) => {
    if (!visible || event.pointerType === 'touch' || event.buttons || press || pinnedSleep
      || !(pose === 'rest' || pose === 'look' || pose === 'sleep')) return;
    // The workbench can mount the composer in a detached slot before placing it beside the transcript.
    const conversation = editor.closest('.local-agent') ?? editor.parentElement;
    if (!(event.target instanceof Node) || !conversation?.contains(event.target)) return;
    const rect = rail.getBoundingClientRect();
    const above = rect.bottom - event.clientY;
    if (!rect.width || above < 0 || above > 45) return;
    const delta = (event.clientX - rect.left) * width / rect.width - xAt(position);
    if (Math.abs(delta) < 4 || Math.abs(delta) > Math.min(135, width * .43)) return;
    const direction = delta < 0 ? -1 : 1;
    if (pose !== 'look' || facing !== direction) { facing = direction; act('look'); }
  };
  rail.ownerDocument.addEventListener('pointermove', follow, { signal, passive: true });
  function callOver(clientX: number) {
    const rect = rail.getBoundingClientRect();
    if (!rect.width) return;
    const x = (clientX - rect.left) * width / rect.width;
    from = position;
    target = clamp((x - trackLeft) / trackWidth, 0, 1);
    if (Math.abs(xAt(target) - xAt(from)) <= 2) { act('happy'); return; }
    facing = target > from ? 1 : -1;
    act('travel');
  }
  const plainMouse = (event: PointerEvent) => event.pointerType === 'mouse' && event.isPrimary && event.button === 0
    && !event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey;
  const withinClick = (event: PointerEvent) => callPress?.pointerId === event.pointerId
    && Math.hypot(event.clientX - callPress.clientX, event.clientY - callPress.clientY) <= 5;
  callArea.addEventListener('pointerdown', event => {
    callPress = plainMouse(event) ? event : undefined;
    if (callPress) event.preventDefault(); // Keep the current draft focus and selection.
  }, { signal });
  callArea.addEventListener('pointermove', event => {
    if (event.pointerType !== 'mouse') return;
    callArea.style.setProperty('--call-x', Math.round(event.offsetX / 2) * 2 + 'px');
    if (callPress && !withinClick(event)) callPress = undefined;
  }, { signal, passive: true });
  const cancelCall = () => { callPress = undefined; };
  callArea.addEventListener('pointerleave', cancelCall, { signal });
  callArea.addEventListener('pointercancel', cancelCall, { signal });
  callArea.addEventListener('pointerup', event => {
    if (plainMouse(event) && withinClick(event)) callOver(event.clientX);
    cancelCall();
  }, { signal });
  function respondToTyping(event: Event) {
    if (!(event.target instanceof HTMLTextAreaElement)) return;
    if (pose === 'travel' || pose === 'play' || pose === 'scratch') return;
    const at = now();
    if (motion.octopus && (pose !== 'alert' || at - lastStroke >= contactMs / 2)) {
      typingHand = 1 - typingHand;
      lastStroke = at;
    }
    act('alert', false);
  }
  editor.addEventListener('input', respondToTyping, { signal });
  editor.addEventListener('compositionstart', event => {
    composing = true; respondToTyping(event);
  }, { signal });
  const endComposition = (event: Event) => {
    if (!composing) return;
    composing = false;
    if (event.type === 'compositionend') respondToTyping(event);
    else draw();
  };
  editor.addEventListener('compositionend', endComposition, { signal });
  editor.addEventListener('focusout', endComposition, { signal });
  function syncVisibility() {
    if (!visible || document.hidden) { savePosition(); clearPress(true); }
    draw();
  }
  window.addEventListener('pagehide', savePosition, { signal });
  window.addEventListener('blur', () => clearPress(true), { signal });
  document.addEventListener('visibilitychange', syncVisibility, { signal });
  media.addEventListener('change', draw, { signal });
  function measure() {
    width = rail.clientWidth;
    trackLeft = callArea.offsetLeft;
    trackWidth = Math.max(1, callArea.clientWidth);
    draw();
    if (width) rail.dataset.positioned = 'true';
  }
  const resize = new ResizeObserver(measure);
  resize.observe(rail);
  const intersection = new IntersectionObserver(([entry]) => { visible = entry.isIntersecting; syncVisibility(); });
  intersection.observe(actor);
  measure();
  return {
    setBaseline(next: PetBaseline) {
      if (baseline === next) return;
      baseline = next;
      pinnedSleep = false;
      if (pose === 'rest' || pose === 'sleep' || pose === 'working' || pose === 'waiting') setPose(next, now());
      draw();
    },
    setSleeping(sleeping: boolean) {
      if (sleeping && baseline !== 'rest') return;
      clearPress(true); act(sleeping ? 'sleep' : 'happy');
    },
    dispose() {
      savePosition();
      disposed = true; controller.abort(); clearPress(true); clearTimeout(clock); clearTimeout(hold);
      resize.disconnect(); intersection.disconnect();
    },
  };
}
