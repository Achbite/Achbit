import { useCallback, useEffect, useRef, useState } from 'react';
import { t, type UiLanguage } from '../../../i18n';
import {
  displayState, nativePlugins, readNativeReleases, registrations,
  type NativeAction, type NativeId, type NativeRegistration, type NativeRelease,
} from '../../../services/managedNative';
import { isRemoteHost, remoteHostLabel } from '../../../services/hostTarget';
import { Button, DisclosureSummary, ModalDialog, NativeSelect, UiIcon } from '../../../ui-components';
import { errorText } from '../../../ui-plugins/runtime';
import { PluginFailure } from './PluginFailure';
import type { ManagedNative } from './useManagedNative';

interface Props { language: UiLanguage; manager: ManagedNative }
const download = (bytes: number) => `${(bytes / 1024 / 1024).toFixed(2)} MiB`;
const actionLabel = (language: UiLanguage, action: NativeAction) => t(language, 'settings.native.' + action);
const pluginName = (language: UiLanguage, id: NativeId) => t(language, 'plugins.builtin.' + nativePlugins[id].slug + '.name');

function Failure({ language, message, retry, market }: {
  language: UiLanguage; message: string; market?: boolean; retry(): void;
}) {
  return <div className="plugin-native__failure">
    <PluginFailure language={language} summary={t(language, market ? 'settings.native.marketFailed' : 'settings.native.failed')} detail={message} />
    <Button size="compact" onClick={retry}>{t(language, 'settings.plugins.refresh')}</Button>
  </div>;
}

export function NativeFeedback({ language, manager }: Props) {
  const { host, transfer, opener, confirm, cancel, reload } = manager;
  const cancelButton = useRef<HTMLButtonElement>(null);
  const feedback = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (['applying', 'error', 'finished'].includes(transfer.phase)) {
      feedback.current?.scrollIntoView({ block: 'nearest' });
    }
  }, [transfer.phase]);
  if (transfer.phase === 'idle') return null;
  if (transfer.phase === 'error') return <div ref={feedback}><Failure language={language} message={transfer.message} retry={reload} /></div>;
  const name = pluginName(language, transfer.id);
  if (transfer.phase === 'confirm' && host) {
    const { plan, id } = transfer;
    const entry = registrations(host).find(item => item.registrationId === id);
    if (!entry) return null;
    const label = actionLabel(language, plan.action);
    const replacing = ['install', 'update', 'repair', 'rollback', 'restore'].includes(plan.action);
    return <ModalDialog aria-label={name + ' · ' + label} className="plugin-import-overlay"
      onClose={cancel} initialFocusRef={cancelButton} returnFocusRef={opener}>
      <section className="plugin-import plugin-native__plan">
        <h3>{name} · {label}</h3>
        <strong>{remoteHostLabel()?.trim() || t(language, isRemoteHost() ? 'settings.native.remoteHost' : 'settings.native.currentHost')}</strong>
        <p>{t(language, plan.action === 'remove' && entry.bundledAvailable === false
          ? 'settings.native.removeOnlyCopy' : 'settings.native.' + plan.action + 'Effect', { name })}</p>
        {replacing && <>
          <p>{[entry.version, plan.version].filter((v, i, values) => !!v && values.indexOf(v) === i).join(' → ')}
            {plan.bytes > 0 && ' · ' + download(plan.bytes)}</p>
          <p>{t(language, 'settings.native.permissions.' + nativePlugins[id].slug)}</p>
          {!entry.enabled && <p>{t(language, 'settings.native.keepsDisabled', { name })}</p>}
        </>}
        {plan.sha256 && <details className="settings-disclosure">
          <DisclosureSummary>SHA-256</DisclosureSummary>
          <code>{plan.sha256}</code>
        </details>}
        <div className="settings-actions">
          <Button ref={cancelButton} onClick={cancel}>{t(language, 'settings.plugins.cancel')}</Button>
          <Button variant={plan.action === 'remove' ? 'danger' : 'primary'} onClick={confirm}>{label}</Button>
        </div>
      </section>
    </ModalDialog>;
  }
  if (transfer.phase === 'finished' && transfer.operation.status === 'failed') {
    return <div ref={feedback}><Failure language={language} message={transfer.operation.error ?? transfer.operation.stage} retry={reload} /></div>;
  }
  const result = transfer.phase === 'finished' || transfer.phase === 'tracking' ? transfer.operation : null;
  const stage = transfer.phase === 'tracking' ? transfer.operation.stage : result?.status ?? transfer.phase;
  const cancellable = transfer.phase === 'checking' || (transfer.phase === 'tracking' && stage !== 'committing');
  return <div className="plugin-native__feedback" ref={feedback}>
    <span role="status">{name} · {t(language, 'settings.native.stage.' + stage)}</span>
    {cancellable && <Button size="compact" onClick={cancel}>{t(language, 'settings.plugins.cancel')}</Button>}
    {transfer.phase === 'finished' && <Button size="compact" onClick={cancel}>{t(language, 'settings.native.dismiss')}</Button>}
  </div>;
}

interface EntryProps extends Props { entry: NativeRegistration }

export function NativeManagement({ language, manager, entry, openMarket }: EntryProps & { openMarket(id: NativeId): void }) {
  const { host, busy, review } = manager;
  if (!host) return null;
  const id = entry.registrationId;
  const installed = entry.state === 'installed' || entry.state === 'damaged';
  const state = displayState(entry);
  const button = (action: NativeAction, version?: string | null) => (
    <Button size="compact" disabled={busy} variant={action === 'remove' ? 'danger-ghost' : 'outline'}
      onClick={event => review(event.currentTarget, id, action)}>
      {actionLabel(language, action)}{version && ' · ' + version}
    </Button>
  );
  return <div className="plugin-native__management">
    <span>{[t(language, 'settings.native.state.' + state), entry.version && 'v' + entry.version].filter(Boolean).join(' · ')}</span>
    {!host.marketConfigured && (state === 'missing' || state === 'damaged') &&
      <p>{t(language, 'settings.native.marketUnavailable', { name: pluginName(language, id) })}</p>}
    {entry.revision !== null && <div className="settings-actions">
      {host.marketConfigured && <Button size="compact" variant="outline" onClick={() => openMarket(id)}>
        {t(language, state === 'missing' ? 'settings.native.viewReleases' : 'settings.plugins.market.discover')}
      </Button>}
      {host.marketConfigured && state === 'damaged' && button('repair')}
      {installed && entry.previousVersion && button('rollback', entry.previousVersion)}
      {entry.bundledAvailable !== false && state !== 'bundled' && button('restore')}
      {installed && button('remove')}
    </div>}
    <details className="settings-disclosure">
      <DisclosureSummary>{t(language, 'settings.native.hostDetails')}</DisclosureSummary>
      <code>{host.target} · {host.platform}</code>
    </details>
  </div>;
}

// Undefined means the user has not yet seen a release. Null requires an
// explicit new selection after a withdrawal or a change to the package.
export function releaseChoices(versions: NativeRelease[], installed: string | null, previous?: NativeRelease | null) {
  const choices = versions.filter(v => !installed || v.version.localeCompare(installed, 'en', { numeric: true }) > 0);
  const selected = previous === undefined ? choices[0] : choices.find(v =>
    previous && v.version === previous.version && v.sha256 === previous.sha256 && v.bytes === previous.bytes) ?? null;
  return { choices, selected, latest: !!installed && versions.length > 0 && !choices.length };
}

// Cards unmount during filtering and pagination. Keep only the last reviewed
// package for each registration, scoped to its Host and installed version.
export function useReleaseSelections() {
  return useState<Partial<Record<NativeId, {
    target: string; installed: string | null; release: NativeRelease | null;
  }>>>({});
}
type Selections = ReturnType<typeof useReleaseSelections>;

interface MarketProps extends Props {
  selections: Selections;
  entries: NativeRegistration[];
  manage(id: NativeId): void;
  revision: number;
}

// One signed marketplace request serves all visible native registrations.
// Mount only inside the active official marketplace, never in the composer.
export function NativeMarket({ language, manager, manage, entries, revision, selections }: MarketProps) {
  const targetId = manager.host!.target;
  const [catalog, setCatalog] = useState<Awaited<ReturnType<typeof readNativeReleases>>>();
  const [error, setError] = useState('');
  const [refresh, setRefresh] = useState(0);
  useEffect(() => {
    const controller = new AbortController();
    void readNativeReleases(targetId, controller.signal)
      .then(data => {
        if (!controller.signal.aborted) { setError(''); setCatalog(data); }
      })
      .catch(reason => { if (!controller.signal.aborted) setError(errorText(reason)); });
    return () => controller.abort();
  }, [targetId, manager.marketRevision, revision, refresh]);
  return <>
    {error && <Failure market language={language} message={error} retry={() => setRefresh(n => n + 1)} />}
    {entries.map(entry => <NativeMarketEntry key={JSON.stringify([entry.registrationId, entry.version])}
      language={language} manager={manager} entry={entry} manage={manage}
      selections={selections} versions={catalog ? catalog[entry.registrationId] ?? [] : undefined} failed={!!error} />)}
  </>;
}

export function NativeMarketEntry({ language, manager, manage, entry, versions, failed, topics, selections }: EntryProps & {
  selections: Selections;
  topics?: string;
  manage(id: NativeId): void; versions?: NativeRelease[]; failed: boolean;
}) {
  const { host, busy, review } = manager;
  const id = entry.registrationId;
  const [pins, setPins] = selections;
  const pin = pins[id];
  const targetId = host?.target;
  const selected = pin && pin.target === targetId && pin.installed === entry.version ? pin.release : undefined;
  const list = versions && releaseChoices(versions, entry.version, selected);
  const release = list?.selected;
  const version = entry.version ?? release?.version;
  // Pin even the displayed default. A refresh cannot silently select a new version.
  const select = useCallback((next: NativeRelease | null) => {
    if (targetId) setPins(current => ({ ...current, [id]: { target: targetId, installed: entry.version, release: next } }));
  }, [targetId, id, entry.version, setPins]);
  useEffect(() => {
    if (release !== undefined && release !== selected) select(release);
  }, [release, selected, select]);
  if (!host) return null;
  const action = entry.version ? 'update' : 'install';
  const canManage = entry.state !== 'removed';
  const canRestore = entry.state === 'removed' && entry.bundledAvailable !== false && entry.revision !== null;
  const chooseVersion = list && (list.choices.length > 1 || !release);
  const singleAction = !canManage && !canRestore && release && !chooseVersion;
  const name = pluginName(language, id);
  return <article className="plugin-market__entry plugin-native" aria-label={name}>
    <span className="plugin-market__icon" aria-hidden="true"><UiIcon name="artifact" size={19} /></span>
    <div className="plugin-market__copy">
      <div className="plugin-market__title"><h3>{name}</h3>{topics && <span className="plugin-market__topics">{topics}</span>}</div>
      <p className="plugin-market__description">{t(language, 'plugins.builtin.' + nativePlugins[id].slug + '.description')}</p>
      <div className="plugin-market__meta">{version ? 'Achbit · v' + version : 'Achbit'}</div>
    </div>
    {canManage && <div className="plugin-market__action">
      <Button size="compact" variant="secondary" onClick={() => manage(id)}>{t(language, 'settings.plugins.market.manage')}</Button>
    </div>}
    <div className={'plugin-native__releases' + (singleAction ? ' plugin-market__action' : '')}>
      {canRestore && <Button size="compact" variant="secondary" disabled={busy}
        onClick={event => review(event.currentTarget, id, 'restore')}>{actionLabel(language, 'restore')}</Button>}
      {!list && !failed && <span role="status">{t(language, 'settings.plugins.market.loading')}</span>}
      {release === null && <span role="status">{t(language, 'settings.native.withdrawn')}</span>}
      {list && entry.revision !== null && (list.choices.length ? <>
        {chooseVersion && <NativeSelect value={release?.version ?? ''} disabled={busy || failed} aria-label={t(language, 'settings.native.version', { name })}
          onChange={event => {
            const match = list.choices.find(v => v.version === event.target.value);
            if (match) select(match);
          }}>
          {!release && <option disabled value="">{t(language, 'settings.native.reselect')}</option>}
          {list.choices.map(v => <option key={v.version} value={v.version}>{v.version} · {download(v.bytes)}</option>)}
        </NativeSelect>}
        {!chooseVersion && entry.version && release && <span>v{release.version} · {download(release.bytes)}</span>}
        <Button variant="outline" size="compact" disabled={busy || failed || !release}
          onClick={event => { if (release) review(event.currentTarget, id, action, release); }}>{actionLabel(language, action)}</Button>
      </> : release !== null && <span>{t(language, list.latest ? 'settings.native.latest' : 'settings.native.noVersion')}</span>)}
    </div>
  </article>;
}
