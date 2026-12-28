import trustedPlugins from '../../../session-core/src/local-agent/pluginCapabilities.json';
import { getHostConnectionHeaders, getKernelApiBase } from './hostTarget';
import { isRecord as objectRecord } from './local-agent/shape';

// The client owns the names and permission descriptions presented for approval.
// Never derive either from strings in a downloaded release.
export type NativeId = `native:achbit-${string}`;
export const nativePlugins = Object.fromEntries(
  trustedPlugins.map(({ registrationId, slug, query, effect, uri }) => [registrationId, { slug, query, effect, uri }]),
) as Record<NativeId, Pick<typeof trustedPlugins[number], 'slug' | 'query' | 'effect' | 'uri'>>;

const pdfId: NativeId = 'native:achbit-pdf';
export const pdfReaderUri = nativePlugins[pdfId].uri;
const nativeIds = Object.keys(nativePlugins) as NativeId[];
export const nativeIdFor = (uri: string) => nativeIds.find(id => nativePlugins[id].uri === uri);

export type NativeAction = 'install' | 'update' | 'remove' | 'enable' | 'disable' | 'repair' | 'restore' | 'rollback';
export type NativeRelease = { version: string; sha256: string; bytes: number };
export type NativePlan = {
  planId: string; action: NativeAction; version: string | null; sha256: string | null;
  registrationId?: NativeId; bytes: number; target: string; revision: number;
};
export type NativeOperation = {
  operationId: string; action: NativeAction; stage: string; error: string | null;
  status: 'pending' | 'running' | 'succeeded' | 'failed' | 'cancelled';
};
export type NativeRegistration = {
  registrationId: NativeId; state: 'bundled' | 'installed' | 'removed' | 'damaged';
  revision: number | null; enabled: boolean; bundledAvailable?: boolean;
  bundledVersion?: string | null; effectiveVersion?: string | null;
  bundledError?: string | null; runtimeError?: string | null; removedByUser?: boolean;
  version: string | null; previousVersion: string | null; error: string | null;
  operation: NativeOperation | null;
};
export type NativeStatus = {
  schemaVersion: 2; target: string; platform: string; marketConfigured: boolean;
  plugins?: Partial<Record<NativeId, NativeRegistration>>;
  pdf: Omit<NativeRegistration, 'operation'>;
  operation: NativeOperation | null;
};

export function registrations(host?: NativeStatus | null): NativeRegistration[] {
  if (!host) return [];
  if (!host.plugins) return [{ ...host.pdf, operation: host.operation }];
  return nativeIds.flatMap(id => host.plugins?.[id] ?? []);
}

// Hosts predating the optional field always shipped the built-in reader.
export function displayState(plugin: NativeRegistration) {
  if (plugin.state !== 'removed' && plugin.runtimeError) return 'runtimeUnavailable';
  if (plugin.state === 'bundled' && plugin.bundledError) return 'damaged';
  return plugin.state === 'removed' && !plugin.removedByUser && plugin.bundledAvailable === false ? 'missing' : plugin.state;
}

// A preinstall has no user registration. Keep its version out of the legacy
// currentVersion field and never treat a removed baseline as active.
export function effectiveVersion(plugin: NativeRegistration) {
  return plugin.effectiveVersion ?? plugin.version ?? (plugin.state === 'bundled' ? plugin.bundledVersion ?? null : null);
}

export function canRestore(plugin: NativeRegistration) {
  return plugin.bundledAvailable !== false && !plugin.bundledError && !plugin.runtimeError
    && plugin.state !== 'bundled' && plugin.revision !== null;
}

const nonempty = (value: unknown): value is string => typeof value === 'string' && !!value.trim();
const optionalText = (value: unknown) => value === null || nonempty(value);
const version = (value: unknown) => nonempty(value) && /^\d+\.\d+\.\d+$/u.test(value);
const size = (value: unknown) => Number.isSafeInteger(value) && (value as number) >= 0;
const digest = (value: unknown) => nonempty(value) && /^[0-9a-f]{64}$/u.test(value);
const stages = new Map<string, readonly string[]>([
  ['pending', ['queued']], ['running', ['preparing', 'committing']],
  ['succeeded', ['completed']], ['failed', ['failed']], ['cancelled', ['cancelled']],
]);
const actions: NativeAction[] = ['install', 'update', 'remove', 'enable', 'disable', 'repair', 'restore', 'rollback'];

async function request(route: string, signal: AbortSignal, body?: object): Promise<unknown> {
  const response = await fetch(`${getKernelApiBase()}/host/plugins/v2/${route}`, {
    signal, cache: 'no-store', redirect: 'error', method: body ? 'POST' : 'GET',
    headers: { ...getHostConnectionHeaders(), ...(body && { 'Content-Type': 'application/json' }) },
    ...(body && { body: JSON.stringify(body) }),
  });
  const raw = await response.text();
  const missingRoute = (route === 'status' || route === 'market/catalog') && response.status === 404;
  if (missingRoute && !raw.trim()) return undefined;
  let result: unknown;
  try { result = JSON.parse(raw); }
  catch { throw new Error(`Plugin ${route}: HTTP ${response.status}, invalid Host response`); }
  if (!objectRecord(result)) throw new Error('Invalid Host response');
  if (missingRoute && result.error === 'host_proxy_route_forbidden') return undefined;
  if (!response.ok || result.ok !== true) {
    throw new Error(nonempty(result.message) ? result.message : `Plugin ${route}: HTTP ${response.status}`);
  }
  if (result.data === undefined) throw new Error('Missing Host response');
  return result.data;
}

function operation(value: unknown): NativeOperation {
  if (!objectRecord(value) || !nonempty(value.operationId) || !nonempty(value.stage)
    || !actions.includes(value.action as NativeAction) || !optionalText(value.error)
    || !stages.get(value.status as string)?.includes(value.stage)) {
    throw new Error('Invalid native plugin operation');
  }
  return value as NativeOperation;
}

function validateRegistration(id: NativeId, entry: unknown, legacy = false) {
  if (!objectRecord(entry) || entry.registrationId !== id
    || !['installed', 'removed', 'damaged', 'bundled'].includes(entry.state as string)
    || ((!legacy || entry.bundledAvailable !== undefined) && typeof entry.bundledAvailable !== 'boolean')
    || (entry.state === 'bundled' && entry.bundledAvailable === false)
    || (entry.bundledVersion != null && (!version(entry.bundledVersion) || entry.bundledAvailable === false))
    || (entry.bundledError !== undefined && !optionalText(entry.bundledError))
    || (entry.runtimeError !== undefined && !optionalText(entry.runtimeError))
    || (entry.removedByUser !== undefined && (typeof entry.removedByUser !== 'boolean' ||
      (entry.removedByUser && entry.state !== 'removed')))
    || (entry.effectiveVersion !== undefined && (entry.effectiveVersion !== null && !version(entry.effectiveVersion)
      || entry.effectiveVersion !== (entry.state === 'bundled' ? entry.bundledVersion ?? null : entry.version)))
    || typeof entry.enabled !== 'boolean' || !optionalText(entry.version)
    || !optionalText(entry.previousVersion) || !optionalText(entry.error)) throw new Error('Invalid native plugin registration');
  if (!legacy && entry.operation !== null) operation(entry.operation);
  if (!legacy && entry.revision === null && !entry.version && !entry.previousVersion && entry.state === 'damaged' && nonempty(entry.error)
    && !entry.enabled && entry.operation === null) return;
  if (!size(entry.revision) || (['installed', 'damaged'].includes(String(entry.state)) !== nonempty(entry.version))) {
    throw new Error('Invalid native plugin registration');
  }
}

export async function readNativeStatus(signal: AbortSignal): Promise<NativeStatus | null> {
  const result = await request('status', signal);
  // Only an absent v2 route identifies a legacy transport.
  if (result === undefined) return null;
  if (!objectRecord(result) || result.schemaVersion !== 2 || !nonempty(result.target)
    || !nonempty(result.platform) || typeof result.marketConfigured !== 'boolean') {
    throw new Error('Invalid native plugin status');
  }
  if (result.plugins === undefined) {
    validateRegistration(pdfId, result.pdf, true);
    if (result.operation !== null) operation(result.operation);
  } else {
    if (!objectRecord(result.plugins) || !(pdfId in result.plugins)) throw new Error('Invalid native plugin inventory');
    for (const id of nativeIds) {
      if (id in result.plugins) validateRegistration(id, result.plugins[id]);
    }
  }
  return result as NativeStatus;
}

export function readHostMarketCatalog(signal: AbortSignal): Promise<unknown> {
  return request('market/catalog', signal);
}

export function decodeNativeReleases(value: unknown): NativeRelease[] {
  if (!objectRecord(value) || !Array.isArray(value.versions)
    || !value.versions.every(v => objectRecord(v) && version(v.version) && digest(v.sha256) && size(v.bytes))
    || new Set(value.versions.map(v => v.version)).size !== value.versions.length) {
    throw new Error('Invalid native plugin release list');
  }
  return value.versions;
}

export async function readNativeReleases(target: string, signal: AbortSignal) {
  const data = await request('market', signal);
  if (!objectRecord(data) || data.target !== target) throw new Error('Invalid release list or unexpected Host');
  const result: Partial<Record<NativeId, NativeRelease[]>> = {};
  if (data.plugins === undefined) {
    result[pdfId] = decodeNativeReleases(data);
  } else {
    if (!objectRecord(data.plugins)) throw new Error('Invalid native plugin release list');
    for (const id of nativeIds) {
      if (id in data.plugins) result[id] = decodeNativeReleases(data.plugins[id]);
    }
  }
  return result;
}

export async function planNativeAction(host: NativeStatus, id: NativeId, action: NativeAction, signal: AbortSignal, release?: NativeRelease): Promise<NativePlan> {
  if (['install', 'update'].includes(action) !== !!release) throw new Error('Invalid native plugin version selection');
  const plugin = registrations(host).find(item => item.registrationId === id);
  if (!plugin || plugin.revision === null) throw new Error('Unavailable native plugin registration');
  const { target } = host;
  const { revision } = plugin;
  // The old PDF-only Host rejects unknown fields.
  const plan = await request('plan', signal, { action, target, revision, version: release?.version, registrationId: host.plugins ? id : undefined });
  if (!objectRecord(plan) || !nonempty(plan.planId) || plan.action !== action || plan.target !== target
    || ((host.plugins || plan.registrationId !== undefined) && plan.registrationId !== id)
    || (host.plugins && (plan.platform !== host.platform || plan.effect !== nativePlugins[id].effect
      || plan.enabled !== plugin.enabled || plan.currentVersion !== plugin.version))
    || plan.revision !== revision || !size(plan.bytes) || !optionalText(plan.version)
    || !(plan.sha256 === null || digest(plan.sha256))
    || (release && (plan.version !== release.version || plan.sha256 !== release.sha256 || plan.bytes !== release.bytes))
    || (plugin.effectiveVersion !== undefined && plan.effectiveVersion !== plugin.effectiveVersion)
    || (action === 'repair' && (plan.version !== effectiveVersion(plugin) || !digest(plan.sha256)))
    || (action === 'restore' && plan.version != null && plan.version !== plugin.bundledVersion)
    || (action === 'rollback' && plan.version !== plugin.previousVersion)) {
    throw new Error('Native plugin plan changed. Refresh and review the selection.');
  }
  return plan as NativePlan;
}

export async function applyNativePlan(plan: NativePlan, requestId: string, signal: AbortSignal) {
  const receipt = operation(await request('apply', signal, { planId: plan.planId, requestId }));
  if (receipt.action !== plan.action) throw new Error('Unexpected native plugin operation');
  return receipt;
}

export async function readNativeOperation(operationId: string, signal: AbortSignal, cancel = false) {
  const receipt = operation(await request(cancel ? 'cancel' : 'operation', signal, { operationId }));
  if (receipt.operationId !== operationId) throw new Error('Native plugin operation changed');
  return receipt;
}
