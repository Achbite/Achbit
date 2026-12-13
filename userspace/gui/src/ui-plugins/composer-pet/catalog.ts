import { settingText, type UiLanguage } from '../../i18n';
import type { UiPluginEntry } from '../runtime';

export const PET_SETTING = 'gui.composerPet';
export const BUILTIN_PETS = ['feiwan', 'jiangyuan', 'ahuang', 'sixi', 'huajuan'] as const;
export type BuiltinPet = typeof BUILTIN_PETS[number];

export function canonicalPetSelection(value: string) {
  if (value === 'feiwan-beard' || value === 'feiwan-beard-hands') return 'feiwan';
  if (value === 'jiangyuan-beard' || value === 'jiangyuan-beard-hands') return 'jiangyuan';
  return value;
}

export function isBuiltinPet(value: unknown): value is BuiltinPet {
  return BUILTIN_PETS.some(id => id === value);
}

export function installedPets(entries: readonly UiPluginEntry[]) {
  return entries.flatMap(entry => entry.status === 'active' && entry.manifest?.slots.includes('composer.pet')
    ? [{ value: 'plugin:' + entry.manifest.id, name: entry.manifest.name, path: entry.path }] : []);
}

export function petChoices(language: UiLanguage, entries: readonly UiPluginEntry[]) {
  const labels = settingText(language, PET_SETTING)?.options;
  return [...BUILTIN_PETS.map(value => ({ value, label: labels?.[value] ?? value })),
    ...installedPets(entries).map(pet => ({ value: pet.value, label: pet.name }))];
}
