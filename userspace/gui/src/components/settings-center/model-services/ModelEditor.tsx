import { ConfirmRemoval } from '../ConfirmRemoval';
import { SettingsDescription } from '../SettingsDescription';
import { Button, DisclosureSummary, NativeSelect, ToggleSwitch } from '../../../ui-components';
import { useAutoDismiss } from '../../shared/useAutoDismiss';
import ConfirmedNumberInput from '../../shared/ConfirmedNumberInput';
import { modelReasoningEfforts, modelThinkingModes } from '@achbit/protocol';
import { t } from '../../../i18n';
import { useInterfaceReloadGuard } from '../../../services/interfaceReload';
import { useEffect, useId, useRef, useState } from 'react';
import type { LlmProviderProfile, ProviderAdapterDescriptor } from '@achbit/protocol';
import { patchLlmProfiles, probeLlmProfile } from '../../../services/apiClient';
import { reconcileSettingFields } from '../settingDraft';
import { useModelLanguage, requireServiceData, serviceErrorMessage } from './modelServiceSettings';
import { ModelSettingsHelp } from './ModelSettingsHelp';

const editableFields = ['name', 'model', 'contextWindowTokens', 'maxOutputTokens', 'temperature'] as const;
const defaultContextWindow = 512_000;
const contextPresets = [{ value: defaultContextWindow, label: '512K' }, { value: 1_000_000, label: '1M' }];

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

export default function ModelEditor({ profile, adapter, defaultId, onSaved, onRemove, reveal = false, onBusyChange }: {
  profile: LlmProviderProfile; adapter: ProviderAdapterDescriptor; defaultId?: string;
  onSaved(): Promise<void>; onRemove?(): void; reveal?: boolean; onBusyChange?(busy: boolean): void;
}) {
  const { text, language } = useModelLanguage();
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
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    const previous = baseline.current;
    baseline.current = profile; setConfirmed(profile);
    setDraft(current => reconcileSettingFields(current, previous, profile));
  }, [profile]);
  useAutoDismiss(!failed && feedback, () => setFeedback(''));
  const changedFields = editableFields.filter(key => !Object.is(draft[key], confirmed[key]));
  const dirty = changedFields.length > 0;
  useInterfaceReloadGuard(!!onRemove || dirty, confirmed.name, busy);
  const set = <K extends keyof LlmProviderProfile>(key: K, value: LlmProviderProfile[K]) => setDraft(p => ({ ...p, [key]: value }));
  const perform = async (action: () => Promise<void>): Promise<boolean> => {
    if (pending.current) return false;
    pending.current = true; setBusy(true); onBusyChange?.(true); setFeedback(''); setFailed(false);
    try { await action(); return true; }
    catch (error) { setFailed(true); setFeedback(serviceErrorMessage(error)); return false; }
    finally { pending.current = false; setBusy(false); onBusyChange?.(false); }
  };
  const persist = async (next: LlmProviderProfile, keys: readonly (keyof LlmProviderProfile)[]) => {
    const result = requireServiceData(await patchLlmProfiles({ profile: next }));
    const saved = result.profiles.find(item => item.id === profile.id);
    if (!saved) throw new Error('Saved model is missing from the response.');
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
      setFeedback(text('已保存', 'Saved'));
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
  const contextLabel = text('上下文窗口', 'Context window');
  const presetWindow = adapter.models.find(item => item.model === selected.model)?.contextWindowTokens;
  const efforts = modelReasoningEfforts(selected, adapter.id);
  const thinkingModes = modelThinkingModes(selected, adapter.id);
  const unsupportedEffort = selected.reasoningEffort !== undefined && !efforts.includes(selected.reasoningEffort);
  const unsupportedThinking = selected.thinking !== undefined && !thinkingModes.includes(selected.thinking);
  const saveChanges = (keys: readonly (keyof LlmProviderProfile)[]) => perform(async () => {
    const changes = Object.fromEntries(keys.map(key => [key, draft[key]]));
    await persist(onRemove ? draft : { ...baseline.current, ...changes }, keys);
    setFeedback(text('已保存', 'Saved'));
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
    <DisclosureSummary><strong>{confirmed.name}</strong><span>{confirmed.model}{profile.id === defaultId ? ` · ${text('新对话默认', 'New chat default')}` : ''}</span></DisclosureSummary>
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
          <label>{text('显示名称', 'Display name')}<input name="name" required value={draft.name} onChange={event => set('name', event.target.value)} /></label>
          <label>{text('模型', 'Model')}<input name="model" required value={draft.model} list={`models-${profile.id}`} onChange={event => editModel(event.target.value)} /><datalist id={`models-${profile.id}`}>{adapter.models.map(model => <option key={model.model} value={model.model} />)}</datalist></label>
          <label className="model-wide">{text('API 协议', 'API protocol')}<NativeSelect value={selected.kind} onChange={event => void choose({ kind: event.target.value as LlmProviderProfile['kind'], hostedWebSearch: undefined,
            ...(event.target.value !== 'openaiCompatible' ? { fileInputMediaTypes: [] } : {}) })}>{adapter.protocols.map(kind => <option key={kind} value={kind}>{kind === 'responses' ? 'Responses API' : kind === 'openaiCompatible' ? 'Chat Completions' : kind === 'anthropic' ? 'Anthropic Messages' : 'Ollama'}</option>)}</NativeSelect></label>
          <div className="model-context-row">
            <div>
              <label htmlFor={contextId}>{contextLabel}</label>
              <SettingsDescription id={`${contextId}-hint`}>{text('实际可用上限取决于服务商和账号。', 'Your provider and account determine the actual limit.')}</SettingsDescription>
            </div>
            <div className="model-context-value">
              <ConfirmedNumberInput key={presetRevision} id={contextId} aria-describedby={`${contextId}-hint`} name="contextWindowTokens"
                min={2} required value={confirmed.contextWindowTokens} language={language} label={contextLabel} disabled={busy}
                presets={presetWindow !== undefined && presetWindow < defaultContextWindow ? undefined : contextPresets}
                onCommit={contextWindowTokens => choose({ contextWindowTokens })} onDraftChange={value => set('contextWindowTokens', value)} />
            </div>
          </div>
          <label>{text('最大输出', 'Maximum output')}{numeric('maxOutputTokens', text('最大输出', 'Maximum output'), { min: 1, max: (draft.contextWindowTokens ?? 2) - 1, required: true })}</label>
          <label>{text('联网搜索', 'Web search')}<NativeSelect disabled={selected.kind !== 'responses'}  value={selected.hostedWebSearch ?? ''} onChange={event => void choose({ hostedWebSearch: event.target.value ? 'web_search' : undefined })}><option value="">{text('关闭', 'Off')}</option><option value="web_search">{text('服务原生搜索', 'Provider search')}</option></NativeSelect>{selected.kind !== 'responses' && <SettingsDescription>{text('当前协议未接入服务原生搜索', 'Provider search is unavailable for this protocol')}</SettingsDescription>}</label>
          <label>{text('图片输入', 'Image input')}<NativeSelect value={selected.imageInput === undefined ? '' : String(selected.imageInput)} onChange={event => void choose({ imageInput: event.target.value === '' ? undefined : event.target.value === 'true' })}><option value="">{text('模型预设', 'Model preset')}</option><option value="true">{text('支持', 'Supported')}</option><option value="false">{text('不支持', 'Unsupported')}</option></NativeSelect></label>
          <label>{text('PDF 输入', 'PDF input')}<NativeSelect disabled={selected.kind !== 'openaiCompatible'}

            value={String(selected.fileInputMediaTypes?.includes('application/pdf') === true)}
            onChange={event => void choose({ fileInputMediaTypes: event.target.value === 'true' ? ['application/pdf'] : [] })}>
            <option value="false">{text('不支持', 'Unsupported')}</option><option value="true">{text('支持', 'Supported')}</option>
          </NativeSelect>{selected.kind !== 'openaiCompatible' && <SettingsDescription>{text('当前协议尚未接入原生 PDF 输入', 'Native PDF input is unavailable for this protocol')}</SettingsDescription>}</label>
        </div>
        <details className="model-advanced"><DisclosureSummary>{text('更多参数', 'More options')}</DisclosureSummary><div className="model-form-grid">
          <label>Thinking<NativeSelect value={selected.thinking ?? ''} onChange={event => void choose({ thinking: (event.target.value || undefined) as LlmProviderProfile['thinking'] })}><option value="">{t(language, 'settings.llm.serviceDefault')}</option>{unsupportedThinking && <option value={selected.thinking} disabled>{text('关闭（当前模型不支持）', 'Disabled (unavailable for this model)')}</option>}{thinkingModes.map(value => <option key={value} value={value}>{value === 'enabled' ? text('启用', 'Enabled') : text('关闭', 'Disabled')}</option>)}</NativeSelect></label>
          <label>{t(language, 'settings.llm.reasoningEffort')}<NativeSelect value={selected.reasoningEffort ?? ''} disabled={selected.thinking === 'disabled' || efforts.length === 0 && !unsupportedEffort} onChange={event => void choose({ reasoningEffort: (event.target.value || undefined) as LlmProviderProfile['reasoningEffort'] })}><option value="">{t(language, 'settings.llm.serviceDefault')}</option>{unsupportedEffort && <option value={selected.reasoningEffort} disabled>{t(language, `settings.llm.effort.${selected.reasoningEffort}`)}</option>}{efforts.map(value => <option key={value} value={value}>{t(language, `settings.llm.effort.${value}`)}</option>)}</NativeSelect></label>
          {(unsupportedThinking || unsupportedEffort) && <p className="model-wide" role="alert">{text('已保存的思考参数不适用于此模型，请重新选择。', 'Saved thinking settings are unavailable for this model. Choose supported values.')}</p>}
          <label>Temperature{numeric('temperature', 'Temperature', { min: 0, max: 2, step: 0.1 })}</label>
          {adapter.id === 'custom' && <label>{text('协议行为', 'Protocol behavior')}<NativeSelect value={selected.providerFlavor} onChange={event => void choose({ providerFlavor: event.target.value as LlmProviderProfile['providerFlavor'] })}>{['openai','deepseek','zhipu','moonshot'].map(value => <option key={value}>{value}</option>)}</NativeSelect></label>}
        </div></details>
        <div className="model-actions"><label className="model-check"><ToggleSwitch checked={selected.enabled} onChange={event => void choose({ enabled: event.target.checked })} />{text('启用', 'Enabled')}</label>
          <Button variant="secondary" disabled={!!onRemove} onClick={() => void perform(async () => { const result = requireServiceData(await probeLlmProfile({ profileId: profile.id })); if (!result.ok) throw new Error(result.error); setFeedback(`${text('连接可用', 'Connected')} · ${result.latencyMs} ms`); })}>{text('探测', 'Test')}</Button><ModelSettingsHelp>{text('发送一次测试请求，计入用量。', 'Send one test request. It counts towards usage.')}</ModelSettingsHelp>
          {!onRemove && profile.id !== defaultId && <Button variant="secondary" disabled={!confirmed.enabled} onClick={() => void perform(async () => { requireServiceData(await patchLlmProfiles({ defaultProfileId: profile.id })); await onSaved(); })}>{text('设为新对话默认', 'Set as new chat default')}</Button>}
          {onRemove ? <Button variant="ghost" onClick={onRemove}>{text('取消','Cancel')}</Button>
            : <ConfirmRemoval language={language} label={text('移除','Remove')} name={profile.name} disabled={busy}
                remove={async () => { await perform(async () => { requireServiceData(await patchLlmProfiles({removeProfileId:profile.id})); await onSaved(); }); }}/>}

          <Button variant="primary" className="model-push" type={onRemove || dirty ? 'submit' : 'button'} disabled={busy || !onRemove && !dirty}
            onClick={event => {
              event.preventDefault();
              if (event.currentTarget.form) submitChanges(event.currentTarget.form);
            }}>
            {onRemove ? text('添加模型', 'Add model') : text('保存修改', 'Save changes')}
          </Button>
        </div>
      </fieldset>
      <div className={failed ? 'settings-error' : !busy && !dirty && !onRemove ? 'model-feedback' : 'model-save-state'}
        role={failed ? 'alert' : 'status'}>{busy ? text('正在处理…', 'Working…') : failed ? feedback
          : dirty ? text('有未保存的修改', 'Unsaved changes')
          : feedback || (!onRemove ? text('已保存', 'Saved') : '')}</div>
    </form>
  </details>;
}
