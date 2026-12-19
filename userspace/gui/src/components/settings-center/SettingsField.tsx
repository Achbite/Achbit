import React, { useEffect, useId, useRef, useState } from 'react';
import { Button, NativeSelect, ToggleSwitch } from '../../ui-components';
import { useInterfaceReloadGuard } from '../../services/interfaceReload';
import { useSettingsSearchTarget } from './settingsSearch';
import { SettingsDescription } from './SettingsDescription';
import { DEFAULT_USER_SETTINGS, type UserSettingValue } from '@achbit/protocol';
import { useSettingsStore, type SettingDefinition } from '../../state/settingsStore';
import { parseSettingDraft, reconcileSettingDraft } from './settingDraft';
import { settingText, t, type UiLanguage } from '../../i18n';
import './customInstructions.css';

interface SettingsFieldProps {
  definition: SettingDefinition;
  value: UserSettingValue | undefined;
  language: UiLanguage;
  disabled?: boolean;
  compact?: boolean;
  onChange: (key: string, value: UserSettingValue) => Promise<unknown>;
}

const SettingsField: React.FC<SettingsFieldProps> = ({
  definition,
  value,
  language,
  disabled = false,
  compact = false,
  onChange,
}) => {
  const targetRef = useSettingsSearchTarget(definition.key);
  const fieldId = useId();
  const helpId = definition.description ? fieldId : undefined;
  const defaultValue = DEFAULT_USER_SETTINGS[definition.key];
  const savedText = String(value ?? defaultValue ?? '');
  const [draft, setDraft] = useState({ saved: savedText, text: savedText });
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const instructions = definition.key === 'agent.systemPrompt';
  const [editingInstructions, setEditingInstructions] = useState(false);
  const editButton = useRef<HTMLButtonElement>(null);
  const collapsed = instructions && !editingInstructions;
  const multiline = definition.control === 'textarea' && !collapsed;
  const editable = !['boolean', 'select'].includes(definition.control);
  const dirty = draft.text !== savedText;
  const showActions = instructions ? editingInstructions : editable && definition.control !== 'number' && dirty;
  const editHintId = definition.control === 'number' && dirty ? fieldId + '-edit' : undefined;
  useInterfaceReloadGuard(editable && dirty, definition.label, saving);
  useEffect(() => setDraft((current) => reconcileSettingDraft(current, savedText)), [savedText]);
  const closeInstructions = () => {
    if (!editingInstructions) return;
    setEditingInstructions(false);
    requestAnimationFrame(() => editButton.current?.focus({ preventScroll: true }));
  };
  const discard = () => {
    setDraft({ saved: savedText, text: savedText });
    setError(null);
    closeInstructions();
  };
  const perform = async (operation: () => Promise<unknown>) => {
    setSaving(true); setError(null);
    try {
      const result = await operation();
      if (result === null || result === false) throw new Error(useSettingsStore.getState().errorMessage ?? t(language, 'settings.edit.failed'));
    } catch (reason) { setError(reason instanceof Error ? reason.message : String(reason)); }
    finally { setSaving(false); }
  };
  const save = () => {
    const next = parseSettingDraft(draft.text, definition.control === 'number');
    if (next === null) { setError(t(language, 'settings.edit.validNumber')); return; }
    const submitted = draft.text;
    void perform(async () => {
      const result = await onChange(definition.key, next);
      if (result !== null && result !== false) {
        const canonical = String(useSettingsStore.getState().effectiveSettings[definition.key] ?? defaultValue ?? '');
        setDraft((current) => current.text === submitted ? { saved: canonical, text: canonical } : reconcileSettingDraft(current, canonical));
        closeInstructions();
      }
      return result;
    });
  };
  const edit = (text: string) => { setDraft((current) => ({ ...current, text })); setError(null); };
  const onEditorKeyDown = (event: React.KeyboardEvent) => {
    if (!event.nativeEvent.isComposing && event.key === 'Escape' && (definition.control === 'number' || editingInstructions)) {
      event.preventDefault(); event.stopPropagation();
      if (!editingInstructions || !dirty) discard();
      return;
    }
    if (!event.nativeEvent.isComposing && !event.repeat && event.key === 'Enter' && (definition.control !== 'textarea' || event.metaKey || event.ctrlKey)) {
      event.preventDefault(); event.stopPropagation(); if (dirty && !disabled && !saving) save();
    }
  };

  const renderControl = () => {
    if (definition.control === 'boolean') {
      return (
        <ToggleSwitch
          aria-label={definition.label} aria-describedby={helpId}
          checked={Boolean(value)}
          disabled={disabled || saving}
          onChange={(event) => { const next = event.target.checked; void perform(() => onChange(definition.key, next)); }}
        />
      );
    }

    if (definition.control === 'number') {
      return (
        <input
          className="settings-field__input"
          aria-label={definition.label} aria-describedby={[helpId, editHintId].filter(Boolean).join(' ') || undefined}
          type="number"
          value={draft.text}
          disabled={disabled || saving}
          onChange={(event) => edit(event.target.value)}
          onKeyDown={onEditorKeyDown}
        />
      );
    }

    if (definition.control === 'select') {
      return (
        <NativeSelect
          className="settings-field__select"
          aria-label={definition.label} aria-describedby={helpId}
          value={String(value ?? defaultValue ?? '')}
          disabled={disabled || saving}
          onChange={(event) => { const next = event.target.value; void perform(() => onChange(definition.key, next)); }}
        >
          {!definition.options?.some(option => option.value === savedText) && <option value={savedText} disabled>
            {settingText(language, definition.key)?.options?.[savedText] ?? savedText}
          </option>}
          {(definition.options ?? []).map((option) => (
            <option key={option.value} value={option.value}>
              {option.label}
            </option>
          ))}
        </NativeSelect>
      );
    }

    if (definition.control === 'textarea') {
      if (collapsed) return (
        <Button ref={editButton} className="settings-field__edit-prompt" variant="secondary"
          aria-describedby={helpId} disabled={disabled || saving} onClick={() => setEditingInstructions(true)}>
          {t(language, 'settings.edit.open')}
        </Button>
      );
      return (
        <textarea
          className="settings-field__input settings-field__textarea"
          autoFocus={editingInstructions}
          aria-label={definition.label} aria-describedby={helpId}
          value={draft.text}
          disabled={disabled || saving}
          rows={6}
          onChange={(event) => edit(event.target.value)}
          onKeyDown={onEditorKeyDown}
        />
      );
    }

    return (
      <input
        className="settings-field__input"
        aria-label={definition.label} aria-describedby={helpId}
        type="text"
        value={draft.text}
        disabled={disabled || saving}
        onChange={(event) => edit(event.target.value)}
        onKeyDown={onEditorKeyDown}
      />
    );
  };

  return (
    <div ref={targetRef} tabIndex={-1} data-escape-layer={editingInstructions ? 'open' : undefined}
      className={`settings-field${compact ? ' settings-field--compact' : ''}${instructions ? ' settings-field--instructions' : ''}${multiline ? ' settings-field--multiline' : ''}`}
    >
      <div className="settings-field__main">
        <div className="settings-field__title-row">
          <span className="settings-field__label">{definition.label}</span>
        </div>
        <SettingsDescription id={helpId}>{definition.description}</SettingsDescription>
        {editHintId && <SettingsDescription id={editHintId}>{t(language, 'settings.edit.confirmNumber')}</SettingsDescription>}
      </div>
      <div className="settings-field__control" aria-busy={saving}>
        {renderControl()}
        {showActions && <div className="settings-field__edit-actions">
          <Button variant="primary" disabled={!dirty || disabled || saving} onClick={save}>{t(language, saving ? 'settings.edit.saving' : 'settings.edit.save')}</Button>
          <Button disabled={saving} onClick={discard}>{t(language, instructions ? 'settings.edit.cancel' : 'settings.edit.discard')}</Button>
        </div>}
        {error && <p className="settings-error" role="alert">{error}</p>}
      </div>
    </div>
  );
};

export default SettingsField;
