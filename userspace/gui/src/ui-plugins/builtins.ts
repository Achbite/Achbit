import builtinIds from '../../../../config/ui/builtin-plugin-ids.json';
import usageSource from './builtinUsage.mjs?raw';
import regionSource from './builtinRegions.mjs?raw';
import type { UiPluginFile } from './types';
import { builtinRegionsPath, regionSlots } from './slots';
export { regionSlots } from './slots';
export function withBuiltinRegions(files: UiPluginFile[], usageEnabled = true): UiPluginFile[] {
  const checked = files.map(file => file.manifest && Object.values(builtinIds).includes(file.manifest.id)
    ? { ...file, error: file.error ?? 'Reserved built-in UI plugin ID: ' + file.manifest.id } : file);
  const hasUsage = checked.some(file => file.enabled && !file.error && file.manifest?.slots.includes('usage.widget'));
  const usage: UiPluginFile[] = usageEnabled && !hasUsage ? [{ path: 'builtin:usage', enabled: true,
    manifest: { id: builtinIds.usage, name: 'Usage', entry: 'builtinUsage.mjs', slots: ['usage.widget'], capabilities: ['usage.read', 'quota.read'] },
    source: usageSource, error: null }] : [];
  // Slot views search in selection order. The default renderer stays mounted for every unclaimed slot.
  return [...checked, { path: builtinRegionsPath, enabled: true,
    manifest: { id: builtinIds.regions, name: 'Achbit', entry: 'builtinRegions.mjs', slots: [...regionSlots] },
    source: regionSource, error: null }, ...usage];
}
