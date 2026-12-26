import { useUiOwner } from '../../ui-ownership/useUiOwner';
import { HistorySearch } from './HistorySearch';
import React, { startTransition, useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import type {
  ConversationProject,
  ConversationSessionSummary,
  ConversationSessionStatus,
} from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import AchbitBrand from './AchbitBrand';
import { UiIcon as AchbitShellIcon, Button, IconButton } from '../../ui-components';
import { ProductUpdateNotice } from '../../components/shared/ProductUpdateNotice';
import { PluginTip } from './PluginTip';
import { SessionRunStatus } from '../../components/local-agent/SessionRunStatus';
import { runReadMarker } from '../../state/readRunMarkers';
import { canDropSidebarItem, type SidebarDragItem, type SidebarDropEdge } from './sidebarOrder';

// Only measure the row being used, after its trailing controls have appeared.
function revealClippedTitle({ currentTarget }: React.SyntheticEvent<HTMLButtonElement>) {
  const label = currentTarget.querySelector<HTMLElement>('.achbit-gui-session-row__title, .achbit-gui-project-name');
  if (!label) return;
  if (label.scrollWidth > label.clientWidth) label.title = label.textContent ?? '';
  else label.removeAttribute('title');
}

interface AchbitSidebarProps {
  modeSwitch?: React.ReactNode;
  renderTitleEdit?: (kind: 'renameProject' | 'renameSession' | 'createProject', id?: string) => React.ReactNode;
  language: UiLanguage;
  catalogStatus: 'pending' | 'ready' | 'error';
  projects: ConversationProject[];
  sessions: ConversationSessionSummary[];
  sessionStatuses: Readonly<Record<string, ConversationSessionStatus>>;
  statusError: string | null;
  readRunMarkers: Readonly<Record<string, string>>;
  collapsedProjectIds: ReadonlySet<string>;
  activeSessionId: string | null;
  draftProjectId: string | null;
  busy: boolean;
  activationBusy?: boolean;
  reorderDisabled: boolean;
  reorderError: string | null;
  onReorder: (source: SidebarDragItem, target: SidebarDragItem, edge: SidebarDropEdge) => void;
  projectCreateMenuOpen: boolean;
  projectMenuId?: string;
  sessionMenuId?: string;
  onCreatePrimarySession: () => void;
  onOpenProjectCreateMenu: (event: React.MouseEvent<HTMLElement>) => void;
  onOpenDetachedChats?: (opener: HTMLButtonElement) => void;
  onToggleProject: (projectId: string) => void;
  onCreateProjectSession: (project: ConversationProject) => void;
  onActivateSession: (session: ConversationSessionSummary) => void;
  onOpenProjectContextMenu: (
    event: React.MouseEvent<HTMLElement>,
    project: ConversationProject,
  ) => void;
  onOpenSessionContextMenu: (
    event: React.MouseEvent<HTMLElement>,
    session: ConversationSessionSummary,
  ) => void;
  onOpenSettings: () => void;
  onManagePlugins?: (opener: HTMLButtonElement) => void;
  collapsed?: boolean;
  /** The workbench places the existing sidebar action in its permanent titlebar slot. */
  renderFrame?: (body: React.ReactElement, collapseAction: ReturnType<ReturnType<typeof useUiOwner>['action']>) => React.ReactElement;
}

function SidebarGroupToggle({ expanded, children, ...props }: React.ComponentProps<typeof Button> & { expanded: boolean }) {
  return <Button {...props} className="achbit-gui-sidebar-group-toggle" size="compact" aria-expanded={expanded}>
    {children}
    <AchbitShellIcon name={expanded ? 'chevronDown' : 'chevronRight'} className="achbit-gui-sidebar-chevron" size={12} />
  </Button>;
}

const PROJECT_SESSION_PREVIEW_LIMIT = 6;
const INITIAL_CATALOG_ROWS = 32;

// Leave a frame for the visible navigation before mounting the remainder.
// The active row stays reachable during restoration, even when it is near the end.
function CatalogRows<T>({ items, isActive, children }: {
  items: T[];
  isActive: (item: T) => boolean;
  children: (item: T) => React.ReactNode;
}) {
  const [complete, setComplete] = useState(false);
  const needsMore = !complete;
  useEffect(() => {
    if (!needsMore) return;
    const frame = requestAnimationFrame(() => startTransition(() => setComplete(true)));
    return () => cancelAnimationFrame(frame);
  }, [needsMore]);
  if (!needsMore) return <>{items.map(children)}</>;
  const first = items.slice(0, INITIAL_CATALOG_ROWS);
  const active = items.find(isActive);
  if (active && !first.includes(active)) first.push(active);
  return <>{first.map(children)}</>;
}

function renderCatalogRows<T>(items: T[], isActive: (item: T) => boolean, render: (item: T) => React.ReactNode) {
  return items.length <= INITIAL_CATALOG_ROWS
    ? items.map(render)
    : <CatalogRows items={items} isActive={isActive}>{render}</CatalogRows>;
}

const AchbitSidebar: React.FC<AchbitSidebarProps> = ({
  language,
  catalogStatus,
  modeSwitch,
  renderTitleEdit,
  projects,
  sessions,
  sessionStatuses,
  statusError,
  readRunMarkers,
  collapsedProjectIds,
  activeSessionId,
  draftProjectId,
  busy,
  activationBusy = busy,
  reorderDisabled,
  reorderError,
  onReorder,
  projectCreateMenuOpen,
  projectMenuId,
  sessionMenuId,
  onCreatePrimarySession,
  onOpenProjectCreateMenu,
  onOpenDetachedChats,
  onToggleProject,
  onCreateProjectSession,
  onActivateSession,
  onOpenProjectContextMenu,
  onOpenSessionContextMenu,
  onOpenSettings,
  onManagePlugins,
  collapsed = false,
  renderFrame,
}) => {
  const identity = useUiOwner('navigation.sidebar');
  const settingsButton = useRef<HTMLButtonElement>(null);
  const listRef = useRef<HTMLElement>(null);
  React.useLayoutEffect(() => {
    const list = listRef.current;
    if (!list || collapsed) return;
    const update = () => list.toggleAttribute('data-fade-end', list.scrollHeight - list.clientHeight - list.scrollTop > 1);
    const resize = new ResizeObserver(update);
    resize.observe(list);
    const changes = new MutationObserver(update);
    changes.observe(list, { childList: true, subtree: true, attributes: true, attributeFilter: ['hidden', 'aria-expanded'] });
    list.addEventListener('scroll', update, { passive: true });
    update();
    return () => { resize.disconnect(); changes.disconnect(); list.removeEventListener('scroll', update); };
  }, [collapsed]);
  const projectListId = useId();
  const [projectsOpen, setProjectsOpen] = useState(true);
  const standaloneId = useId();
  const [standaloneOpen, setStandaloneOpen] = useState(true);
  const [expandedProjectLists, setExpandedProjectLists] = useState<ReadonlySet<string>>(() => new Set());
  const sessionsByProject = useMemo(() => {
    const groups = new Map<string | undefined, ConversationSessionSummary[]>();
    for (const session of sessions) {
      const projectId = session.projectId || undefined;
      const group = groups.get(projectId);
      if (group) group.push(session);
      else groups.set(projectId, [session]);
    }
    return groups;
  }, [sessions]);
  const projectGroups = useMemo(() => projects.map((project) => {
    const projectSessions = sessionsByProject.get(project.id) ?? [];
    const expanded = expandedProjectLists.has(project.id);
    const activeIndex = projectSessions.findIndex((session) => session.id === activeSessionId);
    const visibleSessions = expanded ? projectSessions
      : activeIndex >= PROJECT_SESSION_PREVIEW_LIMIT
        ? [...projectSessions.slice(0, PROJECT_SESSION_PREVIEW_LIMIT - 1), projectSessions[activeIndex]]
        : projectSessions.slice(0, PROJECT_SESSION_PREVIEW_LIMIT);
    return { project, projectSessions, visibleSessions, expanded };
  }), [activeSessionId, expandedProjectLists, projects, sessionsByProject]);
  const activeProjectId = activeSessionId
    ? sessions.find((session) => session.id === activeSessionId)?.projectId
    : draftProjectId;
  const activeProject = projects.find((project) => project.id === activeProjectId);
  const dragSource = useRef<{
    item: SidebarDragItem; x: number; y: number; pointerId: number; element: HTMLElement;
  } | null>(null);
  const dragged = useRef(false);
  const [draggingId, setDraggingId] = useState<string | null>(null);
  const [dropTarget, setDropTarget] = useState<{ id: string; edge: SidebarDropEdge } | null>(null);
  const endDrag = useCallback(() => {
    const source = dragSource.current;
    dragSource.current = null;
    if (source?.element.hasPointerCapture(source.pointerId)) source.element.releasePointerCapture(source.pointerId);
    setDraggingId(null);
    setDropTarget(null);
  }, []);
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => { if (event.key === 'Escape') endDrag(); };
    window.addEventListener('keydown', onKeyDown);
    window.addEventListener('blur', endDrag);
    return () => {
      window.removeEventListener('keydown', onKeyDown);
      window.removeEventListener('blur', endDrag);
    };
  }, [endDrag]);
  const targetAt = (source: SidebarDragItem, x: number, y: number) => {
    const element = document.elementFromPoint(x, y)?.closest<HTMLElement>(`[data-sidebar-kind='${source.kind}']`);
    if (!element) return null;
    const id = element.dataset.sidebarId;
    const record = source.kind === 'project' ? projects.find((item) => item.id === id) : sessions.find((item) => item.id === id);
    if (!record) return null;
    const item: SidebarDragItem = source.kind === 'project'
      ? { kind: 'project', id: record.id }
      : { kind: 'session', id: record.id, projectId: (record as ConversationSessionSummary).projectId };
    if (!canDropSidebarItem(source, item)) return null;
    const rect = element.getBoundingClientRect();
    const edge: SidebarDropEdge = y < rect.top + rect.height / 2 ? 'before' : 'after';
    return { item, edge };
  };
  const movePointer = (event: React.PointerEvent<HTMLElement>) => {
    const source = dragSource.current;
    if (!source || source.pointerId !== event.pointerId) return;
    if (!dragged.current && Math.hypot(event.clientX - source.x, event.clientY - source.y) < 5) return;
    dragged.current = true;
    event.preventDefault();
    setDraggingId(source.item.id);
    const list = listRef.current;
    if (list) {
      const bounds = list.getBoundingClientRect();
      if (event.clientY < bounds.top + 24) list.scrollTop -= 12;
      else if (event.clientY > bounds.bottom - 24) list.scrollTop += 12;
    }
    const target = targetAt(source.item, event.clientX, event.clientY);
    setDropTarget(target ? { id: target.item.id, edge: target.edge } : null);
  };
  const dropPointer = (event: React.PointerEvent<HTMLElement>) => {
    const source = dragSource.current;
    if (!source || source.pointerId !== event.pointerId) return;
    const target = dragged.current ? targetAt(source.item, event.clientX, event.clientY) : null;
    endDrag();
    if (target && !busy && !reorderDisabled) onReorder(source.item, target.item, target.edge);
  };
  const dragProps = (item: SidebarDragItem) => ({
    'data-sidebar-kind': item.kind,
    'data-sidebar-id': item.id,
    'data-dragging': draggingId === item.id || undefined,
    'data-drop-edge': dropTarget?.id === item.id ? dropTarget.edge : undefined,
    onPointerDown: (event: React.PointerEvent<HTMLElement>) => {
      if (event.button !== 0 || busy || reorderDisabled || (event.target as HTMLElement).closest(
        'input, .achbit-gui-project-archive-group__actions, .achbit-gui-session-row__menu',
      )) return;
      event.stopPropagation();
      const element = (event.target as HTMLElement).closest('button') ?? event.currentTarget;
      dragged.current = false;
      dragSource.current = { item, x: event.clientX, y: event.clientY, pointerId: event.pointerId, element };
      element.setPointerCapture(event.pointerId);
    },
  });
  const renderStatus = (sessionId: string) => {
    const run = sessionStatuses[sessionId]?.run;
    const marker = runReadMarker(run ?? null);
    if (!run || (marker && readRunMarkers[sessionId] === marker)) return null;
    return <SessionRunStatus run={run} language={language} compact />;
  };
  const standalone = sessionsByProject.get(undefined) ?? [];
  const renderSession = (session: ConversationSessionSummary) => {
    return (
      <div
        className={`achbit-gui-session-row${session.id === activeSessionId ? ' achbit-gui-session-row--active' : ''}`}
        key={session.id}
        {...dragProps({ kind: 'session', id: session.id, projectId: session.projectId })}
      >
        {renderTitleEdit?.('renameSession', session.id) ?? <>
        <button
          type="button"
          {...identity.action('open-session', 'click', { sessionId: session.id })}
          className={session.id === activeSessionId ? 'active' : ''}
          aria-current={session.id === activeSessionId ? 'page' : undefined}
          onMouseEnter={revealClippedTitle}
          onFocus={revealClippedTitle}
          onClick={() => onActivateSession(session)}
          onContextMenu={(event) => onOpenSessionContextMenu(event, session)}
          disabled={activationBusy}
        >
          <span className="achbit-gui-session-row__title">{sessionTitle(session, language)}</span>
          {renderStatus(session.id)}
        </button>
        <IconButton size="compact" icon="more"
          {...identity.action('session-menu', 'click', { sessionId: session.id })}
          className="achbit-gui-session-row__menu"
          aria-haspopup="menu" aria-expanded={sessionMenuId === session.id}
          aria-controls={sessionMenuId === session.id ? 'achbit-session-menu' : undefined}
          onClick={(event) => onOpenSessionContextMenu(event, session)}
          aria-label={t(language, 'achbitGui.session.actions')}
        />
        </>}
      </div>
    );
  };

  const renderRows = (rows: ConversationSessionSummary[]) =>
    renderCatalogRows(rows, row => row.id === activeSessionId, renderSession);

  const body = (
    <div
      className="achbit-gui-left-rail" data-collapsed={collapsed || undefined}
      onPointerMove={movePointer}
      onPointerUp={dropPointer}
      onPointerCancel={endDrag}
      onLostPointerCapture={endDrag}
      onDragStart={(event) => event.preventDefault()}
      onClickCapture={(event) => {
        if (!dragged.current) return;
        dragged.current = false;
        event.preventDefault();
        event.stopPropagation();
      }}
    >
      <div className="achbit-gui-sidebar-brand">
        <AchbitBrand />
        {modeSwitch}
      </div>
      <div className="achbit-gui-sidebar-actions">
        <button
          type="button"
          {...identity.action('new-chat', 'click', { entry: 'primary', projectId: activeProject?.id })}
          className="achbit-gui-sidebar-action achbit-gui-sidebar-action--primary" aria-label={t(language, 'achbitGui.nav.newChat')}
          onClick={() => {
            if (activeProject) onCreateProjectSession(activeProject);
            else onCreatePrimarySession();
          }}
          disabled={busy}
        >
          <AchbitShellIcon name="compose" className="achbit-gui-sidebar-icon" />
          <span hidden={collapsed}>{t(language, 'achbitGui.nav.newChat')}</span>
        </button>
        <HistorySearch chinese={language === 'zh-CN'} busy={busy}/>
      </div>

      <section ref={listRef} id="achbit-navigation-content" className="achbit-gui-sidebar-section" hidden={collapsed} inert={collapsed}>
        {reorderError && (
          <div className="achbit-gui-sidebar-error" role="alert">
            {t(language, 'achbitGui.sidebar.orderError', { detail: reorderError })}
          </div>
        )}
        {statusError && (
          <div className="achbit-gui-sidebar-error" role="alert">
            {t(language, 'achbitGui.sidebar.statusError', { detail: statusError })}
          </div>
        )}

        <div className="achbit-gui-sidebar-section__heading achbit-gui-sidebar-section__heading--project">
          {projects.length ? <SidebarGroupToggle {...identity.action('toggle-projects', 'click')} expanded={projectsOpen}
            aria-controls={projectListId} onClick={() => setProjectsOpen(value => !value)}>
            {t(language, 'achbitGui.sidebar.project')}
          </SidebarGroupToggle> : <span className="achbit-gui-sidebar-section__label">{t(language, 'achbitGui.sidebar.project')}</span>}
          {onOpenDetachedChats && <IconButton size="compact" icon="message"
            {...identity.action('open-detached-chats', 'click')}
            className="achbit-gui-sidebar-text-action"
            onClick={event => onOpenDetachedChats(event.currentTarget)}
            aria-haspopup="dialog" aria-label={t(language, 'collaboration.directChat.detached')}/>}
          <IconButton size="compact" icon="plus"
            {...identity.action('project-create-menu', 'click')}
            className="achbit-gui-sidebar-text-action achbit-gui-sidebar-reveal-action"
            onClick={onOpenProjectCreateMenu}
            onPointerDown={(event) => event.stopPropagation()}
            disabled={busy}
            aria-haspopup="menu"
            aria-expanded={projectCreateMenuOpen}
            aria-controls="achbit-project-create-menu"
            aria-label={t(language, 'achbitGui.project.new')}
          />
        </div>

        {renderTitleEdit?.('createProject')}
        {projects.length === 0 ? (
          <div className="achbit-gui-sidebar-empty">
            {catalogStatus === 'pending' ? t(language, 'achbitGui.sidebar.loading')
              : catalogStatus === 'error' ? t(language, 'achbitGui.sidebar.loadFailed') : null}
          </div>
        ) : (
          <div id={projectListId} hidden={!projectsOpen} className="achbit-gui-project-archive-list">
            {renderCatalogRows(projectGroups, group => group.project.id === activeProjectId, ({ project, projectSessions, visibleSessions, expanded }) => {
              const collapsed = collapsedProjectIds.has(project.id);
              const sessionsId = `${projectListId}-${project.id}`;
              const current = draftProjectId === project.id
                || projectSessions.some((session) => session.id === activeSessionId);
              return (
                <div
                  key={project.id}
                  className={`achbit-gui-project-archive-group${current ? ' achbit-gui-project-archive-group--current' : ''}`}
                  {...dragProps({ kind: 'project', id: project.id })}
                >
                  <div
                    className="achbit-gui-project-archive-group__title"
                    onContextMenu={(event) => onOpenProjectContextMenu(event, project)}
                  >
                    {renderTitleEdit?.('renameProject', project.id) ?? <>
                    <button
                      type="button"
                      {...identity.action('toggle-project', 'click', { projectId: project.id })}
                      className="achbit-gui-project-archive-group__select"
                      onMouseEnter={revealClippedTitle}
                      onFocus={revealClippedTitle}
                      onClick={() => onToggleProject(project.id)}
                      aria-expanded={!collapsed} aria-controls={`${sessionsId}-branch`}
                    >
                      <span className="achbit-gui-project-symbol" aria-hidden="true">
                        <AchbitShellIcon name={collapsed ? 'folder' : 'folderOpen'} size={17} className="achbit-gui-project-folder" />
                        <AchbitShellIcon name={collapsed ? 'chevronRight' : 'chevronDown'} size={13} className="achbit-gui-sidebar-chevron" />
                      </span>
                      <span className="achbit-gui-project-name">{project.title}</span>
                    </button>
                    <div className="achbit-gui-project-archive-group__actions">
                      <IconButton size="compact" icon="compose"
                        {...identity.action('new-chat', 'click', { entry: 'project', projectId: project.id })}
                        className="achbit-gui-project-archive-group__compose"
                        onClick={(event) => {
                          event.stopPropagation();
                          onCreateProjectSession(project);
                        }}
                        disabled={busy}
                        aria-label={t(language, 'achbitGui.project.newChat')}
                      />
                      <IconButton size="compact" icon="more"
                        {...identity.action('project-menu', 'click', { projectId: project.id })}
                        className="achbit-gui-project-archive-group__menu"
                        aria-haspopup="menu" aria-expanded={projectMenuId === project.id}
                        aria-controls={projectMenuId === project.id ? 'achbit-project-menu' : undefined}
                        onClick={(event) => onOpenProjectContextMenu(event, project)}
                        aria-label={t(language, 'achbitGui.project.actions')}
                      />
                    </div>
                    </>}
                  </div>
                  <div id={`${sessionsId}-branch`} hidden={collapsed} className="achbit-gui-project-archive-group__sessions">
                    {!collapsed && <>
                      <div
                        id={sessionsId}
                        className="achbit-gui-project-session-list"
                        data-expanded={expanded || undefined}
                      >
                        {projectSessions.length === 0 ? (
                          <div className="achbit-gui-sidebar-empty achbit-gui-sidebar-empty--nested" />
                        ) : renderRows(visibleSessions)}
                      </div>
                      {projectSessions.length > PROJECT_SESSION_PREVIEW_LIMIT && (
                        <button
                          type="button"
                          {...identity.action('more-project-sessions', 'click', { projectId: project.id })}
                          className="achbit-gui-project-sessions-toggle"
                          onPointerDown={(event) => event.stopPropagation()}
                          onClick={() => setExpandedProjectLists((current) => {
                            const next = new Set(current);
                            if (next.has(project.id)) next.delete(project.id);
                            else next.add(project.id);
                            return next;
                          })}
                          aria-expanded={expanded}
                          aria-controls={sessionsId}
                        >
                          {t(language, expanded ? 'achbitGui.sidebar.showLess' : 'achbitGui.sidebar.showMore')}
                        </button>
                      )}
                    </>}
                  </div>
                </div>
              );
            })}
          </div>
        )}

        <div className="achbit-gui-sidebar-section__heading">
          {standalone.length ? <SidebarGroupToggle {...identity.action('toggle-standalone', 'click')} expanded={standaloneOpen} aria-controls={standaloneId}
            onClick={() => setStandaloneOpen(value => !value)}>
            {t(language, 'achbitGui.sidebar.chats')}
          </SidebarGroupToggle>
            : <span className="achbit-gui-sidebar-section__label">{t(language, 'achbitGui.sidebar.chats')}</span>}
          <IconButton size="compact" icon="compose"
            {...identity.action('new-chat', 'click', { entry: 'standalone' })}
            className="achbit-gui-sidebar-new-chat"
            onClick={onCreatePrimarySession}
            disabled={busy}
            aria-label={t(language, 'achbitGui.nav.newChat')}
          />
        </div>
        <div id={standaloneId} hidden={!standaloneOpen}>
          {standalone.length === 0 ? (
            <div className="achbit-gui-sidebar-empty" />
          ) : (
            <div className="achbit-gui-session-list">{renderRows(standalone)}</div>
          )}
        </div>
      </section>

      <footer className="achbit-gui-sidebar-footer">
        <ProductUpdateNotice />
        <div className="achbit-gui-sidebar-footer__row">
          <Button {...identity.action('settings', 'click')} ref={settingsButton} className="achbit-gui-sidebar-settings"
            aria-label={t(language, 'achbitGui.settings.entry')} onClick={onOpenSettings}>
            <AchbitShellIcon name="settings" size={17} /><span hidden={collapsed}>{t(language, 'achbitGui.settings.entry')}</span>
          </Button>
          {onManagePlugins && <PluginTip language={language} anchor={settingsButton} onManage={onManagePlugins} />}
        </div>
      </footer>
    </div>
  );
  return renderFrame ? renderFrame(body, identity.action('collapse', 'click')) : body;
};

function sessionTitle(session: ConversationSessionSummary, language: UiLanguage): string {
  return session.title.trim() || t(language, 'agent.session.newTitle');
}

export default AchbitSidebar;
