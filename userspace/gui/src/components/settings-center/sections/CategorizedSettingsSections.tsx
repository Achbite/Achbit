import { ReleaseNotesButton } from '../../shared/ReleaseHighlights';
import { Button, DisclosureSummary, UiIcon } from '../../../ui-components';
import { useAutoDismiss } from '../../shared/useAutoDismiss';
import './runtimeSettings.css';
import CommandRuleSettings from './CommandRuleSettings';
import { requestInterfaceReload } from '../../../services/interfaceReload';
import React, { useEffect, useMemo, useState, useSyncExternalStore } from 'react';
import { productUpdateSnapshot, subscribeProductUpdates, requestProductUpdate, productUpdateConfirmation } from '../../../services/productUpdates';
import { RESPONSE_STYLE_OPTIONS, type UserSettingValue } from '@achbit/protocol';
import { normalizeUiLanguage, t } from '../../../i18n';
import { localizeSettingDefinition } from '../../../settingsLocalization';
import {
  agentSettingDefinitions,
  shellPreferenceSettingDefinitions,
  useSettingsStore,
  type SettingDefinition,
} from '../../../state/settingsStore';
import GuiAppearanceSettings from '../GuiAppearanceSettings';
import CompletionSoundSettings from '../CompletionSoundSettings';
import { canQuitAchbit, hasDesktopNotifications } from '../../../services/runtimeAdapter';
import { supportsDesktopPet } from '../../../services/hostTarget';
import { PET_SETTING, PET_SIZE_SETTING } from '../../../ui-plugins/composer-pet/catalog';
import QuitAchbitAction from '../QuitAchbitAction';
import SettingsField from '../SettingsField';
import SettingsGroup from '../SettingsGroup';
import WorkspaceSandboxSettings from './WorkspaceSandboxSettings';
import CommandDenylistSettings from './CommandDenylistSettings';
import { windowsShellOptions } from './windowsShellOptions';

interface RuntimeProps {
  active?: boolean;
  apiStatus: string;
  serverVersion?: string;
  category?: 'general' | 'files' | 'appearance' | 'about';
}

const APPEARANCE_KEYS = ['gui.colorTheme', 'gui.accentColor', PET_SETTING, PET_SIZE_SETTING] as const;
const PREFERENCES = {
  general: [
    { name: 'workspace', keys: ['workbench.language', 'gui.navigationDensity', 'gui.showContextRail', 'gui.showReasoning'] },
    { name: 'background', keys: ['gui.autoUpdate', 'workbench.preventIdleSleep'] },
    { name: 'notifications', keys: ['gui.completionSound.foreground'] },
    { name: 'usage', keys: ['gui.usageWidget.enabled', 'gui.usageWidget.visibility', 'gui.usageWidget.currency'] },
  ],
  files: [{ name: 'files', keys: ['gui.defaultFileOpen', 'gui.showRuntimeFiles', 'gui.diffLayout'] }],
};
const CONTEXT_MANAGEMENT_KEYS = ['agent.contextManagement.enabled', 'agent.contextManagement.thresholdTokens'] as const;
const AGENT_INSTRUCTION_KEYS = ['agent.systemPrompt'] as const;
const STYLE_KEYS = Object.keys(RESPONSE_STYLE_OPTIONS).map(field => `agent.responseStyle.${field}`);
const ADVANCED_STYLE_KEYS = ['agent.responseStyle.detail', 'agent.responseStyle.emphasis'];
const AGENT_RESPONSE_KEYS = ['agent.responseLanguage', ...STYLE_KEYS.filter(key => !ADVANCED_STYLE_KEYS.includes(key))];
const AGENT_SHELL_KEYS = ['agent.windows.shell', 'agent.windows.gitBashPath'] as const;
const windowsShellKeys = (selectable: boolean) =>
  selectable ? [...AGENT_SHELL_KEYS, 'agent.windows.debugSandbox'] : AGENT_SHELL_KEYS;
const AGENT_WORKFLOW_KEYS = ['agent.minimalMode', 'agent.permissions.workspaceMutation', 'agent.permissions.engineeringDecisions'] as const;
const EXECUTION_KEYS = [
  'agent.permissions.shell',
  'agent.permissions.shellAccess',
] as const;
const RESOURCE_KEYS = [
  'agent.permissions.networkRead',
  'agent.permissions.external',
] as const;
const AGENT_WEB_KEYS = [
  'agent.web.search.endpointTemplate',
  'agent.web.search.authHeaderName',
  'agent.web.search.authSecretRef',
] as const;

function guiDefinitions(): SettingDefinition[] {
  return shellPreferenceSettingDefinitions('gui');
}

function definitionsFor(
  keys: readonly string[],
  available: readonly SettingDefinition[],
  language: ReturnType<typeof normalizeUiLanguage>,
): SettingDefinition[] {
  const byKey = new Map(available.map((definition) => [definition.key, definition]));
  return keys.flatMap((key) => {
    const original = byKey.get(key);
    if (!original) return [];
    const definition = localizeSettingDefinition(original, language);
    if (key === PET_SETTING && supportsDesktopPet()) {
      return [{ ...definition, label: t(language, 'pet.desktop.label'), description: t(language, 'pet.desktop.hint') }];
    }
    return [definition];
  });
}

export function settingsSearchDefinitions(language: ReturnType<typeof normalizeUiLanguage>, os: unknown, selectable = false) {
  const available = [...guiDefinitions(), ...agentSettingDefinitions()];
  const groups = {
    general: PREFERENCES.general.flatMap(group => group.keys),
    files: PREFERENCES.files.flatMap(group => group.keys),
    gui: APPEARANCE_KEYS,
    agent: [...AGENT_RESPONSE_KEYS, ...ADVANCED_STYLE_KEYS, ...CONTEXT_MANAGEMENT_KEYS, ...AGENT_INSTRUCTION_KEYS, ...AGENT_WORKFLOW_KEYS],
    permissions: [...(os === 'windows' ? windowsShellKeys(selectable) : []), ...EXECUTION_KEYS, ...RESOURCE_KEYS],
    llm: AGENT_WEB_KEYS,
  };
  return [
    ...Object.entries(groups).flatMap(([category, keys]) => definitionsFor(keys, available, language).map((definition) => ({ id: definition.key, title: definition.label, keywords: `${definition.key} ${definition.description}`, category }))),
    ...(hasDesktopNotifications() ? [{ id: 'gui.completionSound', title: t(language, 'settings.completion.title'), keywords: t(language, 'settings.completion.searchKeywords'), category: 'general' }] : []),
    ...(canQuitAchbit() ? [{ id: 'about.quit', title: t(language, 'settings.quit.action'), keywords: t(language, 'settings.quit.search'), category: 'about' }] : []),
  ];
}

const ignoreUpdates = () => () => {};

export const GuiSettingsSection: React.FC<RuntimeProps> = ({
  apiStatus,
  serverVersion,
  category = 'appearance',
  active = true,
}) => {
  const about = category === 'about' && active;
  const update = useSyncExternalStore(about ? subscribeProductUpdates : ignoreUpdates, productUpdateSnapshot, productUpdateSnapshot);
  const confirmation = useSyncExternalStore(about ? subscribeProductUpdates : ignoreUpdates, productUpdateConfirmation, productUpdateConfirmation);
  const updatePhase = confirmation ? 'confirming' : update.phase;
  const [updateError, setUpdateError] = useState<string | null>(null);
  // The native command only queues a check. A new status snapshot carries the result.
  const [requested, setRequested] = useState<typeof update | null>(null);
  const [receipt, setReceipt] = useState<typeof update | null>(null);
  useEffect(() => setUpdateError(null), [update]);
  useEffect(() => {
    if (!about) {
      setRequested(null);
      setReceipt(null);
    } else if (requested && requested !== update && updatePhase !== 'checking') {
      setRequested(null);
      if (updatePhase === 'current' && !update.error) setReceipt(update);
    }
  }, [about, requested, update, updatePhase]);
  useAutoDismiss(receipt, () => setReceipt(null), 3000);
  const effectiveSettings = useSettingsStore((state) => state.effectiveSettings);
  const loading = useSettingsStore((state) => state.loading);
  const errorMessage = useSettingsStore((state) => state.errorMessage);
  const storePath = useSettingsStore((state) => state.storePath);
  const patchUserSetting = useSettingsStore((state) => state.patchUserSetting);
  const language = normalizeUiLanguage(effectiveSettings['workbench.language']);
  const appearance = useMemo(
    () => definitionsFor(APPEARANCE_KEYS, guiDefinitions(), language),
    [language],
  );
  const preferences = useMemo(
    () => category === 'general' || category === 'files' ? PREFERENCES[category].map(group => ({ name: group.name,
      fields: definitionsFor(group.keys, guiDefinitions(), language) })).filter(group => group.fields.length > 0) : [],
    [category, language],
  );
  const onChange = (key: string, value: UserSettingValue) => {
    return patchUserSetting(key, value);
  };
  const manualChecking = !!requested && (requested === update || updatePhase === 'checking');
  const updateBusy = manualChecking || ['checking', 'downloading', 'confirming', 'preparing', 'installing'].includes(updatePhase);
  const updateAction = updatePhase === 'waiting' ? 'installNow'
    : ['preparing', 'installing'].includes(updatePhase) ? 'installing'
      : updateBusy && !manualChecking ? updatePhase : 'check';
  const reloadAction = <Button variant="secondary" onClick={() => requestInterfaceReload()}>
    {t(language, 'settings.categorizedSettingsSections.reloadInterface')}
  </Button>;

  return (
    <div>
      <h2 className="settings-title">{category === 'files' ? t(language, 'settings.nav.files') : category === 'general' ? (t(language, 'settings.categorizedSettingsSections.general')) : category === 'about' ? (t(language, 'settings.categorizedSettingsSections.aboutAchbit')) : t(language, 'settings.gui.title')}</h2>
      {category === 'appearance' && <GuiAppearanceSettings definitions={appearance} language={language} />}
      {preferences.map(group => (
        <SettingsGroup key={group.name} label={category === 'general' ? t(language, `settings.group.${group.name}`) : undefined}>
          {group.fields.map((definition) => (
            <SettingsField
              key={definition.key}
              definition={definition}
              value={effectiveSettings[definition.key]}
              language={language}
              disabled={loading}
              compact
              onChange={onChange}
            />
          ))}
          {group.name === 'notifications' && <CompletionSoundSettings language={language} />}
        </SettingsGroup>
      ))}
      {category === 'about' && (
        <div className="settings-card settings-runtime-card">
          <h3 className="settings-card__title">{t(language, 'settings.runtime.title')}</h3>
          <table className="settings-kv">
            <tbody>
              <tr><td>{t(language, 'settings.runtime.product')}</td><td>Achbit</td></tr>
              <tr><td>{t(language, 'settings.runtime.serverVersion')}</td><td>{serverVersion ?? '-'}</td></tr>
              <tr><td>{t(language, 'settings.runtime.apiStatus')}</td><td>{apiStatus}</td></tr>
              <tr>
                <td>{t(language, 'settings.runtime.userSettingsFile')}</td>
                <td>{storePath
                  ? t(language, 'settings.runtime.loaded')
                  : t(language, 'settings.runtime.notLoaded')}</td>
              </tr>
            </tbody>
          </table>
          <div className="settings-card__body">
            <div className="settings-actions">
              {update.phase !== 'disabled' && <Button variant={update.phase === 'waiting' ? 'primary' : 'secondary'}
                disabled={updateBusy && !manualChecking}
                aria-disabled={manualChecking || undefined}
                onClick={() => {
                  if (updateBusy) return;
                  if (updatePhase !== 'waiting') setRequested(update);
                  setReceipt(null);
                  setUpdateError(null);
                  void requestProductUpdate().catch(reason => {
                    if (productUpdateSnapshot() === update) {
                      setRequested(null);
                      setUpdateError(String(reason));
                    }
                  });
                }}>
                {t(language, `productUpdate.${updateAction}`, { version: update.version ?? '' })}
              </Button>}
              <ReleaseNotesButton language={language} version={update.currentVersion || undefined} />
              {reloadAction}
              <QuitAchbitAction language={language} />
            </div>
            <div className="settings-update-status" role="status" aria-atomic="true">
              {manualChecking && t(language, 'productUpdate.checking')}
              {receipt === update && updatePhase === 'current' && !updateError && !update.error &&
                <span><UiIcon name="check" size={15} />{t(language, 'productUpdate.current')}</span>}
            </div>
            {!manualChecking && (updateError || update.error) && <div className="settings-error" role="alert">{updateError || update.error}</div>}
          </div>
        </div>
      )}
      {errorMessage && <div className="settings-error" role="alert">{errorMessage}</div>}
    </div>
  );
};

interface AgentSettingsSectionProps {
  category?: 'agent' | 'permissions' | 'services';
  initialEnvironmentOpen?: boolean;
}

export const AgentSettingsSection: React.FC<AgentSettingsSectionProps> = ({ category = 'agent', initialEnvironmentOpen }) => {
  const effectiveSettings = useSettingsStore((state) => state.effectiveSettings);
  const loading = useSettingsStore((state) => state.loading);
  const errorMessage = useSettingsStore((state) => state.errorMessage);
  const patchUserSetting = useSettingsStore((state) => state.patchUserSetting);
  const language = normalizeUiLanguage(effectiveSettings['workbench.language']);
  const available = useMemo(() => agentSettingDefinitions(), []);
  const environment = useSettingsStore((state) => state.environment);
  const shellSettings = useMemo(() => definitionsFor(windowsShellKeys(environment?.windowsSandboxSelectable === true), available, language).map(definition =>
    definition.key === 'agent.windows.shell' ? {
      ...definition,
      options: [...windowsShellOptions(definition.options ?? [], String(effectiveSettings[definition.key] ?? 'auto'), environment)],
    } : definition), [available, language, effectiveSettings, environment]);
  const shell = environment?.shell as { executable?: string; dialect?: string } | undefined;
  const shellName = shell?.dialect === 'powershell7' ? 'PowerShell 7'
    : shell?.dialect === 'windowsPowerShell' ? 'Windows PowerShell 5.1'
      : shell?.dialect === 'bash' ? (environment?.os === 'windows' ? 'Git Bash' : 'Bash') : shell?.dialect;
  const commands = Array.isArray(environment?.developerCommands) ? environment.developerCommands.filter((item): item is string => typeof item === 'string') : [];
  const chinese = language === 'zh-CN';
  const sandbox = environment?.workspaceSandbox as { available?: boolean } | undefined;
  const unavailable = sandbox?.available === false || environment?.shellAvailable === false;
  const system = environment?.os === 'macos' ? 'macOS' : environment?.os === 'windows' ? 'Windows' : environment?.os;
  const platform = [system, environment?.arch, shellName].filter(Boolean).join(' · ');
  const environmentLabel = unavailable ? (t(language, 'settings.categorizedSettingsSections.shellUnavailable')) : platform || '—';
  const response = useMemo(
    () => definitionsFor(AGENT_RESPONSE_KEYS, available, language),
    [available, language],
  );
  const advancedStyle = useMemo(
    () => definitionsFor(ADVANCED_STYLE_KEYS, available, language),
    [available, language],
  );
  const contextManagement = useMemo(
    () => definitionsFor(CONTEXT_MANAGEMENT_KEYS, available, language),
    [available, language],
  );
  const instructions = useMemo(
    () => definitionsFor(AGENT_INSTRUCTION_KEYS, available, language),
    [available, language],
  );
  const workflow = useMemo(() => definitionsFor(AGENT_WORKFLOW_KEYS, available, language), [available, language]);
  const execution = useMemo(() => definitionsFor(EXECUTION_KEYS, available, language), [available, language]);
  const resources = useMemo(() => definitionsFor(RESOURCE_KEYS, available, language), [available, language]);
  const web = useMemo(
    () => definitionsFor(AGENT_WEB_KEYS, available, language),
    [available, language],
  );
  const onChange = (key: string, value: UserSettingValue) => {
    return patchUserSetting(key, value);
  };
  const renderField = (definition: SettingDefinition) => (
    <SettingsField
      key={definition.key}
      definition={definition}
      value={effectiveSettings[definition.key]}
      language={language}
      disabled={loading}
      compact
      onChange={onChange}
    />
  );
  return (
    <div>
      <h2 className="settings-title">{t(language, category === 'services' ? 'settings.agent.webTools' : `settings.nav.${category}`)}</h2>
      {category === 'agent' && <>
        <SettingsGroup className="settings-replies" title={t(language, 'settings.group.replies')}>
          {response.map(renderField)}
          <details className="settings-disclosure settings-replies__options">
            <DisclosureSummary chevronPosition="leading">{t(language, 'settings.responseStyle.more')}</DisclosureSummary>
            <div>{advancedStyle.map(renderField)}</div>
          </details>
        </SettingsGroup>
        <SettingsGroup title={t(language, 'settings.group.context')}>
          {contextManagement.map(renderField)}
          {instructions.map(renderField)}
        </SettingsGroup>
        <SettingsGroup title={t(language, 'agent.permission.workflow')}>{workflow.map(renderField)}</SettingsGroup>
      </>}
      {category === 'permissions' && <details className="settings-environment" id="setting-page-environment"
        open={initialEnvironmentOpen || unavailable || undefined}>
        <DisclosureSummary>
          <strong>{t(language, 'settings.nav.environment')}</strong>
          <span>{environmentLabel}</span>
        </DisclosureSummary>
        {environment?.os === 'windows' && shellSettings.map(renderField)}
        <dl className="settings-environment__facts">
          {unavailable && platform && <><dt>{t(language, 'settings.categorizedSettingsSections.localEnvironment')}</dt><dd>{platform}</dd></>}
          <WorkspaceSandboxSettings chinese={chinese} executable={shell?.executable} />
          <dt>{t(language, 'settings.categorizedSettingsSections.developerCommands')}</dt>
          <dd>{commands.join(' · ') || '—'}</dd>
        </dl>
        <Button variant="secondary" disabled={loading}
          onClick={() => void patchUserSetting('agent.environmentRevision', Number(effectiveSettings['agent.environmentRevision'] ?? 0) + 1)}>
          {t(language, 'settings.categorizedSettingsSections.refreshEnvironment')}
        </Button>
      </details>}

      {category === 'permissions' && <>
        <SettingsGroup title={t(language, 'settings.group.execution')}>
          {execution.map(renderField)}
          <CommandDenylistSettings language={language} />
          <CommandRuleSettings language={language} />
        </SettingsGroup>
        <SettingsGroup title={t(language, 'settings.group.resources')}>
          {resources.map(renderField)}
          <CommandDenylistSettings language={language} setting="runtimeReadRoots" />
        </SettingsGroup>
      </>}
      {category === 'services' && web.length > 0 && <SettingsGroup>{web.map(renderField)}</SettingsGroup>}
      {errorMessage && <div className="settings-error">{errorMessage}</div>}
    </div>
  );
};
