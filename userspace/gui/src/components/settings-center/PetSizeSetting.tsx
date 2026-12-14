import { useCallback, useEffect, useRef, useState } from 'react';
import { t, type UiLanguage } from '../../i18n';
import { selectPetSize, useSettingsStore, type SettingDefinition } from '../../state/settingsStore';
import { Button } from '../../ui-components';
import { PET_SIZE_RANGE, PET_SIZE_SETTING, petSize } from '../../ui-plugins/composer-pet/catalog';
import { useSettingsSearchTarget } from './settingsSearch';

export function PetSizeSetting({ definition, language }: { definition: SettingDefinition; language: UiLanguage }) {
  const target = useSettingsSearchTarget(PET_SIZE_SETTING);
  const size = useSettingsStore(selectPetSize);
  const loading = useSettingsStore(state => state.loading);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string>();
  const adjusting = useRef(false);
  const previewing = useRef(false);
  const clear = useCallback(() => {
    // A save can finish after the user has reopened the settings panel.
    if (!previewing.current) return;
    previewing.current = false;
    useSettingsStore.setState({ petSizePreview: undefined });
  }, []);
  useEffect(() => clear, [clear]);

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
  const begin = () => { adjusting.current = true; };
  const finish = () => { if (adjusting.current) void commit(selectPetSize(useSettingsStore.getState())); };
  const cancel = () => { adjusting.current = false; clear(); };
  return <div ref={target} tabIndex={-1} className="settings-field settings-field--compact">
    <div className="settings-field__main"><span className="settings-field__label">{definition.label}</span></div>
    <div>
      <div className="settings-field__control" aria-busy={saving}>
        <input type="range" {...PET_SIZE_RANGE} aria-label={definition.label} value={size} aria-valuetext={size + '%'}
          style={{ minWidth: 0, flex: 1, accentColor: 'var(--ac-accent)' }} disabled={loading || saving}
          onPointerDown={begin} onPointerUp={finish} onPointerCancel={cancel} onBlur={finish}
          onKeyDown={event => { if (event.key === 'Escape') cancel(); else begin(); }} onKeyUp={finish}
          onChange={event => {
            const value = event.currentTarget.valueAsNumber;
            previewing.current = true;
            useSettingsStore.setState({ petSizePreview: value });
            if (!adjusting.current) void commit(value);
          }} />
        <output style={{ fontVariantNumeric: 'tabular-nums', minWidth: '4ch' }}>{size}%</output>
        <Button size="compact" disabled={size === 100 || loading || saving} onClick={() => void commit(100)}>
          {t(language, 'pet.size.reset')}
        </Button>
      </div>
      {error && <p className="settings-error" role="alert">{error}</p>}
    </div>
  </div>;
}
