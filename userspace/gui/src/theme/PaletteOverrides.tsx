import { normalizeUiLanguage, t } from '../i18n';
import { useSettingsStore } from '../state/settingsStore';
import { PALETTE_SETTING, paletteOverrideCss } from './palette';

export default function PaletteOverrides() {
  const encoded = String(useSettingsStore((state) => state.effectiveSettings[PALETTE_SETTING]) ?? '{}');
  const language = normalizeUiLanguage(useSettingsStore((state) => state.effectiveSettings['workbench.language']));
  try {
    return <style data-achbit-palette="user">{paletteOverrideCss(encoded)}</style>;
  } catch (reason) {
    return <div className="ui-palette-error" role="alert">
      <span>{t(language, 'conversation.paletteOverrides.unableToApplyPalette')}{String(reason)}</span>
      <button type="button" onClick={() => void useSettingsStore.getState().resetUserSetting(PALETTE_SETTING)}>
        {t(language, 'conversation.paletteOverrides.restoreDefaultColors')}
      </button>
    </div>;
  }
}
