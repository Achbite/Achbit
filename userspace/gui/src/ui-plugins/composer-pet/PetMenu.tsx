import { useLayoutEffect, useRef, useState, type RefObject } from 'react';
import { settingText, t, type UiLanguage } from '../../i18n';
import { useSettingsStore } from '../../state/settingsStore';
import { Button, ContextMenu, UiIcon } from '../../ui-components';
import { useUiPlugins } from '../UiPlugins';
import { BUILTIN_PETS, installedPets, PET_SETTING } from './catalog';

export interface PetMenuPosition { x: number; y: number; origin: HTMLElement | null }

export function PetMenu({ id, position, anchor, language, sleeping, canSleep, onSleep, onClose }: {
  id: string; position: PetMenuPosition; anchor: RefObject<HTMLDivElement | null>; language: UiLanguage;
  sleeping: boolean; canSleep: boolean; onSleep(sleep: boolean): void; onClose(): void;
}) {
  const { entries } = useUiPlugins();
  const selected = useSettingsStore(state => state.effectiveSettings[PET_SETTING]);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const restore = useRef(true);
  const labels = settingText(language, PET_SETTING)?.options;
  const choices = [...BUILTIN_PETS.map(value => ({ value, label: labels?.[value] ?? value })),
    ...installedPets(entries).map(pet => ({ value: pet.value, label: pet.name }))];

  useLayoutEffect(() => {
    const menu = document.getElementById(id);
    const origin = position.origin;
    return () => {
      const active = document.activeElement;
      if (restore.current && origin?.isConnected && origin !== document.body && (active === document.body || menu?.contains(active))) {
        origin.focus({ preventScroll: true });
      }
    };
  }, [id, position.origin]);

  async function select(value: string) {
    if (value === selected) { onClose(); return; }
    setSaving(true);
    setError(null);
    try {
      const saved = await useSettingsStore.getState().patchUserSetting(PET_SETTING, value);
      if (saved !== null) { onClose(); return; }
      setError(useSettingsStore.getState().errorMessage ?? t(language, 'settings.error.saveUser', { key: PET_SETTING }));
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setSaving(false);
    }
  }

  return <ContextMenu id={id} x={position.x} y={position.y} anchor={anchor}
    className="achbit-gui-session-context-menu composer-pet-menu" label={t(language, 'pet.menu.title')}
    onClose={reason => { restore.current = reason === 'escape'; onClose(); }}>
    <Button size="compact" role="menuitem" disabled={saving || !canSleep} onClick={() => { onSleep(!sleeping); onClose(); }}>
      {t(language, sleeping ? 'pet.menu.wake' : 'pet.menu.sleep')}
    </Button>
    <div className="composer-pet-menu__choices" role="group" aria-label={t(language, 'pet.menu.switch')}>
      <div className="achbit-gui-session-context-menu__section-title" aria-hidden="true">{t(language, 'pet.menu.switch')}</div>
      {choices.map(choice => <Button key={choice.value} size="compact" role="menuitemradio"
        aria-checked={selected === choice.value} disabled={saving} onClick={() => void select(choice.value)}>
        {choice.label}{selected === choice.value && <UiIcon name="check" size={14} />}
      </Button>)}
    </div>
    <Button size="compact" role="menuitem" disabled={saving} onClick={() => void select('off')}>{t(language, 'pet.menu.off')}</Button>
    {error && <div role="alert" className="composer-pet-menu__error">{error}</div>}
  </ContextMenu>;
}
