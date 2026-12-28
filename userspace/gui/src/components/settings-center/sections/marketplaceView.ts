import { t, type UiLanguage } from '../../../i18n';
import { nativePlugins, registrations, type NativeStatus } from '../../../services/managedNative';
import {
  marketplacePageSize, type DesktopMarketplace, type MarketplaceTag, type PluginMarketplaceEntry,
} from '../../../services/pluginMarketplace';
import { matchesSettingsQuery } from '../settingsSearch';

export type Directory = DesktopMarketplace | { entries: PluginMarketplaceEntry[] };
export type Filters = {
  language: UiLanguage;
  kind: PluginMarketplaceEntry['kind'] | 'all';
  tags: string[];
  verified: boolean;
  query: string;
  page: number;
};

export function tagLabel(tag: MarketplaceTag, language: UiLanguage) {
  return language === 'zh-CN' ? tag.nameZhCN : tag.name;
}

// Bind a signed listing to the executing Host's registration before exposing its versions.
export function marketplaceView(directory: Directory, host: NativeStatus | null | undefined, filters: Filters) {
  const { language, query, kind, verified, tags } = filters;
  const topics = new Map<string, MarketplaceTag & { count: number }>();
  const match = (type: PluginMarketplaceEntry['kind'], labels: MarketplaceTag[] = [], trusted: boolean, ...text: string[]) => {
    for (const tag of labels) {
      if (!topics.has(tag.id)) topics.set(tag.id, { ...tag, count: 0 });
    }
    if ((kind !== 'all' && kind !== type) || (verified && !trusted)
      || !tags.every(id => labels.some(tag => tag.id === id))
      || !matchesSettingsQuery(query, ...text, t(language, 'settings.plugins.market.category.' + type),
        t(language, 'settings.plugins.market.' + type), ...labels.flatMap(tag => [tag.name, tag.nameZhCN, tag.id]))) return false;
    for (const tag of labels) topics.get(tag.id)!.count++;
    return true;
  };

  const modern = 'native' in directory;
  const native = host?.marketConfigured && (!modern || directory.target === host.target)
    ? registrations(host).flatMap(entry => {
      const listing = modern ? directory.native.find(row => row.registrationId === entry.registrationId) : undefined;
      if (modern && !listing) return [];
      const { slug, query: keyword } = nativePlugins[entry.registrationId];
      return match('cli', listing?.tags, !!listing?.versions.length, keyword, entry.registrationId, 'Achbit',
        t(language, 'plugins.builtin.' + slug + '.name'), t(language, 'plugins.builtin.' + slug + '.description'),
        listing?.name ?? '', listing?.description ?? '', listing?.descriptionZhCN ?? '') ? [{ entry, listing }] : [];
    }) : [];
  const entries = directory.entries.filter(entry => match(entry.kind, entry.tags, !!entry.verification,
    entry.name, entry.id, entry.description, entry.descriptionZhCN ?? '', entry.author));

  // A removed topic remains removable after a refresh. Never silently broaden a search.
  for (const id of tags) {
    if (!topics.has(id)) topics.set(id, { id, name: id, nameZhCN: id, count: 0 });
  }
  const total = entries.length + native.length;
  const pageCount = Math.ceil(total / marketplacePageSize);
  const page = Math.min(filters.page, Math.max(1, pageCount));
  const start = (page - 1) * marketplacePageSize;
  const end = start + marketplacePageSize;
  return {
    tags: [...topics.values()], total, page, pageCount,
    native: native.slice(start, end),
    entries: entries.slice(Math.max(0, start - native.length), Math.max(0, end - native.length)),
  };
}
