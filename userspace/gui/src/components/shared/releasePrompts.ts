import { useSyncExternalStore } from 'react';
import type { UiLanguage } from '../../i18n';
import { restoredProductLaunch, subscribeProductUpdates } from '../../services/productUpdates';

type Announcement = {
  version: string;
  announcement?: { type: string; locales: Record<UiLanguage, { title: string; summary: string }> };
};

const declarations = import.meta.glob<Announcement>('../../../../../config/ui/release-announcement.json', {
  eager: true, import: 'default',
});
const declaration = Object.values(declarations)[0];

export const pluginTipReceipt = 'achbit.ui.pluginTipSeen';
const pluginTipVersion = '0.8.3';

// Fresh installs keep onboarding. On upgrade, show only a prompt for the exact
// release we landed on, with the release announcement taking priority.
export function useReleasePrompts(language: UiLanguage) {
  const launch = useSyncExternalStore(subscribeProductUpdates, restoredProductLaunch, restoredProductLaunch);
  if (!launch) return { pluginTip: 'available' };
  const { installed, announcement } = launch;
  if (!installed || announcement === undefined) return { pluginTip: 'pending' };
  const copy = installed === announcement && declaration?.version === installed && declaration.announcement?.type === 'whats-new'
    ? declaration.announcement.locales[language] : undefined;
  return { copy, pluginTip: installed === pluginTipVersion && !copy ? 'available' : 'expired' };
}
