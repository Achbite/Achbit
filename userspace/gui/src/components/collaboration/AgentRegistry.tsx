import { useUiOwner } from '../../ui-ownership/useUiOwner';
import React, { useState } from 'react';
import type { CollaborationAgentKind, CollaborationRegistration } from '@achbit/protocol';
import type { UiLanguage } from '../../i18n';
import { Button, DisclosureSummary, NativeSelect, PanelHeader, ToggleSwitch } from '../../ui-components';
import { collaboration } from '../../services/collaboration';
import { projectText } from './projectView';
import './collaboration.css';
import { runnerNames, useRegistrations } from './useRegistrations';
import { TemplateLibrary } from './TemplateLibrary';
import { Editor } from './Editor';

function AccountDirectory({ entry, tr }: { entry: CollaborationRegistration; tr: ReturnType<typeof projectText> }) {
  if (!entry.accountHome || entry.kind === 'native' || entry.kind === 'custom') return null;
  return <><dt>{tr('accountHome')}</dt>
    <dd><code>{entry.accountHome}</code><small>{tr('vendorConfig',
      { directory: { pi: '.pi/agent', dsh: '.dsh', codex: '.codex' }[entry.kind] })}</small></dd></>;
}

export function AgentRegistry({ language, active }: { language: UiLanguage; active: boolean }) {
  const tr = projectText(language);
  const registry = useRegistrations(active);
  const identity = useUiOwner('collaboration.registry');
  const [selection, setSelection] = useState('');
  const [filter, setFilter] = useState('all');
  const [addingTemplate, setAddingTemplate] = useState(false);
  const [editing, setEditing] = useState<CollaborationRegistration | null>(null);
  const [probing, setProbing] = useState(false);
  const [receipt, setReceipt] = useState<{ id: string; revision: number; value: string; error: boolean } | null>(null);
  const rows = registry.entries.filter(row => filter === 'all' || (row.kind === 'native' ? 'native' : 'cli') === filter);
  const selected = rows.find(row => row.id === selection) ?? rows[0];
  const latest = receipt && receipt.id === selected?.id && receipt.revision === selected.revision ? receipt : null;
  const verified = selected?.probe?.revision === selected?.revision ? selected?.probe : undefined;
  const probeDetail = latest?.value ?? verified?.reason ?? (verified?.details && JSON.stringify(verified.details, null, 2));
  const probe = async (entry: CollaborationRegistration) => {
    setProbing(true);
    try {
      const observed = await collaboration.probe(entry.id);
      setReceipt({ id: entry.id, revision: entry.revision, value: JSON.stringify(observed, null, 2), error: false });
    } catch (cause) {
      setReceipt({ id: entry.id, revision: entry.revision, value: String(cause), error: true });
    } finally { setProbing(false); registry.refresh(); }
  };
  return <section className="project-work project-registry">
    <PanelHeader><h2 className="settings-title">{tr('registry')}</h2>
      {filter === 'templates' ? <Button variant="secondary" onClick={() => setAddingTemplate(true)}>{tr('addTemplate')}</Button> :
      <Button variant="secondary" onClick={() => setEditing({ id: crypto.randomUUID(), kind: 'pi', name: '', executable: '', model: '', effort: '', enabled: false, networkAccess: false, revision: 0 })}>{tr('register')}</Button>}
    </PanelHeader>
    <p className="project-hint">{tr('registryScope')}</p>
    <div className="project-tabs">{(['all', 'native', 'cli', 'templates'] as const).map(value =>
      <Button key={value} size="compact" aria-pressed={filter === value} onClick={() => setFilter(value)}>{tr(value)}</Button>)}</div>
    {filter === 'templates' ? <TemplateLibrary language={language} active={active} adding={addingTemplate} endAdding={() => setAddingTemplate(false)} /> : <>
    {registry.error && <p role="alert">{registry.error} <Button onClick={registry.refresh}>{tr('retry')}</Button></p>}
    <div className="project-registry-layout">
      <div className="project-list" aria-label={tr('bindings')}>{rows.map(entry => <Button {...identity.action('binding', 'click', { registrationId: entry.id })} className="project-member-choice" key={entry.id}
        aria-pressed={selected?.id === entry.id} onClick={() => setSelection(entry.id)}>
        <strong>{entry.name}</strong><small>{runnerNames[entry.kind]} · {tr(entry.enabled ? 'enabled' : 'disabled')}</small>
      </Button>)}</div>
      {selected ? <section className="project-panel">
        <PanelHeader><h3>{selected.name}</h3><small>{tr('revision', { n: selected.revision })}</small></PanelHeader>
        <dl className="project-fields">
          <dt>{tr('runner')}</dt><dd>{runnerNames[selected.kind]}</dd>
          {selected.kind !== 'native' && <><dt>{tr('launchMode')}</dt><dd>{tr(selected.launchMode ?? 'managed')}</dd></>}
          {selected.kind === 'custom' ? <><dt>{tr('timeout')}</dt><dd>{selected.timeoutMs ?? 300000} ms</dd></> : <>
            <dt>{tr('defaultModel')}</dt><dd>{selected.model || tr('runtimeDefault')}</dd>
            <dt>{tr('defaultEffort')}</dt><dd>{selected.effort || tr('runtimeDefault')}</dd></>}
          <dt>{tr('network')}</dt><dd>{tr(selected.networkAccess ? 'enabled' : 'disabled')}</dd>
        </dl>
        {selected.kind !== 'native' && <details className="project-registration-paths" key={selected.id}>
          <DisclosureSummary chevronPosition="leading">{tr('programPaths')}</DisclosureSummary>
          <dl className="project-fields"><dt>{tr('executable')}</dt><dd><code>{selected.executable || tr('unset')}</code></dd>
            <AccountDirectory entry={selected} tr={tr} />
            {selected.kind === 'custom' && <><dt>{tr('arguments')}</dt><dd><pre>{selected.args?.join('\n') || tr('empty')}</pre></dd></>}
          </dl></details>}
        <div className="project-verification"><strong>{tr('verification')}</strong>
          <p role={latest?.error ? 'alert' : 'status'}>{tr(latest ? (latest.error ? 'failed' : 'verified') : verified?.status ?? 'unverified')}
            {verified && ' · ' + new Date(verified.verifiedAt).toLocaleString(language)}</p>
          {probeDetail && <details key={selected.id} className="project-probe-details">
            <DisclosureSummary chevronPosition="leading">{tr('probeDetails')}</DisclosureSummary>
            <pre>{probeDetail}</pre></details>}
        </div>
        <div className="project-actions"><Button variant="secondary" onClick={() => setEditing({ ...selected })}>{tr('edit')}</Button>
          <Button {...identity.action('probe', 'click', { registrationId: selected.id })} disabled={probing} onClick={() => void probe(selected)}>{tr('probe')}</Button></div>
      </section> : !registry.error && <p role="status">{tr(registry.loaded ? 'empty' : 'loading')}</p>}
    </div>
    </>}
    {editing && <RegistrationForm initial={editing} language={language} onClose={() => setEditing(null)}
      onSave={() => { setSelection(editing.id); setEditing(null); registry.refresh(); }} />}
  </section>;
}

function RegistrationForm({ initial, language, onClose, onSave }: {
  initial: CollaborationRegistration; language: UiLanguage; onClose(): void; onSave(): void;
}) {
  const tr = projectText(language);
  const [draft, setDraft] = useState(initial);
  const [argumentsText, setArgumentsText] = useState(initial.args?.join('\n') ?? '');
  return <Editor language={language} title={tr('binding')} onClose={onClose} onSave={onSave} submit={() =>
    collaboration.saveRegistration(draft.kind === 'custom' ? { ...draft, transport: 'oneshot-stdio', launchMode: 'managed',
      model: '', effort: '', args: argumentsText ? argumentsText.split('\n') : [] } : draft)}>
      <div className="project-pair">
        <label>{tr('name')}<input data-editor-focus required value={draft.name}
          onChange={e => setDraft({ ...draft, name: e.target.value })} /></label>
        <label>{tr('runner')}<NativeSelect value={draft.kind} disabled={initial.revision > 0} onChange={event =>
          setDraft({ ...draft, kind: event.target.value as CollaborationAgentKind })}>
          {Object.entries(runnerNames).map(([key, name]) => <option key={key} value={key}>{name}</option>)}</NativeSelect></label></div>
      {draft.kind === 'custom' ? <label>{tr('timeout')}<input type="number" min="1" max="900000" required value={draft.timeoutMs ?? 300000}
          onChange={e => setDraft({ ...draft, timeoutMs: e.target.valueAsNumber || undefined })} /></label>
        : draft.kind !== 'native' && <label>{tr('launchMode')}<NativeSelect value={draft.launchMode ?? 'managed'}
        onChange={e => setDraft({ ...draft, launchMode: e.target.value === 'manual' ? 'manual' : 'managed' })}>
        <option value="managed">{tr('managed')}</option><option value="manual">{tr('manual')}</option></NativeSelect></label>}
      {draft.kind !== 'custom' && <div className="project-pair">{(['model', 'effort'] as const).map(key =>
        <label key={key}>{tr(key === 'model' ? 'defaultModel' : 'defaultEffort')}
          <input value={draft[key]} placeholder={tr('runtimeDefault')} onChange={e => setDraft({ ...draft, [key]: e.target.value })} />
        </label>)}</div>}
      {draft.kind !== 'native' && <label className="project-check"><ToggleSwitch checked={draft.networkAccess} onChange={e =>
        setDraft({ ...draft, networkAccess: e.target.checked })} />{tr('network')}</label>}
      <label className="project-check"><ToggleSwitch checked={draft.enabled} onChange={e => setDraft({ ...draft, enabled: e.target.checked })} />{tr('enabled')}</label>
      {draft.kind !== 'native' && <details className="project-registration-paths">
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
