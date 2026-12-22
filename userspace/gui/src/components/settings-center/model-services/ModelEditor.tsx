import { ModelServiceFailure } from './ModelServiceFailure';
import { ConfirmRemoval } from '../ConfirmRemoval';
import { SettingsDescription } from '../SettingsDescription';
import { Button, DisclosureSummary, NativeSelect, ToggleSwitch } from '../../../ui-components';
import { useAutoDismiss } from '../../shared/useAutoDismiss';
import ConfirmedNumberInput from '../../shared/ConfirmedNumberInput';
import { modelReasoningEfforts, modelThinkingModes } from '@achbit/protocol';
import { t } from '../../../i18n';
import { useInterfaceReloadGuard } from '../../../services/interfaceReload';
import { useEffect, useId, useRef, useState } from 'react';
import type { ConnectionSummary, LlmProviderProfile, ProviderAdapterDescriptor } from '@achbit/protocol';
import { patchLlmProfiles, probeLlmProfile } from '../../../services/apiClient';
import { reconcileSettingFields } from '../settingDraft';
import { useModelLanguage, requireServiceData, asServiceError } from './modelServiceSettings';
import { ModelSettingsHelp } from './ModelSettingsHelp';

const editableFields = ['name', 'model', 'contextWindowTokens', 'maxOutputTokens', 'temperature'] as const;
const defaultContextWindow = 512_000;

export function newModelDraft(connectionId: string, adapter: ProviderAdapterDescriptor, modelInput = ''): LlmProviderProfile {
  const model = modelInput.trim();
  const preset = adapter.models.find(item => item.model === model);
  return { ...(preset ?? {
    name: model, model, kind: adapter.protocols[0],
    providerFlavor: adapter.models[0]?.providerFlavor ?? 'openai',
    contextWindowTokens: defaultContextWindow, maxOutputTokens: 16000, enabled: true,
  }), id: `model:${crypto.randomUUID()}`, connectionId };
}

// Applying a preset is an explicit action on a new, unsaved profile only.
export function selectNewModelPreset(profile: LlmProviderProfile, adapter: ProviderAdapterDescriptor, model: string): LlmProviderProfile {
  const preset = adapter.models.find(item => item.model === model.trim());
  if (!preset) return { ...profile, model };
  const name = !profile.name || adapter.models.some(item => item.name === profile.name) || profile.name === profile.model ? preset.name : profile.name;
  return { ...preset, id: profile.id, connectionId: profile.connectionId, name };
}

export default function ModelEditor({ profile, adapter, contextWindows, defaultId, onSaved, onRemove, reveal = false, onBusyChange }: {
  profile: LlmProviderProfile; adapter: ProviderAdapterDescriptor; defaultId?: string;
  contextWindows?: ConnectionSummary['contextWindows'];
  onSaved(): Promise<void>; onRemove?(): void; reveal?: boolean; onBusyChange?(busy: boolean): void;
}) {
  const { language } = useModelLanguage();
  const details = useRef<HTMLDetailsElement>(null);
  useEffect(() => {
    if (!reveal || !details.current) return;
    details.current.open = true;
    const frame = requestAnimationFrame(() => details.current?.scrollIntoView({ block: 'start' }));
    return () => cancelAnimationFrame(frame);
  }, [reveal]);
  const [draft, setDraft] = useState(profile);
  const [confirmed, setConfirmed] = useState(profile);
  const [presetRevision, setPresetRevision] = useState(0);
  const baseline = useRef(profile);
  const [busy, setBusy] = useState(false);
  const pending = useRef(false);
  const [feedback, setFeedback] = useState('');
  const [failure, setFailure] = useState<Error | null>(null);
  useEffect(() => {
    const previous = baseline.current;
    baseline.current = profile; setConfirmed(profile);
    setDraft(current => reconcileSettingFields(current, previous, profile));
  }, [profile]);
  useAutoDismiss(!failure && feedback, () => setFeedback(''));
  const changedFields = editableFields.filter(key => !Object.is(draft[key], confirmed[key]));
  const dirty = changedFields.length > 0;
  useInterfaceReloadGuard(!!onRemove || dirty, confirmed.name, busy);
  const set = <K extends keyof LlmProviderProfile>(key: K, value: LlmProviderProfile[K]) => setDraft(p => ({ ...p, [key]: value }));
  const perform = async (action: () => Promise<void>): Promise<boolean> => {
    if (pending.current) return false;
    pending.current = true; setBusy(true); onBusyChange?.(true); setFeedback(''); setFailure(null);
    try { await action(); return true; }
    catch (error) { setFailure(asServiceError(error)); return false; }
    finally { pending.current = false; setBusy(false); onBusyChange?.(false); }
  };
  const persist = async (next: LlmProviderProfile, keys: readonly (keyof LlmProviderProfile)[]) => {
    const result = requireServiceData(await patchLlmProfiles({ profile: next }));
    const saved = result.profiles.find(item => item.id === profile.id);
    if (!saved) throw new Error('Saved model is missing from the response');
    const previous = baseline.current;
    baseline.current = saved; setConfirmed(saved);
    setDraft(current => {
      const merged = reconcileSettingFields(current, previous, saved);
      for (const key of keys) {
        if (Object.hasOwn(saved, key)) Object.assign(merged, { [key]: saved[key] });
        else delete merged[key];
      }
      return merged;
    });
    await onSaved();
  };
  const choose = async (patches: Partial<LlmProviderProfile>): Promise<boolean> => {
    if (onRemove) {
      // Explicit choices are the Escape baseline for this unsaved model. Typing only edits the draft.
      setDraft(current => ({ ...current, ...patches }));
      setConfirmed(current => ({ ...current, ...patches }));
      return true;
    }
    return perform(async () => {
      await persist({ ...baseline.current, ...patches }, Object.keys(patches) as (keyof LlmProviderProfile)[]);
      setFeedback(t(language, 'settings.modelEditor.saved'));
    });
  };
  const selected = onRemove ? draft : confirmed;
  const editModel = (model: string) => {
    if (!onRemove) { set('model', model); return; }
    const next = selectNewModelPreset(draft, adapter, model);
    setDraft(next);
    if (adapter.models.some(item => item.model === next.model)) {
      setConfirmed(next);
      // Reapplying the same preset also replaces unconfirmed numeric text.
      setPresetRevision(revision => revision + 1);
    }
  };
  const contextId = useId();
  const contextLabel = t(language, 'settings.modelEditor.contextWindow');
  const capacity = contextWindows?.[draft.model];
  const target = Math.min(draft.contextWindowTokens ?? 2, typeof capacity === 'number' ? capacity : Infinity);
  const contextHint = () => {
    if (typeof capacity !== 'number' || !draft.contextWindowTokens) return t(language, 'settings.modelEditor.accountLimits');
    const values = { capacity: capacity.toLocaleString(language), target: target.toLocaleString(language) };
    const window = draft.contextWindowTokens > capacity
      ? t(language, 'settings.modelEditor.cappedWindow', values)
      : t(language, 'settings.modelEditor.workingWindow', values);
    if (adapter.id === 'openai-codex' && draft.maxOutputTokens && target > draft.maxOutputTokens) {
      return window + ' · ' + t(language, 'settings.modelEditor.fixedPressure', {
        output: draft.maxOutputTokens.toLocaleString(language), pressure: (target - draft.maxOutputTokens).toLocaleString(language),
      });
    }
    return window + ' · ' + t(language, 'settings.modelEditor.accountLimits');
  };
  const efforts = modelReasoningEfforts(selected, adapter.id);
  const thinkingModes = modelThinkingModes(selected, adapter.id);
  const unsupportedEffort = selected.reasoningEffort !== undefined && !efforts.includes(selected.reasoningEffort);
  const unsupportedThinking = selected.thinking !== undefined && !thinkingModes.includes(selected.thinking);
  const saveChanges = (keys: readonly (keyof LlmProviderProfile)[]) => perform(async () => {
    const changes = Object.fromEntries(keys.map(key => [key, draft[key]]));
    await persist(onRemove ? draft : { ...baseline.current, ...changes }, keys);
    setFeedback(t(language, 'settings.modelEditor.saved'));
  });
  const submitChanges = (form: HTMLFormElement) => {
    if (busy || !onRemove && !dirty) return;
    if (onRemove) {
      if (!form.reportValidity()) return;
    } else {
      // Partial edits validate only submitted fields. The Host checks the merged profile.
      for (const key of changedFields) {
        const input = form.elements.namedItem(key);
        if (input instanceof HTMLInputElement && !input.reportValidity()) return;
      }
    }
    void saveChanges(onRemove ? Object.keys(draft) as (keyof LlmProviderProfile)[] : changedFields);
  };
  const numeric = (key: 'maxOutputTokens' | 'temperature', label: string, constraints: { min: number; max?: number; step?: number; required?: boolean }) =>
    <ConfirmedNumberInput key={presetRevision} {...constraints} name={key} value={confirmed[key]} language={language} label={label} disabled={busy}
      onCommit={value => choose({ [key]: value })} onDraftChange={value => set(key, value)} />;
  return <details ref={details} className="model-editor" data-profile-id={profile.id} open={onRemove || reveal ? true : undefined}>
    <DisclosureSummary><strong>{confirmed.name}</strong><span>{confirmed.model}{profile.id === defaultId ? ` · ${t(language, 'settings.modelEditor.defaultForNewChats')}` : ''}</span></DisclosureSummary>
    <form noValidate={!onRemove} onKeyDown={event => {
      const input = event.target as HTMLInputElement;
      if (event.key !== 'Enter' || event.defaultPrevented || event.nativeEvent.isComposing || event.keyCode === 229 || event.repeat
        || input.tagName !== 'INPUT' || input.type !== 'text') return;
      event.preventDefault();
      if (busy) return;
      if (onRemove) submitChanges(event.currentTarget);
      else {
        const textFields = changedFields.filter(key => key === 'name' || key === 'model');
        if (textFields.length) void saveChanges(textFields);
      }
    }} onSubmit={event => {
      event.preventDefault();
      submitChanges(event.currentTarget);
    }}>
      <fieldset disabled={busy}>
        <div className="model-form-grid">
          <label>{t(language, 'settings.modelEditor.displayName')}<input name="name" required value={draft.name} onChange={event => set('name', event.target.value)} /></label>
          <label>{t(language, 'settings.modelEditor.model')}<input name="model" required value={draft.model} list={`models-${profile.id}`} onChange={event => editModel(event.target.value)} /><datalist id={`models-${profile.id}`}>{adapter.models.map(model => <option key={model.model} value={model.model} />)}</datalist></label>
          <label className="model-wide">{t(language, 'settings.modelEditor.apiProtocol')}<NativeSelect value={selected.kind} onChange={event => void choose({ kind: event.target.value as LlmProviderProfile['kind'], hostedWebSearch: undefined,
            ...(event.target.value !== 'openaiCompatible' ? { fileInputMediaTypes: [] } : {}) })}>{adapter.protocols.map(kind => <option key={kind} value={kind}>{kind === 'responses' ? 'Responses API' : kind === 'openaiCompatible' ? 'Chat Completions' : kind === 'anthropic' ? 'Anthropic Messages' : 'Ollama'}</option>)}</NativeSelect></label>
          <div className="model-context-row">
            <div>
              <label htmlFor={contextId}>{contextLabel}</label>
              <SettingsDescription id={`${contextId}-hint`}>{contextHint()}</SettingsDescription>
            </div>
            <div>
              <ConfirmedNumberInput key={presetRevision} id={contextId} aria-describedby={`${contextId}-hint`} name="contextWindowTokens"
                min={2} required value={confirmed.contextWindowTokens} language={language} label={contextLabel} disabled={busy}
                onCommit={contextWindowTokens => choose({ contextWindowTokens })} onDraftChange={value => set('contextWindowTokens', value)} />
            </div>
          </div>
          <label>{t(language, 'settings.modelEditor.maximumOutput')}{numeric('maxOutputTokens', t(language, 'settings.modelEditor.maximumOutput'), { min: 1, max: target - 1, required: true })}</label>
          <label>{t(language, 'settings.modelEditor.webSearch')}<NativeSelect disabled={selected.kind !== 'responses'}  value={selected.hostedWebSearch ?? ''} onChange={event => void choose({ hostedWebSearch: event.target.value ? 'web_search' : undefined })}><option value="">{t(language, 'settings.modelEditor.off')}</option><option value="web_search">{t(language, 'settings.modelEditor.providerSearch')}</option></NativeSelect>{selected.kind !== 'responses' && <SettingsDescription>{t(language, 'settings.modelEditor.searchUnavailable')}</SettingsDescription>}</label>
          <label>{t(language, 'settings.modelEditor.imageInput')}<NativeSelect value={selected.imageInput === undefined ? '' : String(selected.imageInput)} onChange={event => void choose({ imageInput: event.target.value === '' ? undefined : event.target.value === 'true' })}><option value="">{t(language, 'settings.modelEditor.modelPreset')}</option><option value="true">{t(language, 'settings.modelEditor.supported')}</option><option value="false">{t(language, 'settings.modelEditor.unsupported')}</option></NativeSelect></label>
          <label>{t(language, 'settings.modelEditor.pdfInput')}<NativeSelect disabled={selected.kind !== 'openaiCompatible'}

            value={String(selected.fileInputMediaTypes?.includes('application/pdf') === true)}
            onChange={event => void choose({ fileInputMediaTypes: event.target.value === 'true' ? ['application/pdf'] : [] })}>
            <option value="false">{t(language, 'settings.modelEditor.unsupported')}</option><option value="true">{t(language, 'settings.modelEditor.supported')}</option>
          </NativeSelect>{selected.kind !== 'openaiCompatible' && <SettingsDescription>{t(language, 'settings.modelEditor.pdfUnavailable')}</SettingsDescription>}</label>
        </div>
        <details className="model-advanced"><DisclosureSummary>{t(language, 'settings.modelEditor.moreOptions')}</DisclosureSummary><div className="model-form-grid">
          <label>{t(language, 'settings.modelEditor.thinking')}<NativeSelect value={selected.thinking ?? ''} onChange={event => void choose({ thinking: (event.target.value || undefined) as LlmProviderProfile['thinking'] })}><option value="">{t(language, 'settings.llm.serviceDefault')}</option>{unsupportedThinking && <option value={selected.thinking} disabled>{t(language, 'settings.modelEditor.disabledUnsupported')}</option>}{thinkingModes.map(value => <option key={value} value={value}>{value === 'enabled' ? t(language, 'settings.modelEditor.enabled') : t(language, 'settings.modelEditor.disabled')}</option>)}</NativeSelect></label>
          <label>{t(language, 'settings.llm.reasoningEffort')}<NativeSelect value={selected.reasoningEffort ?? ''} disabled={selected.thinking === 'disabled' || efforts.length === 0 && !unsupportedEffort} onChange={event => void choose({ reasoningEffort: (event.target.value || undefined) as LlmProviderProfile['reasoningEffort'] })}><option value="">{t(language, 'settings.llm.serviceDefault')}</option>{unsupportedEffort && <option value={selected.reasoningEffort} disabled>{t(language, `settings.llm.effort.${selected.reasoningEffort}`)}</option>}{efforts.map(value => <option key={value} value={value}>{t(language, `settings.llm.effort.${value}`)}</option>)}</NativeSelect></label>
          {(unsupportedThinking || unsupportedEffort) && <p className="model-wide" role="alert">{t(language, 'settings.modelEditor.thinkingUnsupported')}</p>}
          <label>{t(language, 'settings.modelEditor.temperature')}{numeric('temperature', t(language, 'settings.modelEditor.temperature'), { min: 0, max: 2, step: 0.1 })}</label>
          {adapter.id === 'custom' && <label>{t(language, 'settings.modelEditor.protocolBehavior')}<NativeSelect value={selected.providerFlavor} onChange={event => void choose({ providerFlavor: event.target.value as LlmProviderProfile['providerFlavor'] })}>{['openai','deepseek','zhipu','moonshot'].map(value => <option key={value}>{value}</option>)}</NativeSelect></label>}
        </div></details>
        <div className="model-actions"><label className="model-check"><ToggleSwitch checked={selected.enabled} onChange={event => void choose({ enabled: event.target.checked })} />{t(language, 'settings.modelEditor.enabled')}</label>
          <Button variant="secondary" disabled={!!onRemove} onClick={() => void perform(async () => { const result = requireServiceData(await probeLlmProfile({ profileId: profile.id })); if (!result.ok) throw new Error(result.error); setFeedback(`${t(language, 'settings.modelEditor.connected')} · ${result.latencyMs} ms`); })}>{t(language, 'settings.modelEditor.test')}</Button><ModelSettingsHelp>{t(language, 'settings.modelEditor.testRequestCost')}</ModelSettingsHelp>
          {!onRemove && profile.id !== defaultId && <Button variant="secondary" disabled={!confirmed.enabled} onClick={() => void perform(async () => { requireServiceData(await patchLlmProfiles({ defaultProfileId: profile.id })); await onSaved(); })}>{t(language, 'settings.modelEditor.setAsNewChatDefault')}</Button>}
          {onRemove ? <Button variant="ghost" onClick={onRemove}>{t(language, 'settings.modelEditor.cancel')}</Button>
            : <ConfirmRemoval language={language} label={t(language, 'settings.modelEditor.remove')} name={profile.name} disabled={busy}
                remove={async () => { await perform(async () => { requireServiceData(await patchLlmProfiles({removeProfileId:profile.id})); await onSaved(); }); }}/>}

          <Button variant="primary" className="model-push" type={onRemove || dirty ? 'submit' : 'button'} disabled={busy || !onRemove && !dirty}
            onClick={event => {
              event.preventDefault();
              if (event.currentTarget.form) submitChanges(event.currentTarget.form);
            }}>
            {onRemove ? t(language, 'settings.modelEditor.addModel') : t(language, 'settings.modelEditor.saveChanges')}
          </Button>
        </div>
      </fieldset>
      {failure ? <ModelServiceFailure error={failure} language={language} />
        : <div className={!busy && !dirty && !onRemove ? 'model-feedback' : 'model-save-state'}
          role="status">{busy ? t(language, 'settings.modelEditor.working')
          : dirty ? t(language, 'settings.modelEditor.unsavedChanges')
          : feedback || (!onRemove ? t(language, 'settings.modelEditor.saved') : '')}</div>}
    </form>
  </details>;
}
