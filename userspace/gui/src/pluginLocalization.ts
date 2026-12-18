import searchTerms from '../../../config/ui/plugin-search-terms.json';
import { bundledSkills } from '@achbit/protocol';
import type { GuidanceReference, PluginCatalogItem, PluginCatalogProjection, PluginSelectionInput } from '@achbit/protocol';
import { t, type UiLanguage } from './i18n';

const builtinText: Record<string, string> = {
  'plugin://documents@builtin': 'documents',
  'plugin://achbit-documents@builtin': 'documentDesign',
  'plugin://achbit-frontend-design@builtin': 'frontendDesign',
  'plugin://achbit-backend-design@builtin': 'backendDesign',
  'plugin://achbit-code-simplification@builtin': 'codeSimplification',
  'plugin://achbit-skill-creator@builtin': 'skillCreator',
  'plugin://github@first-party': 'github',
  'plugin://pdf@first-party': 'pdf',
  'plugin://arxiv@first-party': 'arxiv',
  'plugin://computer-use@builtin': 'computerUse',
  'plugin://chrome-devtools@builtin': 'chrome',
  'plugin://containers@builtin': 'containers',
  'plugin://session-diagnostics@builtin': 'sessionDiagnostics',
};

const skillTerms = new Map(Object.entries(bundledSkills).map(([id, skill]) =>
  ['plugin://' + id + '@builtin', skill.name + ' ' + skill.terms]));

/** Index alternate spellings and design terms without adding them to visible copy. */
export function pluginSearchTerms(uri: string): string {
  const key = builtinText[uri];
  if (!key) return '';
  return [searchTerms[uri as keyof typeof searchTerms], skillTerms.get(uri), ...(['zh-CN', 'en-US'] as const).map(lang => t(lang, `plugins.builtin.${key}.name`))].join(' ');
}

// A pre-bundle Creator may be installed beside the built-in one. Preserve
// its registration, path and any author-edited description.
const legacyCreator = 'Create a Skill only when the user explicitly requests it. Use the requested language and provide a full bilingual comparison when it differs from the user\'s usual language. Includes experience, design and workflow templates.';

/** Translate bundled product labels without changing catalog identity or user plugin metadata. */
export function localizePlugin(plugin: PluginCatalogItem, language: UiLanguage): PluginCatalogItem {
  if (plugin.management?.key === 'skills.mounts') {
    if (plugin.displayName === 'Skill Creator' && plugin.shortDescription === legacyCreator)
      return { ...plugin, displayName: t(language, 'plugins.builtin.skillCreator.installedName'),
        shortDescription: t(language, 'plugins.builtin.skillCreator.description') };
    if (plugin.shortDescription === '任务方法与指导资料。' || plugin.shortDescription === 'Task methods and reference material.')
      return { ...plugin, shortDescription: t(language, 'plugins.builtin.mountedSkill.description') };
  }
  const key = builtinText[plugin.uri];
  return key ? {
    ...plugin,
    displayName: t(language, `plugins.builtin.${key}.name`),
    shortDescription: t(language, `plugins.builtin.${key}.description`),
  } : plugin;
}

/** Translate official UI metadata while respecting the labels in customized copies. */
export function uiPluginText(
  language: UiLanguage,
  plugin: { id: string; name: string; description?: string; kind?: string } | null | undefined,
  field: 'name' | 'description',
): string | undefined {
  const value = plugin?.[field];
  if (plugin?.id !== 'achbit.session-usage' || (plugin.kind && plugin.kind !== 'ui') || !value) return value;
  const key = 'plugins.builtin.sessionUsage.' + field;
  return value === t('en-US', key) || value === t('zh-CN', key) ? t(language, key) : value;
}

// A newer GUI may be connected to a Host that still offers these original built-ins.
const retiredGuides = new Map<string, string | null>([
  ['plugin://achbit-product@builtin', 'operations.md'],
  ['plugin://achbit-session@builtin', 'session-query.md'],
  ['plugin://achbit-iteration@builtin', null],
  ['plugin://achbit-release-audit@builtin', null],
]);

export function retiredDraftSkillNotice(catalog: PluginCatalogProjection, selections: PluginSelectionInput[],
  references: GuidanceReference[] | undefined, language: UiLanguage): string | null {
  if (!catalog.plugins.length || (!selections.length && !references?.length)) return null;
  const missing = [...selections, ...(references ?? [])].find(item =>
    (!('toolName' in item) || item.toolName === 'skill.read') && retiredGuides.has(item.uri)
    && !catalog.plugins.some(plugin => plugin.uri === item.uri));
  if (!missing) return null;
  const guide = retiredGuides.get(missing.uri);
  return guide ? t(language, 'agent.plugin.retiredPublic', { name: missing.label, guide })
    : t(language, 'agent.plugin.retiredLocal', { name: missing.label });
}
