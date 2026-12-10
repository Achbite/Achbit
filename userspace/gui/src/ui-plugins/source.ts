import { getHostConnectionHeaders, getKernelApiBase } from '../services/hostTarget';
import type { UiPluginFile, UiPluginSource } from './types';

export function decodePluginSources(encoded: string): UiPluginSource[] {
  const value: unknown = JSON.parse(encoded);
  if (!Array.isArray(value) || !value.every((item) => item && typeof item.path === 'string' && item.path.trim() && typeof item.enabled === 'boolean')
    || new Set(value.map((item) => item.path)).size !== value.length) throw new Error('UI plugin sources must be unique folders with enabled flags.');
  return value;
}

async function watchUiPluginBatch(sources: UiPluginSource[], signal: AbortSignal, changed: (files: UiPluginFile[]) => void): Promise<void> {
  const response = await fetch(`${getKernelApiBase()}/host/ui-plugins/watch`, {
    method: 'POST', headers: { 'Content-Type': 'application/json', ...getHostConnectionHeaders() },
    body: JSON.stringify({ sources }), signal,
  });
  if (!response.ok) throw new Error(`UI plugin watch: ${response.status} ${await response.text()}`);
  if (!response.body) throw new Error('UI plugin watch returned no stream.');
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let pending = '';
  try {
    for (;;) {
      const { value, done } = await reader.read();
      if (done) throw new Error('UI plugin watch disconnected.');
      pending += decoder.decode(value, { stream: true });
      let end;
      while ((end = pending.indexOf('\n')) >= 0) {
        const line = pending.slice(0, end); pending = pending.slice(end + 1);
        const files: unknown = JSON.parse(line);
        if (!Array.isArray(files) || !files.every((file) => file && typeof file.path === 'string' && typeof file.enabled === 'boolean'
          && (file.source === null || typeof file.source === 'string') && (file.error === null || typeof file.error === 'string')
          && (file.manifest === null || (typeof file.manifest.id === 'string' && typeof file.manifest.name === 'string' && Array.isArray(file.manifest.slots))))) {
          throw new Error('UI plugin watch returned invalid source data.');
        }
        const ordered = new Map(files.map(file => [file.path, file]));
        if (files.length !== sources.length || sources.some(source => ordered.get(source.path)?.enabled !== source.enabled))
          throw new Error('UI plugin watch returned a different set of sources.');
        if (!signal.aborted) changed(sources.map(source => ordered.get(source.path)!));
      }
    }
  } finally { await reader.cancel().catch(() => {}); reader.releaseLock(); }
}

/** Each settings lease or file batch reconnects independently; disposal also cancels the backoff. */
export async function reconnectPluginStream(
  signal: AbortSignal, connect: (ready: () => void) => Promise<void>, onError: (error: string | null) => void,
): Promise<void> {
  let delay = 500;
  while (!signal.aborted) {
    try {
      await connect(() => { if (!signal.aborted) { delay = 500; onError(null); } });
    } catch (error) {
      if (!signal.aborted) onError(error instanceof Error ? error.message : String(error));
    }
    if (signal.aborted) break;
    await new Promise<void>(resolve => {
      const finish = () => { clearTimeout(timer); signal.removeEventListener('abort', finish); resolve(); };
      const timer = setTimeout(finish, delay);
      signal.addEventListener('abort', finish, { once: true });
    });
    delay = Math.min(5000, delay * 2);
  }
}

export async function watchUiPlugins(
  sources: UiPluginSource[], signal: AbortSignal, changed: (files: UiPluginFile[]) => void,
  onError: (error: string | null) => void,
): Promise<void> {
  const batches: UiPluginSource[][] = [];
  for (let start = 0; start < sources.length; start += 32) batches.push(sources.slice(start, start + 32));
  const snapshots = batches.map(() => null as UiPluginFile[] | null);
  const errors = new Map<number, string>();
  await Promise.all(batches.map((batch, index) => reconnectPluginStream(signal, ready =>
    watchUiPluginBatch(batch, signal, files => {
      snapshots[index] = files;
      ready();
      // Resolve cross-batch conflicts against a complete ordered selection.
      if (snapshots.every(snapshot => snapshot !== null)) changed(snapshots.flat());
    }), error => {
      if (error) errors.set(index, error); else errors.delete(index);
      onError([...errors.values()].join('\n') || null);
    })));
}

export interface LocalPluginInspection {
  kind: 'ui' | 'cli' | 'guidance' | 'service'; path: string; id: string; name: string; description: string;
  manifestPath: string; slots?: string[]; command?: string; args?: string[]; entry?: string;
}
export async function inspectLocalPlugin(path: string, signal?: AbortSignal): Promise<LocalPluginInspection> {
  const response = await fetch(`${getKernelApiBase()}/host/plugins/inspect`, {
    method: 'POST', headers: { 'Content-Type':'application/json', ...getHostConnectionHeaders() }, body:JSON.stringify({path}), signal,
  });
  if (!response.ok) throw new Error(`Plugin inspection: ${response.status} ${await response.text()}`);
  const result = await response.json();
  if (!result.ok) throw new Error(`${result.error}: ${result.message}`);
  const item = result.data;
  if (!item || !['ui','cli','guidance','service'].includes(item.kind) || !['path','manifestPath','id','name','description'].every(key=>typeof item[key]==='string')) throw new Error('Invalid plugin manifest metadata.');
  return item;
}

type PluginInstallRequest =
  | { path: string; replacePath?: string }
  | { marketplace: { id: string; version: string; kind: string; manifestId: string; sha256: string } };

export async function requestPluginInstallation(request: PluginInstallRequest): Promise<unknown> {
  const response = await fetch(`${getKernelApiBase()}/host/plugins/install`, {
    method: 'POST', headers: { 'Content-Type': 'application/json', ...getHostConnectionHeaders() },
    body: JSON.stringify(request),
  });
  if (!response.ok) throw new Error(`Plugin installation: ${response.status} ${await response.text()}`);
  const result = await response.json();
  if (!result.ok) throw new Error(`${result.error}: ${result.message}`);
  return result.data;
}

/** Host copies and publishes one installation; GUI never persists an external source path. */
export async function installLocalPlugin(path: string, replacePath?: string): Promise<void> {
  const data = await requestPluginInstallation({ path, ...(replacePath ? { replacePath } : {}) }) as
    { application?: { status: string; error?: string } } | undefined;
  if (data?.application?.status === 'failed') throw new Error(data.application.error ?? 'Plugin activation failed');
}
