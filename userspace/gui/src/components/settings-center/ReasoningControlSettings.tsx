import { useState } from 'react';
import { t, type UiLanguage } from '../../i18n';
import { useSettingsStore } from '../../state/settingsStore';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import { useInterfaceReloadGuard } from '../../services/interfaceReload';
import { REASONING_CONTROL_SETTING, reasoningControlStyle, type ReasoningControlStyle } from '../local-agent/reasoningControlStyle';
import { useSettingsSearchEntries, useSettingsSearchTarget } from './settingsSearch';
import { AppearancePicker } from './AppearancePicker';

export default function ReasoningControlSettings({ language }: { language: UiLanguage }) {
  const identity = useUiOwner('settings.reasoningControl');
  const value = useSettingsStore(state => state.effectiveSettings[REASONING_CONTROL_SETTING]);
  const loading = useSettingsStore(state => state.loading);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const target = useSettingsSearchTarget(REASONING_CONTROL_SETTING);
  const title = t(language, 'settings.reasoningControl.title');
  useInterfaceReloadGuard(false, title, saving);
  useSettingsSearchEntries('reasoning-control', [{ id: REASONING_CONTROL_SETTING, category: 'gui', title,
    keywords: '思考 推理 强度 分段 按钮 滑条 reasoning effort segments slider' }]);
  let selected: ReasoningControlStyle | null = null, configError: string | null = null;
  try { selected = reasoningControlStyle(value); } catch (cause) { configError = String(cause); }
  const save = async (style: ReasoningControlStyle) => {
    if (saving || loading || style === selected) return;
    setSaving(true); setError(null);
    try {
      const activation = await useSettingsStore.getState().patchUserSetting(REASONING_CONTROL_SETTING, style);
      if (!activation) throw new Error(useSettingsStore.getState().errorMessage ?? t(language, 'settings.common.saveFailed'));
    } catch (cause) { setError(cause instanceof Error ? cause.message : String(cause)); }
    finally { setSaving(false); }
  };
  return <section {...identity.part('root')} className="settings-card appearance-config-box appearance-reasoning-control">
    <div ref={target} className="appearance-reasoning-row" aria-busy={saving}>
      <span className="settings-field__label">{title}</span>
      <AppearancePicker label={title} selected={selected} disabled={loading || saving} bothAxes
        choices={(['slider', 'segments'] as const).map(id => ({ id, name: t(language, `settings.reasoningControl.${id}`) }))}
        actions={{ open: identity.action('open-style', 'click'), select: style => identity.action('select-style', 'click', { style }) }}
        onSelect={save} />
    </div>
    {(configError || error) && <p className="settings-error" role="alert">{configError || error}</p>}
  </section>;
}
