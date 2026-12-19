import { useEffect, useId, useMemo, useState, type CSSProperties } from 'react';
import { DEFAULT_USER_SETTINGS, type UserSettings } from '@achbit/protocol';
import { Button, DisclosureSummary, NativeSelect } from '../../ui-components';
import { useInterfaceReloadGuard } from '../../services/interfaceReload';
import { t, type UiLanguage } from '../../i18n';
import { useSettingsStore } from '../../state/settingsStore';
import { CODE_FONT_SIZE_SETTING, CONTENT_FONT_FAMILY_SETTING, CONTENT_FONT_SIZE_SETTING, FONT_SETTING_KEYS,
  INTERFACE_FONT_FAMILY_SETTING, TERMINAL_FONT_FAMILY_SETTING, UI_FONT_FAMILY_SETTING, UI_FONT_SIZE_SETTING,
  UI_FONT_PRESETS, fontFamilyIssue, typographyStyles } from '../../theme/typography';
import { useSettingsSearchEntries, useSettingsSearchTarget } from './settingsSearch';
import { reconcileJsonSettingDraft } from './settingDraft';
import { AppearancePicker } from './AppearancePicker';

const GROUPS = [
  { id: 'interface', family: INTERFACE_FONT_FAMILY_SETTING, size: UI_FONT_SIZE_SETTING, minimum: 12 },
  { id: 'content', family: CONTENT_FONT_FAMILY_SETTING, size: CONTENT_FONT_SIZE_SETTING, minimum: 12 },
  { id: 'terminal', family: TERMINAL_FONT_FAMILY_SETTING, size: CODE_FONT_SIZE_SETTING, minimum: 10 },
] as const;
const FAMILY_KEYS = [UI_FONT_FAMILY_SETTING, ...GROUPS.map(group => group.family)];
const fontSnapshot = (settings: UserSettings) => JSON.stringify(Object.fromEntries(
  FONT_SETTING_KEYS.map(key => [key, settings[key] ?? DEFAULT_USER_SETTINGS[key]]),
));
const familyPatch = (key: string, value: string): UserSettings => ({ [key]: value,
  ...(key === UI_FONT_FAMILY_SETTING ? Object.fromEntries(GROUPS.map(group => [group.family, 'inherit'])) : {}),
});

function fontOptions(language: UiLanguage) {
  const collator = new Intl.Collator(language);
  const option = (id: string) => ({ id, name: t(language, `settings.font.${id}`) });
  const names = Object.keys(UI_FONT_PRESETS).filter(value => value !== 'system')
    .map(option).sort((a, b) => collator.compare(a.name, b.name));
  const defaults = [option('system'), ...names, option('custom')];
  return { defaults, group: [option('inherit'), ...defaults] };
}

export default function GuiFontSettings({ language }: { language: UiLanguage }) {
  const settings = useSettingsStore((state) => state.effectiveSettings);
  const loading = useSettingsStore((state) => state.loading);
  const saved = fontSnapshot(settings);
  const [draft, setDraft] = useState({ saved, text: saved });
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [custom, setCustom] = useState<Record<string, boolean>>({});
  const errorId = useId();
  const options = useMemo(() => fontOptions(language), [language]);
  useInterfaceReloadGuard(draft.text !== saved, t(language, 'settings.font.title'), saving);
  useEffect(() => setDraft(current => reconcileJsonSettingDraft(current, saved)), [saved]);
  const values = JSON.parse(draft.text) as UserSettings;
  const savedValues = JSON.parse(saved) as UserSettings;
  const textChanges = FAMILY_KEYS.filter(key => values[key] !== savedValues[key]);
  const target = useSettingsSearchTarget(UI_FONT_FAMILY_SETTING);
  useSettingsSearchEntries('ui-font', [{ id: UI_FONT_FAMILY_SETTING, category: 'gui', title: t(language, 'settings.font.title'),
    keywords: ['UI 界面 内容 终端 字体 字号 代码 font family size typography code terminal', ...options.group.map(option => option.name)].join(' ') }]);
  const edit = (key: string, value: string) => {
    setDraft(current => ({ ...current, text: JSON.stringify({ ...JSON.parse(current.text), ...familyPatch(key, value) }) }));
    setError(null);
  };
  const save = async (patches: UserSettings) => {
    setSaving(true); setError(null);
    try {
      const state = useSettingsStore.getState();
      typographyStyles({ ...state.effectiveSettings, ...patches });
      const result = await state.patchUserSettingsBatch(patches);
      if (result === null) throw new Error(useSettingsStore.getState().errorMessage ?? t(language, 'settings.edit.failed'));
      const canonical = fontSnapshot(useSettingsStore.getState().effectiveSettings);
      setDraft(current => reconcileJsonSettingDraft(current, canonical, Object.keys(patches)));
      setCustom(current => Object.fromEntries(Object.entries(current).filter(([key]) => !Object.hasOwn(patches, key))));
    } catch (reason) { setError(reason instanceof Error ? reason.message : String(reason)); }
    finally { setSaving(false); }
  };
  const issues = new Map(FAMILY_KEYS.map(key => [key, fontFamilyIssue(String(values[key]))]));
  let preview: CSSProperties | undefined;
  let previewError: string | undefined;
  if (![...issues.values()].some(Boolean)) {
    try { preview = typographyStyles(values) as CSSProperties; }
    catch (reason) { previewError = String(reason); }
  }
  const picker = (key: string, label: string, inherit = false) => {
    const family = String(values[key]);
    const preset = (inherit && family === 'inherit') || Object.hasOwn(UI_FONT_PRESETS, family);
    const selected = !custom[key] && preset ? family : 'custom';
    const issue = issues.get(key);
    return <div className="appearance-font-choice">
      {!inherit && <div className="appearance-font-heading">
        <span className="settings-field__label" id="ui-font-heading">{label}</span>
        <p className="appearance-config-box__hint">{t(language, 'settings.font.description')}</p>
      </div>}
      <AppearancePicker label={label} choices={inherit ? options.group : options.defaults} selected={selected} disabled={loading || saving} onSelect={next => {
        if (next === selected) return;
        if (next === 'custom') setCustom(current => ({ ...current, [key]: true }));
        else void save(familyPatch(key, next));
      }} />
      {selected === 'custom' && <label>{!inherit && t(language, 'settings.font.customName')}<input
        aria-label={inherit ? label + ' · ' + t(language, 'settings.font.customName') : undefined}
        aria-invalid={issue ? true : undefined} aria-describedby={issue ? errorId + key : undefined}
        value={preset ? '' : family}
        placeholder="PingFang SC" disabled={loading || saving} onChange={event => edit(key, event.target.value)}
        onKeyDown={event => {
          if (event.key === 'Enter' && !event.nativeEvent.isComposing && !event.repeat) {
            event.preventDefault(); event.stopPropagation();
            const name = event.currentTarget.value;
            if (fontFamilyIssue(name)) edit(key, name);
            else void save(familyPatch(key, name));
          }
        }} /></label>}
      {issue && <p className="settings-error" role="status" id={errorId + key}>{t(language, `settings.font.${issue}`)}</p>}
    </div>;
  };
  return <section ref={target} tabIndex={-1} className="settings-card appearance-config-box appearance-fonts" aria-labelledby="ui-font-heading">
    <div className="appearance-config-box__body">
      {picker(UI_FONT_FAMILY_SETTING, t(language, 'settings.font.default'))}
      <details className="appearance-font-details">
        <DisclosureSummary chevronPosition="leading">{t(language, 'settings.font.details')}</DisclosureSummary>
        <table className="appearance-font-table" aria-label={t(language, 'settings.font.details')}>
          <thead><tr>
            <th scope="col">{t(language, 'settings.font.usage')}</th>
            <th scope="col">{t(language, 'settings.font.family')}</th>
            <th scope="col">{t(language, 'settings.font.size')}</th>
          </tr></thead>
          <tbody>{GROUPS.map(group => {
            const role = t(language, `settings.font.${group.id}`);
            return <tr key={group.id}>
              <th scope="row">{role}</th>
              <td>{picker(group.family, role + ' · ' + t(language, 'settings.font.family'), true)}</td>
              <td><NativeSelect aria-label={role + ' · ' + t(language, 'settings.font.size')}
                value={Number(values[group.size])} disabled={loading || saving}
                onChange={event => void save({ [group.size]: Number(event.target.value) })}>
                {Array.from({ length: 19 - group.minimum }, (_, index) => group.minimum + index).map(size => <option key={size} value={size}>{size} px</option>)}
              </NativeSelect></td>
            </tr>;
          })}</tbody>
        </table>
        <div className="appearance-font-preview" style={preview}>
          <span className="appearance-font-preview__interface">Achbit · {t(language, 'settings.font.interfacePreview')}</span>
          <p className="appearance-font-preview__content">{t(language, 'settings.font.preview')}</p>
          <code className="appearance-font-preview__code">const message = "你好，Achbit"; // 0123456789</code>
        </div>
      </details>
      {textChanges.length > 0 && <div className="appearance-config-box__actions">
        <Button variant="primary" disabled={loading || saving || !preview}
          onClick={() => void save(Object.fromEntries(textChanges.map(key => [key, values[key]])))}>{t(language, saving ? 'settings.edit.saving' : 'settings.edit.save')}</Button>
      </div>}
      {(error || previewError) && <p className="settings-error" role="alert">{error || previewError}</p>}
    </div>
  </section>;
}
