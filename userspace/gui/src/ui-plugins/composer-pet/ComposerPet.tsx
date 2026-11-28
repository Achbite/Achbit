import { memo, useEffect, useMemo, useRef, useState, type RefObject } from 'react';
import { settingText, t, type UiLanguage } from '../../i18n';
import { useSettingsStore } from '../../state/settingsStore';
import { UiPluginSlotView, useDisplayTheme, useUiPlugins } from '../UiPlugins';
import type { ComposerPetInput } from '../types';
import { installedPets, isBuiltinPet, PET_SETTING, type BuiltinPet } from './catalog';
import { atlasCell } from './motion';
import { initialPetState, mountPerch } from './perch';
import './composerPet.css';

const sheets = import.meta.glob<string>('./sprites/*.png', { eager: true, query: '?url', import: 'default' });
type PerchProps = { editor: RefObject<HTMLDivElement | null>; language: UiLanguage };
function BuiltinSprite({ id, input }: { id: BuiltinPet; input: ComposerPetInput }) {
  const cell = atlasCell(id, input.pose, input.frame);
  const url = sheets['./sprites/' + id + (cell.sheet === 'play' ? '-play' : '') + '.png'];
  return <span className="composer-pet__sprite" style={{
    backgroundImage: 'url("' + url + '")', backgroundSize: cell.cols * 100 + '% ' + cell.rows * 100 + '%',
    backgroundPosition: cell.col * 100 / (cell.cols - 1) + '% ' + cell.row * 100 / (cell.rows - 1) + '%',
    transform: input.facing === 'right' ? 'scaleX(-1)' : undefined,
  }} />;
}

function Perch({ editor, language, id, name, path }: PerchProps & { id?: BuiltinPet; name: string; path?: string }) {
  const rail = useRef<HTMLDivElement>(null);
  const [state, setState] = useState(initialPetState);
  const theme = useDisplayTheme();
  const input = useMemo<ComposerPetInput>(() => ({ kind: 'composer.pet', ...state, locale: language, theme }), [state, language, theme]);
  useEffect(() => {
    if (rail.current && editor.current) return mountPerch(rail.current, editor.current, id ?? 'custom', setState);
  }, [editor, id]);
  return <div className="composer-pet" ref={rail} data-pose={state.pose}>
    <div className="composer-pet__actor" role="img" aria-label={name + ' · ' + t(language, 'pet.pose.' + state.pose)}>
      <div className="composer-pet__view" aria-hidden="true">
        {id ? <BuiltinSprite id={id} input={input} /> :
          <UiPluginSlotView slot="composer.pet" pluginPath={path} input={input}>{null}</UiPluginSlotView>}
      </div>
      {state.pose === 'sleep' && <span className="composer-pet__zzz" aria-hidden="true"><i /><i /><i /></span>}
    </div>
    <span className="composer-pet__ball" aria-hidden="true" hidden />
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
