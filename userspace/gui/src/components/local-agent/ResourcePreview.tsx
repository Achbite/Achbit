import { useRemoteConnectionId } from '../../state/appStatusStore';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import { IconButton, CloseButton, ResizeHandle } from '../../ui-components';
import { usePaneWidth } from '../shared/usePaneWidth';
import { PANE_GEOMETRY, boundedPaneWidth } from '../shared/paneGeometry';
import { UiRegion } from '../../ui-plugins/UiRegion';
import { ProjectWorkspace } from '../collaboration/ProjectWorkspace';
import { AgentConversationPage } from './AgentTasksPanel';
import SshConnection from '../../achbit-gui/layout/SshConnection';
import { ResourceTree } from './ResourceTree';
import type { AttachTreeResource } from './ResourceTreeMenu';
import { FileChangePreview } from './FileChanges';
import { resourceKey, type ResourceReference } from '../../services/conversationResources';
import { restoredInterfaceView, takeRestoredInterfaceView, useInterfaceReloadView } from '../../services/interfaceReload';
import type { BrowserAnnotation, BrowserAnnotationDraft, BrowserReviewEdit } from './browserReview';
import { nextEnabledIndex } from '../shared/keyboardNavigation';
import { returnFocusTo, useInteractionFocus } from '../shared/interactionFocus';
import { usePanePresence } from '../shared/usePanePresence';
import { useDismissibleLayer } from '../shared/useDismissibleLayer';
import { InterfaceLoadBoundary } from '../shared/InterfaceUpdateNotice';
import { loadInterfaceModule } from '../../services/interfaceUpdates';
import { createPortal } from 'react-dom';
import { useId, lazy, Suspense, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { revealActiveReaderTab } from './readerTabVisibility';
import { useConversationHost } from './ConversationHost';
import { openFilesystemAttachment, type OpenAttachment } from './fileOpening';
import { resourceFilename as readerFilename, type SourcePosition } from './resourceLinks';
import { localizedError, t, type UiLanguage } from '../../i18n';
import {
  isBinaryResourceReadError,
  type ConversationResourceReadResult,
} from '../../services/localAgentApi';
import { documentFormat, imageMediaType, isUnpreviewableBinary, readDocumentText, selectedFilePreview, type DocumentFormat } from './documentResources';
import { documentImageLoader, ReaderImageScope } from './documentImages';
import { READER_OPEN_EVENT, readViewState, saveViewState, readReaderViewState, reconcileReaderPages, removeReaderTab, selectReaderTarget, isPageReview, settleReaderOpen, identifyReaderFiles, isReaderFile, type ReaderFileTarget, type ReaderViewState, type ReaderTab, type ResolvedReaderTarget, type ReaderTarget, readerTargetKey as targetKey } from './readerState';
import { NativeBrowserPreview } from './NativeBrowserPreview';
import { browserAddressError } from './BrowserChrome';
import { ReaderHtmlActions, type DocumentSourceView } from './ReaderHtmlActions';
import { ReaderFileLocation } from './ReaderFileLocation';
import { UnsupportedFilePreview } from './UnsupportedFilePreview';
import { useUiLanguage } from '../../useUiLanguage';
import {
  hasNativeBrowser,
  listenNativeActivation,
  nativeBrowserCommand,
  nativeHostBinding,
  nativeNavigationInput,
  watchNativePages,
  type NativeHostBinding,
  type NativePage,
} from '../../services/nativeBrowser';
import { ConversationBodyLinkScope, openBoundResource, useConversationBodyLinks } from './useConversationBodyLinks';
import AchbitShellIcon from '../shared/AchbitShellIcon';
import ProjectFolderDialog from '../workspace-open-dialog/ProjectFolderDialog';
import './documentPreview.css';
import { ArtifactInteractivePreview } from './InteractivePreview';
import type { ReaderNavigation } from './readerState';

const DocumentPreview = lazy(() =>
  loadInterfaceModule(() => import('./DocumentPreview').then((module) => ({ default: module.DocumentPreview }))),
);
const SourceFileView = lazy(() => loadInterfaceModule(() => import('./SourceFileView')));
type DocumentState =
  | { status: 'loading' }
  | { status: 'document'; blob: Blob; format: DocumentFormat | 'image' }
  | { status: 'source'; content: string }
  | { status: 'unsupported' }
  | { status: 'text'; result: ConversationResourceReadResult }
  | { status: 'error'; error: string };
export { readerFilename };
export function readerPageName(url: string): string {
  try {
    const value = new URL(url);
    return value.protocol === 'file:'
      ? readerFilename(decodeURIComponent(value.pathname))
      : value.host || url;
  } catch {
    return url;
  }
}
function tabName(tab: ReaderTab, language: UiLanguage): string {
  if (tab.page) return tab.page.navigation?.title.trim() || readerPageName(tab.page.url);
  if (tab.target.kind === 'agent') return t(language, tab.target.project ? 'collaboration.project' : 'agent.page.title');
  if (tab.target.kind === 'diff') return readerFilename(tab.target.file.path) + ' · diff';
  if (tab.target.kind === 'resource') return tab.target.name;
  if (tab.target.kind === 'file') return readerFilename(tab.target.path);
  if (tab.target.kind === 'workspace') return readerFilename(tab.target.logicalPath);
  if (tab.target.kind === 'artifact') return readerFilename(tab.target.artifact.label);
  return tab.target.selfPreview
    ? 'Achbit'
    : tab.target.filePath
      ? readerFilename(tab.target.filePath)
      : tab.target.url
        ? readerPageName(tab.target.url)
        : t(language, 'reader.start.browser');
}

/** View state owns open tabs; a collapsed panel keeps their content and native pages mounted. */
export function useResourcePreview(sessionId: string | null, navigation?: ReaderNavigation, draftKey?: string) {
  const host = useConversationHost();
  const language = useUiLanguage();
  const [state, setState] = useState<ReaderViewState>(() => readReaderViewState(sessionId));
  useInterfaceReloadView('reader', { ...state, draftKey, tabs: state.tabs.map(tab => tab.page ? { ...tab, target: { kind: 'browser', previewId: tab.page.previewId } } : tab) });
  const [fileTreeVisible, setFileTreeVisible] = useState(() => readViewState('file-tree', true));
  const [width, setWidth] = useState(() => readViewState<number>('panel-width', PANE_GEOMETRY.preview.initial));
  const [error, setError] = useState<string | null>(null);
  const [reviewEdit, setReviewEdit] = useState<(BrowserReviewEdit & { sessionId: string | null }) | null>(null);
  const bindings = useRef(new Map<string, NativeHostBinding>());
  const stateRef = useRef(state);
  const interaction = useInteractionFocus();
  const agentOpener = useRef<{element: HTMLElement; sessionId: string; member?: string; keyboard: boolean} | null>(null);
  stateRef.current = state;
  const openSequence = useRef(0);
  const openLifetime = useRef({});
  const lastDraft = useRef<string | undefined>(undefined);
  useLayoutEffect(() => {
    if (sessionId) lastDraft.current = undefined;
    else if (lastDraft.current !== draftKey) {
      lastDraft.current = draftKey;
      const saved = restoredInterfaceView<(ReaderViewState & { draftKey?: string }) | null>('reader', null);
      setState(saved && saved.sessionId === null && saved.draftKey === draftKey
        ? takeRestoredInterfaceView('reader', saved) : readReaderViewState(null));
    }
    return () => { openLifetime.current = {}; };
  }, [sessionId, draftKey]);
  const currentSession = useRef(sessionId);
  currentSession.current = sessionId;
  const live =
    state.sessionId === sessionId
      ? state
      : { sessionId, tabs: [], activeId: null, visible: false, expanded: false };
  const selectTarget = useCallback(
    (target: ResolvedReaderTarget, activate = true, restored?: Map<ReaderTarget, ReaderFileTarget>) => {
      if (!sessionId && target.kind !== 'file') return;
      setState(old => selectReaderTarget(old, sessionId, target, activate, restored));
      if (activate) setError(null);
    },
    [sessionId],
  );
  const reportFileError = useCallback((reason: unknown) => {
    setState(old => old.sessionId === sessionId ? { ...old, visible: true } : old);
    setError(reason instanceof Error ? reason.message : String(reason));
  }, [sessionId]);
  const beginFileResolution = useCallback(() => {
    const lifetime = openLifetime.current, sequence = ++openSequence.current;
    return () => openLifetime.current === lifetime && currentSession.current === sessionId && openSequence.current === sequence;
  }, [sessionId]);
  const openTarget = useCallback((target: ReaderTarget, startReview = false, beforeFilePreview?: () => void) => {
    if (!sessionId) {
      if (target.kind === 'file' && !target.sourceSessionId) selectTarget(target);
      return;
    }
    const sequence = ++openSequence.current;
    const lifetime = openLifetime.current;
    const isCurrent = () => currentSession.current === sessionId && openLifetime.current === lifetime;
    const isLatest = () => sequence === openSequence.current;
    if (isReaderFile(target)) {
      const tabs = stateRef.current.sessionId === sessionId ? stateRef.current.tabs : [];
      const request = identifyReaderFiles(sessionId, target, tabs, async (owner, file) => {
        if (file.kind === 'file') return host.selectedFilePath(file.path);
        const reference = file.kind === 'resource' ? file.resource : { workspaceId: file.workspaceId, logicalPath: file.logicalPath };
        return (await host.resources.resolveResourceReference(owner, reference)).path;
      });
      void settleReaderOpen(request, isCurrent, isLatest, ({ located, restored }, activate) => {
        // Hold the source row just as the split changes its width, after resolving the file.
        if (activate && !stateRef.current.visible) beforeFilePreview?.();
        selectTarget(located, activate, restored);
      }, reportFileError);
      return;
    }
    if (target.kind !== 'browser') {
      selectTarget(target);
      return;
    }
    if (target.previewId) {
      selectTarget({ ...target, previewId: target.previewId });
      return;
    }
    const open = async () => {
      const binding = await nativeHostBinding();
      if (!binding) throw new Error('Native browser requires the desktop GUI Host.');
      return nativeBrowserCommand<NativePage>({ ...binding, sessionId }, target.selfPreview
        ? { action: 'openSelf', viewport: { mode: 'adaptive' } }
        : { action: 'open', viewport: { mode: 'adaptive' }, ...(target.filePath ? { filePath: target.filePath, ...(startReview ? { documentReview: true } : {}) } : nativeNavigationInput(target.url ?? '')) });
    };
    void settleReaderOpen(open(), isCurrent, isLatest, (page, activate) => {
      selectTarget({ kind: 'browser', previewId: page.previewId }, activate);
      if (activate && startReview) setReviewEdit({ sessionId, previewId: page.previewId, requestId: crypto.randomUUID() });
    }, reason => setError(browserAddressError(reason, language)));
  }, [sessionId, selectTarget, language, host, reportFileError]);
  useEffect(() => {
    bindings.current.clear();
    setState(current => current.sessionId === sessionId ? current : readReaderViewState(sessionId));
    setError(null);
    if (!sessionId) return;
    const restored = restoredInterfaceView<typeof state | null>('reader', null);
    if (restored?.sessionId === sessionId) takeRestoredInterfaceView('reader', null);
    if (restored?.sessionId === sessionId) setState(restored);
    const listener = (event: Event) => {
      const detail = (event as CustomEvent<{ sessionId: string; target: ReaderTarget }>).detail;
      if (detail.sessionId === sessionId && agentOpener.current?.sessionId !== sessionId && detail.target.kind === 'agent'
          && (detail.target.agentSessionId || detail.target.project?.memberId) && document.activeElement instanceof HTMLElement) {
        agentOpener.current = {
          element: document.activeElement, sessionId, member: detail.target.agentSessionId || detail.target.project?.memberId,
          keyboard: interaction?.keyboard ?? document.activeElement.matches(':focus-visible'),
        };
      }
      if (detail.sessionId === sessionId) openTarget(detail.target);
      // A child result opens in the main view, retaining its own file/archive identity.
      else if (detail.target.kind !== 'browser') openTarget({ ...detail.target, sourceSessionId: detail.sessionId });
    };
    window.addEventListener(READER_OPEN_EVENT, listener);
    return () => window.removeEventListener(READER_OPEN_EVENT, listener);
  }, [sessionId, openTarget, interaction]);
  useEffect(() => {
    // Never save the outgoing session's visibility under the incoming session.
    if (sessionId && state.sessionId === sessionId) saveViewState(sessionId + ':visible', state.visible);
  }, [sessionId, state.sessionId, state.visible]);
  const request = navigation?.request;
  useEffect(() => {
    if (!request || request.location.sessionId !== sessionId) return;
    openSequence.current++;
    const { target, visible, expanded } = request.location;
    if (target) selectTarget(target);
    else if (sessionId) saveViewState(sessionId + ':selection', null);
    setState(old => ({ ...old, sessionId, activeId: target ? old.activeId : null, visible, expanded }));
  }, [request, sessionId, selectTarget]);
  const selectedTab = live.tabs.find(tab => tab.id === live.activeId);
  const selectedTarget = selectedTab?.target ?? null;
  const reviewing = isPageReview(selectedTab);
  const treeVisible = reviewing ? !!selectedTab?.reviewTreeVisible : fileTreeVisible;
  const toggleTabView = (id: string, field: 'showSource' | 'reviewTreeVisible') => {
    setState(old => ({ ...old, tabs: old.tabs.map(tab => tab.id === id ? { ...tab, [field]: !tab[field] } : tab) }));
  };
  const inspectingMember = live.visible && selectedTarget?.kind === 'agent' &&
    (selectedTarget.agentSessionId || selectedTarget.project?.memberId);
  const [splitMember,setSplitMember] = useState<string>();
  useLayoutEffect(() => setSplitMember(undefined), [inspectingMember,sessionId]);
  const expanded = live.visible && (inspectingMember ? splitMember !== inspectingMember : live.expanded);
  const pane = usePanePresence<HTMLElement>(live.visible ? expanded ? 'expanded' : 'split' : null, sessionId);
  const wasInspectingMember = useRef(false);
  useLayoutEffect(() => {
    // The outgoing reader still hides the entire rail until its opacity transition finishes.
    if (pane.leaving) return;
    if (wasInspectingMember.current && !inspectingMember) {
      const opener = agentOpener.current;
      agentOpener.current = null;
      if (opener?.sessionId === sessionId && opener.keyboard) {
        const original = opener.element;
        const link = original !== document.body && original.getClientRects().length ? original :
          Array.from(document.querySelectorAll<HTMLElement>('[data-history-member]'))
            .find(row => row.dataset.historyMember === opener.member && row.getClientRects().length);
        const target = link ?? document.querySelector<HTMLElement>('.project-session-members h3');
        returnFocusTo(target, interaction, null);
        if (!link && target && document.activeElement === target) target.scrollIntoView({ block: 'nearest' });
      }
    }
    wasInspectingMember.current = Boolean(inspectingMember);
  }, [inspectingMember, sessionId, pane.leaving, interaction]);
  useEffect(() => {
    if (selectedTarget && sessionId && state.sessionId === sessionId) saveViewState(sessionId + ':selection', selectedTarget);
  }, [selectedTarget, sessionId, state.sessionId]);
  const onNavigationChange = navigation?.onChange;
  useEffect(() => {
    // Wait for this session's reader state to settle before reporting a location.
    if (state.sessionId === sessionId) onNavigationChange?.({ sessionId, target: selectedTarget, visible: live.visible, expanded: live.expanded });
  }, [sessionId, state.sessionId, selectedTarget, live.visible, live.expanded, onNavigationChange]);
  useEffect(() => {
    if (!sessionId || !hasNativeBrowser()) return;
    let ended = false;
    let dispose: (() => void) | undefined;
    let savedSelection = readViewState<ReaderTarget | null>(sessionId + ':selection', null);
    void (async () => {
      const binding = await nativeHostBinding();
      if (ended || !binding) return;
      dispose = await watchNativePages({ ...binding, sessionId }, pages => {
        if (ended) return;
        const selection = savedSelection;
        savedSelection = null;
        setState(current => current.sessionId === sessionId ? reconcileReaderPages(current, pages, selection) : current);
      });
      if (ended) dispose();
    })().catch(reason => { if (!ended) setError(String(reason)); });
    return () => { ended = true; dispose?.(); };
  }, [sessionId]);
  const activationTarget = useRef(openTarget); activationTarget.current = openTarget;
  // Keep the request across selection, lazy mounting and bindSurface. An inactive tab
  // cannot consume a one-shot layout event until React commits its active state.
  const [activation, setActivation] = useState<NativePage | null>(null);
  useEffect(() => {
    if (!hasNativeBrowser()) return;
    let ended = false;
    let unlisten: (() => void) | undefined;
    void listenNativeActivation(page => {
      if (ended) return;
      if (page.sessionId !== currentSession.current) {
        void nativeBrowserCommand(page, { action: 'activationResult', previewId: page.previewId,
          activationId: page.surface.activationId, reason: 'sessionNotSelected' }).catch(reason => setError(String(reason)));
        return;
      }
      setActivation(page);
      activationTarget.current({ kind: 'browser', previewId: page.previewId });
    }).then(dispose => { if (ended) dispose(); else unlisten = dispose; })
      .catch(reason => { if (!ended) setError(String(reason)); });
    return () => { ended = true; unlisten?.(); };
  }, []);
  const openWorkspaceResource = useCallback(async (workspaceId: string, logicalPath: string, position?: SourcePosition) => {
    if (!sessionId) return;
    const current = beginFileResolution();
    try {
      await openBoundResource(host, sessionId, workspaceId, logicalPath, position, current, openTarget);
    } catch (reason) {
      if (current()) reportFileError(reason);
    }
  }, [host, sessionId, openTarget, beginFileResolution, reportFileError]);
  const openAttachment: OpenAttachment = useCallback(async (source, kind, mediaType, beforePreview) => {
    const current = beginFileResolution();
    if (!('path' in source) && source.sessionId !== sessionId) throw new Error('conversation_session_changed');
    try {
      await openFilesystemAttachment(host, source, kind, target => openTarget(target, false, beforePreview), current, mediaType);
    }
    catch (reason) { if (current()) throw reason; }
  }, [host, openTarget, sessionId, beginFileResolution]);
  const removeTab = (id: string, selectRemaining = false, restoreConversation = false) => {
    openLifetime.current = {};
    navigation?.onTabClosed(sessionId, id);
    bindings.current.delete(id);
    setState((old) => {
      const next = removeReaderTab(old, id, selectRemaining);
      if (!sessionId && !next.tabs.length) return readReaderViewState(null);
      if (sessionId) saveViewState(
        sessionId + ':selection',
        next.tabs.find(tab => tab.id === next.activeId)?.target ?? null,
      );
      return restoreConversation ? { ...next, visible:false, expanded:false } : next;
    });
  };
  const closeTab = async (id: string) => {
    const tab = live.tabs.find((tab) => tab.id === id);
    const active = live.activeId === id, sequence = openSequence.current;
    try {
      if (tab?.target.kind === 'browser' && sessionId) {
        const binding = bindings.current.get(id) ?? await nativeHostBinding();
        if (!binding) throw new Error('Native browser requires the desktop GUI Host.');
        await nativeBrowserCommand({ ...binding, sessionId }, { action: 'close', previewId: tab.target.previewId });
      }
      const restoreConversation = active && tab?.target.kind === 'agent' && (tab.target.returnToConversation || tab.target.project?.returnToRail);
      if (currentSession.current === sessionId) removeTab(id, active && sequence === openSequence.current, restoreConversation);
    } catch (reason) {
      if (currentSession.current === sessionId) setError(String(reason));
    }
  };
  const ready = (id: string, page: NativePage, binding: NativeHostBinding) => {
    bindings.current.set(id, binding);
    setState((old) => ({
      ...old,
      tabs: old.tabs.map((tab) => (tab.id === id ? { ...tab, page } : tab)),
    }));
  };
  const resize = (value: number) => {
    const next = boundedPaneWidth(value, PANE_GEOMETRY.preview.min, PANE_GEOMETRY.preview.max);
    setWidth(next);
    saveViewState('panel-width', next);
  };
  const toggle = () =>
    setState((old) => ({ ...old, sessionId, visible: !old.visible }));
  const expand = () => {
    if (inspectingMember) setSplitMember(expanded ? inspectingMember : undefined);
    else setState((old) => ({ ...old, expanded: !old.expanded }));
  };
  const selectTab = (id: string) => {
    openSequence.current++;
    setState((old) => {
      if (sessionId) saveViewState(
        sessionId + ':selection',
        old.tabs.find((tab) => tab.id === id)?.target ?? null,
      );
      return { ...old, activeId: id };
    });
  };
  const newPage = () => {
    openSequence.current++;
    setState(old => ({ ...old, activeId: null, visible: true }));
  };
  return {
    ...live,
    activation: activation?.sessionId === sessionId ? activation : null,
    expanded, pane,
    width,
    treeVisible,
    toggleTree() {
      if (reviewing && selectedTab) return toggleTabView(selectedTab.id, 'reviewTreeVisible');
      saveViewState('file-tree', !fileTreeVisible);
      setFileTreeVisible(!fileTreeVisible);
    },
    toggleSource(id: string) { toggleTabView(id, 'showSource'); },
    error,
    openTarget,
    openWorkspaceResource,
    openAttachment,
    closeTab,
    removeTab,
    ready,
    resize,
    toggle,
    expand,
    selectTab,
    newPage,
    reviewEdit: reviewEdit?.sessionId === sessionId ? reviewEdit : null,
    editBrowserReview(review: BrowserAnnotationDraft) {
      openTarget({ kind: 'browser', previewId: review.previewId, url: review.annotation.url });
      setReviewEdit({ requestId: crypto.randomUUID(), sessionId, previewId: review.previewId, annotation: review.annotation });
    },
  };
}

export function ResourcePreview({
  ready = true,
  language,
  preview,
  tabsTarget,
  onTreeWidthChange,
  onReview,
  onAttach,
}: {
  language: UiLanguage;
  preview: ReturnType<typeof useResourcePreview>;
  ready?: boolean;
  tabsTarget?: HTMLElement | null;
  onTreeWidthChange?: (width: number) => void;
  onReview?: (annotation: BrowserAnnotation, previewId: string, screenshot?: string) => void;
  onAttach?: AttachTreeResource;
}) {
  const activeTarget = preview.tabs.find(tab => tab.id === preview.activeId)?.target;
  const sourceSessionId = (target?: ReaderTarget) =>
    target && target.kind !== 'browser' ? target.sourceSessionId ?? preview.sessionId : preview.sessionId;
  const activeSessionId = sourceSessionId(activeTarget);
  const sourceView = (tab: ReaderTab): DocumentSourceView => ({
    visible: !!tab.showSource, toggle: () => preview.toggleSource(tab.id),
  });
  const showTree = preview.visible && preview.treeVisible;
  // Restored panes must be readable even if WebKit pauses transitions before the first interaction.
  const paneMotion = globalThis.document?.visibilityState === 'visible' && globalThis.navigator?.userActivation?.hasBeenActive
    ? 'interactive' : '';
  const treePane = usePanePresence<HTMLDivElement>(showTree ? 'tree' : null, activeSessionId);
  const openFileTarget = (sessionId: string | null, target: ReaderTarget) => preview.openTarget(
    sessionId && sessionId !== preview.sessionId && target.kind !== 'browser' ? { ...target, sourceSessionId: sessionId } : target,
  );
  const readerData = { kind: 'reader' as const, tabs: preview.tabs.map(tab => ({ id: tab.id, title: tabName(tab, language) })),
    activeId: preview.activeId, visible: preview.visible, expanded: preview.expanded, treeVisible: preview.treeVisible };
  const readerActions = { toggleTree: preview.toggleTree, toggleReaderExpanded: preview.expand,
    selectReaderTab: (id: string) => {
      if (!preview.tabs.some(tab => tab.id === id)) throw new Error('reader_tab_unavailable');
      preview.selectTab(id);
    } };
  const tabsId = useId();
  const tabsList = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const list = tabsList.current;
    if (!list || !preview.visible) return;
    revealActiveReaderTab(list);
    const observer = new ResizeObserver(() => revealActiveReaderTab(list));
    observer.observe(list);
    return () => observer.disconnect();
  }, [preview.activeId, preview.visible, preview.expanded, tabsTarget]);
  const workspace = useRef<HTMLDivElement>(null);
  const treeWidth = usePaneWidth('fileTreeWidth', PANE_GEOMETRY.fileTree, workspace);
  const visibleTreeWidth = ready && activeSessionId && activeTarget?.kind !== 'agent' && preview.visible && preview.treeVisible ? treeWidth.width : 0;
  useLayoutEffect(() => { onTreeWidthChange?.(visibleTreeWidth); }, [onTreeWidthChange, visibleTreeWidth]);
  const tabs = (
        <header className="reader-tabs">
          <div
            className="reader-tabs__list"
            ref={tabsList}
            role="tablist"
            aria-label={t(language, 'preview.tabs')}
          >
            {preview.tabs.map((tab, index) => (
              <div
                className={
                  'reader-tab' + (tab.id === preview.activeId ? ' reader-tab--active' : '')
                }
                key={tab.id}
              >
                <button
                  type="button"
                  role="tab"
                  id={`${tabsId}-tab-${index}`}
                  aria-controls={`${tabsId}-panel-${index}`}
                  tabIndex={tab.id === preview.activeId || (!preview.activeId && index === 0) ? 0 : -1}
                  onKeyDown={(event) => {
                    if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
                    event.preventDefault();
                    const next = nextEnabledIndex(preview.tabs.map(() => true), index, event.key);
                    preview.selectTab(preview.tabs[next].id);
                    document.getElementById(`${tabsId}-tab-${next}`)?.focus();
                  }}
                  aria-selected={tab.id === preview.activeId}
                  onClick={() => preview.selectTab(tab.id)}
                  onPointerEnter={({ currentTarget }) => {
                    const label = currentTarget.querySelector('span');
                    if (label && label.scrollWidth > label.clientWidth) currentTarget.title = tabName(tab, language);
                    else currentTarget.removeAttribute('title');
                  }}
                >
                  <AchbitShellIcon name={tab.target.kind === 'agent' ? 'subagents' : tab.target.kind === 'browser' ? 'browser' : 'artifact'} />
                  <span>{tab.target.kind === 'diff' ? readerFilename(tab.target.file.path) : tabName(tab, language)}</span>
                  {tab.target.kind === 'diff' && <small className="reader-tab__kind">· {t(language, 'reader.tab.diff')}</small>}
                </button>
                <CloseButton size="compact" onMouseDown={keepDraftFocus}
                  onClick={() => void preview.closeTab(tab.id)}
                  aria-label={t(language, 'preview.closeTab', { name: tabName(tab, language) })}
                />
              </div>
            ))}
          </div>
          {preview.sessionId && <IconButton icon="plus"
            className="reader-icon-button"
            onClick={preview.newPage}
            aria-label={t(language, 'preview.openTab')}
           />}
          <div className="reader-tabs__actions">
            <UiRegion slot="reader.toolbar" data={readerData} actions={readerActions}>
              {ready && <ReaderFileActions sessionId={activeSessionId} target={activeTarget} language={language} />}
            </UiRegion>
          </div>
        </header>
  );
  return (
    <>
      {preview.visible && !preview.expanded && (
        <ResizeHandle className="reader-resize" label={t(language, 'preview.resize')}
          value={preview.width} min={PANE_GEOMETRY.preview.min} max={PANE_GEOMETRY.preview.max} step={PANE_GEOMETRY.preview.step}
          direction={-1} onResize={preview.resize} pixelsPerUnit={element => element.parentElement!.getBoundingClientRect().width / 100} />
      )}
      <aside
        className="local-agent__reader"
        ref={preview.pane.ref} hidden={!preview.visible} inert={!preview.visible} aria-hidden={!preview.visible || undefined}
        data-pane-motion={paneMotion} data-pane-leaving={preview.pane.leaving || undefined}
        aria-label={t(language, 'agent.resource.preview')}
      >
        {tabsTarget ? createPortal(tabs, tabsTarget) : tabs}
        {preview.error && (
          <p role="alert" className="local-agent__resource-error">
            {localizedError(language, preview.error)}
          </p>
        )}
        <div className="reader-workspace" ref={workspace}><UiRegion slot="reader.layout" data={readerData} actions={readerActions}>
        <div className="reader-panes">
          {preview.tabs.map((tab, index) => (
            <div
              className="reader-pane"
              key={preview.sessionId + ':' + tab.id}
              hidden={preview.activeId !== tab.id}
              role="tabpanel" id={`${tabsId}-panel-${index}`} aria-labelledby={`${tabsId}-tab-${index}`}
            >
              {!ready ? <div role="status" aria-busy="true" /> : tab.target.kind === 'browser' && preview.sessionId ? (
                <NativeBrowserPreview
                  sessionId={preview.sessionId}
                  active={preview.visible && preview.activeId === tab.id}
                  activation={preview.activation}
                  onReady={(page, binding) => preview.ready(tab.id, page, binding)}
                  onClosed={() => preview.removeTab(tab.id)}
                  onRequestClose={() => preview.closeTab(tab.id)}
                  previewId={tab.target.previewId}
                  onReview={onReview}
                  reviewEdit={preview.reviewEdit?.previewId === (tab.page?.previewId ?? tab.target.previewId) ? preview.reviewEdit : null}
                />
              ) : tab.target.kind === 'agent' && tab.target.project ? (
                preview.sessionId && <ProjectWorkspace key={tab.target.project.projectId} project={tab.target.project}
                  parentSessionId={tab.target.project.memberId ? preview.sessionId : tab.target.parentSessionId}
                  language={language} active={preview.visible && preview.activeId === tab.id} onClose={() => void preview.closeTab(tab.id)} />
              ) : tab.target.kind === 'agent' ? (
                <AgentConversationPage key={tab.target.parentSessionId} target={tab.target} language={language}
                  active={preview.visible && preview.activeId === tab.id} onReturnToConversation={() => void preview.closeTab(tab.id)} />
              ) : tab.target.kind === 'diff' && preview.sessionId ? (
                <FileChangePreview sessionId={sourceSessionId(tab.target)!} file={tab.target.file} round={tab.target.round} />
              ) : tab.target.kind === 'artifact' && tab.target.interactive && preview.sessionId ? (
                <ArtifactInteractivePreview sourceView={sourceView(tab)} sessionId={sourceSessionId(tab.target)!} artifact={tab.target.artifact}
                  browser={{ active: preview.visible && preview.activeId === tab.id, canReview: !!onReview,
                    openBrowser: (filePath, startReview) => preview.openTarget({ kind: 'browser', filePath }, startReview) }} />
              ) : (
                (preview.sessionId || tab.target.kind === 'file') && (
                  <ReaderDocument
                    sourceView={sourceView(tab)}
                    active={preview.visible && preview.activeId === tab.id}
                    key={tab.target.kind === 'workspace' ? `${tab.id}:${tab.target.line ?? ''}:${tab.target.column ?? ''}` : tab.id}
                    sessionId={sourceSessionId(tab.target)}
                    target={tab.target as Exclude<ReaderTarget, { kind: 'browser' | 'diff' | 'agent' }>}
                    language={language}
                    openBrowser={(filePath, startReview) => preview.openTarget({ kind: 'browser', filePath }, startReview)}
                    canReview={!!onReview}
                  />
                )
              )}
            </div>
          ))}
          {ready && preview.activeId === null && preview.sessionId && (
            <ReaderStart
              language={language}
              openTarget={preview.openTarget}
              pages={preview.tabs.flatMap(tab => tab.page ? [tab.page] : [])}
            />
          )}
        </div>
        {ready && activeSessionId && activeTarget?.kind !== 'agent' && <div className="reader-tree-panel" ref={treePane.ref} hidden={!showTree} inert={!showTree} aria-hidden={!showTree || undefined}
          data-pane-motion={paneMotion} data-pane-leaving={treePane.leaving && preview.visible || undefined} style={{ width: treeWidth.width }}>
          {preview.visible && preview.treeVisible && <ResizeHandle className="reader-tree-resize" label={t(language, 'preview.resizeTree')}
            value={treeWidth.width} min={treeWidth.min} max={treeWidth.max} step={PANE_GEOMETRY.fileTree.step}
            direction={-1} onResize={treeWidth.setWidth} />}
          <ResourceTree key={activeSessionId} sessionId={activeSessionId} visible={preview.visible && preview.treeVisible} activeTarget={activeTarget} language={language} openTarget={target => openFileTarget(activeSessionId, target)} onAttach={onAttach} /></div>}
        </UiRegion></div>
      </aside>
    </>
  );
}

/** Closing a side-by-side preview need not interrupt an active draft. */
function keepDraftFocus(event: React.MouseEvent<HTMLButtonElement>) {
  if (event.button === 0 && document.activeElement?.matches('.local-agent__composer > textarea, .local-agent__composer--plan .local-agent__feedback-input > textarea')) event.preventDefault();
}

/** Shared header controls stay mounted at the same position in split and expanded views. */
export function ReaderControls({ sessionId, language, preview, disabled }: {
  sessionId: string | null;
  language: UiLanguage;
  preview: ReturnType<typeof useResourcePreview>;
  disabled: boolean;
}) {
  const identity = useUiOwner('reader.controls', undefined, { sessionId });
  const expandLabel = preview.expanded ? t(language, 'preview.split') : t(language, 'preview.expand');
  const sidebarLabel = t(language, 'agent.resource.preview');
  return <>
    {sessionId && preview.visible && preview.tabs.find(tab => tab.id === preview.activeId)?.target.kind !== 'agent' && <IconButton icon="folder" {...identity.action('toggle-tree', 'click')} className="reader-icon-button" aria-label={t(language, 'preview.tree')} aria-pressed={preview.treeVisible} onClick={preview.toggleTree} />}
    {preview.visible && <IconButton icon={preview.expanded ? 'collapse' : 'expand'} {...identity.action('toggle-expanded', 'click')} className="reader-icon-button" onClick={preview.expand} aria-label={expandLabel} />}
    <SshConnection language={language} />
    <IconButton icon="sidebar" {...identity.action('toggle', 'click')} className="reader-icon-button" disabled={disabled} aria-label={sidebarLabel} aria-pressed={preview.visible} onMouseDown={preview.visible ? keepDraftFocus : undefined} onClick={preview.toggle} />
  </>;
}

function ReaderStart({
  language,
  openTarget,
  pages,
}: {
  language: UiLanguage;
  openTarget(target: ReaderTarget): void;
  pages: NativePage[];
}) {
  const addressId = useId();
  const interaction = useInteractionFocus();
  const browserButton = useRef<HTMLButtonElement>(null);
  const [enteringAddress, setEnteringAddress] = useState(false);
  const [url, setUrl] = useState(''),
    [error, setError] = useState<string | null>(null),
    [choosing, setChoosing] = useState<'file' | 'browser' | null>(null);
  return (
    <div className="reader-start">
      <button type="button" className="reader-start__entry" onClick={() => setChoosing('file')}>
        <AchbitShellIcon name="folder" />
        <span>{t(language, 'preview.openFile')}</span>
        <AchbitShellIcon name="chevronRight" />
      </button>
      {hasNativeBrowser() ? (
        <>
          <div className="reader-start__entries">
            <button
              ref={browserButton}
              type="button"
              className="reader-start__entry"
              aria-expanded={enteringAddress}
              aria-controls={addressId}
              onClick={() => setEnteringAddress((value) => !value)}
            >
              <AchbitShellIcon name="browser" />
              <span>{t(language, 'reader.start.browser')}</span>
              <AchbitShellIcon name={enteringAddress ? 'chevronDown' : 'chevronRight'} />
            </button>
          </div>
          {enteringAddress && <button type="button" className="settings-button" onClick={() => setChoosing('browser')}>
            {t(language, 'preview.openLocalHtml')}
          </button>}
          {enteringAddress && (
            <form
              id={addressId}
              onSubmit={(event) => {
                event.preventDefault();
                if (url.trim()) openTarget({ kind: 'browser', url: url.trim() });
              }}
              onKeyDown={(event) => {
                if (event.key === 'Escape') {
                  event.preventDefault();
                  event.stopPropagation();
                  setEnteringAddress(false);
                  returnFocusTo(browserButton.current, interaction, event.currentTarget);
                }
              }}
            >
              <input
                autoFocus
                aria-label={t(language, 'reader.address')}
                value={url}
                onChange={(event) => setUrl(event.target.value)}
                placeholder="https://…"
              />
              <button className="settings-button" disabled={!url.trim()}>
                {t(language, 'reader.open')}
              </button>
            </form>
          )}
          {pages.length > 0 && (
            <section className="reader-start__pages">
              <h3>{t(language, 'reader.start.openPages')}</h3>
              {pages.map((page) => (
                <button
                  type="button"
                  className="reader-start__entry"
                  key={page.previewId}
                  title={page.url}
                  onClick={() => openTarget({ kind: 'browser', previewId: page.previewId })}
                >
                  <AchbitShellIcon name="browser" />
                  <span>{readerPageName(page.url)}</span>
                  <AchbitShellIcon name="chevronRight" />
                </button>
              ))}
            </section>
          )}
        </>
      ) : null}
      {error && (
        <p role="alert" className="local-agent__resource-error">
          {error}
        </p>
      )}
      {choosing && (
        <ProjectFolderDialog
          language={language}
          selectionMode="file"
          filters={choosing === 'browser' ? [{ name: 'HTML', extensions: ['html', 'htm'] }] : undefined}
          title={choosing === 'browser' ? t(language, 'preview.selectHtml') : t(language, 'preview.openFile')}
          onCancel={() => setChoosing(null)}
          onSelect={(path, kind) => {
            if (kind !== 'file') { setError(t(language, 'preview.selectFile')); setChoosing(null); return; }
            setChoosing(null);
            openTarget(choosing === 'browser' ? { kind: 'browser', filePath: path } : { kind: 'file', path });
          }}
        />
      )}
    </div>
  );
}

function ReaderDocument({
  sourceView,
  active,
  sessionId,
  target,
  language,
  openBrowser,
  canReview,
}: {
  active: boolean;
  sessionId: string | null;
  sourceView: DocumentSourceView;
  target: Exclude<ReaderTarget, { kind: 'browser' | 'diff' | 'agent' }>;
  language: UiLanguage;
  openBrowser(filePath: string, startReview: boolean): void;
  canReview: boolean;
}) {
  const host = useConversationHost();
  const [state, setState] = useState<DocumentState>({ status: 'loading' }),
    [revision, setRevision] = useState(0),
    [startByte, setStartByte] = useState<number>();
  const [locationError, setLocationError] = useState<string | null>(null);
  const scroll = useRef<HTMLDivElement>(null);
  const path = target.kind === 'resource' ? (target.resource.logicalPath || target.name) : target.kind === 'workspace' ? target.logicalPath : target.kind === 'file' ? target.path : target.artifact.label,
    key = sessionId + ':' + targetKey(target) + (target.kind === 'workspace' && target.line ? `:${target.line}:${target.column ?? 1}` : '');
  const sourceLine = target.kind === 'workspace' ? target.line : undefined;
  const sourceColumn = target.kind === 'workspace' ? target.column : undefined;
  const [wrap, setWrap] = useState(() => readViewState(key + ':wrap', true));
  useEffect(() => setWrap(readViewState(key + ':wrap', true)), [key]);
  const columnOffset = state.status === 'text' && sourceLine && sourceColumn && startByte === undefined
    ? Math.min(sourceColumn - 1, state.result.content.split('\n', 1)[0].length)
    : undefined;
  useEffect(() => { setStartByte(undefined); }, [key]);
  const reference = targetResource(target);
  const referenceId = reference && resourceKey(reference);
  const loadImage = useMemo(() => documentImageLoader(host, sessionId, target, language), [host, sessionId, target, language]);
  const bodyLinks = useConversationBodyLinks(sessionId ? { sessionId, document: { reference,
    path: isReaderFile(target) ? target.canonicalPath ?? (target.kind === 'file' ? target.path : undefined) : undefined,
  } } : null, language, setLocationError, true);
  const openDraftLink: typeof bodyLinks.open = event => {
    if (event.defaultPrevented) return;
    event.preventDefault();
    const href = (event.target as Element).closest('a')?.getAttribute('href') ?? '';
    if (/^https?:\/\//iu.test(href)) return host.openExternalLink(href).catch(reason => setLocationError(String(reason)));
    setLocationError(t(language, 'preview.draftFileOnly'));
  };
  const [watchError, setWatchError] = useState('');
  const [watchReady, setWatchReady] = useState(false);
  const connectionId = useRemoteConnectionId();
  // A watched resource gets a fresh read from the new stream's ready event.
  const fileConnection = reference ? null : connectionId;
  const [watchAttempt, setWatchAttempt] = useState(0);
  useEffect(() => {
    if (!reference || !sessionId) return;
    const controller = new AbortController();
    setWatchReady(false);
    setState({ status: 'loading' });
    setWatchError('');
    // Keep the subscription for the lifetime of the open tab. Its ready event
    // starts the first read after the watch is installed, closing the read/watch gap.
    void host.resources.watchResources(sessionId, [reference], controller.signal, () => {
      setWatchReady(true); setRevision(value => value + 1);
    }, connectionId).catch(error => {
      if (!controller.signal.aborted) {
        setWatchReady(false); setWatchError(String(error));
        setState(current => current.status === 'loading' ? { status: 'error', error: String(error) } : current);
      }
    });
    return () => controller.abort();
  }, [sessionId, referenceId, host, watchAttempt, connectionId]);
  useEffect(() => {
    if (reference && !watchReady) return;
    const controller = new AbortController();
    setState({ status: 'loading' });
    void (async () => {
      if (target.kind !== 'artifact' && isUnpreviewableBinary(path, target.mediaType)) {
        setState({ status: 'unsupported' }); return;
      }
      if (target.kind === 'file') {
        if (!host.readLocalFile) throw new Error('Local file reading requires the desktop Host.');
        const blob = await host.readLocalFile(target.path);
        const result = await selectedFilePreview(path, blob);
        if (!controller.signal.aborted) setState(result);
        return;
      }
      if (!sessionId) throw new Error('conversation_session_required');
      if (target.kind === 'artifact') {
        const a = target.artifact, mime = a.contentType.split(';', 1)[0].trim().toLowerCase();
        const format = mime.startsWith('image/') ? 'image' : documentFormat('', mime);
        if (!format && !mime.startsWith('text/') && mime !== 'application/json') {
          setState({ status: 'unsupported' }); return;
        }
        const blob = await host.readArtifact(sessionId, a.artifactId, controller.signal);
        if (!format) {
          const content = await readDocumentText(blob);
          if (!controller.signal.aborted) setState({ status: 'source', content });
          return;
        }
        if (!controller.signal.aborted) setState({ status: 'document', blob, format });
        return;
      }
      const format = startByte === undefined && sourceLine === undefined ? documentFormat(path, target.mediaType) : null;
      if (startByte === undefined && (target.mediaType?.startsWith('image/') || imageMediaType(path))) {
        const blob = await host.resources.readResourceBlob(sessionId, reference!, 'image', controller.signal);
        if (!controller.signal.aborted) setState({ status: 'document', blob, format: 'image' });
      } else if (format) {
        const blob = await host.resources.readResourceBlob(sessionId, reference!, 'document', controller.signal);
        if (!controller.signal.aborted) setState({ status: 'document', blob, format });
      } else {
        const result = await host.resources.readResourceReference(sessionId, reference!, controller.signal, startByte, sourceLine);
        if (!controller.signal.aborted) setState({ status: 'text', result });
      }
    })().catch((reason) => {
      if (!controller.signal.aborted) setState(isBinaryResourceReadError(reason) ? { status: 'unsupported' } : { status: 'error', error: String(reason) });
    });
    return () => controller.abort();
  // Reselecting the same file may create a new target object; only its resource
  // identity/location or an explicit revision changes the content being read.
  }, [sessionId, key, host, path, startByte, sourceLine, revision, watchReady, fileConnection]);
  useEffect(() => {
    if (scroll.current) scroll.current.scrollTop = sourceLine ? 0 : readViewState(key + ':scroll', 0);
  }, [key, state.status, sourceLine]);
  const resolve = async () => {
    if (target.kind === 'file') return target.path;
    if (target.kind === 'artifact') return target.artifact.logicalPath ?? target.artifact.uri ?? target.artifact.artifactId;
    if (!sessionId) throw new Error('conversation_session_required');
    return (await host.resources.resolveResourceReference(sessionId, reference!)).path;
  };
  const actions = <>
        {(state.status === 'source' || state.status === 'text') && <button
          className="reader-wrap-button" type="button" aria-pressed={wrap}
          onClick={() => { const next = !wrap; setWrap(next); saveViewState(key + ':wrap', next); }}
          title={t(language, 'preview.wrapHint')}
        >{t(language, 'preview.wrap')}</button>}
        <ReaderFileLocation key={key} active={active} language={language} resolve={resolve} copy={host.copyText} />
        {sessionId && target.kind !== 'artifact' && /\.html?$/i.test(path) &&
          <ReaderHtmlActions active={active} canReview={canReview} openBrowser={openBrowser} language={language} resolve={resolve} />}
        <IconButton icon="refresh"
          className="reader-icon-button"
          onClick={() => {
            if (reference) { setWatchReady(false); setWatchAttempt(value => value + 1); }
            else setRevision(value => value + 1);
          }}
          aria-label={t(language, 'preview.readAgain')}
         />
    </>;
  return (
    <>
      {state.status !== 'document' && <div className="document-preview__toolbar document-preview__file-toolbar">
        <div className="document-preview__actions">{actions}</div>
      </div>}
      {state.status !== 'error' && watchError && <p role="alert" className="local-agent__resource-error">{watchError}</p>}
      {locationError && (
        <p role="alert" className="local-agent__resource-error">
          {locationError}
        </p>
      )}
      <div
        ref={scroll}
        data-review-path={path}
        className={`local-agent__resource-body${state.status === 'source' || state.status === 'text' ? ' reader-source-body' : ''}`}
        onScroll={() => {
          if (scroll.current) saveViewState(key + ':scroll', scroll.current.scrollTop);
        }}
      >
        {state.status === 'loading' ? (
          <p>{t(language, 'agent.resource.reading')}</p>
        ) : state.status === 'unsupported' ? (
          <UnsupportedFilePreview key={key} language={language} sessionId={sessionId} resolve={resolve}
            archive={target.kind === 'artifact' ? target.artifact : undefined} />
        ) : state.status === 'error' ? (
          <p role="alert" className="local-agent__resource-error">
            {localizedError(language, state.error)}
          </p>
        ) : state.status === 'source' ? (
          <InterfaceLoadBoundary><Suspense fallback={<p>{t(language, 'agent.resource.reading')}</p>}>
            <SourceFileView viewKey={key} content={state.content} filename={path} wrap={wrap} />
          </Suspense></InterfaceLoadBoundary>
        ) : state.status === 'document' ? (
          <InterfaceLoadBoundary><Suspense fallback={<p>{t(language, 'agent.resource.reading')}</p>}>
            <ReaderImageScope.Provider value={loadImage}><ConversationBodyLinkScope.Provider value={sessionId ? bodyLinks.open : openDraftLink}><DocumentPreview
              sourceView={sourceView}
              readingKey={key}
              active={active}
              location={target.kind === 'workspace' ? target : undefined}
              blob={state.blob}
              format={state.format}
              filename={path}
              language={language}
              actions={actions}
            /></ConversationBodyLinkScope.Provider></ReaderImageScope.Provider>{bodyLinks.selection}
          </Suspense></InterfaceLoadBoundary>
        ) : (
          <>
            {sourceLine && <small>{t(language, 'preview.startLine')} {state.result.startLine}{target.kind === 'workspace' && target.column ? ` · ${t(language, 'preview.column')} ${target.column}` : ''}</small>}
            <InterfaceLoadBoundary><Suspense fallback={<p>{t(language, 'agent.resource.reading')}</p>}>
              <SourceFileView viewKey={key} content={state.result.content} filename={path} startLine={state.result.startLine} column={columnOffset === undefined ? 1 : columnOffset + 1} wrap={wrap} />
            </Suspense></InterfaceLoadBoundary>
            {state.result.truncated && (
              <small>{t(language, 'preview.partial')}</small>
            )}
            {state.result.nextByte !== undefined && (
              <button
                className="settings-button"
                onClick={() => setStartByte(state.result.nextByte)}
              >
                {t(language, 'preview.nextPart')}
              </button>
            )}
          </>
        )}
      </div>
    </>
  );
}

function targetResource(target: ReaderTarget): ResourceReference | undefined {
  if (target.kind === 'resource') return target.resource;
  if (target.kind === 'workspace') return { workspaceId: target.workspaceId, logicalPath: target.logicalPath };
  if (target.kind === 'diff') {
    const { recordId, index } = target.file.changes.at(-1)!;
    return { change: { recordId, index }, logicalPath: '' };
  }
}

function ReaderFileActions({ sessionId, target, language }: {
  sessionId: string | null; target?: ReaderTarget; language: UiLanguage;
}) {
  const host = useConversationHost();
  const [error, setError] = useState('');
  const [expanded, setExpanded] = useState(false);
  const menu = useRef<HTMLDetailsElement>(null);
  const trigger = useRef<HTMLElement>(null);
  const close = () => { if (menu.current) menu.current.open = false; };
  useDismissibleLayer({ open: expanded, roots: [menu], trigger, onDismiss: close });
  const open = async (action: 'code' | 'folder') => {
    const callback = action === 'code' ? host.openFile : host.locatePath;
    if (!sessionId || !target || !callback) return;
    close();
    setError('');
    try {
      const reference = targetResource(target);
      const path = target.kind === 'file' ? target.path : reference ? (await host.resources.resolveResourceReference(sessionId, reference)).path : undefined;
      if (!path) throw new Error('resource_has_no_local_file');
      await callback(path);
    } catch (error) { setError(String(error)); }
  };
  useEffect(() => setError(''), [target]);
  if ((!host.openFile && !host.locatePath) || !sessionId || !target || target.kind === 'browser' || target.kind === 'artifact' || target.kind === 'agent') return null;
  return <div className="reader-file-actions">
      <details className="reader-external-open" ref={menu} data-native-overlay onToggle={event => setExpanded(event.currentTarget.open)}>
        <summary ref={trigger} aria-label={t(language, 'preview.openWith')}>{t(language, 'reader.open')} <AchbitShellIcon name="chevronDown" /></summary>
        <div role="menu">
          {host.openFile && <button role="menuitem" onClick={() => void open('code')}>{t(language, 'preview.openCode')}</button>}
          {host.locatePath && <button role="menuitem" onClick={() => void open('folder')}>{t(language, 'preview.openFolder')}</button>}
        </div>
      </details>
    {error && <p role="alert" className="reader-file-actions__error local-agent__resource-error" data-native-overlay>{error}</p>}
  </div>;
}
