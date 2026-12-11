import React, { useId, useState } from 'react';
import { t, type UiLanguage } from '../../../i18n';
import { useSettingsStore } from '../../../state/settingsStore';
import { useInterfaceReloadGuard } from '../../../services/interfaceReload';
import { Button } from '../../../ui-components';
import { SettingsDescription } from '../SettingsDescription';
import { useSettingsSearchEntries, useSettingsSearchTarget } from '../settingsSearch';

export default function CommandDenylistSettings({ language, setting = 'commandDenylist' }: { language: UiLanguage; setting?: 'commandDenylist' | 'runtimeReadRoots' }) {
  const SETTING_KEY = `agent.permissions.${setting}`;
  const messages = `settings.${setting}`;
  const value = useSettingsStore((state) => state.effectiveSettings[SETTING_KEY]);
  const loading = useSettingsStore((state) => state.loading);
  const patch = useSettingsStore((state) => state.patchUserSetting);
  const [draft, setDraft] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const id = useId();
  const title = t(language, `${messages}.title`);
  const description = t(language, `${messages}.description`);
  const target = useSettingsSearchTarget(SETTING_KEY);
  const helpId = id + '-description';
  useSettingsSearchEntries(SETTING_KEY, [{ id: SETTING_KEY, category: 'permissions', title, keywords: description }]);
  const valid = Array.isArray(value) && value.every((command) => typeof command === 'string' && command.trim().length > 0 && !/[\r\n]/u.test(command));
  const savedText = valid ? value.join('\n') : null;
  const configurationError = valid ? null : t(language, `${messages}.invalid`);
  useInterfaceReloadGuard(draft !== null && draft !== savedText, title, saving);

  const close = () => { setDraft(null); setError(null); };
  const save = async (event: React.FormEvent) => {
    event.preventDefault();
    if (draft === null) return;
    setSaving(true); setError(null);
    try {
      const commands = draft.split(/\r?\n/u).map((command) => command.trim()).filter(Boolean);
      const result = await patch(SETTING_KEY, commands);
      if (result === null) throw new Error(useSettingsStore.getState().errorMessage ?? t(language, 'settings.edit.failed'));
      close();
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setSaving(false);
    }
  };

  return <>
    <div ref={target} tabIndex={-1} aria-describedby={helpId} className="settings-field settings-field--compact">
      <div className="settings-field__main"><span className="settings-field__label" id={id}>{title}</span><SettingsDescription id={helpId}>{description}</SettingsDescription></div>
      <div className="settings-field__control">
        <Button variant="secondary" aria-expanded={draft !== null} disabled={loading || savedText === null || draft !== null}
          onClick={() => { setError(null); setDraft(savedText); }}>{t(language, `${messages}.edit`)}</Button>
        {configurationError && <p className="settings-error" role="alert">{configurationError}</p>}
      </div>
    </div>
    {draft !== null && <form className="settings-inline-list" onSubmit={event => void save(event)} onKeyDown={event => {
      if (event.key === 'Escape' && !event.nativeEvent.isComposing && !saving) { event.preventDefault(); event.stopPropagation(); close(); }
    }}>
        <textarea autoFocus className="settings-field__input settings-field__textarea" rows={10}
          aria-labelledby={id} aria-describedby={helpId} value={draft}
          spellCheck={false} disabled={saving} onChange={(event) => { setDraft(event.target.value); setError(null); }} />
        {error && <p className="settings-error" role="alert">{error}</p>}
        <div className="settings-actions">
          <Button disabled={saving} onClick={close}>{t(language, 'agent.session.cancel')}</Button>
          <Button type="submit" variant="primary" disabled={saving || draft === savedText}>
            {t(language, saving ? 'settings.edit.saving' : 'settings.edit.save')}
          </Button>
        </div>
      </form>}
  </>;
}
