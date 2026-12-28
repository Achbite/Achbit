import sources from '../../../protocol/src/pluginMarketplaceSources.json';
import { getHostConnectionHeaders, getKernelApiBase } from './hostTarget';
import { requestPluginInstallation } from '../ui-plugins/source';
import { isRecord as objectRecord } from './local-agent/shape';
import { decodeNativeReleases, nativePlugins, readHostMarketCatalog, type NativeId, type NativeRelease } from './managedNative';

export { objectRecord };

export const PLUGIN_MARKETPLACE_REPOSITORY_URL = sources.repositoryUrl;
export const PLUGIN_MARKETPLACE_INDEX_URL = sources.indexUrl;
export const marketplacePageSize = 12;

export interface PluginMarketplaceVerification {
  kind: 'publisher' | 'installation';
  platform?: string;
  version?: string;
  evidenceUrl?: string;
}

export interface MarketplaceTag {
  id: string;
  name: string;
  nameZhCN: string;
}

function validateTagIds(ids: readonly string[]): void {
  if (ids.length > 12 || new Set(ids).size !== ids.length
    || ids.some(id => typeof id !== 'string' || id.length > 32 || !/^[a-z][a-z0-9]*(?:-[a-z0-9]+)*$/u.test(id))) {
    throw new Error('Invalid or duplicate plugin directory tag ID.');
  }
}

function directoryTags(value: unknown, vocabulary: Map<string, MarketplaceTag>): MarketplaceTag[] {
  if (!Array.isArray(value) || value.length > 12) throw new Error('Invalid plugin directory tags.');
  const validTitle = (s: unknown): s is string => typeof s === 'string' && !!s && [...s].length <= 64
    && !/^\p{White_Space}|\p{White_Space}$|[\p{Cc}\p{Cs}]/u.test(s);
  const tags = value.map(item => {
    if (!objectRecord(item) || Object.keys(item).length !== 3 || typeof item.id !== 'string'
      || !validTitle(item.name) || !validTitle(item.nameZhCN)) throw new Error('Invalid plugin directory tag.');
    const { id, name, nameZhCN } = item;
    const previous = vocabulary.get(id);
    if (previous && (previous.name !== name || previous.nameZhCN !== nameZhCN)) {
      throw new Error('Conflicting plugin directory tag titles.');
    }
    const tag = previous ?? { id, name, nameZhCN };
    vocabulary.set(id, tag);
    return tag;
  });
  validateTagIds(tags.map(tag => tag.id));
  return tags;
}

export interface PluginMarketplaceEntry {
  tags?: MarketplaceTag[];
  id: string;
  name: string;
  description: string;
  descriptionZhCN?: string;
  install?: { sha256: string; manifestId: string };
  kind: 'ui' | 'cli' | 'service' | 'guidance';
  author: string;
  version: string;
  sourceCommit: string;
  sourceUrl: string;
  repositoryUrl?: string;
  licenseName: string;
  licenseUrl: string;
  licenseKind: 'open-source' | 'source-available';
  downloadUrl: string;
  verification?: PluginMarketplaceVerification;
}

export interface NativeMarketplaceEntry {
  registrationId: NativeId;
  id: string;
  name: string;
  description: string;
  descriptionZhCN?: string;
  kind: 'cli';
  tags: MarketplaceTag[];
  versions: NativeRelease[];
}

export interface DesktopMarketplace {
  target: string;
  revision: string;
  entries: PluginMarketplaceEntry[];
  native: NativeMarketplaceEntry[];
}

function requiredText(value: unknown, field: string): string {
  if (typeof value !== 'string' || !value.trim()) throw new Error(`Invalid plugin directory field: ${field}`);
  return value.trim();
}

function httpsUrl(value: unknown, field: string): URL {
  const url = new URL(requiredText(value, field));
  if (url.protocol !== 'https:' || url.username || url.password) throw new Error(`Invalid plugin directory URL: ${field}`);
  return url;
}

function fixedDownloadUrl(value: unknown): string {
  const url = httpsUrl(value, 'downloadUrl');
  // Other hosts may use content-addressed links. Maintainers verify those during review.
  const parts = url.pathname.split('/').filter(Boolean);
  const github = url.hostname === 'github.com';
  const raw = url.hostname === 'raw.githubusercontent.com';
  const ref = raw ? parts[2] : github && ['raw', 'blob', 'archive'].includes(parts[2]) ? parts[3] : undefined;
  if (github && parts[2] === 'releases' && parts[3] === 'latest'
    || ref && (['HEAD', 'main', 'master'].includes(ref) || ref === 'refs' && parts.includes('heads'))) {
    throw new Error('Plugin download must identify a fixed version.');
  }
  return url.href;
}

function verification(value: unknown, version: string): PluginMarketplaceVerification | undefined {
  if (value === undefined) return undefined;
  if (!objectRecord(value) || (value.kind !== 'installation' && value.kind !== 'publisher')) {
    throw new Error('Invalid plugin directory verification.');
  }
  const platform = value.platform === undefined ? undefined : requiredText(value.platform, 'verification.platform');
  const testedVersion = value.version === undefined ? undefined : requiredText(value.version, 'verification.version');
  if (value.kind === 'installation' && (!platform || testedVersion !== version)) {
    throw new Error('Installation verification requires the tested platform and matching plugin version.');
  }
  return {
    kind: value.kind,
    ...(platform && { platform }),
    ...(testedVersion && { version: testedVersion }),
    ...(value.evidenceUrl !== undefined && { evidenceUrl: httpsUrl(value.evidenceUrl, 'verification.evidenceUrl').href }),
  };
}

function installMetadata(value: unknown): PluginMarketplaceEntry['install'] {
  if (value === undefined) return undefined;
  if (!objectRecord(value) || typeof value.sha256 !== 'string' || !/^[a-f0-9]{64}$/u.test(value.sha256)) {
    throw new Error('Invalid plugin ZIP SHA-256.');
  }
  return { sha256: value.sha256, manifestId: requiredText(value.manifestId, 'install.manifestId') };
}

function isPluginKind(value: unknown): value is PluginMarketplaceEntry['kind'] {
  return value === 'ui' || value === 'cli' || value === 'service' || value === 'guidance';
}

function entry(value: unknown, vocabulary: Map<string, MarketplaceTag>): PluginMarketplaceEntry {
  if (!objectRecord(value)) throw new Error('Invalid plugin directory entry.');
  const { kind, licenseKind } = value;
  if (!isPluginKind(kind)) throw new Error('Unknown plugin kind.');
  if (licenseKind !== 'open-source' && licenseKind !== 'source-available') throw new Error('Unknown plugin license kind.');
  const sourceCommit = requiredText(value.sourceCommit, 'sourceCommit');
  const sourceUrl = httpsUrl(value.sourceUrl, 'sourceUrl');
  if (!/^(?:[\da-f]{40}|[\da-f]{64})$/i.test(sourceCommit)
    || ![...sourceUrl.pathname.split('/'), ...sourceUrl.searchParams.values()].some(part => part.toLowerCase() === sourceCommit.toLowerCase())) {
    throw new Error('Plugin source link must identify its full source commit.');
  }
  const version = requiredText(value.version, 'version');
  const mark = verification(value.verification, version);
  const install = installMetadata(value.install);
  return {
    id: requiredText(value.id, 'id'), name: requiredText(value.name, 'name'),
    description: requiredText(value.description, 'description'), kind, author: requiredText(value.author, 'author'), version,
    ...(value.descriptionZhCN !== undefined && { descriptionZhCN: requiredText(value.descriptionZhCN, 'descriptionZhCN') }),
    ...(value.tags !== undefined && { tags: directoryTags(value.tags, vocabulary) }),
    ...(install && { install }),
    sourceCommit, sourceUrl: sourceUrl.href,
    ...(value.repositoryUrl !== undefined && { repositoryUrl: httpsUrl(value.repositoryUrl, 'repositoryUrl').href }),
    licenseName: requiredText(value.licenseName, 'licenseName'), licenseKind,
    licenseUrl: httpsUrl(value.licenseUrl, 'licenseUrl').href, downloadUrl: fixedDownloadUrl(value.downloadUrl),
    ...(mark && { verification: mark }),
  };
}

export function decodePluginMarketplace(value: unknown, tags: readonly string[] = []): PluginMarketplaceEntry[] {
  if (!objectRecord(value) || value.schemaVersion !== 1 || !Array.isArray(value.plugins)) {
    throw new Error('Unsupported plugin directory format.');
  }
  validateTagIds(tags);
  const vocabulary = new Map<string, MarketplaceTag>();
  const plugins = value.plugins.map(item => entry(item, vocabulary));
  if (new Set(plugins.map(plugin => plugin.id)).size !== plugins.length) throw new Error('Duplicate plugin directory ID.');
  return tags.length ? plugins.filter(item => tags.every(id => item.tags?.some(tag => tag.id === id))) : plugins;
}

// Only a missing route permits the legacy public directory + native market.
// A current Host owns source selection and reports signing failures itself.
export async function fetchDesktopMarketplace(signal: AbortSignal): Promise<DesktopMarketplace | null> {
  const data = await readHostMarketCatalog(signal);
  signal.throwIfAborted();
  if (data === undefined) return null;
  if (!objectRecord(data) || !Array.isArray(data.entries) || !Array.isArray(data.native)) {
    throw new Error('Invalid Host marketplace catalog.');
  }
  const target = requiredText(data.target, 'target');
  const revision = requiredText(data.revision, 'revision');
  const vocabulary = new Map<string, MarketplaceTag>();
  const entries = data.entries.map(item => entry(item, vocabulary));
  const ids = new Set(entries.map(item => item.id));
  if (ids.size !== entries.length) throw new Error('Duplicate plugin directory ID.');
  const native: NativeMarketplaceEntry[] = [];
  for (const item of data.native) {
    if (!revision.startsWith('v2:') || !objectRecord(item) || item.kind !== 'cli'
      || typeof item.id !== 'string' || !item.id || ids.has(item.id)
      || typeof item.registrationId !== 'string' || item.registrationId !== 'native:' + item.id) {
      throw new Error('Invalid native marketplace registration.');
    }
    ids.add(item.id);
    // A newer Host may support registrations for which this GUI has no permission copy.
    if (!Object.hasOwn(nativePlugins, item.registrationId)) continue;
    native.push({
      registrationId: item.registrationId as NativeId, id: item.id, kind: 'cli',
      name: requiredText(item.name, 'name'), description: requiredText(item.description, 'description'),
      ...(item.descriptionZhCN !== undefined && { descriptionZhCN: requiredText(item.descriptionZhCN, 'descriptionZhCN') }),
      tags: item.tags === undefined ? [] : directoryTags(item.tags, vocabulary),
      versions: decodeNativeReleases(item),
    });
  }
  return { target, revision, entries, native };
}

const REQUEST_TIMEOUT_MS = 6_000;

export class DirectoryHttpError extends Error {
  constructor(readonly status: number) { super(`Plugin directory HTTP ${status}`); }
}

async function readBoundedText(response: Response, limit: number): Promise<string> {
  const reader = response.body?.getReader();
  if (!reader) return '';
  const decoder = new TextDecoder();
  let result = '';
  let size = 0;
  for (;;) {
    const { value, done } = await reader.read();
    if (done) return result + decoder.decode();
    size += value.byteLength;
    if (size > limit) {
      void reader.cancel().catch(() => {});
      throw new Error(`Plugin directory exceeds ${limit} bytes`);
    }
    result += decoder.decode(value, { stream: true });
  }
}

export async function readDirectory(url: string, signal?: AbortSignal, headers?: Record<string, string>, source: 'achbit' | 'external' = 'achbit'): Promise<string> {
  const request = new AbortController();
  const cancel = () => request.abort();
  if (signal?.aborted) throw signal.reason ?? new DOMException('Aborted', 'AbortError');
  signal?.addEventListener('abort', cancel, { once: true });
  let timedOut = false;
  const timer = setTimeout(() => {
    timedOut = true;
    request.abort();
  }, REQUEST_TIMEOUT_MS);
  try {
    const response = await fetch(url, { signal: request.signal, credentials: 'omit', cache: 'no-cache', headers,
      referrerPolicy: 'no-referrer', redirect: source === 'external' ? 'error' : 'follow' });
    if (!response.ok) throw new DirectoryHttpError(response.status);
    // The timeout covers the body transfer as well as connecting to the origin.
    return await (source === 'external' ? readBoundedText(response, 2 * 1024 * 1024) : response.text());
  } catch (error) {
    if (signal?.aborted) throw signal.reason ?? error;
    if (timedOut) throw new Error(`Plugin directory request timed out after ${REQUEST_TIMEOUT_MS / 1000}s`);
    throw error;
  } finally {
    clearTimeout(timer);
    signal?.removeEventListener('abort', cancel);
  }
}

export async function fetchPluginMarketplace(signal?: AbortSignal, tags: readonly string[] = []): Promise<PluginMarketplaceEntry[]> {
  let raw: string;
  try {
    raw = await readDirectory(PLUGIN_MARKETPLACE_INDEX_URL, signal);
  } catch (primaryError) {
    if (signal?.aborted || primaryError instanceof DirectoryHttpError) throw primaryError;
    try {
      const mirror = await readDirectory(sources.contentsUrl, signal, { Accept: 'application/vnd.github.raw+json' });
      return decodePluginMarketplace(JSON.parse(mirror), tags);
    } catch (secondaryError) {
      if (signal?.aborted) throw secondaryError;
      throw new Error(`raw.githubusercontent.com: ${String(primaryError)} · api.github.com: ${String(secondaryError)}`);
    }
  }
  return decodePluginMarketplace(JSON.parse(raw), tags);
}

export interface InstalledPluginIdentity {
  id: string;
  kind: PluginMarketplaceEntry['kind'];
  path: string;
  registrationId?: string;
  name?: string;
  description?: string;
  marketplace?: { id: string; version: string; sha256: string };
}

export function matchesMarketplaceReceipt(item: InstalledPluginIdentity, entry: PluginMarketplaceEntry): boolean {
  return !!entry.install && item.kind === entry.kind && item.id === entry.install.manifestId
    && item.marketplace?.id === entry.id && item.marketplace.version === entry.version
    && item.marketplace.sha256 === entry.install.sha256;
}

export interface LocalPluginInstallation {
  plugin: InstalledPluginIdentity;
  application: { status: string; error?: string | null };
}

function installedIdentity(value: unknown): InstalledPluginIdentity {
  if (!objectRecord(value) || typeof value.id !== 'string' || !value.id
    || typeof value.path !== 'string' || !value.path
    || (value.registrationId !== undefined && (typeof value.registrationId !== 'string' || !value.registrationId.trim()))
    || !isPluginKind(value.kind)) {
    throw new Error('Invalid installed plugin identity.');
  }
  const receipt = value.marketplace;
  if (receipt !== undefined && (!objectRecord(receipt) || typeof receipt.id !== 'string' || !receipt.id
    || typeof receipt.version !== 'string' || !receipt.version
    || typeof receipt.sha256 !== 'string' || !/^[a-f0-9]{64}$/u.test(receipt.sha256))) {
    throw new Error('Invalid plugin marketplace receipt.');
  }
  return { id: value.id, kind: value.kind, path: value.path,
    ...(receipt && { marketplace: { id: receipt.id as string, version: receipt.version as string, sha256: receipt.sha256 as string } }),
    ...(value.registrationId !== undefined && {registrationId:value.registrationId}),
    ...(typeof value.name === 'string' && value.name && { name: value.name }),
    ...(typeof value.description === 'string' && value.description && { description: value.description }),
  };
}

export async function installMarketplacePlugin(entry: PluginMarketplaceEntry): Promise<LocalPluginInstallation> {
  if (!entry.install) throw new Error('This entry provides an author download only.');
  const data = await requestPluginInstallation({
    marketplace: { id: entry.id, version: entry.version, kind: entry.kind, ...entry.install },
  });
  if (!objectRecord(data) || !objectRecord(data.application) || typeof data.application.status !== 'string') {
    throw new Error('Host did not report the plugin installation result.');
  }
  const plugin = installedIdentity(data.plugin);
  if (plugin.kind !== entry.kind || plugin.id !== entry.install.manifestId) throw new Error('Unexpected installed plugin identity.');
  const { status, error } = data.application;
  return { plugin, application: { status, ...(typeof error === 'string' && { error }) } };
}

export async function fetchInstalledMarketplacePlugins(signal?: AbortSignal): Promise<InstalledPluginIdentity[]> {
  const response = await fetch(`${getKernelApiBase()}/host/plugins`, { headers: getHostConnectionHeaders(), signal });
  if (!response.ok) throw new Error(`Plugin inventory: ${response.status} ${await response.text()}`);
  const result = await response.json();
  if (!result.ok) throw new Error(result.message ?? result.error ?? 'Plugin inventory failed.');
  if (!Array.isArray(result.data?.plugins)) throw new Error('Host returned an invalid plugin inventory.');
  return result.data.plugins.filter((item: unknown) =>
    // A broken Skill registration may carry its mount ID instead of its manifest identity.
    !(objectRecord(item) && item.error && (!item.id || item.kind === 'guidance'))
  ).map(installedIdentity);
}
