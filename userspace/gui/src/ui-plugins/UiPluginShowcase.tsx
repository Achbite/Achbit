import { useMemo, useState } from 'react';
import { t, type UiLanguage } from '../i18n';
import { NativeSelect } from '../ui-components';
import { DocumentPreview } from '../components/local-agent/DocumentPreview';
import { UiPluginSlotView, useDisplayTheme } from './UiPlugins';
import type { UiPluginEntry } from './runtime';
import type { UiPluginSlot } from './slots';

function previewLocation(slot: UiPluginSlot) {
  if (slot === 'theme') return 'theme';
  if (slot === 'composer.pet') return 'pet';
  if (slot.startsWith('settings.')) return slot === 'settings.navigation' ? 'settings' : 'models';
  if (slot.startsWith('document.') || slot.startsWith('reader.')) return 'reader';
  if (slot.startsWith('composer.')) return 'composer';
  if (slot.startsWith('activity.') || slot === 'tool.result') return 'activity';
  return 'workbench';
}

export function UiPluginShowcase({ language, entry }: { language: UiLanguage; entry: UiPluginEntry }) {
  const slots = entry.manifest?.slots ?? [];
  const [selected, setSelected] = useState<UiPluginSlot | null>(null);
  const slot = selected && slots.includes(selected) ? selected : slots[0];
  const [edited, setEdited] = useState<string | null>(null);
  const text = edited ?? t(language, 'plugins.preview.markdown');
  const theme = useDisplayTheme();
  const blob = useMemo(() => new Blob([
    '<!doctype html><meta charset="utf-8"><h1>' + t(language, 'plugins.preview.documentTitle')
    + '</h1><p>' + t(language, 'plugins.preview.documentBody') + '</p>',
  ], { type: 'text/html' }), [language]);
  if (!slot) return null;
  const label = t(language, 'plugins.preview.slot');
  return <section className="settings-group">
    {slots.length > 1 ? <label>{label} <NativeSelect value={slot} onChange={event => setSelected(event.target.value as UiPluginSlot)}>
      {slots.map(id => <option key={id} value={id}>{id}</option>)}
    </NativeSelect></label> : <p>{label} <code>{slot}</code></p>}
    {entry.status === 'active' && (slot === 'message.plain' || slot === 'message.markdown' ? <>
      <textarea className="settings-field__input" rows={5} aria-label={t(language, 'plugins.preview.content')} value={text} onChange={event => setEdited(event.target.value)} />
      <div className="settings-card settings-card__body"><UiPluginSlotView slot={slot} pluginPath={entry.path}
        input={{ kind: 'message', text, format: slot === 'message.plain' ? 'plain' : 'markdown', locale: language, theme }}>
        {null}
      </UiPluginSlotView></div>
    </> : slot === 'document.html' ? <DocumentPreview pluginPath={entry.path} blob={blob} format="html" filename="component.html" language={language} />
      : <p>{t(language, 'plugins.preview.location.' + previewLocation(slot))}</p>)}
  </section>;
}
