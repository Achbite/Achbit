import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type CSSProperties } from 'react';
import { t, type UiLanguage } from '../../i18n';
import { selectPetSize, useSettingsStore, type SettingDefinition } from '../../state/settingsStore';
import { Button, UiIcon } from '../../ui-components';
import { PET_SIZE_RANGE, PET_SIZE_SETTING, petSize } from '../../ui-plugins/composer-pet/catalog';
import { focusOpenedPanel, useInteractionFocus } from '../shared/interactionFocus';
import { useSettingsSearchTarget } from './settingsSearch';
import { useAppearancePopover } from './useAppearancePopover';
import './petSizeSetting.css';

export function PetSizeSetting({ definition, language }: { definition: SettingDefinition; language: UiLanguage }) {
  const target = useSettingsSearchTarget(PET_SIZE_SETTING);
  const size = useSettingsStore(selectPetSize);
  const loading = useSettingsStore(state => state.loading);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string>();
  const { root, menu, trigger, open, setOpen } = useAppearancePopover();
  const id = useId();
  const interaction = useInteractionFocus();
  const slider = useRef<HTMLInputElement>(null);
  const adjusting = useRef(false);
  const previewing = useRef(false);
  const clear = useCallback(() => {
    // A save can finish after the user has reopened the settings panel.
    if (!previewing.current) return;
    previewing.current = false;
    useSettingsStore.setState({ petSizePreview: undefined });
  }, []);
  useEffect(() => clear, [clear]);

  useLayoutEffect(() => {
    if (open && menu.current) focusOpenedPanel(menu.current, slider.current, interaction);
    if (!open && adjusting.current) {
      adjusting.current = false;
      clear();
    }
  }, [open, menu, interaction, clear]);

  // Share only a transient preview while dragging. Persist once, on release.
  async function commit(value: number) {
    adjusting.current = false;
    const state = useSettingsStore.getState();
    if (saving) return;
    if (value === petSize(state.effectiveSettings[PET_SIZE_SETTING])) { clear(); return; }
    setSaving(true);
    setError(undefined);
    try {
      const saved = await state.patchUserSetting(PET_SIZE_SETTING, value);
      if (!saved) setError(useSettingsStore.getState().errorMessage ?? t(language, 'settings.error.saveUser', { key: definition.label }));
    } catch (reason) {
      setError(String(reason));
    } finally {
      clear();
      setSaving(false);
    }
  }
  const locked = loading || saving;
  const finish = () => { if (adjusting.current) void commit(selectPetSize(useSettingsStore.getState())); };
  const cancel = () => { adjusting.current = false; clear(); };
  const { min, max } = PET_SIZE_RANGE;
  const progress = (size - min) / (max - min);
  return <div ref={target} tabIndex={-1} className="settings-field settings-field--compact settings-pet-size">
    <div className="settings-field__main"><span id={id + '-label'} className="settings-field__label">{definition.label}</span></div>
    <div ref={root} className="settings-field__control" aria-busy={saving}>
      <Button ref={trigger} className="settings-pet-size__trigger" size="compact" disabled={loading}
        aria-labelledby={id + '-label ' + id + '-value'} aria-haspopup="dialog" aria-controls={id} aria-expanded={open}
        onClick={() => setOpen(!open)}>
        <span id={id + '-value'}>{size}%</span><UiIcon name="chevronDown" size={14} />
      </Button>
      <div ref={menu} className="settings-pet-size__popover" popover="manual" role="dialog" tabIndex={-1}
        id={id} aria-labelledby={id + '-label'} data-native-overlay>
        <div className="settings-pet-size__adjustment">
          <input ref={slider} id={id + '-range'} type="range" {...PET_SIZE_RANGE}
            aria-label={definition.label} value={size} aria-valuetext={size + '%'}
            style={{ '--pet-progress': progress } as CSSProperties} disabled={loading && !saving} aria-disabled={locked}
            onPointerDown={event => {
              if (locked) event.preventDefault();
              else if (event.button === 0) adjusting.current = true;
            }}
            onPointerUp={finish} onPointerCancel={cancel} onBlur={finish}
            onKeyDown={event => {
              if (event.key === 'Escape') cancel();
              else if (['Home', 'End', 'PageUp', 'PageDown', 'ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown'].includes(event.key)) {
                if (locked) event.preventDefault();
                else adjusting.current = true;
              }
            }} onKeyUp={finish}
            onChange={event => {
              if (locked || !open) return;
              const value = event.currentTarget.valueAsNumber;
              previewing.current = true;
              useSettingsStore.setState({ petSizePreview: value });
              if (!adjusting.current) void commit(value);
            }} />
          <output htmlFor={id + '-range'}>{size}%</output>
          <Button variant="secondary" size="compact" className="settings-pet-size__reset" disabled={size === 100 || locked}
            onClick={() => void commit(100)}>
            {t(language, 'pet.size.reset')}
          </Button>
        </div>
      </div>
      {error && <p className="settings-error" role="alert">{error}</p>}
    </div>
  </div>;
}
