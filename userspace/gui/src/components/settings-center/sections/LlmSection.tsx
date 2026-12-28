import { ModelServiceFailure } from '../model-services/ModelServiceFailure';
import { ConfirmRemoval } from '../ConfirmRemoval';
import { useAutoDismiss } from '../../shared/useAutoDismiss';
import { captureFocusReturn, returnInteractionFocus, useInteractionFocus, type FocusReturn } from '../../shared/interactionFocus';
import { Button, DisclosureSummary, NativeSelect } from '../../../ui-components';
import { connectedModelReasoningEfforts, type UserSettings } from '@achbit/protocol';
import { t } from '../../../i18n';
import { useInterfaceReloadGuard } from '../../../services/interfaceReload';
import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from 'react';
import type { ConnectionSummary, ConnectionsResult, LlmProviderProfile, LlmProfilesResult, ModelConnection, ProviderAdapterDescriptor, UsageReport } from '@achbit/protocol';
import { getLlmProfiles, getModelConnections, patchModelConnections, queryModelUsage } from '../../../services/apiClient';
import { useLocalAgentStore } from '../../../state/localAgentStore';
import { useSettingsStore } from '../../../state/settingsStore';
import { useSettingsSearchEntries } from '../settingsSearch';
import { SettingsDescription } from '../SettingsDescription';
import { useSettingsEscape } from '../useSettingsEscape';
import { AgentSettingsSection } from './CategorizedSettingsSections';
import ModelEditor, { newModelDraft } from '../model-services/ModelEditor';
import ModelPickerDialog from '../model-services/ModelPickerDialog';
import SubscriptionAuth, { subscriptionLoginLabel } from '../model-services/SubscriptionAuth';
import UsageView from '../model-services/UsageView';
import SubagentSettings from '../model-services/SubagentSettings';
import type { ModelSettingsTarget } from '../modelSettingsNavigation';
import { ModelServiceError, requireServiceData, asServiceError, useModelLanguage } from '../model-services/modelServiceSettings';
import { ModelSettingsHelp } from '../model-services/ModelSettingsHelp';
import { formatUsageTokens, periodQuery } from '../model-services/usageFormatting';
import { UsageCost } from '../model-services/UsageCost';
import { UiSettingsContributions, useDisplayTheme } from '../../../ui-plugins/UiPlugins';
import '../model-services/modelServices.css';

type Page = { kind: 'list' } | { kind: 'usage'; connectionId?: string } | { kind: 'web' } |
  { kind: 'connection'; id: string; profileId?: string } | { kind: 'new'; mode: 'metered' | 'subscription' };

function ApprovalReviewerModel({ profiles, connections }: { profiles: LlmProviderProfile[]; connections: ModelConnection[] }) {
  const { language } = useModelLanguage();
  const helpId = useId();
  const selected = useSettingsStore(state => String(state.effectiveSettings['agent.approvalReview.profileId'] ?? ''));
  const effort = useSettingsStore(state => String(state.effectiveSettings['agent.approvalReview.reasoningEffort'] ?? ''));
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<Error | string>('');
  const conversationModel = useLocalAgentStore(state => state.selectedProfileId);
  const profile = profiles.find(profile => profile.id === (selected || conversationModel));
  const available = profiles.filter(profile => profile.enabled);
  const efforts = connectedModelReasoningEfforts(profile, connections);
  const unsupportedEffort = !!effort && (profile?.thinking === 'disabled' || !efforts.some(value => value === effort));
  const save = async (patches: UserSettings) => {
    setSaving(true); setError('');
    try {
      const activation = await useSettingsStore.getState().patchUserSettingsBatch(patches);
      if (!activation) setError(useSettingsStore.getState().errorMessage ?? t(language, 'settings.common.saveFailed'));
    } catch (error) { setError(asServiceError(error)); }
    finally { setSaving(false); }
  };
  return <details className="model-editor model-divider">
    <DisclosureSummary aria-describedby={helpId}><span><strong>{t(language, 'settings.approvalReview.title')}</strong><SettingsDescription id={helpId}>{t(language,'settings.approvalReview.description')}</SettingsDescription></span>
      <span>{selected ? profile?.name ?? t(language, 'settings.approvalReview.unavailable') : t(language, 'settings.approvalReview.conversationModel')}
        {effort ? ` · ${t(language, `settings.llm.effort.${effort}`)}` : ''}</span></DisclosureSummary>
    <div className="model-form-grid model-reviewer-settings">
      <label>{t(language, 'settings.approvalReview.providerModel')}
        <NativeSelect value={selected} disabled={saving} onChange={event => {
          const next = profiles.find(profile => profile.id === (event.target.value || conversationModel));
          void save({ 'agent.approvalReview.profileId': event.target.value,
            ...(next?.thinking === 'disabled' || effort && !connectedModelReasoningEfforts(next, connections).some(value => value === effort)
              ? { 'agent.approvalReview.reasoningEffort': '' } : {}) });
        }}>
          <option value="">{t(language, 'settings.approvalReview.useConversationModel')}</option>
          {selected && !available.some(profile => profile.id === selected) && <option value={selected}>{selected}</option>}
          {connections.map(connection => <optgroup key={connection.id} label={connection.name}>
            {available.filter(profile => profile.connectionId === connection.id).map(profile => <option key={profile.id} value={profile.id}>{profile.name} · {profile.model}</option>)}
          </optgroup>)}
        </NativeSelect>
      </label>
      <label>{t(language, 'settings.llm.reasoningEffort')}
        <NativeSelect value={effort} disabled={saving} onChange={event => void save({ 'agent.approvalReview.reasoningEffort': event.target.value })}>
          <option value="">{profile?.thinking === 'disabled' ? t(language, 'agent.profile.thinkingDisabled') : t(language, 'settings.approvalReview.inheritEffort')}</option>
          {effort && !efforts.some(value => value === effort) && <option value={effort} disabled>{t(language, `settings.llm.effort.${effort}`)}</option>}
          {efforts.map(value => <option key={value} value={value} disabled={profile?.thinking === 'disabled'}>{t(language, `settings.llm.effort.${value}`)}</option>)}
        </NativeSelect>
      </label>
      {unsupportedEffort && <p className="model-wide" role="alert">{t(language, 'settings.approvalReview.effortUnavailable')}</p>}
      {error && <ModelServiceFailure error={error} language={language} wide />}
    </div>
  </details>;
}
export function adapterCredentialKind(adapter: ProviderAdapterDescriptor): ModelConnection['credentialKind'] {
  if (adapter.authMethods.includes('apiKey')) return 'apiKey';
  if (adapter.authMethods.includes('browser') || adapter.authMethods.includes('deviceCode')) return 'oauth';
  return 'none';
}

function connectionSettings(connection: ModelConnection): ModelConnection {
  const { id, name, adapterId, billingMode, baseUrl, credentialKind } = connection;
  return { id, name, adapterId, billingMode, baseUrl, credentialKind };
}

export function ConnectionDetail({ current, adapters, profiles, defaultId, mode, onMode, onSaved, onBack, targetProfileId }: {
  current?: ConnectionSummary; adapters: ProviderAdapterDescriptor[]; profiles: LlmProviderProfile[];
  targetProfileId?: string; defaultId?: string; mode: 'metered' | 'subscription'; onMode?(mode: 'metered' | 'subscription'): void; onSaved(id?: string): Promise<ConnectionsResult>; onBack(): void;
}) {
  const { language } = useModelLanguage();
  const theme = useDisplayTheme();
  const available = adapters.filter(a => a.billingModes.includes(mode));
  const first = available[0];
  const [draft, setDraft] = useState<ModelConnection>(current ? connectionSettings(current) : {
    id: `connection:${crypto.randomUUID()}`, name: first.name, adapterId: first.id, billingMode: mode,
    baseUrl: first.defaultBaseUrl, credentialKind: adapterCredentialKind(first),
  });
  const adapter = adapters.find(a => a.id === draft.adapterId)!;
  const [apiKey, setApiKey] = useState('');
  const [initialModel, setInitialModel] = useState(first.models[0]?.model ?? '');
  const [pickerOpen, setPickerOpen] = useState(false);
  const [modelAdded, setModelAdded] = useState(false);
  useAutoDismiss(modelAdded, () => setModelAdded(false));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<Error | string>('');
  const [saved, setSaved] = useState(false);
  useAutoDismiss(saved, () => setSaved(false));
  const models = profiles.filter(p => p.connectionId === draft.id);
  // An API key belongs to the edited snapshot. OAuth sign-in refreshes its own reference.
  const [baseline, setBaseline] = useState({ settings: draft, credentialRef: current?.credentialRef });
  const expectedConnection = { ...baseline.settings,
    credentialRef: draft.credentialKind === 'oauth' ? current?.credentialRef : baseline.credentialRef };
  const initialModelBaseline = useRef(initialModel);
  const dirty = !!apiKey || !current && initialModel !== initialModelBaseline.current || JSON.stringify(draft) !== JSON.stringify(baseline.settings);
  useInterfaceReloadGuard(dirty, draft.name, busy);
  const resetDraft = (catalog: ConnectionsResult) => {
    const entry = catalog.connections.find(c => c.id === draft.id);
    if (!entry) return;
    const settings = connectionSettings(entry);
    setBaseline({ settings, credentialRef: entry.credentialRef });
    setDraft(settings);
    setApiKey('');
  };
  const refresh = async () => { await onSaved(); };
  const reload = async () => {
    setBusy(true); setError(''); setSaved(false);
    try { resetDraft(await onSaved()); }
    catch (e) { setError(asServiceError(e)); }
    finally { setBusy(false); }
  };
  const save = async () => {
    setBusy(true); setError(''); setSaved(false);
    try {
      const savedCatalog = requireServiceData(await patchModelConnections({
        connection: draft, expectedConnection: current ? expectedConnection : null,
        ...(apiKey ? { apiKey } : {}),
        ...(!current ? { profile: newModelDraft(draft.id, adapter, initialModel) } : {}),
      }));
      if (current) resetDraft(savedCatalog);
      else setApiKey('');
      await onSaved(draft.id); setSaved(true);
    } catch (e) { setError(asServiceError(e)); } finally { setBusy(false); }
  };
  return <>
    <div className="model-heading"><h2>{current?.name ?? (mode === 'subscription' ? t(language, 'model.connection.addPlan') : t(language, 'model.connection.addApi'))}</h2></div>
    {!current && onMode && <div className="model-mode-switch" role="group" aria-label={t(language, 'model.connection.access')}>
      <Button aria-pressed={mode === 'metered'} onClick={() => onMode('metered')}>{t(language, 'model.connection.apiLocal')}</Button>
      <Button aria-pressed={mode === 'subscription'} onClick={() => onMode('subscription')}>Coding Plan</Button>
    </div>}
    <form className="model-connection-form" onSubmit={e => { e.preventDefault(); void save(); }}>
      <fieldset disabled={busy}>
        <div className="model-form-grid">
          {!current && <label>{t(language, 'model.connection.service')}<NativeSelect value={draft.adapterId} onChange={e => { const a = adapters.find(a => a.id === e.target.value)!; setDraft(p => ({ ...p, adapterId: a.id, name: a.name, baseUrl: a.defaultBaseUrl, credentialKind: adapterCredentialKind(a) })); setApiKey(''); setInitialModel(a.models[0]?.model ?? ''); }}>{available.map(a => <option key={a.id} value={a.id}>{a.name}</option>)}</NativeSelect></label>}
          <label>{t(language, 'model.connection.name')}<input required value={draft.name} onChange={e => { setDraft(p => ({ ...p, name: e.target.value })); setSaved(false); }} /></label>
          {draft.credentialKind !== 'oauth' && <label className="model-wide">{t(language, 'model.connection.address')}<input type="url" required value={draft.baseUrl} onChange={e => { setDraft(p => ({ ...p, baseUrl: e.target.value })); setSaved(false); }} /></label>}
          {draft.credentialKind === 'apiKey' && <label className="model-wide">{t(language, 'model.connection.apiKey')}<input type="password" autoComplete="off" required={!current} value={apiKey} placeholder={current?.authStatus === 'ready' ? t(language, 'model.connection.keepKey') : ''} onChange={e => { setApiKey(e.target.value); setSaved(false); }} /></label>}
          {!current && <label>{t(language, 'model.connection.initialModel')}<input required value={initialModel} list="connection-model-templates" placeholder={t(language, 'model.connection.modelId')} onChange={event => setInitialModel(event.target.value)} /><datalist id="connection-model-templates">{adapter.models.map(model => <option key={model.model} value={model.model}>{model.name}</option>)}</datalist></label>}
        </div>
        <p className="model-connection-hint">{draft.credentialKind === 'oauth'
          ? t(language, 'model.connection.subscriptionHint')
          : draft.credentialKind === 'none' ? t(language, 'model.connection.localHint')
          : mode === 'subscription' ? t(language, 'model.connection.regionHint')
          : t(language, 'model.connection.billingHint')}</p>
        <div className="model-actions"><span className="model-feedback" role="status">{saved ? t(language, 'model.connection.saved') : ''}</span><Button className="model-push" type="submit" variant="primary">{current ? t(language, 'model.connection.save') : draft.credentialKind === 'oauth' ? t(language, 'model.connection.createAndLogin') : t(language, 'model.connection.create')}</Button></div>
      </fieldset>
    </form>
    {error && <ModelServiceFailure error={error} language={language} />}
    {current && <>
      {current.credentialKind === 'oauth' && <SubscriptionAuth connection={current} onChanged={refresh} />}
      <UiSettingsContributions slot="settings.connection.detail" onConnectionChanged={refresh} input={{ kind: 'settings.connection', connection: current, locale: language, theme }} />
      <div className="model-heading model-divider"><h3>{t(language, 'model.connection.model')}</h3><button type="button" onClick={() => { setModelAdded(false); setPickerOpen(true); }}>{t(language, 'model.connection.addModel')}</button></div>
      {models.map(profile => <ModelEditor key={profile.id} profile={profile} adapter={adapter} contextWindows={current.contextWindows} defaultId={defaultId} reveal={targetProfileId === profile.id} onSaved={refresh} />)}
      {modelAdded && <p className="model-feedback" role="status">{t(language, 'model.connection.added')}</p>}
      {pickerOpen && <ModelPickerDialog connection={current} adapter={adapter} onClose={() => setPickerOpen(false)}
        onSaved={async () => { await onSaved(); setModelAdded(true); setPickerOpen(false); }} />}
      <div className="model-actions model-divider">
        <button disabled={busy} onClick={() => void reload()}>
          {t(language, dirty ? 'conversation.interfaceReloadDialog.discardAndReload' : 'model.connection.reload')}
        </button>
        <ConfirmRemoval label={t(language, 'model.connection.remove')} name={current.name} language={language}
        disabled={busy || models.length > 0} remove={async () => {
          setBusy(true);
          try { requireServiceData(await patchModelConnections({ removeConnectionId: draft.id, expectedConnection })); await onSaved(); onBack(); }
          catch(e) { setError(asServiceError(e)); }
          finally { setBusy(false); }
        }}/>{models.length > 0 && <ModelSettingsHelp>{t(language, 'model.connection.removeHint')}</ModelSettingsHelp>}</div>
    </>}
  </>;
}

export default function LlmSection({ active = true, initialModelTarget }: { active?: boolean; initialModelTarget?: ModelSettingsTarget | null }) {
  const interaction = useInteractionFocus();
  const { language } = useModelLanguage();
  const theme = useDisplayTheme();
  const [page, setPage] = useState<Page>(() => initialModelTarget?.kind === 'model'
    ? { kind: 'connection', id: initialModelTarget.connectionId, profileId: initialModelTarget.profileId } : { kind: 'list' });
  const [catalog, setCatalog] = useState<ConnectionsResult | null>(null);
  const [profiles, setProfiles] = useState<LlmProfilesResult | null>(null);
  const [usage, setUsage] = useState<UsageReport | null>(null);
  const [error, setError] = useState<Error | string>('');
  const [usageError, setUsageError] = useState<Error | string>('');
  const [loading, setLoading] = useState(true);
  const [revision, setRevision] = useState(0);
  // The list unmounts on entry. Restore by connection and action, never by row position.
  const [source, setSource] = useState('');
  const title = useRef<HTMLHeadingElement>(null);
  const destination = useRef<HTMLButtonElement>(null);
  const pendingFocus = useRef<(FocusReturn & { moved?: HTMLButtonElement }) | null>(null);
  const navigate = (next: Page) => {
    pendingFocus.current = captureFocusReturn();
    setPage(next);
  };
  const entry = (key: string, next: Page) => ({
    ref: source === key ? destination : undefined,
    onClick: () => { setSource(key); navigate(next); },
  });
  useLayoutEffect(() => {
    const origin = pendingFocus.current;
    pendingFocus.current = null;
    if (!origin || !active) return;
    // Moving to the first or last position disables the pressed arrow.
    const moved = origin.moved;
    const arrow = moved?.disabled ? moved.parentElement?.querySelector<HTMLButtonElement>('button:enabled') : moved;
    const target = arrow ?? (destination.current?.getClientRects().length ? destination.current : title.current);
    returnInteractionFocus({ ...origin, target }, interaction?.keyboard ?? true);
    if (target && document.activeElement === target) target.scrollIntoView({ block: 'nearest' });
  }, [active, interaction, page, catalog]);
  const goBack = () => navigate({ kind: 'list' });
  const backToPeriod = useRef<(() => boolean) | null>(null);
  useSettingsEscape(active && page.kind !== 'list', () => {
    if (!backToPeriod.current?.()) goBack();
  });
  const refresh = useCallback(async (id?: string) => {
    const [connectionsResult, profilesResult] = await Promise.all([getModelConnections(), getLlmProfiles()]);
    const latest = requireServiceData(connectionsResult);
    setCatalog(latest);
    // An invalid default still exposes editable profiles; the original error remains visible.
    if (profilesResult.data) setProfiles(profilesResult.data);
    if (!profilesResult.ok) setError(new ModelServiceError(profilesResult.error, profilesResult.message ?? 'Profile read failed'));
    else { setError(''); await useLocalAgentStore.getState().refreshProfiles(); }
    setRevision(n => n + 1);
    if (id) setPage({ kind: 'connection', id });
    return latest;
  }, []);
  useEffect(() => { setLoading(true); void refresh().catch(e => setError(asServiceError(e))).finally(() => setLoading(false)); }, [refresh]);
  useEffect(() => {
    const controller = new AbortController(); setUsageError(''); setUsage(null);
    void queryModelUsage(periodQuery(30), controller.signal).then(requireServiceData).then(report => {
      if (!controller.signal.aborted) setUsage(report);
    }).catch(reason => {
      if (!controller.signal.aborted) setUsageError(asServiceError(reason));
    });
    return () => controller.abort();
  }, [revision]);
  useSettingsSearchEntries('llm', [{ id: 'llm-connections', category: 'llm', title: t(language, 'model.connection.manageConnections'), keywords: 'Model Models API Coding Plan OpenAI Codex subagent delegation 子代理 协作成员 并发 连接 模型 用量 订阅' }]);
  const current = page.kind === 'connection' ? catalog?.connections.find(c => c.id === page.id) : undefined;
  const reorder = async (button: HTMLButtonElement, id: string, neighbour: string) => {
    if (!catalog) return;
    const order = catalog.connections.map(c => c.id); const index = order.indexOf(id);
    const next = order.indexOf(neighbour);
    if (index < 0 || next < 0) return;
    [order[index], order[next]] = [order[next], order[index]];
    try {
      const reordered = requireServiceData(await patchModelConnections({ order }));
      if (document.activeElement === button) pendingFocus.current = { ...captureFocusReturn(), moved: button };
      setCatalog(reordered);
    } catch (e) { setError(asServiceError(e)); }
  };
  return <section className="model-services" id="llm-connections">
    {page.kind !== 'list' && <nav className="model-breadcrumb"><button ref={destination} onClick={goBack}>← {t(language, 'model.connection.title')}</button><span>›</span><span>{page.kind === 'usage' ? t(language, 'model.connection.usage') : page.kind === 'web' ? t(language, 'model.connection.web') : current?.name ?? t(language, 'model.connection.add')}</span></nav>}
    {error && <ModelServiceFailure error={error} language={language} />}
    {!loading && page.kind === 'connection' && (!current || page.profileId && !profiles?.profiles.some(profile => profile.id === page.profileId && profile.connectionId === page.id))
      && <div className="settings-error" role="alert">{t(language, 'settings.llm.targetUnavailable')}</div>}
    {loading && <div role="status">{t(language, 'model.connection.loading')}</div>}
    {page.kind === 'list' && <>
      <div className="model-heading connection-title">
        <h2 ref={title} tabIndex={-1}>{t(language, 'model.connection.title')}</h2>
        <div className="model-connection-entry">
          <Button variant="secondary" {...entry('api', { kind: 'new', mode: 'metered' })}>+ {t(language, 'model.connection.api')}</Button>
          <Button variant="secondary" {...entry('plan', { kind: 'new', mode: 'subscription' })}>+ Coding Plan</Button>
        </div>
      </div>
      <div className="model-actions model-subheading"><span>{t(language, 'model.connection.defaultChat')}<strong>{profiles?.profiles.find(p => p.id === profiles.defaultProfileId)?.name ?? '—'}</strong></span>
        <Button size="compact" className="model-push usage-link" {...entry('usage', { kind: 'usage' })}>{t(language, 'model.connection.usage')} ↗</Button>
      </div>

      {catalog && (['metered', 'subscription'] as const).map(mode => {
        const list = catalog.connections.filter(c => c.billingMode === mode);
        return <section className="model-connection-group" key={mode}>
          <div className="connection-columns">
            <h3>{mode === 'metered' ? t(language, 'model.connection.apiList') : 'Coding Plan'}</h3>
            <span>{t(language, 'model.connection.recent')}</span>
          </div>
          {list.length === 0 ? <div className="model-empty">{t(language, 'model.connection.empty')}</div> : list.map((c, index) => {
            const stat = usage?.connections.find(v => v.connectionId === c.id);
            const count = profiles?.profiles.filter(p => p.connectionId === c.id && p.enabled).length ?? 0;
            const adapterName = catalog.adapters.find(a => a.id === c.adapterId)?.name ?? c.adapterId;
            return <div className="model-connection-row" key={c.id}>
              <button className="model-connection-open" {...entry('open:' + c.id, { kind: 'connection', id: c.id })}>
                <span className={`model-status model-status--${c.authStatus}`} />
                <span><strong>{c.name}</strong>
                <small>{c.credentialKind === 'oauth' ? subscriptionLoginLabel(c, language)
                  : [adapterName === c.name ? '' : adapterName, c.authStatus === 'ready' ? t(language, 'model.connection.configured') : t(language, 'model.connection.missing')].filter(Boolean).join(' · ')} · {t(language, count === 1 ? 'model.connection.oneModel' : 'model.connection.models', { count })}</small></span>
              </button>
              <button className="model-connection-usage" title={t(language, 'model.connection.viewUsage')} {...entry('usage:' + c.id, { kind: 'usage', connectionId: c.id })}>
                {mode === 'metered' ? stat?.calls && stat.estimatedCost == null ? <span className="unpriced">{t(language, 'model.connection.unpriced')}</span> : <UsageCost totals={stat} />
                  : <span>{stat?.reportedCalls ? formatUsageTokens(stat.inputTokens + stat.outputTokens) : '—'} tokens</span>}
                <small>{t(language, stat?.calls === 1 ? 'model.connection.oneCall' : 'model.connection.calls', { count: stat?.calls.toLocaleString(language) ?? (usage ? 0 : '—') })}</small>
              </button>
              {list.length > 1 && <div className="model-reorder">
                <button aria-label={t(language, 'model.connection.up')} disabled={index === 0} onClick={e => void reorder(e.currentTarget, c.id, list[index - 1].id)}>↑</button>
                <button aria-label={t(language, 'model.connection.down')} disabled={index === list.length - 1} onClick={e => void reorder(e.currentTarget, c.id, list[index + 1].id)}>↓</button>
              </div>}
              <button aria-label={t(language, 'model.connection.configure')} {...entry('configure:' + c.id, { kind: 'connection', id: c.id })}>›</button>
            </div>;
          })}
          {mode === 'metered' && <details className="usage-billing">
            <DisclosureSummary>{t(language, 'model.connection.billing')}</DisclosureSummary>
            <ModelSettingsHelp>{t(language, 'model.connection.aboutBilling')}</ModelSettingsHelp>
          </details>}
        </section>;
      })}
      {profiles && <h3 className="model-other-title">{t(language, 'model.connection.roles')}</h3>}
      {profiles && <ApprovalReviewerModel profiles={profiles.profiles} connections={profiles.connections} />}
      {profiles && <SubagentSettings profiles={profiles.profiles} connections={profiles.connections} />}
      {catalog && <UiSettingsContributions slot="settings.models.overview" input={{ kind: 'settings.models', connections: catalog.connections, adapters: catalog.adapters, locale: language, theme }} />}
      {usageError && <ModelServiceFailure error={usageError} language={language} />}
      <div className="model-actions model-divider model-utilities"><button {...entry('web', { kind: 'web' })}>{t(language, 'model.connection.web')} ›</button><button className="model-push" onClick={() => void refresh().catch(e => setError(asServiceError(e)))}>{t(language, 'model.connection.reload')}</button></div>
    </>}
    {catalog && profiles && (page.kind === 'new' || current) && <ConnectionDetail key={current?.id ?? (page.kind === 'new' ? page.mode : '')} current={current} adapters={catalog.adapters} profiles={profiles.profiles} defaultId={profiles.defaultProfileId} targetProfileId={page.kind === 'connection' ? page.profileId : undefined} mode={current?.billingMode ?? (page.kind === 'new' ? page.mode : 'metered')} onMode={mode => setPage({ kind: 'new', mode })} onSaved={refresh} onBack={goBack} />}
    {page.kind === 'usage' && catalog && <UsageView connections={catalog.connections} initialConnection={page.connectionId} backToPeriodRef={backToPeriod} />}
    {page.kind === 'web' && <AgentSettingsSection category="services" />}
  </section>;
}
