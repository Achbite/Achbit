import { useCallback, useLayoutEffect, useRef, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { settingText, t, type UiLanguage } from '../../i18n';
import { BuiltinSprite } from './BuiltinSprite';
import { isBuiltinPet, PET_SETTING, petSize, type BuiltinPet } from './catalog';
import { bindDesktopPetMenu, type DesktopMotion, type Grab, type Reaction } from './gestures';
import { motions, skinPose, type PetBaseline } from './motion';
import { initialPetState, mountPerch } from './perch';
import type { PetTyping } from './typing';
import './composerPet.css';
import './desktopPet.css';

type Appearance = { id: BuiltinPet; size: number; language: UiLanguage; baseline: PetBaseline; activeCount: number };
type Update = { appearance: Appearance } | { sleeping: boolean } | { typing: PetTyping };
const core = window.__TAURI__?.core;
if (!core?.invoke || !core.Channel) throw new Error('pet_bridge_unavailable');
const invoke = core.invoke;
const Channel = core.Channel;
const positionKey = 'achbit:desktop-pet:position';

function readPosition() {
  try {
    const value: unknown = JSON.parse(localStorage.getItem(positionKey) ?? 'null');
    if (Array.isArray(value) && value.length === 2 && value.every(n => Number.isFinite(n) && n >= 0 && n <= 1)) return value;
  } catch { /* The native window can still be moved with storage disabled. */ }
  return null;
}

function desktopMotion(rail: HTMLElement) {
  let pending = 0;
  const move = async (grab: Grab, dropped: boolean) => {
    try {
      const position = await invoke<number[]>('achbit_pet_drag', { grab, dropped });
      if (dropped) localStorage.setItem(positionKey, JSON.stringify(position));
    } catch (error) { console.error('Pet position', error); }
  };
  const motion: DesktopMotion = {
    cancelMove() {
      cancelAnimationFrame(pending);
      pending = 0;
    },
    move(grab, dropped) {
      if (dropped) {
        motion.cancelMove();
        void move(grab, true);
      } else if (!pending) {
        pending = requestAnimationFrame(() => { pending = 0; void move(grab, false); });
      }
    },
    react(reaction: Reaction) {
      if (rail.dataset.reaction === reaction) {
        // The effect can finish before the pose. Restart it on a second tap.
        delete rail.dataset.reaction;
        void rail.offsetWidth;
      }
      rail.dataset.reaction = reaction;
    },
  };
  return motion;
}

function DesktopActor({ id, size, language, baseline, activeCount }: Appearance) {
  const rail = useRef<HTMLDivElement>(null);
  const [state, setState] = useState(initialPetState);
  useLayoutEffect(() => {
    const node = rail.current!;
    const desktop = desktopMotion(node);
    const mounted = mountPerch(node, { desktop }, id, next => {
      if (next.pose !== 'happy' && next.pose !== 'look') delete node.dataset.reaction;
      setState(next);
    });
    controls = mounted;
    return () => { controls = undefined; mounted.dispose(); };
  }, [id]);
  useLayoutEffect(() => controls?.setSize(petSize(size)), [size, id]);
  useLayoutEffect(() => controls?.setBaseline(baseline), [baseline, id]);
  const name = settingText(language, PET_SETTING)?.options?.[id] ?? id;
  const pose = state.pose === 'travel' || state.pose === 'rest' ? 'pet.desktop.' : 'pet.pose.';
  const menu = useCallback((x: number, y: number, sessionsOnly = false) => {
    void invoke('achbit_pet_menu', { sleeping: rail.current?.dataset.pose === 'sleep', anchor: [x, y], sessionsOnly })
      .catch(error => console.error('Pet menu', error));
  }, []);
  useLayoutEffect(() => bindDesktopPetMenu(rail.current!, menu), [menu]);
  return <div className="composer-pet" ref={rail} data-octopus={motions[id].octopus} data-pose={state.pose}>
    <div className="composer-pet__actor" role="button" tabIndex={0} aria-haspopup="menu"
      aria-label={name + ' · ' + t(language, pose + state.pose)}
      onKeyDown={event => {
        if (['Enter', ' ', 'ContextMenu'].includes(event.key) || event.key === 'F10' && event.shiftKey) {
          event.preventDefault(); menu(0, innerHeight);
        }
      }}>
      <div className="composer-pet__view" aria-hidden="true">
        <BuiltinSprite id={id} input={{ ...state, ...skinPose(state.pose) }} />
      </div>
      <span className="pet-heart" aria-hidden="true" />
      {state.pose === 'sleep' && <span className="composer-pet__zzz" aria-hidden="true"><i /><i /><i /></span>}
    </div>
    <span className="composer-pet__ball" aria-hidden="true" hidden />
    {activeCount > 0 && <button type="button" className="pet-activity" data-status={baseline}
      aria-haspopup="menu" aria-label={t(language, baseline === 'waiting' ? 'pet.desktop.waiting' : 'pet.desktop.active', { count: activeCount })}
      onPointerDown={event => event.preventDefault()}
      onClick={event => menu(event.clientX, event.clientY, true)}>
      <span aria-hidden="true" />{activeCount > 99 ? '99+' : activeCount}
    </button>}
  </div>;
}

let controls: ReturnType<typeof mountPerch> | undefined;
const root = createRoot(document.getElementById('root')!);
const updates = new Channel<Update>(update => {
  if ('appearance' in update) {
    if (!isBuiltinPet(update.appearance.id)) return;
    document.documentElement.lang = update.appearance.language;
    root.render(<DesktopActor key={update.appearance.id} {...update.appearance} />);
  } else if ('typing' in update) controls?.typing(update.typing);
  else controls?.setSleeping(update.sleeping);
});
const options = new URLSearchParams(location.search);
const instance = options.get('instance');
if (options.get('hover') === 'native') {
  const notify = (inside: boolean) => {
    void invoke('achbit_pet_hover', { instance, inside }).catch(error => console.error('Pet hover', error));
  };
  document.documentElement.addEventListener('pointerenter', event => { if (!event.buttons) notify(true); });
  document.documentElement.addEventListener('pointerleave', () => notify(false));
}
void invoke('achbit_pet_ready', { instance, updates, position: readPosition() }).catch(error => console.error('Pet startup', error));
