import { builtinRegionsPath, isSettingsContributionSlot } from './slots';
import type {
  UiPluginContext,
  UiPluginFile,
  UiPluginManifest,
  UiPluginModule,
  UiPluginRenderer,
  UiPluginScope,
  UiPluginSlot,
  UiPluginSource,
} from './types';

export const errorText = (error: unknown): string =>
  error instanceof Error ? error.message : String(error);
type Disposer = () => void | Promise<void>;

export function createPluginScope(
  addStyle: (css: string) => () => void,
  reportError: (error: unknown) => void,
): UiPluginScope & { abort(): void; dispose(): Promise<void> } {
  const controller = new AbortController();
  const disposers: Disposer[] = [];
  let completion: Promise<void> | undefined;
  let finished = false;
  const onDispose = (dispose: Disposer) => {
    if (typeof dispose !== 'function') throw new Error('UI plugin disposer must be a function.');
    if (finished) void Promise.resolve().then(dispose).catch(reportError);
    else disposers.push(dispose);
  };
  return {
    signal: controller.signal,
    onDispose,
    abort: () => controller.abort(),
    reportError: (error) => {
      if (!controller.signal.aborted) reportError(error);
    },
    addStyle(css) {
      if (controller.signal.aborted) return;
      if (typeof css !== 'string') throw new Error('UI plugin stylesheet must be a string.');
      onDispose(addStyle(css));
    },
    dispose() {
      controller.abort();
      return (completion ??= (async () => {
        const errors: string[] = [];
        while (disposers.length) {
          try {
            await disposers.pop()!();
          } catch (error) {
            errors.push(errorText(error));
          }
        }
        finished = true;
        if (errors.length) throw new Error(errors.join('\n'));
      })());
    },
  };
}

export interface UiPluginEntry {
  path: string;
  manifest: UiPluginManifest | null;
  generation: number;
  status: 'disabled' | 'loading' | 'active' | 'error';
  error: string | null;
  renderers: ReadonlyMap<UiPluginSlot, UiPluginRenderer>;
}
interface LivePlugin {
  file: UiPluginFile;
  selectionError: string | null;
  entry: UiPluginEntry;
  scope?: ReturnType<typeof createPluginScope>;
  views: Set<Disposer>;
  activation?: Promise<void>;
  lateDisposalError?: string;
}

function competesForSlot(left: UiPluginFile, right: UiPluginFile) {
  if (left.path === builtinRegionsPath || right.path === builtinRegionsPath || !left.manifest || !right.manifest) return false;
  const owner = left.manifest, other = right.manifest;
  return owner.slots.some(slot => other.slots.includes(slot) && slot !== 'composer.pet'
    && !isSettingsContributionSlot(slot) && (slot !== 'tool.result' || owner.toolId === other.toolId));
}

function sharesOwnership(left: UiPluginFile, right: UiPluginFile) {
  if (left.path === right.path) return true;
  return !!(left.enabled && right.enabled && left.manifest && right.manifest
    && (left.manifest.id === right.manifest.id || competesForSlot(left, right)));
}

/** Independent paths activate separately. A successor waits for every owner of its path or exclusive slot. */
export class UiPluginRuntime {
  private plugins = new Map<string, LivePlugin>();
  private readonly listeners = new Set<() => void>();
  private snapshot: readonly UiPluginEntry[] = [];
  private nextGeneration = 0;
  private readonly retiring = new Map<LivePlugin, Promise<string | null>>();
  constructor(
    private readonly importModule: (source: string) => Promise<UiPluginModule>,
    private readonly insertStyle: (css: string) => () => void,
  ) {}
  readonly subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };
  readonly getSnapshot = () => this.snapshot;
  private publish() {
    this.snapshot = [...this.plugins.values()].map((plugin) => plugin.entry);
    this.listeners.forEach((listener) => listener());
  }
  private retire(plugin: LivePlugin): Promise<string | null> {
    const existing = this.retiring.get(plugin);
    if (existing) return existing;
    plugin.scope?.abort();
    // A pending apply may already have installed styles or registered effects.
    // Release those immediately, then also wait for its eventual returned disposer.
    const releasing = Promise.resolve().then(() => this.release(plugin));
    const finished = Promise.all([releasing, plugin.activation]).then(([cleanupError]) =>
      [cleanupError, plugin.lateDisposalError].filter(Boolean).join('\n') || null);
    this.retiring.set(plugin, finished);
    void finished.finally(() => this.retiring.delete(plugin));
    return finished;
  }
  private async release(plugin: LivePlugin): Promise<string | null> {
    plugin.scope?.abort();
    const errors: string[] = [];
    for (const dispose of plugin.views) {
      try {
        await dispose();
      } catch (error) {
        errors.push(errorText(error));
      }
    }
    plugin.views.clear();
    try {
      await plugin.scope?.dispose();
    } catch (error) {
      errors.push(errorText(error));
    }
    plugin.scope = undefined;
    return errors.length ? errors.join('\n') : null;
  }
  attachView(entry: UiPluginEntry, dispose: Disposer): () => void {
    const plugin = this.plugins.get(entry.path);
    if (!plugin || plugin.entry.generation !== entry.generation || plugin.entry.status !== 'active')
      throw new Error('UI plugin generation is no longer active.');
    plugin.views.add(dispose);
    return () => {
      plugin.views.delete(dispose);
    };
  }
  async select(sources: UiPluginSource[]) {
    const enabled = new Set(sources.filter(source => source.enabled).map(source => source.path));
    const removed = [...this.plugins].filter(([path]) => !enabled.has(path));
    if (!removed.length) return;
    for (const [path] of removed) this.plugins.delete(path);
    const retiring = removed.map(async ([path, plugin]) => {
      const error = await this.retire(plugin);
      return error ? path + ': ' + error : null;
    });
    this.publish();
    const errors = (await Promise.all(retiring)).filter(Boolean);
    if (errors.length) throw new Error(errors.join('\n'));
  }
  async retry(path: string): Promise<void> {
    if (!this.plugins.get(path)?.file.enabled) return;
    await this.replace([...this.plugins.values()].map(plugin => plugin.file), path);
  }
  async replace(files: UiPluginFile[], force: boolean | string = false): Promise<void> {
    const next = new Map<string, LivePlugin>();
    const changed: LivePlugin[] = [];
    const removed: Array<[string, Promise<string | null>]> = [];
    for (const file of files) {
      const manifest = file.manifest;
      let selectionError = file.error;
      if (file.enabled && manifest && !file.error) {
        const others = files.filter(other => other.path !== file.path && other.enabled && other.manifest && !other.error);
        const duplicate = others.some(other => other.manifest!.id === manifest.id);
        const overlap = others.find(other => competesForSlot(file, other));
        if (duplicate || overlap) selectionError = duplicate
          ? 'Duplicate UI plugin id: ' + manifest.id : 'UI plugin slot already selected by ' + overlap!.manifest!.name;
      }
      const previous = this.plugins.get(file.path);
      if (previous && force !== true && force !== file.path && previous.selectionError === selectionError && JSON.stringify(previous.file) === JSON.stringify(file)) {
        next.set(file.path, previous);
        continue;
      }
      const entry: UiPluginEntry = {
        path: file.path, manifest: file.manifest ?? previous?.entry.manifest ?? null,
        generation: ++this.nextGeneration, status: selectionError ? 'error' : file.enabled ? 'loading' : 'disabled',
        error: selectionError, renderers: new Map(),
      };
      const plugin: LivePlugin = { file, selectionError, entry, views: new Set() };
      next.set(file.path, plugin);
      changed.push(plugin);
    }
    for (const [path, previous] of this.plugins) {
      if (next.get(path) === previous) continue;
      const finished = this.retire(previous);
      if (!next.has(path)) removed.push([path, finished]);
    }
    this.plugins = next;
    for (const plugin of changed) {
      const predecessors = [...this.retiring].filter(([old]) => sharesOwnership(old.file, plugin.file));
      plugin.activation = Promise.all(predecessors.map(([, finished]) => finished)).then(async errors => {
        if (this.plugins.get(plugin.file.path) !== plugin) return;
        const error = [plugin.selectionError, ...errors].filter(Boolean).join('\n');
        if (error) {
          plugin.entry = { ...plugin.entry, status: 'error', error };
          this.publish();
        } else if (plugin.entry.status === 'loading') await this.load(plugin);
      });
    }
    this.publish();
    await Promise.all(changed.map(plugin => plugin.activation));
    const errors = await Promise.all(removed.map(async ([path, finished]) => {
      const error = await finished;
      return error ? path + ': ' + error : null;
    }));
    if (errors.some(Boolean)) throw new Error(errors.filter(Boolean).join('\n'));
  }
  private async load(plugin: LivePlugin) {
    const scope = createPluginScope(this.insertStyle, (error) => this.report(plugin.entry, error));
    plugin.scope = scope;
    try {
      if (!plugin.file.manifest || plugin.file.source === null)
        throw new Error('UI plugin source is missing.');
      const module = await this.importModule(plugin.file.source);
      if (scope.signal.aborted) return;
      if (!module || typeof module.apply !== 'function')
        throw new Error('UI module must export default { apply(context) }.');
      const renderers = new Map<UiPluginSlot, UiPluginRenderer>();
      let registering = true;
      const context: UiPluginContext = {
        ...scope,
        slots: plugin.file.manifest.slots,
        register: (slot, renderer) => {
          if (
            !registering || scope.signal.aborted ||
            !plugin.file.manifest?.slots.includes(slot) ||
            slot === ('theme' as UiPluginSlot)
          )
            throw new Error(`Undeclared or late UI plugin slot: ${slot}`);
          if (renderers.has(slot) || typeof renderer !== 'function')
            throw new Error(`Invalid UI renderer: ${slot}`);
          renderers.set(slot, renderer);
        },
      };
      const dispose = await module.apply(context);
      registering = false;
      if (scope.signal.aborted) {
        if (dispose !== undefined) {
          try { await dispose(); } catch (error) { plugin.lateDisposalError = errorText(error); }
        }
        return;
      }
      if (dispose !== undefined) scope.onDispose(dispose);
      for (const slot of plugin.file.manifest.slots)
        if (slot !== 'theme' && !renderers.has(slot))
          throw new Error(`UI module did not register ${slot}.`);
      plugin.entry = { ...plugin.entry, status: 'active', renderers };
    } catch (error) {
      const cleanupError = await this.release(plugin);
      plugin.entry = {
        ...plugin.entry,
        status: 'error',
        error: [errorText(error), cleanupError].filter(Boolean).join('\n'),
        renderers: new Map(),
      };
    }
    this.publish();
  }
  async report(entry: UiPluginEntry, error: unknown) {
    const plugin = this.plugins.get(entry.path);
    if (!plugin || plugin.entry.generation !== entry.generation || plugin.entry.status === 'error') return;
    plugin.entry = { ...plugin.entry, status: 'error', error: errorText(error), renderers: new Map() };
    this.publish();
    const cleanupError = await this.retire(plugin);
    if (cleanupError && this.plugins.get(entry.path) === plugin) {
      plugin.entry = { ...plugin.entry, error: errorText(error) + '\n' + cleanupError };
      this.publish();
    }
  }
  async dispose(): Promise<void> {
    for (const plugin of this.plugins.values()) this.retire(plugin);
    this.plugins.clear();
    this.publish();
    const errors = await Promise.all([...this.retiring].map(async ([plugin, finished]) => {
      const error = await finished;
      return error ? plugin.file.path + ': ' + error : null;
    }));
    if (errors.some(Boolean)) throw new Error(errors.filter(Boolean).join('\n'));
  }
}
