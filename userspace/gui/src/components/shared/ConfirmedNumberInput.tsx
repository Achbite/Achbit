import { useEffect, useRef, useState, type InputHTMLAttributes } from 'react';
import { t, type UiLanguage } from '../../i18n';
import { useInterfaceReloadGuard } from '../../services/interfaceReload';
import { reconcileSettingDraft } from '../settings-center/settingDraft';
import { Button } from '../../ui-components';

type Props = Omit<InputHTMLAttributes<HTMLInputElement>, 'type' | 'value' | 'defaultValue' | 'onChange' | 'onKeyDown'> & {
  value: number | undefined;
  language: UiLanguage;
  label: string;
  presets?: readonly { value: number; label: string }[];
  onCommit(value: number | undefined): Promise<boolean | void>;
  /** Forms can submit the current numeric draft without first pressing Enter. */
  onDraftChange?(value: number | undefined): void;
};

const sameNumber = (text: string, saved: string) => text === saved || text !== '' && saved !== '' && Number(text) === Number(saved);

export default function ConfirmedNumberInput({ value, language, label, presets, onCommit, onDraftChange, disabled, ...props }: Props) {
  const saved = value === undefined || !Number.isFinite(value) ? '' : String(value);
  const [draft, setDraft] = useState({ saved, text: saved });
  const [saving, setSaving] = useState(false);
  const pending = useRef(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => setDraft(current => current.saved !== saved && sameNumber(current.text, saved)
    ? { saved, text: saved } : reconcileSettingDraft(current, saved)), [saved]);
  useInterfaceReloadGuard(!sameNumber(draft.text, saved), label, saving);
  const resetDraft = () => {
    setDraft({ saved, text: saved }); setError(null); onDraftChange?.(value);
  };
  const commit = async (next: number | undefined) => {
    if (disabled || pending.current) return;
    pending.current = true; setSaving(true); setError(null);
    try {
      if (await onCommit(next) !== false) {
        const text = next === undefined ? '' : String(next);
        setDraft({ saved: text, text });
      }
    } catch (cause) { setError(cause instanceof Error ? cause.message : String(cause)); }
    finally { pending.current = false; setSaving(false); }
  };
  return <>
    <input {...props} type="number" value={draft.text} disabled={disabled || saving}
      title={props.title ?? t(language, 'settings.edit.confirmNumber')}
      onChange={event => {
        const input = event.target, text = input.value;
        setDraft(current => ({ ...current, text })); setError(null);
        // Native number inputs can expose an empty value for incomplete, invalid input.
        onDraftChange?.(text === '' && !input.validity.badInput ? undefined : input.valueAsNumber);
      }}
      onKeyDown={async event => {
        if (event.nativeEvent.isComposing || event.keyCode === 229 || event.repeat) return;
        if (event.key === 'Escape') {
          event.preventDefault(); event.stopPropagation();
          resetDraft(); return;
        }
        if (event.key !== 'Enter') return;
        event.preventDefault(); event.stopPropagation();
        const input = event.currentTarget;
        if (disabled || pending.current || !input.reportValidity() || input.value === saved) return;
        const next = input.value === '' ? undefined : input.valueAsNumber;
        if (next !== undefined && !Number.isFinite(next)) { setError(t(language, 'settings.edit.validNumber')); return; }
        await commit(next);
      }} />
    {presets?.map(preset => <Button key={preset.value} size="compact" disabled={disabled || saving}
      aria-label={`${label} · ${preset.label}`} aria-pressed={sameNumber(draft.text, String(preset.value))}
      onClick={() => preset.value === value ? resetDraft() : void commit(preset.value)}>{preset.label}</Button>)}
    {error && <span className="settings-error" role="alert">{error}</span>}
  </>;
}
