import {CollaborationErrorNotice} from './CollaborationErrorNotice';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import React, { useContext, useRef, useState } from 'react';
import type { CollaborationAgentKind, CollaborationRegistration } from '@achbit/protocol';
import type { UiLanguage } from '../../i18n';
import { Button, DisclosureSummary, NativeSelect, PanelHeader, SegmentedControl, ToggleSwitch, UiIcon } from '../../ui-components';
import { collaboration } from '../../services/collaboration';
import { projectText } from './projectView';
import './collaboration.css';
import './registryTable.css';
import { runnerNames, useRegistrations, useRegistryChoice } from './useRegistrations';
import { TemplateLibrary } from './TemplateLibrary';
import { ExternalAccount } from './ExternalAccount';
import { Editor } from './Editor';
import { RegistrationSetup } from './RegistrationSetup';
import { RegistrationRemoval } from './RegistrationRemoval';
import { AgentSetupConversationContext } from './agentSetupConversation';
import { RegistrationHelp, RegistrationPicker } from './RegistrationPicker';

function AccountDirectory({ entry, tr }: { entry: CollaborationRegistration; tr: ReturnType<typeof projectText> }) {
  if (!entry.accountHome || entry.kind === 'native' || entry.kind === 'custom') return null;
  return <><dt>{tr('accountHome')}</dt>
    <dd><code>{entry.accountHome}</code><small>{tr('vendorConfig',
      { directory: { pi: '.pi/agent', dsh: '.dsh', codex: '.codex' }[entry.kind] })}</small></dd></>;
}

export function AgentRegistry({ language, active, onOpenTeam, teamLink }: {
  language: UiLanguage; active: boolean; onOpenTeam?: () => void; teamLink?: React.Ref<HTMLButtonElement>;
}) {
  const tr = projectText(language);
  const registry = useRegistrations(active);
  const identity = useUiOwner('collaboration.registry');
  const [selection, setSelection] = useState('');
  const [filter, setFilter] = useState('all');
  const conversations = useContext(AgentSetupConversationContext);
  const [setupEntry, setSetupEntry] = useState<CollaborationRegistration | null>(null);
  const [operationError, setOperationError] = useState('');
  const pending = useRef(false);
  const [choosing, setChoosing] = useState(false);
  const [linkedTemplate, setLinkedTemplate] = useState('');
  const [addingTemplate, setAddingTemplate] = useState(false);
  const [editing, setEditing] = useState<CollaborationRegistration | null>(null);
  const [probing, setProbing] = useState(false);
  const [receipt, setReceipt] = useState<{ id: string; revision: number; value: string; error: boolean } | null>(null);
  const rows = registry.entries.filter(row => filter === 'all' || (row.kind === 'native' ? 'native' : 'cli') === filter);
  const selected = rows.find(row => row.id === selection) ?? rows[0];
  const choice = useRegistryChoice(active && !choosing && !setupEntry, selected?.id, filter);
  const latest = receipt && receipt.id === selected?.id && receipt.revision === selected.revision ? receipt : null;
  const verified = selected?.probe?.revision === selected?.revision ? selected?.probe : undefined;
  const probeDetail = latest?.value ?? verified?.reason ?? (verified?.details && JSON.stringify(verified.details, null, 2));
  const status = latest ? (latest.error ? 'failed' : 'verified') : verified?.status;
  const missingProgram = status === 'failed' && probeDetail?.includes('external_agent_executable_unavailable');
  const closeSetup = () => { setSetupEntry(null); setChoosing(false); };
  const probe = async (entry: CollaborationRegistration) => {
    if (pending.current) return;
    pending.current = true;
    setProbing(true);
    setOperationError('');
    try {
      const observed = await collaboration.probe(entry.id);
      setReceipt({ id: entry.id, revision: entry.revision, value: JSON.stringify(observed, null, 2), error: false });
    } catch (cause) {
      setReceipt({ id: entry.id, revision: entry.revision, value: String(cause), error: true });
    } finally { pending.current = false; setProbing(false); registry.refresh(); }
  };
  const saved = (entry: CollaborationRegistration) => {
    closeSetup(); setFilter('cli'); setSelection(entry.id); setReceipt(null); registry.refresh();
    void probe(entry);
  };
  const enable = async (entry: CollaborationRegistration) => {
    if (pending.current) return;
    pending.current = true; setProbing(true); setOperationError('');
    let updated: CollaborationRegistration;
    try {
      updated = await collaboration.saveRegistration({ ...entry, enabled: true });
    } catch (cause) {
      setOperationError(String(cause)); registry.refresh();
      return;
    } finally { pending.current = false; setProbing(false); }
    saved(updated);
  };
  return <section className="project-work project-registry">
    {setupEntry ? <RegistrationSetup key={setupEntry.id} initial={setupEntry} language={language} onRegistered={saved}
      onClose={closeSetup} onBack={() => setSetupEntry(null)} onReload={() => { setFilter('cli'); setSelection(setupEntry.id); closeSetup(); registry.refresh(); }} /> : choosing ?
      <RegistrationPicker language={language} onChoose={setSetupEntry} onCancel={closeSetup} /> : <>
    <PanelHeader><div className="project-registration-heading"><h2 className="settings-title">{tr('registry')}</h2>
      <RegistrationHelp label={tr('setupHelp')} description={tr('registryScope')} /></div>
      {filter === 'templates' ? <Button variant="secondary" onClick={() => setAddingTemplate(true)}>{tr('addTemplate')}</Button> :
      <Button variant="secondary" disabled={probing} onClick={() => { setOperationError(''); setChoosing(true); }}>{tr('register')}</Button>}
    </PanelHeader>
    {!!conversations?.recent.length && <details className="project-registration-recent">
      <DisclosureSummary chevronPosition="leading">{tr('setup.recent')}</DisclosureSummary>
      <div className="project-preset-list">{conversations.recent.map(chat => <Button key={chat.sessionId}
        className="project-preset-row" onClick={async () => { setOperationError(''); try { await conversations.open(chat.sessionId); }
          catch (cause) { setOperationError(String(cause)); } }}>{chat.title}</Button>)}</div>
    </details>}
    {operationError && <CollaborationErrorNotice language={language} error={operationError}/>}
    <div className="project-registry-toolbar">
      <SegmentedControl aria-label={tr('registry')}>{(['all', 'native', 'cli', 'templates'] as const).map(value =>
        <Button key={value} size="compact" aria-pressed={filter === value} onClick={() => setFilter(value)}>{tr(value)}</Button>)}</SegmentedControl>
      {onOpenTeam && <Button ref={teamLink} {...identity.action('team-settings', 'click')} className="project-registry-settings-link"
        onClick={onOpenTeam}><UiIcon name="settings" size={15}/>{tr('settings')}</Button>}
    </div>
    {filter === 'templates' ? <TemplateLibrary language={language} active={active} initialSelection={linkedTemplate} adding={addingTemplate} endAdding={() => setAddingTemplate(false)} /> : <>
    {registry.error && <CollaborationErrorNotice language={language} error={registry.error} onRetry={registry.refresh}/>}
    <div className="project-registry-layout">
      {selected ? <div className="project-registry-list" role="group" aria-label={tr('bindings')}>
        {rows.map(entry => <Button key={entry.id} {...identity.action('binding', 'click', { registrationId: entry.id })}
          ref={selected.id === entry.id ? choice : undefined} className="project-member-choice"
          aria-pressed={selected.id === entry.id} onClick={() => setSelection(entry.id)}>
          <strong>{entry.name}</strong>
          <small>{runnerNames[entry.kind]} · {tr(entry.pendingRemoval ? 'removal.pending' : entry.enabled ? 'enabled' : 'disabled')}</small>
        </Button>)}
      </div> : !registry.error && <table className="project-registry-table" aria-label={tr('bindings')}>
        <thead><tr>
          <th scope="col">{tr('name')}</th>
          <th scope="col">{tr('runner')}</th>
          <th scope="col" className="project-registry-model">{tr('defaultModel')}</th>
          <th scope="col">{tr('status')}</th>
        </tr></thead>
        <tbody><tr><td colSpan={4} className="project-registry-empty">
          <span role="status">{tr(registry.loaded ? `empty.${filter}` : 'loading')}</span>
        </td></tr></tbody>
      </table>}
      {selected && <section className="project-panel">
        <PanelHeader><h3>{selected.name}</h3>
          <RegistrationRemoval key={selected.id} entry={selected} language={language} onRefresh={registry.refresh}
            onOpenTemplate={id => { setLinkedTemplate(id); setFilter('templates'); }} onRemoved={() => {
            setSelection(''); setReceipt(null); setOperationError(''); registry.refresh();
          }} /></PanelHeader>
        {selected.pendingRemoval ? <p role="status">{tr('removal.pending')}</p> : <>
        <dl className="project-fields">
          <dt>{tr('runner')}</dt><dd>{runnerNames[selected.kind]}</dd>
          {selected.kind !== 'native' && <><dt>{tr('launchMode')}</dt><dd>{tr(selected.launchMode ?? 'managed')}</dd></>}
          {selected.kind === 'custom' ? <><dt>{tr('timeout')}</dt><dd>{selected.timeoutMs ?? 300000} ms</dd></> : <>
            <dt>{tr('defaultModel')}</dt><dd>{selected.model || tr('runtimeDefault')}</dd>
            <dt>{tr('defaultEffort')}</dt><dd>{selected.effort || tr('runtimeDefault')}</dd></>}
          {selected.executionMode === 'vendor' ? <><dt>{tr('accountSource')}</dt><dd>{language === 'zh-CN' ? 'CLI 自己管理登录、工具和执行权限' : 'CLI-managed account, tools and permissions'}</dd></> :
            <><dt>{tr('network')}</dt><dd>{tr(selected.networkAccess ? 'enabled' : 'disabled')}</dd></>}
        </dl>
        {selected.kind !== 'native' && <details className="project-registration-paths" key={selected.id}>
          <DisclosureSummary chevronPosition="leading">{tr('programPaths')}</DisclosureSummary>
          <dl className="project-fields"><dt>{tr('executable')}</dt><dd><code>{selected.executable || tr('unset')}</code></dd>
            {selected.executionMode !== 'vendor' && <AccountDirectory entry={selected} tr={tr} />}
            {selected.kind === 'custom' && <><dt>{tr('arguments')}</dt><dd><pre>{selected.args?.join('\n') || tr('empty')}</pre></dd></>}
          </dl></details>}
        {active && selected.executionMode !== 'vendor' && (selected.kind === 'codex' || selected.kind === 'dsh') &&
          <ExternalAccount entry={selected} language={language} />}
        <div className="project-verification"><strong>{tr('verification')}</strong>
          <p role="status">{missingProgram ? tr('setup.programMissing', { name: selected.executable }) :
            tr(status === 'verified' && selected.kind === 'custom' ? 'setup.fileVerified' : status ?? 'unverified')}
            {verified && ' · ' + new Date(verified.verifiedAt).toLocaleString(language)}</p>
          {probeDetail && <details key={selected.id} className="project-probe-details">
            <DisclosureSummary chevronPosition="leading">{tr('probeDetails')}</DisclosureSummary>
            <pre>{probeDetail}</pre></details>}
        </div>
        <div className="project-actions">
          {selected.kind !== 'native' && status === 'failed' && <Button variant="secondary" disabled={probing}
            onClick={() => setSetupEntry(selected)}>{tr('setup.reselect')}</Button>}
          {selected.kind !== 'native' && !selected.enabled && status === 'verified' && <Button variant="primary" disabled={probing}
            onClick={() => void enable(selected)}>{tr('setup.enable')}</Button>}
          <Button variant="secondary" disabled={probing} onClick={() => setEditing({ ...selected })}>{tr('edit')}</Button>
          <Button {...identity.action('probe', 'click', { registrationId: selected.id })} disabled={probing} onClick={() => void probe(selected)}>{tr(status === 'failed' ? 'setup.retryProbe' : 'probe')}</Button></div></>}
      </section>}
    </div>
    </>}
    </>}
    {editing && <RegistrationForm initial={editing} language={language} onClose={() => setEditing(null)}
      onSave={() => { setSelection(editing.id); setReceipt(null); setEditing(null); registry.refresh(); }} />}
  </section>;
}

function RegistrationForm({ initial, language, onClose, onSave }: {
  initial: CollaborationRegistration; language: UiLanguage; onClose(): void; onSave(kind: CollaborationAgentKind): void;
}) {
  const tr = projectText(language);
  const [draft, setDraft] = useState(initial);
  const [argumentsText, setArgumentsText] = useState(initial.args?.join('\n') ?? '');
  const supportsVendor = ['pi','dsh','codex'].includes(draft.kind) && (draft.vendorExecutionAvailable ?? /Mac/.test(navigator.platform));
  const mode = draft.executionMode ?? (supportsVendor && initial.revision === 0 ? 'vendor' : 'managed');
  const preset = initial.revision === 0 && Boolean(initial.name);
  return <Editor language={language} draft={[draft, argumentsText]} title={preset ? initial.name : tr('binding')}
    titleHelp={preset && draft.kind === 'custom' && <RegistrationHelp label={tr('setupHelp')} description={draft.transport === 'antigravity-headless' ? tr('protocolHint', { protocol: 'Antigravity stream-json' }) : tr('oneShotSetupHint', { name: initial.name })} />}
    onClose={onClose} onSave={() => onSave(draft.kind)} submit={() =>
    collaboration.saveRegistration(draft.kind === 'custom' ? { ...draft, transport: draft.transport ?? 'oneshot-stdio', launchMode: 'managed', args: argumentsText ? argumentsText.split('\n') : [] } : draft)}>
      <div className="project-pair">
        <label>{tr('name')}<input data-editor-focus required value={draft.name}
          onChange={e => setDraft({ ...draft, name: e.target.value })} /></label>
        <label>{tr('runner')}<NativeSelect value={draft.kind} disabled={initial.revision > 0 || preset} onChange={event =>
          setDraft({ ...draft, kind: event.target.value as CollaborationAgentKind, accountProfile: event.target.value === 'codex' ? 'official' : undefined })}>
          {Object.entries(runnerNames).map(([key, name]) => <option key={key} value={key}>{name}</option>)}</NativeSelect></label></div>
      {draft.kind === 'custom' && <label>{tr('runner')}<NativeSelect value={draft.transport ?? 'oneshot-stdio'} onChange={e =>
          setDraft({ ...draft, transport: e.target.value === 'antigravity-headless' ? 'antigravity-headless' : 'oneshot-stdio' })}>
          <option value="oneshot-stdio">stdin / stdout</option><option value="antigravity-headless">Antigravity stream-json</option>
        </NativeSelect></label>}
      {draft.kind === 'custom' ? <label>{tr('timeout')}<input type="number" min="1" max="900000" required value={draft.timeoutMs ?? 300000}
          onChange={e => setDraft({ ...draft, timeoutMs: e.target.valueAsNumber || undefined })} /></label>
        : draft.kind !== 'native' && <label>{tr('launchMode')}<NativeSelect value={draft.launchMode ?? 'managed'}
        onChange={e => setDraft({ ...draft, launchMode: e.target.value === 'manual' ? 'manual' : 'managed' })}>
        <option value="managed">{tr('managed')}</option><option value="manual">{tr('manual')}</option></NativeSelect></label>}
      {supportsVendor && <label>{language === 'zh-CN' ? '执行环境' : 'Execution environment'}
        <NativeSelect value={mode} onChange={e => setDraft({...draft,executionMode:e.target.value === 'vendor' ? 'vendor' : 'managed'})}>
          <option value="vendor">{language === 'zh-CN' ? '使用 CLI 自身的登录和权限' : 'Use the CLI account and permissions'}</option>
          <option value="managed">{language === 'zh-CN' ? 'Achbit 托管环境' : 'Achbit-managed environment'}</option>
        </NativeSelect></label>}
      {mode !== 'vendor' && (draft.kind === 'codex' || draft.kind === 'dsh') && <label>{tr('accountSource')}
        <NativeSelect value={draft.accountProfile ?? 'managed'} onChange={e => setDraft({ ...draft, accountProfile: e.target.value === 'official' ? 'official' : 'managed' })}>
          <option value="official">{tr('officialProfile',{name:draft.kind==='codex'?'Codex CLI':'DSH CLI'})}</option><option value="managed">{tr('managedProfile')}</option>
        </NativeSelect></label>}
      <div className="project-pair">{(['model', 'effort'] as const).map(key =>
        <label key={key}>{tr(key === 'model' ? 'defaultModel' : 'defaultEffort')}
          <input value={draft[key]} placeholder={tr('runtimeDefault')} onChange={e => setDraft({ ...draft, [key]: e.target.value })} />
        </label>)}</div>
      {['pi','dsh','codex'].includes(draft.kind) && <details className="project-registration-paths">
        <DisclosureSummary chevronPosition="leading">{language === 'zh-CN' ? '模型供应商接口' : 'Model provider connection'}</DisclosureSummary>
        <label>{language === 'zh-CN' ? 'CLI 已配置的供应商 ID' : 'Provider ID configured in the CLI'}
          <input value={draft.providerProfile ?? ''} onChange={e=>setDraft({...draft,providerProfile:e.target.value || undefined,expectedEndpoint:e.target.value ? draft.expectedEndpoint : undefined})} /></label>
        {draft.providerProfile && draft.kind !== 'dsh' && <label>{language === 'zh-CN' ? '派单时核对的接口地址' : 'Expected endpoint at dispatch'}
          <input type="url" value={draft.expectedEndpoint ?? ''} onChange={e=>setDraft({...draft,expectedEndpoint:e.target.value || undefined})} /></label>}
      </details>}
      {(draft.kind === 'dsh' || draft.kind === 'codex') && <label>{language === 'zh-CN' ? '官方 CLI 子代理' : 'Official CLI subagents'}
        <NativeSelect value={draft.officialSubagents ?? ''} onChange={e=>setDraft({...draft,officialSubagents:e.target.value === 'allowed' ? 'allowed' : e.target.value === 'disabled' ? 'disabled' : undefined})}>
          <option value="">{tr('runtimeDefault')}</option><option value="disabled">{language === 'zh-CN' ? '禁用' : 'Disabled'}</option>
          <option value="allowed">{language === 'zh-CN' ? '允许' : 'Allowed'}</option>
        </NativeSelect></label>}
      {mode !== 'vendor' && draft.kind !== 'native' && <label className="project-check"><ToggleSwitch checked={draft.networkAccess} onChange={e =>
        setDraft({ ...draft, networkAccess: e.target.checked })} />{tr('network')}</label>}
      <label className="project-check"><ToggleSwitch checked={draft.enabled} onChange={e => setDraft({ ...draft, enabled: e.target.checked })} />{tr('enabled')}</label>
      {draft.kind !== 'native' && <details className="project-registration-paths" open={initial.revision === 0 || undefined}>
        <DisclosureSummary chevronPosition="leading">{tr('programPaths')}</DisclosureSummary>
        <div className="project-registration-path-inputs"><label>{tr('executable')}
          <input required value={draft.executable} onChange={e => setDraft({ ...draft, executable: e.target.value })}
            onInvalid={event => { const paths = event.currentTarget.closest('details'); if (paths) paths.open = true; }} />
        </label>
        {draft.kind === 'custom' && <label>{tr('arguments')}<textarea value={argumentsText} onChange={e => setArgumentsText(e.target.value)} /></label>}
        {draft.accountHome && draft.kind !== 'custom' && <dl className="project-fields"><AccountDirectory entry={draft} tr={tr} /></dl>}
        </div>
      </details>}
  </Editor>;
}
