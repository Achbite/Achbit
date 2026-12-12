import { DirectoryHttpError, marketplacePageSize, objectRecord, readDirectory } from './pluginMarketplace';
import { t, type UiLanguage } from '../i18n';

export type ExternalSource = 'github' | 'pi' | 'dsh';
const githubRepo = /^[a-z\d][a-z\d-]{0,38}\/[a-z\d_.-]{1,100}$/i;
const packageId = /^(?:@[\w.-]+\/)?[\w.-]{1,214}$/;
const directoryFiles = ['plugins.json', '.claude-plugin/marketplace.json', '.agents/plugins/marketplace.json', 'marketplace.json', 'package.json'];

// Keep imported metadata out of the Host installation and verification types.
export interface ExternalListing {
  format: 'GitHub' | 'Pi' | 'DeepSeek Harness';
  id: string;
  name: string;
  source: string;
  version?: string;
  license?: string;
  description?: string;
  descriptionZhCN?: string;
}

export interface ExternalDirectory {
  listings: ExternalListing[];
  total: number;
}

const text = (value: unknown) => typeof value === 'string' ? value.trim().slice(0, 600) || undefined : undefined;

function githubLocation(input: string) {
  const match = /^(?:(https:\/\/(?:raw\.githubusercontent\.com|github\.com))\/)?([\w-]+\/[\w.-]+)(?:\/(.*))?$/.exec(input.trim());
  if (!match || !githubRepo.test(match[2]) || /\/\.{1,2}$/.test(match[2])) throw new Error('Expected a public GitHub repository or JSON file.');
  const [, origin, repo, suffix] = match;
  const raw = origin === 'https://raw.githubusercontent.com';
  if (!raw && !suffix) return { repo, files: directoryFiles };
  const segments = suffix?.split('/') ?? [];
  if (raw && segments[0] === 'refs' && (segments[1] === 'heads' || segments[1] === 'tags')) segments.splice(0, 2);
  if ((!raw && segments.shift() !== 'blob') || segments.length < 2 || !segments.at(-1)?.endsWith('.json')
    || segments.some(segment => !/^[\w.-]+$/.test(segment) || segment === '.' || segment === '..')) {
    throw new Error('Expected a GitHub JSON file with a branch, tag or commit.');
  }
  return { repo, ref: segments.shift(), files: [segments.join('/')] };
}

async function json(url: string, signal: AbortSignal, headers?: Record<string, string>): Promise<unknown> {
  return JSON.parse(await readDirectory(url, signal, headers, 'external'));
}

function listing(item: unknown, source: string, format: ExternalListing['format']): ExternalListing {
  if (!objectRecord(item)) throw new Error('Invalid plugin entry.');
  const id = text(item.id) ?? text(item.name) ?? text(item.packageName);
  if (!id || !packageId.test(id) || /(?:^|\/)\.{1,2}$/.test(id)) throw new Error('Invalid plugin identifier.');
  const version = text(item.version);
  return {
    id, format, source, name: text(item.name) ?? id,
    description: text(item.description), descriptionZhCN: text(item.descriptionZhCN),
    version: version && /^[\w.+-]{1,100}$/.test(version) ? version : undefined,
    license: text(item.licenseName) ?? text(item.license),
  };
}

function decodeGithub(value: unknown, source: string): ExternalListing[] {
  if (!objectRecord(value)) throw new Error('Invalid GitHub directory.');
  if (Array.isArray(value.plugins)) return value.plugins.map(item => listing(item, source, 'GitHub'));
  if (objectRecord(value.pi) || (Array.isArray(value.keywords) && value.keywords.includes('pi-package'))) return [listing(value, source, 'Pi')];
  if (objectRecord(value.dsh) && objectRecord(value.dsh.bundle)) return [listing(value, source, 'DeepSeek Harness')];
  throw new Error('Expected a plugins array, Pi package or DeepSeek Harness bundle.');
}

async function githubDirectory(input: string, signal: AbortSignal): Promise<ExternalDirectory> {
  const { repo, ref, files } = githubLocation(input);
  for (const file of files) {
    const url = `https://api.github.com/repos/${repo}/contents/${file}` + (ref ? '?ref=' + ref : '');
    try {
      const value = await json(url, signal, { Accept: 'application/vnd.github.raw+json' });
      const listings = decodeGithub(value, `https://github.com/${repo}/blob/${ref ?? 'HEAD'}/${file}`);
      if (new Set(listings.map(item => item.id)).size !== listings.length) throw new Error('Duplicate plugin identifier.');
      return { listings, total: listings.length };
    } catch (error) {
      if (signal.aborted || !(error instanceof DirectoryHttpError && error.status === 404) || files.length === 1) throw error;
    }
  }
  throw new Error('No supported directory found (HTTP 404).');
}

export async function fetchExternalDirectory(source: ExternalSource, input: string, page: number, signal: AbortSignal): Promise<ExternalDirectory> {
  if (source === 'github') return githubDirectory(input, signal);
  const pi = source === 'pi';
  const url = new URL(pi ? 'https://registry.npmjs.org/-/v1/search' : 'https://api.github.com/search/repositories');
  url.searchParams.set(pi ? 'text' : 'q', ((pi ? 'keywords:pi-package ' : 'topic:dsh-plugin ') + input.trim()).trimEnd());
  url.searchParams.set(pi ? 'size' : 'per_page', String(marketplacePageSize));
  url.searchParams.set(pi ? 'from' : 'page', String(pi ? (page - 1) * marketplacePageSize : page));
  const result = await json(url.href, signal);
  if (!objectRecord(result)) throw new Error('Invalid catalog response.');
  const rows = pi ? result.objects : result.items;
  const total = pi ? result.total : result.total_count;
  if (!Array.isArray(rows) || typeof total !== 'number' || !Number.isSafeInteger(total) || total < 0) throw new Error('Invalid catalog page.');
  const listings = rows.map(row => {
    if (pi) {
      const pkg = row?.package;
      if (!Array.isArray(pkg?.keywords) || !pkg.keywords.includes('pi-package')) throw new Error('Missing pi-package keyword.');
      const entry = listing(pkg, '', 'Pi');
      entry.source = 'https://www.npmjs.com/package/' + entry.id + (entry.version ? '/v/' + entry.version : '');
      return entry;
    }
    if (typeof row?.full_name !== 'string' || !githubRepo.test(row.full_name) || !Array.isArray(row.topics) || !row.topics.includes('dsh-plugin')) {
      throw new Error('Invalid dsh-plugin repository.');
    }
    const name = row.full_name;
    return { id: name, name, format: 'DeepSeek Harness' as const, source: 'https://github.com/' + name,
      description: text(row.description), license: text(row.license?.spdx_id) };
  });
  // GitHub search exposes at most 1000 results per query.
  return { listings, total: pi ? total : Math.min(total, 1000) };
}

export function adaptationMessage(language: UiLanguage, entry: ExternalListing): string {
  // Only the validated identifier, provenance and declared version are relevant to the request.
  const details = [entry.format, entry.id, entry.version ?? t(language, 'settings.plugins.market.unknownVersion')].join(' · ') + '\n' + entry.source;
  return t(language, 'settings.plugins.market.request', { details });
}
