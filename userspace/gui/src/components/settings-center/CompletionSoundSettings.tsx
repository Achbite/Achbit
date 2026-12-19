import { useEffect, useRef, useState } from 'react';
import { t, type UiLanguage } from '../../i18n';
import { getCompletionSound, hasDesktopNotifications, previewCompletionSound, setCompletionSound,
  type CompletionSoundInfo } from '../../services/runtimeAdapter';
import { Button } from '../../ui-components';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import { AppearancePicker } from './AppearancePicker';
import { useSettingsSearchTarget } from './settingsSearch';

export default function CompletionSoundSettings({ language }: { language: UiLanguage }) {
  const identity = useUiOwner('settings.completionSound');
  const [info, setInfo] = useState<CompletionSoundInfo | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const input = useRef<HTMLInputElement>(null);
  const target = useSettingsSearchTarget('gui.completionSound');
  const available = hasDesktopNotifications();
  useEffect(() => {
    if (!available) return;
    let disposed = false;
    void getCompletionSound().then(value => { if (!disposed) setInfo(value); })
      .catch(reason => { if (!disposed) setError(String(reason)); });
    return () => { disposed = true; };
  }, [available]);
  if (!available) return null;
  const perform = async (action: () => Promise<void>) => {
    setBusy(true); setError(null);
    try { await action(); } catch (reason) { setError(String(reason)); }
    finally { setBusy(false); }
  };
  const title = t(language, 'settings.completion.title');
  const choices = [{ id: 'default', name: t(language, 'settings.completion.default') }];
  if (info?.custom) choices.push({ id: 'custom', name: t(language, 'settings.completion.custom') });
  choices.push({ id: 'choose', name: t(language, 'settings.completion.choose') });
  return <div className="settings-field" ref={target} tabIndex={-1}>
    <div className="settings-field__main"><span className="settings-field__label">{title}</span></div>
    <div className="settings-field__control">
      <Button variant="secondary" disabled={busy || !info} {...identity.action('preview', 'click')}
        onClick={() => void perform(previewCompletionSound)}>{t(language, 'settings.completion.preview')}</Button>
      <AppearancePicker label={title} choices={choices} selected={info?.custom ? 'custom' : 'default'} disabled={busy || !info}
        actions={{ open: identity.action('open', 'click'), select: choice => identity.action('select', 'click', { choice }) }}
        onSelect={choice => {
          // WebKit requires the file picker to open directly from the option's activation.
          if (choice === 'choose') input.current?.click();
          if (choice === 'default' && info?.custom) void perform(async () => { setInfo(await setCompletionSound(null)); });
        }} />
      <input ref={input} type="file" accept=".wav,audio/wav,audio/x-wav" hidden onChange={event => {
        const file = event.currentTarget.files?.[0]; event.currentTarget.value = '';
        if (file) void perform(async () => {
          if (file.size > 8 * 1024 * 1024) throw new Error(t(language, 'settings.completion.format'));
          setInfo(await setCompletionSound(Array.from(new Uint8Array(await file.arrayBuffer()))));
        });
      }} />
      {error && <div className="settings-error" role="alert">{error}</div>}
    </div>
  </div>;
}
