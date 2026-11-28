import { memo, useEffect, useId, useMemo, useRef, useState, type RefObject } from 'react';
import { settingText, t, type UiLanguage } from '../../i18n';
import { useSettingsStore } from '../../state/settingsStore';
import { UiPluginSlotView, useDisplayTheme, useUiPlugins } from '../UiPlugins';
import type { ComposerPetInput } from '../types';
import { installedPets, isBuiltinPet, PET_SETTING, type BuiltinPet } from './catalog';
import { atlasCell, motions, skinPose, type PetBaseline } from './motion';
import { initialPetState, mountPerch } from './perch';
import { PetMenu, type PetMenuPosition } from './PetMenu';
import './composerPet.css';

const sheets = import.meta.glob<string>('./sprites/*.png', { eager: true, query: '?url', import: 'default' });
type PerchProps = { editor: RefObject<HTMLDivElement | null>; language: UiLanguage; baseline: PetBaseline };
function BuiltinSprite({ id, input }: { id: BuiltinPet; input: ComposerPetInput }) {
  const cell = atlasCell(id, input.pose, input.frame, input.activity);
  const url = sheets['./sprites/' + id + (cell.sheet === 'base' ? '' : '-' + cell.sheet) + '.png'];
  return <span className="composer-pet__sprite" style={{
    backgroundImage: 'url("' + url + '")', backgroundSize: cell.cols * 100 + '% ' + cell.rows * 100 + '%',
    backgroundPosition: cell.col * 100 / (cell.cols - 1) + '% ' + (cell.rows === 1 ? 0 : cell.row * 100 / (cell.rows - 1)) + '%',
    transform: input.facing === 'right' ? 'scaleX(-1)' : undefined,
  }} />;
}

function Perch({ editor, language, baseline, id, name, path }: PerchProps & { id?: BuiltinPet; name: string; path?: string }) {
  const rail = useRef<HTMLDivElement>(null);
  const actor = useRef<HTMLDivElement>(null);
  const controls = useRef<ReturnType<typeof mountPerch> | null>(null);
  const menuId = useId();
  const [menu, setMenu] = useState<PetMenuPosition | null>(null);
  const [state, setState] = useState<typeof initialPetState>(() => ({ ...initialPetState, pose: baseline }));
  const theme = useDisplayTheme();
  const input = useMemo<ComposerPetInput>(() => ({ kind: 'composer.pet', ...state, ...skinPose(state.pose), locale: language, theme }), [state, language, theme]);
  // The editor is the rail's following sibling. Its ref is attached after the rail's layout effects.
  useEffect(() => {
    if (!rail.current || !editor.current) return;
    const mounted = mountPerch(rail.current, editor.current, id ?? 'custom', setState);
    controls.current = mounted;
    return () => { controls.current = null; mounted.dispose(); };
  }, [editor, id]);
  useEffect(() => { controls.current?.setBaseline(baseline); }, [baseline, editor, id]);
  const openMenu = (x: number, y: number) => {
    const active = document.activeElement;
    const origin = active instanceof HTMLElement ? active : null;
    // Repositioning an open menu keeps the original draft or keyboard trigger as its return target.
    setMenu(current => ({ x, y, origin: current ? current.origin : origin }));
  };
  return <div className="composer-pet" ref={rail} data-octopus={id && motions[id].octopus || undefined} data-pose={state.pose}>
    <span className="composer-pet__call-area" aria-hidden="true" />
    <div ref={actor} className="composer-pet__actor" role="button" tabIndex={0}
      aria-label={name + ' · ' + t(language, 'pet.pose.' + state.pose)} aria-haspopup="menu" aria-expanded={!!menu}
      aria-controls={menu ? menuId : undefined}
      onContextMenu={event => { event.preventDefault(); event.stopPropagation(); openMenu(event.clientX, event.clientY); }}
      onKeyDown={event => {
        if (event.key !== 'ContextMenu' && !(event.key === 'F10' && event.shiftKey) && event.key !== 'Enter' && event.key !== ' ') return;
        event.preventDefault(); event.stopPropagation();
        const rect = event.currentTarget.getBoundingClientRect();
        openMenu(rect.left, rect.bottom);
      }}>
      <div className="composer-pet__view" aria-hidden="true">
        {id ? <BuiltinSprite id={id} input={input} /> :
          <UiPluginSlotView slot="composer.pet" pluginPath={path} input={input}>{null}</UiPluginSlotView>}
      </div>
      {state.pose === 'sleep' && <span className="composer-pet__zzz" aria-hidden="true"><i /><i /><i /></span>}
    </div>
    <span className="composer-pet__ball" aria-hidden="true" hidden />
    {menu && <PetMenu id={menuId} position={menu} anchor={actor} language={language} sleeping={state.pose === 'sleep'} canSleep={baseline === 'rest'}
      onSleep={sleep => controls.current?.setSleeping(sleep)} onClose={() => setMenu(null)} />}
  </div>;
}
function InstalledPet({ value, ...props }: PerchProps & { value: string }) {
  const { entries } = useUiPlugins();
  const selected = installedPets(entries).find(pet => pet.value === value);
  return selected ? <Perch {...props} path={selected.path} name={selected.name} /> : null;
}
export const ComposerPet = memo(function ComposerPet(props: PerchProps) {
  const selected = useSettingsStore(state => state.effectiveSettings[PET_SETTING]);
  if (isBuiltinPet(selected)) {
    const name = settingText(props.language, PET_SETTING)?.options?.[selected] ?? selected;
    return <Perch key={selected} {...props} id={selected} name={name} />;
  }
  if (typeof selected === 'string' && selected.startsWith('plugin:')) return <InstalledPet key={selected} {...props} value={selected} />;
  return null;
});
