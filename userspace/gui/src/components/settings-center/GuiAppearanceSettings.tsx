import { useId } from 'react';
import { Button } from '../../ui-components';
import GuiFontSettings from './GuiFontSettings';
import ThemeLibrarySettings from './ThemeLibrarySettings';
import ReasoningControlSettings from './ReasoningControlSettings';
import './appearanceConfiguration.css';
import SettingsField from './SettingsField';
import SettingsGroup from './SettingsGroup';
import { PetSizeSetting } from './PetSizeSetting';
import { installedPets, PET_SETTING, PET_SIZE_SETTING } from '../../ui-plugins/composer-pet/catalog';
import { supportsDesktopPet } from '../../services/hostTarget';
import { useUiPlugins } from '../../ui-plugins/UiPlugins';
import { PALETTE_SETTING, decodePaletteOverrides, paletteToken } from '../../theme/palette';
import GuiPaletteSettings from './GuiPaletteSettings';
import { useSettingsSearchTarget } from './settingsSearch';
import AchbitShellIcon from '../shared/AchbitShellIcon';
import { SettingsDescription } from './SettingsDescription';
import React from 'react';
import { t, type UiLanguage } from '../../i18n';
import {
  useSettingsStore,
  type SettingDefinition,
} from '../../state/settingsStore';
import {
  GUI_ACCENT_COLORS,
  GUI_THEME_PREFERENCES,
  normalizeGuiAccentColor,
  normalizeGuiThemePreference,
  type GuiAccentColor,
  type GuiThemePreference,
} from '../../theme/achbitGuiTheme';


interface GuiAppearanceSettingsProps {
  definitions: SettingDefinition[];
  language: UiLanguage;
}


function optionLabel(definition: SettingDefinition, value: string): string {
  return definition.options?.find((option) => option.value === value)?.label ?? value;
}

interface AppearanceSettingHeaderProps {
  definition: SettingDefinition;
}

const AppearanceSettingHeader: React.FC<AppearanceSettingHeaderProps> = ({
  definition,
}) => {
  const target = useSettingsSearchTarget(definition.key);
  const id = useId();
  const helpId = definition.description ? id : undefined;
  return (
    <div ref={target} tabIndex={-1} aria-describedby={helpId} className="settings-appearance__header">
      <div>
        <div className="settings-field__title-row">
          <span className="settings-field__label">{definition.label}</span>
        </div>
        <SettingsDescription id={helpId}>{definition.description}</SettingsDescription>
      </div>
    </div>
  );
};

const GuiAppearanceSettings: React.FC<GuiAppearanceSettingsProps> = ({
  definitions,
  language,
}) => {
  const effectiveSettings = useSettingsStore((state) => state.effectiveSettings);
  const loading = useSettingsStore((state) => state.loading);
  const patchUserSetting = useSettingsStore((state) => state.patchUserSetting);
  const patchUserSettingsBatch = useSettingsStore((state) => state.patchUserSettingsBatch);
  const themeDefinition = definitions.find((definition) => definition.key === 'gui.colorTheme');
  const accentDefinition = definitions.find((definition) => definition.key === 'gui.accentColor');
  const sizeDefinition = definitions.find(definition => definition.key === PET_SIZE_SETTING);
  const petDefinition = definitions.find(definition => definition.key === PET_SETTING);
  const { entries } = useUiPlugins();
  const petOptions = [...(petDefinition?.options ?? []), ...installedPets(entries).map(pet => ({ value: pet.value, label: pet.name }))];
  const selectedPet = effectiveSettings[PET_SETTING];
  const pluginPet = typeof selectedPet === 'string' && selectedPet.startsWith('plugin:');
  if (pluginPet && !petOptions.some(option => option.value === selectedPet)) {
    petOptions.push({ value: selectedPet, label: selectedPet.slice(7) + ' · ' + t(language, 'pet.unavailable') });
  }
  const theme = normalizeGuiThemePreference(effectiveSettings['gui.colorTheme']);
  const accent = normalizeGuiAccentColor(effectiveSettings['gui.accentColor']);
  const themeDisabled = loading;
  const accentDisabled = loading;
  if (!themeDefinition && !accentDefinition && !petDefinition) return null;

  const selectTheme = (value: GuiThemePreference, disabled: boolean) => {
    if (!disabled && value !== theme) void patchUserSetting('gui.colorTheme', value);
  };
  const selectAccent = (value: GuiAccentColor, disabled: boolean) => {
    if (disabled) return;
    try {
      const colors = decodePaletteOverrides(String(effectiveSettings[PALETTE_SETTING] ?? '{}'));
      delete colors[paletteToken('light', 'accent')];
      delete colors[paletteToken('dark', 'accent')];
      void patchUserSettingsBatch({ 'gui.accentColor': value, [PALETTE_SETTING]: JSON.stringify(colors) });
    } catch (reason) {
      useSettingsStore.setState({ errorMessage: String(reason) });
    }
  };

  return (
    <div className="settings-appearance">
      <SettingsGroup className="settings-appearance__group" label={t(language, 'settings.gui.visualStyle')}>
        <div className="settings-appearance__body">
          {themeDefinition && (
            <section className="settings-appearance__setting">
              <AppearanceSettingHeader definition={themeDefinition} />
              <div
                className="settings-theme-grid"
                role="group"
                aria-label={themeDefinition.label}
              >
                {GUI_THEME_PREFERENCES.map((value) => (
                  <Button
                    className="settings-theme-card"
                    data-theme-choice={value}
                    aria-pressed={theme === value}
                    disabled={themeDisabled}
                    key={value}
                    onClick={event => { selectTheme(value, themeDisabled); if (event.detail > 0) event.currentTarget.blur(); }}
                  >
                    <span className="settings-theme-preview" aria-hidden="true" />
                    <span className="settings-theme-label">
                      <span className="settings-selection-check" aria-hidden="true"><AchbitShellIcon name="check" size={14} /></span>
                      {optionLabel(themeDefinition, value)}
                    </span>
                  </Button>
                ))}
              </div>
            </section>
          )}
          {accentDefinition && (
            <section className="settings-appearance__setting">
              <AppearanceSettingHeader definition={accentDefinition} />
              <div
                className="settings-accent-options"
                role="group"
                aria-label={accentDefinition.label}
              >
                {GUI_ACCENT_COLORS.map((value) => (
                  <Button
                    className="settings-accent-option"
                    aria-pressed={accent === value}
                    disabled={accentDisabled}
                    key={value}
                    onClick={event => { selectAccent(value, accentDisabled); if (event.detail > 0) event.currentTarget.blur(); }}
                  >
                    <span
                      className={`settings-accent-swatch settings-accent-swatch--${value}`}
                      aria-hidden="true"
                    />
                    <span>{optionLabel(accentDefinition, value)}</span>
                    <span className="settings-accent-check" aria-hidden="true"><AchbitShellIcon name="check" size={14} /></span>
                  </Button>
                ))}
              </div>
            </section>
          )}
        </div>
        <ThemeLibrarySettings language={language} />
        <GuiPaletteSettings language={language} />
      </SettingsGroup>
      <SettingsGroup className="settings-appearance__group" label={t(language, 'settings.font.title')}>
        <GuiFontSettings language={language} />
      </SettingsGroup>
      <SettingsGroup className="settings-appearance__group" label={t(language, 'settings.gui.composer')}>
        {petDefinition && <div className="settings-appearance__pets">
          <SettingsField definition={{ ...petDefinition, options: petOptions,
            description: pluginPet && supportsDesktopPet() ? t(language, 'pet.desktop.plugin') : petDefinition.description,
          }} value={selectedPet} language={language}
            disabled={loading} onChange={patchUserSetting} compact />
          {sizeDefinition && <PetSizeSetting definition={sizeDefinition} language={language} />}
        </div>}
        <ReasoningControlSettings language={language} />
      </SettingsGroup>
    </div>
  );
};

export default GuiAppearanceSettings;
