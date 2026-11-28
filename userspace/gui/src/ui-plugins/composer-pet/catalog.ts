import type { UiPluginEntry } from '../runtime';

export const PET_SETTING = 'gui.composerPet';
export const BUILTIN_PETS = ['feiwan', 'feiwan-beard', 'feiwan-beard-hands', 'jiangyuan', 'jiangyuan-beard', 'jiangyuan-beard-hands', 'ahuang', 'sixi', 'huajuan'] as const;
export type BuiltinPet = typeof BUILTIN_PETS[number];

export function isBuiltinPet(value: unknown): value is BuiltinPet {
  return BUILTIN_PETS.some(id => id === value);
}

export function installedPets(entries: readonly UiPluginEntry[]) {
  return entries.flatMap(entry => entry.status === 'active' && entry.manifest?.slots.includes('composer.pet')
    ? [{ value: 'plugin:' + entry.manifest.id, name: entry.manifest.name, path: entry.path }] : []);
}
