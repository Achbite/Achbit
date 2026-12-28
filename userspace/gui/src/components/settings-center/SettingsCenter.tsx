import { UiRegion } from '../../ui-plugins/UiRegion';
import { takeRestoredInterfaceView, useInterfaceReloadView, registerInterfaceReloadView } from '../../services/interfaceReload';
import { createPortal } from 'react-dom';
import { SearchField, UI_ICON_ROLES } from '../../ui-components';
import { SettingsSearchContext, SettingsSearchTargets, matchesSettingsQuery, type SettingsSearchEntry } from './settingsSearch';
import { settingsSearchDefinitions } from './sections/CategorizedSettingsSections';
import { useSettingsEscape } from './useSettingsEscape';
import React, { useCallback, useEffect, useRef, useState } from 'react';
import { normalizeUiLanguage, t } from '../../i18n';
import { useSettingsStore } from '../../state/settingsStore';
import {
  AgentSettingsSection,
  GuiSettingsSection,
} from './sections/CategorizedSettingsSections';
import DataStorage from './sections/DataStorage';
import LlmSection from './sections/LlmSection';
import type { ModelSettingsTarget } from './modelSettingsNavigation';
import { CollaborationSettings } from '../collaboration/CollaborationSettings';
import type { TeamSettingsTarget } from '../collaboration/TeamSettingsButton';
import { useCollaborationMode } from '../collaboration/projectView';
import { AgentRegistry } from '../collaboration/AgentRegistry';
import PluginsSection, { type PluginsView } from './sections/PluginsSection';
import AchbitShellIcon, { type AchbitShellIconName } from '../shared/AchbitShellIcon';
import './settingsCenter.css';
import { createInteractionFocus, InteractionFocusContext, useInteractionFocus } from '../shared/interactionFocus';

type SettingsKey = 'storage' | 'members' | 'general' | 'files' | 'about' | 'gui' | 'agent' | 'permissions' | 'llm' | 'plugins';

interface SettingsCenterProps {
  apiStatus: string;
  serverVersion?: string;
  navigationTarget?: HTMLElement | null;
  workbenchNavigation?: boolean;
  initialPluginSearch?: string;
  initialPage?: SettingsKey | 'environment';
  initialGeneralSetting?: string | null;
  initialTeam?: TeamSettingsTarget | null;
  initialModelTarget?: ModelSettingsTarget | null;
}

const SettingsCenter: React.FC<SettingsCenterProps> = ({
  apiStatus,
  serverVersion,
  navigationTarget,
  workbenchNavigation,
  initialModelTarget, initialTeam, initialGeneralSetting, initialPage, initialPluginSearch,
}) => {
  const { collaborationProjectId, sessionId } = useCollaborationMode();
  const team = initialTeam ?? (collaborationProjectId && sessionId ? { projectId: collaborationProjectId, scopeSessionId: sessionId } : null);
  const inheritedInteraction = useInteractionFocus();
  const [localInteraction] = useState(createInteractionFocus);
  const interaction = inheritedInteraction ?? localInteraction;
  useEffect(() => () => interaction.clearReveal(), [interaction]);
  const [initialKey] = useState<SettingsKey | 'environment'>(
    () => initialTeam ? 'members' : initialModelTarget ? 'llm' : initialGeneralSetting ? 'general'
      : initialPage ?? takeRestoredInterfaceView<SettingsKey | 'environment'>('settingsPage', 'general'),
  );
  const [activeKey, setActiveKey] = useState<SettingsKey>(initialKey === 'environment' ? 'permissions' : initialKey);
  const [teamPage, setTeamPage] = useState(() => initialTeam != null || takeRestoredInterfaceView('memberSettingsOpen', false));
  const teamLink = useRef<HTMLButtonElement>(null);
  useInterfaceReloadView('memberSettingsOpen', teamPage);
  const [searchEntries, setSearchEntries] = useState<Record<string, SettingsSearchEntry[]>>({});
  const register = useCallback((owner: string, entries: SettingsSearchEntry[]) => setSearchEntries((current) => ({ ...current, [owner]: entries })), []);
  const scrollRef = useRef<HTMLElement>(null);
  useEffect(() => registerInterfaceReloadView('settingsScroll', () => scrollRef.current?.scrollTop ?? 0), []);
  useEffect(() => { if (scrollRef.current) scrollRef.current.scrollTop = takeRestoredInterfaceView('settingsScroll', 0); }, []);
  const targets = useRef(new Map<string, HTMLElement>());
  const [pendingTarget, setPendingTarget] = useState<string | null>(initialKey === 'environment' ? 'page-environment' : initialGeneralSetting ?? null);
  const searchInput = useRef<HTMLInputElement>(null);
  const firstResult = useRef<HTMLButtonElement>(null);
  const [searchQuery, setSearchQuery] = useState('');
  const [pluginsView, setPluginsView] = useState<PluginsView>({ tab: 'all', search: initialPluginSearch ?? '' });
  const [visited, setVisited] = useState<SettingsKey[]>([activeKey]);
  useInterfaceReloadView('settingsPage', activeKey);
  const language = normalizeUiLanguage(
    useSettingsStore((state) => state.effectiveSettings['workbench.language']),
  );
  const statusText = (value: string) => ['connected', 'disconnected', 'checking'].includes(value)
    ? t(language, `achbitGui.status.${value}`) : value;
  const items: Array<{ key: SettingsKey; icon: AchbitShellIconName; label: string }> = [
    { key: 'general', icon: UI_ICON_ROLES.settings.general, label: t(language, 'settings.settingsCenter.general') },
    { key: 'gui', icon: UI_ICON_ROLES.settings.appearance, label: t(language, 'settings.nav.gui') },
    { key: 'files', icon: 'file', label: t(language, 'settings.nav.files') },
    { key: 'storage', icon: 'folder', label: t(language, 'settings.nav.storage') },
    { key: 'agent', icon: UI_ICON_ROLES.settings.agent, label: t(language, 'settings.nav.agent') },
    { key: 'members', icon: 'subagents', label: t(language, 'collaboration.registry') },
    { key: 'llm', icon: UI_ICON_ROLES.settings.models, label: t(language, 'settings.nav.llm') },
    { key: 'permissions', icon: UI_ICON_ROLES.settings.permissions, label: t(language, 'settings.nav.permissions') },
    { key: 'plugins', icon: UI_ICON_ROLES.settings.plugins, label: t(language, 'settings.nav.plugins') },
    { key: 'about', icon: UI_ICON_ROLES.settings.about, label: t(language, 'settings.settingsCenter.about') },
  ];

  const searching = !!searchQuery.trim();
  useSettingsEscape(searching, () => {
    setSearchQuery('');
    searchInput.current?.focus();
  });
  const environment = useSettingsStore((state) => state.environment);
  const definitions = settingsSearchDefinitions(language, environment?.os, environment?.windowsSandboxSelectable === true);
  const entries = [
    ...items.map((item) => ({ id: `page-${item.key}`, title: item.label, category: item.key, keywords: t(language, `settings.search.terms.${item.key}`) })),
    { id: 'page-environment', category: 'permissions', title: t(language, 'settings.nav.environment'),
      keywords: [t(language, 'settings.search.terms.environment'), t(language, 'settings.settingsCenter.localEnvironment')].join(' ') },
    { id: 'team-settings', title: t(language, 'collaboration.settings'), category: 'members', keywords: t(language, 'settings.search.terms.collaboration') },
    ...definitions,
    ...Object.values(searchEntries).flat(),
  ];
  const matches = entries.filter((entry) => items.some((item) => item.key === entry.category) && matchesSettingsQuery(searchQuery, entry.title, entry.keywords ?? ''));
  const navigate = (key: SettingsKey, target?: string) => {
    interaction.clearReveal();
    setPendingTarget(searching || target === 'page-environment' ? target ?? null : null);
    if (key === 'members') {
      setTeamPage(target === 'team-settings');
      if (target === 'team-settings' && !searching && interaction.keyboard) {
        requestAnimationFrame(() => document.getElementById('setting-team-settings')?.focus({ preventScroll: true }));
      }
      if (scrollRef.current) scrollRef.current.scrollTop = 0;
    }
    if (key === 'plugins' && target?.startsWith('plugin-')) {
      setPluginsView({ tab: target === 'plugin-marketplace' ? 'discover' : 'all', search: '' });
    }
    if (key !== activeKey && scrollRef.current) scrollRef.current.scrollTop = 0;
    setActiveKey(key); setSearchQuery('');
    setVisited((current) => current.includes(key) ? current : [...current, key]);
  };
  function backToRegistry(restoreFocus = interaction.keyboard) {
    navigate('members');
    if (restoreFocus) requestAnimationFrame(() => teamLink.current?.focus({ preventScroll: true }));
  }
  useSettingsEscape(!searching && activeKey === 'members' && teamPage, () => backToRegistry(true));
  useEffect(() => {
    if (searching) setVisited((current) => [...new Set([...current, ...items.map((item) => item.key)])]);
  }, [searching]);
  useEffect(() => {
    if (searching || !pendingTarget) return;
    const element = targets.current.get(pendingTarget) ?? document.getElementById(`setting-${pendingTarget}`);
    if (!element) return;
    const disclosure = element.closest('details');
    if (disclosure) disclosure.open = true;
    interaction.reveal(element === disclosure ? disclosure.querySelector('summary') ?? element : element);
    setPendingTarget(null);
  }, [searching, pendingTarget, activeKey, visited, teamPage, interaction]);

  const body = (key: SettingsKey) => {
    switch (key) {
      case 'storage':
        return <DataStorage chinese={language === 'zh-CN'} active={activeKey === 'storage'} />;
      case 'general':
      case 'files':
      case 'about':
      case 'gui':
        return (
          <GuiSettingsSection
            active={!searching && activeKey === key}
            category={key === 'gui' ? 'appearance' : key}
            apiStatus={statusText(apiStatus)}
            serverVersion={serverVersion}
          />
        );
      case 'agent':
      case 'permissions':
        return <AgentSettingsSection category={key} initialEnvironmentOpen={initialKey === 'environment'} />;
      case 'members':
        return <>
          <div hidden={teamPage}><AgentRegistry language={language} active={!searching && activeKey === 'members' && !teamPage}
            teamLink={teamLink} onOpenTeam={() => navigate('members', 'team-settings')} /></div>
          {teamPage && <CollaborationSettings key={team?.scopeSessionId} team={team} language={language}
            active={!searching && activeKey === 'members'} onBack={() => backToRegistry()} />}
        </>;
      case 'llm':
        return <LlmSection active={!searching && activeKey === 'llm'} initialModelTarget={initialModelTarget} />;
      case 'plugins':
        return <PluginsSection active={!searching && activeKey === key} view={pluginsView} setView={setPluginsView} />;
    }
  };

  const navigation = (
    <UiRegion slot="settings.navigation" data={{ kind: 'settingsNavigation',
      pages: items.map(item => ({ id: item.key, label: item.label, icon: item.icon })),
      activePage: activeKey, searchQuery,
    }} actions={{ setSettingsSearch: setSearchQuery, selectSettingsPage: id => {
      if (id === 'environment') return navigate('permissions', 'page-environment');
      const item = items.find(item => item.key === id);
      if (!item) throw new Error('settings_page_unavailable');
      navigate(item.key);
    } }}><nav className="settings-nav" aria-label={t(language, 'settings.title')}>
        <div className="settings-nav__title">{t(language, 'settings.title')}</div>
        <SearchField className="settings-search" variant="outline"
          aria-label={t(language, 'settings.search.placeholder')}
          ref={searchInput}
          value={searchQuery}
          onKeyDown={event => {
            if (!searching || !matches.length || event.nativeEvent.isComposing || event.keyCode === 229
              || event.repeat || !['ArrowDown', 'Enter'].includes(event.key)) return;
            event.preventDefault();
            if (event.key === 'ArrowDown') firstResult.current?.focus();
            else navigate(matches[0].category as SettingsKey, matches[0].id);
          }}
          onChange={(event) => setSearchQuery(event.target.value)}
          placeholder={t(language, 'settings.search.label')}
        />
        <div className="settings-nav-group">
          {items.map((item) => (
            <button
              key={item.key}
              data-page={item.key}
              className={`settings-nav-item ${
                !searching && activeKey === item.key ? 'settings-nav-item--active' : ''
              }`}
              onClick={() => navigate(item.key)}
              aria-current={!searching && activeKey === item.key ? 'page' : undefined}
              type="button"
            >
              <span className="settings-nav-item__icon"><AchbitShellIcon name={item.icon} /></span>
              <span>{item.label}</span>
            </button>
          ))}
        </div>
      </nav></UiRegion>
  );

  return (
    <InteractionFocusContext.Provider value={interaction}><SettingsSearchTargets.Provider value={targets.current}><SettingsSearchContext.Provider value={register}><div className="settings-center"
      onPointerDownCapture={inheritedInteraction ? undefined : event => interaction.pointerDown(event.target)}
      onKeyDownCapture={inheritedInteraction ? undefined : event => interaction.keyDown(event.key)}>
      {workbenchNavigation
        ? <div className="settings-navigation-slot">{navigation}</div>
        : navigationTarget ? createPortal(navigation, navigationTarget) : navigation}

      <section className="settings-body" ref={scrollRef}>
        {searching && <div className="settings-search-results">
          <h2 className="settings-title">{t(language, 'settings.search.results')}</h2>
          <p role="status">{t(language, 'settings.search.count', { count: matches.length })}</p>
          {matches.map((entry, index) => <button key={entry.id} type="button" className="settings-search-result"
            ref={index === 0 ? firstResult : undefined}
            onKeyDown={event => {
              if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
              event.preventDefault();
              const target = event.key === 'ArrowDown' ? event.currentTarget.nextElementSibling : event.currentTarget.previousElementSibling;
              if (target instanceof HTMLButtonElement) target.focus();
              else if (event.key === 'ArrowUp') searchInput.current?.focus();
            }}
            onClick={() => navigate(entry.category as SettingsKey, entry.id)}>
            <strong>{entry.title}</strong>{!entry.id.startsWith('page-') && <span>{items.find((item) => item.key === entry.category)?.label}</span>}
          </button>)}
          {!matches.length && <p>{t(language, 'settings.noSearchMatch')}</p>}
        </div>}
        {visited.map((key) => <div className="settings-page" id={`setting-page-${key}`} tabIndex={-1} key={key} hidden={searching || key !== activeKey}>{body(key)}</div>)}
      </section>
    </div></SettingsSearchContext.Provider></SettingsSearchTargets.Provider></InteractionFocusContext.Provider>
  );
};

export default SettingsCenter;
