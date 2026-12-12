import { objectRecord } from './pluginMarketplace';

export type PluginSource =
  | { kind: 'github'; repo: string; ref?: string; path?: string }
  | { kind: 'npm'; name: string; version: string };

interface Snapshot {
  revision: string;
  files: { path: string; text: string }[];
  partial: boolean;
}
interface Entry { path: string; size: number }
const maxText = 500 * 1024;
const maxFiles = 32;
const MiB = 1024 * 1024;
const utf8 = new TextDecoder('utf-8', { fatal: true });

function check(ok: unknown, reason: string): asserts ok {
  if (!ok) throw new Error(reason);
}

function checkPath(path: string) {
  check(typeof path === 'string' && path.length <= 512 && !/[\\%:?#\p{C}]/u.test(path)
    && path.split('/').every(part => part && part !== '.' && part !== '..' && part === part.trim()), 'Invalid source path.');
}

// Bound the bytes actually delivered, including responses without a length and expanded gzip.
async function readBytes(stream: ReadableStream<Uint8Array>, limit: number, signal: AbortSignal) {
  signal.throwIfAborted();
  const reader = stream.getReader();
  const cancel = () => { void reader.cancel().catch(() => {}); };
  signal.addEventListener('abort', cancel, { once: true });
  const result = new Uint8Array(limit);
  let offset = 0;
  try {
    for (;;) {
      const { done, value } = await reader.read();
      signal.throwIfAborted();
      if (done) return result.subarray(0, offset);
      if (offset + value.length > limit) {
        cancel();
        throw new Error(`Plugin source exceeds ${limit} bytes.`);
      }
      result.set(value, offset);
      offset += value.length;
    }
  } finally {
    signal.removeEventListener('abort', cancel);
    // This reader owns the stream through EOF, error or cancellation. Explicit
    // releaseLock() can deadlock WebKit during garbage collection.
  }
}

async function download(url: string, limit: number, signal: AbortSignal) {
  signal.throwIfAborted();
  const response = await fetch(url, { credentials: 'omit', redirect: 'error', referrerPolicy: 'no-referrer', cache: 'no-store', signal });
  check(response.status === 200 && !response.redirected && response.body, `Plugin source HTTP ${response.status}.`);
  return readBytes(response.body, limit, signal);
}

async function metadata(url: string, signal: AbortSignal, limit = 2 * MiB) {
  const data: unknown = JSON.parse(utf8.decode(await download(url, limit, signal)));
  check(objectRecord(data), 'Invalid plugin source metadata.');
  return data;
}

function priority(path: string) {
  const name = path.split('/').at(-1)!.toLowerCase();
  if (/(?:^|\/)(?:node_modules|\.git|\.ssh|\.env[^/]*)(?:\/|$)/i.test(path)
    || /^(?:package-lock|npm-shrinkwrap)\.json$|\.min\.js$/.test(name)) return 0;
  if (['package.json', 'skill.md', 'manifest.json', 'plugin.json'].includes(name)) return 1;
  if (/^(?:pi|dsh|cordis)(?:[.-]|$)|\.(?:patch|diff)$/.test(name)) return 2;
  if (/^(?:license|licence|copying|readme|notice)(?:[.-]|$)/.test(name)) return 3;
  if (/\.(?:[cm]?[jt]sx?|py|rs|go|sh|rb|lua|java|c|cpp|h|cs|swift|vue|svelte|html|css)$/.test(name)) return 4;
  return /\.(?:jsonc?|toml|ya?ml|mdx?|txt|rst|xml|ini|conf)$/.test(name) ? 5 : 0;
}

async function collect<T extends Entry>(revision: string, entries: T[], partial: boolean,
  read: (entry: T) => Promise<Uint8Array>): Promise<Snapshot> {
  const seen = new Set<string>();
  const ranked = entries.map(entry => {
    checkPath(entry.path);
    check(!seen.has(entry.path), 'Duplicate source path.');
    seen.add(entry.path);
    return { entry, rank: priority(entry.path), depth: entry.path.split('/').length };
  });
  ranked.sort((a, b) => a.rank - b.rank || a.depth - b.depth || a.entry.path.localeCompare(b.entry.path, 'en'));
  let available = maxText;
  const selected: T[] = [];
  for (const { entry, rank } of ranked) {
    if (!rank || !entry.size || entry.size > available || selected.length >= maxFiles) { partial = true; continue; }
    available -= entry.size;
    selected.push(entry);
  }
  const files: Snapshot['files'] = [];
  for (let i = 0; i < selected.length; i += 4) {
    const batch = selected.slice(i, i + 4);
    const bodies = await Promise.all(batch.map(read));
    for (const [index, bytes] of bodies.entries()) {
      const { path, size } = batch[index];
      check(bytes.length === size, 'Plugin file length mismatch.');
      let text;
      try { text = utf8.decode(bytes); } catch { partial = true; continue; }
      if (!text || /[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]/.test(text)) { partial = true; continue; }
      files.push({ path, text });
    }
  }
  check(files.length, 'No supported source files found.');
  return { revision, files, partial };
}

async function github({ repo, ref = 'HEAD', path = '' }: Extract<PluginSource, { kind: 'github' }>, signal: AbortSignal) {
  check(typeof repo === 'string' && /^[a-z\d][a-z\d-]{0,38}\/[\w.-]{1,100}$/i.test(repo), 'Invalid GitHub repository.');
  checkPath(repo);
  check(typeof ref === 'string' && /^[\w./-]{1,255}$/.test(ref) && !ref.includes('..'), 'Invalid GitHub ref.');
  checkPath(ref);
  if (path !== '') checkPath(path);
  const prefix = path ? path + '/' : '';
  const api = `https://api.github.com/repos/${repo}`;
  const resolved = await metadata(api + '/commits/' + encodeURIComponent(ref), signal);
  const sha = /^[0-9a-f]{40}$/i;
  check(typeof resolved.sha === 'string' && sha.test(resolved.sha)
    && (!sha.test(ref) || resolved.sha === ref.toLowerCase())
    && objectRecord(resolved.commit) && objectRecord(resolved.commit.tree), 'Invalid GitHub commit.');
  const revision = resolved.sha;
  let root = resolved.commit.tree.sha;
  check(typeof root === 'string' && sha.test(root), 'Invalid GitHub tree.');
  // Descend by immutable tree IDs first. A monorepo's recursive root may be
  // truncated or too large even when the selected plugin contains a few files.
  const segments = path ? path.split('/') : [];
  check(segments.length <= 12, 'Source directory is too deep.');
  for (const segment of segments) {
    const level = await metadata(api + '/git/trees/' + root, signal);
    check(level.sha === root && Array.isArray(level.tree), 'Invalid GitHub tree.');
    const child = level.tree.find(item => objectRecord(item) && item.path === segment);
    check(child?.type === 'tree' && child.mode === '040000' && typeof child.sha === 'string' && sha.test(child.sha),
      'GitHub source directory not found.');
    root = child.sha;
  }
  const tree = await metadata(api + '/git/trees/' + root + '?recursive=1', signal, 8 * MiB);
  check(tree.sha === root && Array.isArray(tree.tree) && tree.tree.length <= 40_000, 'Invalid GitHub tree.');
  let partial = tree.truncated !== false;
  const entries: Entry[] = [];
  for (const item of tree.tree) {
    check(objectRecord(item) && typeof item.path === 'string', 'Invalid GitHub tree entry.');
    if (item.type === 'tree') continue;
    if (item.type !== 'blob' || (item.mode !== '100644' && item.mode !== '100755')) { partial = true; continue; }
    check(typeof item.size === 'number' && Number.isSafeInteger(item.size) && item.size >= 0, 'Invalid GitHub file size.');
    entries.push({ path: item.path, size: item.size });
  }
  return collect(revision, entries, partial, entry => {
    const file = (prefix + entry.path).split('/').map(encodeURIComponent).join('/');
    return download(`https://raw.githubusercontent.com/${repo}/${revision}/${file}`, entry.size, signal);
  });
}

function octal(bytes: Uint8Array) {
  const value = utf8.decode(bytes).replace(/[\0 ]+$/, '');
  check(/^[0-7]+$/.test(value), 'Invalid npm tar number.');
  return parseInt(value, 8);
}

function tarString(field: Uint8Array) {
  const end = field.indexOf(0);
  if (end < 0) return utf8.decode(field);
  check(field.subarray(end).every(byte => byte === 0), 'Invalid npm tar path.');
  return utf8.decode(field.subarray(0, end));
}

// Only standard npm package/ USTAR files and directories. Never interpret links,
// extended headers or device records. All offsets refer to the bounded memory buffer.
function packageEntries(archive: Uint8Array) {
  const entries: (Entry & { start: number })[] = [];
  check(archive.length % 512 === 0, 'Truncated npm tar.');
  let offset = 0;
  for (let count = 0; offset + 512 <= archive.length; count++) {
    const header = archive.subarray(offset, offset + 512);
    if (header.every(byte => byte === 0)) {
      check(archive.length - offset >= 1024 && archive.subarray(offset).every(byte => byte === 0), 'Invalid npm tar trailer.');
      return entries;
    }
    check(count < 4096, 'Too many npm tar entries.');
    check(utf8.decode(header.subarray(257, 265)) === 'ustar\x0000', 'Unsupported npm tar format.');
    const checksum = header.reduce((sum, byte, i) => sum + (i >= 148 && i < 156 ? 32 : byte), 0);
    check(checksum === octal(header.subarray(148, 156)), 'Invalid npm tar checksum.');
    const type = header[156];
    check(type === 0 || type === 48 || type === 53, 'Unsupported npm tar entry.');
    const size = octal(header.subarray(124, 136));
    const prefix = tarString(header.subarray(345, 500));
    const name = (prefix ? prefix + '/' : '') + tarString(header.subarray(0, 100));
    const path = type === 53 ? name.replace(/\/$/, '') : name;
    checkPath(path);
    check(path.startsWith('package/') || (type === 53 && path === 'package'), 'Invalid npm package path.');
    const start = offset + 512;
    offset = start + Math.ceil(size / 512) * 512;
    check(offset <= archive.length, 'Truncated npm tar entry.');
    if (type === 53) check(size === 0, 'Invalid npm directory.');
    else entries.push({ path: path.slice('package/'.length), size, start });
  }
  throw new Error('Missing npm tar trailer.');
}

async function npm({ name, version }: Extract<PluginSource, { kind: 'npm' }>, signal: AbortSignal) {
  check(typeof name === 'string' && name.length <= 214 && /^(?:@[a-z\d][a-z\d._-]*\/)?[a-z\d][a-z\d._-]*$/i.test(name),
    'Invalid npm package name.');
  check(typeof version === 'string' && version.length <= 100
    && /^\d+\.\d+\.\d+(?:-[\da-z-]+(?:\.[\da-z-]+)*)?(?:\+[\da-z-]+(?:\.[\da-z-]+)*)?$/i.test(version), 'Expected a fixed npm version.');
  const registry = 'https://registry.npmjs.org/';
  const pkg = await metadata(registry + encodeURIComponent(name) + '/' + encodeURIComponent(version), signal);
  check(pkg.name === name && pkg.version === version && objectRecord(pkg.dist), 'npm package identity mismatch.');
  const url = registry + name + '/-/' + name.split('/').at(-1) + '-' + version + '.tgz';
  check(pkg.dist.tarball === url, 'Invalid npm tarball URL.');
  const integrity = pkg.dist.integrity;
  check(typeof integrity === 'string' && /^sha512-[a-z\d+/]{86}==$/i.test(integrity), 'Expected npm SHA-512 integrity.');
  const compressed = await download(url, 4 * MiB, signal);
  const hash = new Uint8Array(await crypto.subtle.digest('SHA-512', compressed));
  check(integrity === 'sha512-' + btoa(String.fromCharCode(...hash)), 'npm SHA-512 integrity mismatch.');
  signal.throwIfAborted();
  const stream = new Blob([compressed]).stream().pipeThrough(new DecompressionStream('gzip'));
  const archive = await readBytes(stream, 16 * MiB, signal);
  const entries = packageEntries(archive);
  const bytes = (entry: typeof entries[number]) => archive.subarray(entry.start, entry.start + entry.size);
  const manifest = entries.find(entry => entry.path === 'package.json');
  check(manifest && manifest.size <= maxText, 'Missing or oversized npm package.json.');
  const data: unknown = JSON.parse(utf8.decode(bytes(manifest)));
  check(objectRecord(data) && data.name === name && data.version === version, 'npm archive identity mismatch.');
  return collect(version, entries, false, async entry => bytes(entry));
}

export async function downloadPluginSource(source: PluginSource, signal: AbortSignal): Promise<Snapshot> {
  signal.throwIfAborted();
  const request = new AbortController();
  const cancel = () => request.abort(signal.reason);
  signal.addEventListener('abort', cancel, { once: true });
  const timer = setTimeout(() => request.abort(new Error('Plugin source download timed out.')), 30_000);
  try {
    check(source.kind === 'github' || source.kind === 'npm', 'Unsupported plugin source.');
    const snapshot = await (source.kind === 'github' ? github(source, request.signal) : npm(source, request.signal));
    request.signal.throwIfAborted();
    return snapshot;
  } catch (error) {
    request.signal.throwIfAborted();
    throw error;
  } finally {
    clearTimeout(timer);
    signal.removeEventListener('abort', cancel);
    request.abort(); // Stop sibling downloads after an individual file fails.
  }
}
