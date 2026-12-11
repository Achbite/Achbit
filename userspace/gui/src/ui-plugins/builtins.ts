import usageSource from './builtinUsage.mjs?raw';
import regionSource from './builtinRegions.mjs?raw';
import type { UiPluginFile } from './types';
import { builtinRegionsPath, regionSlots } from './slots';
export { regionSlots } from './slots';
export function withBuiltinRegions(files: UiPluginFile[], usageEnabled = true): UiPluginFile[] {
  const hasUsage = files.some(file => file.enabled && file.manifest?.slots.includes('usage.widget'));
  const usage: UiPluginFile[] = usageEnabled && !hasUsage ? [{ path: 'builtin:usage', enabled: true,
    manifest: { id: 'achbit.usage', name: 'Usage', entry: 'builtinUsage.mjs', slots: ['usage.widget'], capabilities: ['usage.read', 'quota.read'] },
    source: usageSource, error: null }] : [];
  // Slot views search in selection order. The default renderer stays mounted for every unclaimed slot.
  return [...files, { path: builtinRegionsPath, enabled: true,
    manifest: { id: 'achbit.regions', name: 'Achbit', entry: 'builtinRegions.mjs', slots: [...regionSlots] },
    source: regionSource, error: null }, ...usage];
}
