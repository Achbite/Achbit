import { PERMISSION_DEFAULTS } from './permissions.js';

export type UserSettingValue = string | number | boolean | null | string[];
export type UserSettings = Record<string, UserSettingValue>;
export type SettingsSurface = 'gui' | 'cli' | 'tui';

export type SettingCatalogDomain =
  | 'agent'
  | 'skills'
  | 'mcp'
  | 'plugins'
  | 'workbench'
  | 'gui'
  | 'cli'
  | 'tui';

export interface SettingCatalogEntry {
  key: string;
  domain: SettingCatalogDomain;
  shellSurface: SettingsSurface[];
}

export const RESPONSE_STYLE_OPTIONS = {
  tone: ['professional', 'conversational', 'direct'],
  warmth: ['less', 'more'],
  enthusiasm: ['less', 'more'],
  emoji: ['less', 'off', 'more'],
  visuals: ['less', 'more'],
  structure: ['less', 'more'],
  detail: ['less', 'more'],
  emphasis: ['less', 'more'],
} as const;

export type ResponseStyle = {
  [K in keyof typeof RESPONSE_STYLE_OPTIONS]?: (typeof RESPONSE_STYLE_OPTIONS)[K][number];
};

export const DEFAULT_USER_SETTINGS: UserSettings = {
  'workbench.language': 'zh-CN',
  'workbench.preventIdleSleep': true,
  'workbench.styleTokenOverrides': '{}',
  'workbench.uiPlugins': '[]',
  'gui.colorTheme': 'light',
  'gui.composerPet': 'off',
  'gui.composerPetSize': 100,
  'gui.accentColor': 'blue',
  'gui.themeLibrary': '[]',
  'gui.fontFamily': 'system',
  'gui.interfaceFontFamily': 'inherit',
  'gui.contentFontFamily': 'inherit',
  'gui.terminalFontFamily': 'inherit',
  'gui.fontSize': 14,
  'gui.contentFontSize': 14,
  'gui.codeFontSize': 12,
  'gui.navigationDensity': 'comfortable',
  'gui.showContextRail': true,
  'gui.usageWidget.enabled': true,
  'gui.usageWidget.visibility': 'summary',
  'gui.usageWidget.currency': 'USD',
  'gui.showReasoning': false,
  'gui.reasoningEffortControl': 'slider',
  'gui.autoUpdate': true,
  'gui.completionSound.foreground': false,
  'gui.defaultFileOpen': 'reader',
  'gui.showRuntimeFiles': false,
  'gui.diffLayout': 'inline',
  'gui.sidebarOrder': '{"projects":[],"sessions":[]}',
  'agent.systemPrompt': '',
  'agent.approvalReview.profileId': '',
  'agent.approvalReview.reasoningEffort': '',
  'agent.subagents.enabled': false,
  'agent.subagents.profileId': '',
  'agent.subagents.reasoningEffort': '',
  'agent.subagents.maxConcurrent': 4,
  'agent.subagents.maxCallsPerRun': 16,
  'agent.subagents.maxMembersPerSession': 4,
  'agent.subagents.allowMemberAnalysis': true,
  'agent.subagents.allowFullConfiguration': false,
  'agent.subagents.presets': '[]',
  'agent.minimalMode': false,
  'agent.contextManagement.enabled': false,
  'agent.contextManagement.thresholdTokens': 500_000,
  'agent.responseLanguage': 'auto',
  ...Object.fromEntries(Object.keys(RESPONSE_STYLE_OPTIONS).map((field) => [
    `agent.responseStyle.${field}`, 'default',
  ])),
  'agent.windows.shell': 'auto',
  'agent.windows.debugSandbox': 'windows-lpac',
  'agent.windows.gitBashPath': '',
  'agent.environmentRevision': 0,
  'agent.projectEnvironments': '{}',
  ...PERMISSION_DEFAULTS,
  'agent.web.search.endpointTemplate': '',
  'agent.web.search.authHeaderName': 'Authorization',
  'agent.web.search.authSecretRef': '',
  'skills.autoLoad': true,
  'skills.mounts': '[]',
  'mcp.autoLoad': false,
  'mcp.servers': '[]',
  'plugins.sources': '[]',
  'plugins.services': '[]',
  'plugins.disabled': '[]',
};

const SHARED_AGENT_PREFIX = 'agent.';
const PLUGIN_SETTING_PREFIXES = ['skills.', 'mcp.', 'plugins.'];
const NON_SHELL_SETTING_PREFIXES = [SHARED_AGENT_PREFIX, ...PLUGIN_SETTING_PREFIXES];

export const SETTING_CATALOG: readonly SettingCatalogEntry[] = Object.freeze(
  Object.keys(DEFAULT_USER_SETTINGS).map((key) => ({
    key,
    domain: domainForKey(key),
    shellSurface: surfacesForKey(key),
  })),
);

export function agentSettingsIndex(): readonly SettingCatalogEntry[] {
  return SETTING_CATALOG.filter((entry) => entry.key.startsWith(SHARED_AGENT_PREFIX));
}

export function shellPreferenceSettingsIndex(
  surface: SettingsSurface,
): readonly SettingCatalogEntry[] {
  return SETTING_CATALOG.filter((entry) =>
    !NON_SHELL_SETTING_PREFIXES.some((prefix) => entry.key.startsWith(prefix))
      && entry.shellSurface.includes(surface),
  );
}

function domainForKey(key: string): SettingCatalogDomain {
  const prefix = key.split('.')[0];
  return isDomain(prefix) ? prefix : 'agent';
}

function isDomain(value: string): value is SettingCatalogDomain {
  return [
    'agent', 'skills', 'mcp', 'plugins', 'workbench',
    'gui', 'cli', 'tui',
  ].includes(value);
}

function surfacesForKey(key: string): SettingsSurface[] {
  if (key === 'workbench.uiPlugins') return ['gui'];
  const domain = domainForKey(key);
  if (NON_SHELL_SETTING_PREFIXES.some((prefix) => key.startsWith(prefix))) {
    return ['gui', 'cli', 'tui'];
  }
  if (domain === 'gui') return ['gui'];
  if (domain === 'cli') return ['cli'];
  if (domain === 'tui') return ['tui'];
  return ['gui'];
}

export interface GetUserSettingsResult {
  environment?: Record<string, unknown>;
  settings: UserSettings;
  runtimeSettings: UserSettings;
  storePath: string;
}

export interface SkillSettingsItem {
  id: string;
  displayName: string;
  description: string;
  source: 'builtin' | 'mounted';
}

export interface PatchUserSettingsRequest {
  patches: Record<string, UserSettingValue>;
}

export type UserSettingsActivation = 'immediate' | 'nextRequest' | 'nextRun';

export interface PatchUserSettingsResult {
  settings: UserSettings;
  changedKeys: string[];
  activation: UserSettingsActivation;
}
