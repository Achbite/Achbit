import { ModelServiceFailure } from './ModelServiceFailure';
import { t } from '../../../i18n';
import { useRef, useState } from 'react';
import type { ConnectionSummary, ProviderAdapterDescriptor } from '@achbit/protocol';
import { Button, CloseButton, ModalDialog, PanelHeader, SegmentedControl, UiIcon } from '../../../ui-components';
import { useUiOwner } from '../../../ui-ownership/useUiOwner';
import { patchLlmProfiles } from '../../../services/apiClient';
import ModelEditor, { newModelDraft } from './ModelEditor';
import { requireServiceData, asServiceError, useModelLanguage } from './modelServiceSettings';
import './modelPicker.css';

export default function ModelPickerDialog({ connection, adapter, onClose, onSaved }: {
  connection: ConnectionSummary; adapter: ProviderAdapterDescriptor; onClose(): void; onSaved(): Promise<void>;
}) {
  const { language } = useModelLanguage();
  const owner = useUiOwner('settings.model-picker', undefined, { connectionId: connection.id });
  const [mode, setMode] = useState<'catalog' | 'custom'>('catalog');
  const [visitedCustom, setVisitedCustom] = useState(false);
  const [query, setQuery] = useState('');
  const [selected, setSelected] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const pending = useRef(false);
  const [error, setError] = useState<Error | string>('');
  // One draft identity per opening, including a retry after a failed readback.
  const [custom] = useState(() => newModelDraft(connection.id, adapter));
  const words = query.trim().toLocaleLowerCase().split(/\s+/u);
  const candidates = adapter.models.filter(model => words.every(word => `${model.name} ${model.model}`.toLocaleLowerCase().includes(word)));
  const preset = candidates.find(model => model.model === selected);
  const add = async () => {
    if (!preset || pending.current) return;
    pending.current = true; setBusy(true); setError('');
    try {
      const profile = { ...preset, id: custom.id, connectionId: connection.id };
      const saved = requireServiceData(await patchLlmProfiles({ profile }));
      if (!saved.profiles.some(item => item.id === profile.id)) throw new Error(t(language, 'settings.modelPickerDialog.missingModel'));
      await onSaved();
    } catch (reason) { setError(asServiceError(reason)); }
    finally { pending.current = false; setBusy(false); }
  };
  return <ModalDialog className="achbit-gui-text-dialog-backdrop model-picker-backdrop" aria-label={t(language, 'settings.modelPickerDialog.addModel')} busy={busy} onClose={onClose}>
    <section {...owner.part('dialog')} className="achbit-gui-text-dialog model-picker-dialog">
      <PanelHeader><h2>{t(language, 'settings.modelPickerDialog.addModel')}</h2><CloseButton {...owner.action('close', 'click')} aria-label={t(language, 'settings.modelPickerDialog.close')} disabled={busy} onClick={onClose} /></PanelHeader>
      <div className="model-picker-context">{connection.name}{connection.name !== adapter.name && <span>{adapter.name}</span>}</div>
      <SegmentedControl className="model-picker-tabs" aria-label={t(language, 'settings.modelPickerDialog.modelSource')}>
        <Button {...owner.action('catalog', 'click')} aria-pressed={mode === 'catalog'} disabled={busy} onClick={() => setMode('catalog')}>{t(language, 'settings.modelPickerDialog.providerModels')}</Button>
        <Button {...owner.action('custom', 'click')} aria-pressed={mode === 'custom'} disabled={busy} onClick={() => { setVisitedCustom(true); setMode('custom'); }}>{t(language, 'settings.modelPickerDialog.customModel')}</Button>
      </SegmentedControl>
      {mode === 'catalog' && <>
        <div className="model-picker-body">
          <input {...owner.action('search', 'type')} className="settings-field__input" aria-label={t(language, 'settings.modelPickerDialog.searchModels')} placeholder={t(language, 'settings.modelPickerDialog.searchNameOrModelID')}
            value={query} disabled={busy} onChange={event => setQuery(event.target.value)} />
          <div className="model-picker-list" role="listbox" aria-label={t(language, 'settings.modelPickerDialog.availableModels')} onKeyDown={event => {
            if (busy || !['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
            event.preventDefault();
            const rows = [...event.currentTarget.querySelectorAll<HTMLButtonElement>('[role=option]')];
            const index = rows.indexOf(event.currentTarget.ownerDocument.activeElement as HTMLButtonElement);
            const next = event.key === 'Home' ? 0 : event.key === 'End' ? rows.length - 1 : Math.max(0, Math.min(rows.length - 1, index + (event.key === 'ArrowDown' ? 1 : -1)));
            rows[next]?.focus(); if (candidates[next]) setSelected(candidates[next].model);
          }}>
            {candidates.map((model, i) => <Button {...owner.action('choose', 'click', { model: model.model })} key={model.model} role="option" aria-selected={preset === model}
              tabIndex={preset === model || !preset && i === 0 ? 0 : -1} className="model-picker-candidate" disabled={busy} onClick={() => setSelected(model.model)}>
              <span className="model-picker-candidate__name"><strong>{model.name}</strong><code>{model.model}</code></span>
              <span className="model-picker-candidate__meta">{model.contextWindowTokens != null && <small>{model.contextWindowTokens.toLocaleString(language)} {t(language, 'settings.modelPickerDialog.context')}</small>}
                <span className="model-picker-candidate__check" aria-hidden="true"><UiIcon name="check" size={14} /></span></span>
            </Button>)}
          </div>
          {!candidates.length && <p className="model-picker-empty">{adapter.models.length ? t(language, 'settings.modelPickerDialog.noMatchingModels') : t(language, 'settings.modelPickerDialog.addACustomModelForThis')}</p>}
          {error && <ModelServiceFailure error={error} language={language} />}
        </div>
        <footer><span className="model-picker-status" role="status">{busy ? t(language, 'settings.modelPickerDialog.adding') : preset?.model ?? t(language, 'settings.modelPickerDialog.chooseAModel')}</span>
          <Button {...owner.action('cancel', 'click')} variant="secondary" disabled={busy} onClick={onClose}>{t(language, 'settings.modelPickerDialog.cancel')}</Button>
          <Button {...owner.action('add', 'click')} variant="primary" disabled={busy || !preset} onClick={() => void add()}>{t(language, 'settings.modelPickerDialog.addModel')}</Button>
        </footer>
      </>}
      {visitedCustom && <div hidden={mode !== 'custom'} className="model-picker-body model-services"><ModelEditor profile={custom} adapter={adapter} contextWindows={connection.contextWindows} onRemove={onClose} onBusyChange={setBusy} onSaved={onSaved} /></div>}
    </section>
  </ModalDialog>;
}
