import { UiRegion } from '../../ui-plugins/UiRegion';
import React, { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { normalizeUiLanguage, t } from '../../i18n';
import { hasNativeBrowser } from '../../services/nativeBrowser';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { useSettingsStore } from '../../state/settingsStore';
import { stillLocal } from '../../state/localInputs';
import useAppStatusStore from '../../state/appStatusStore';
import { useHostWatchError } from '../shared/useHostWatchError';
import { usePresentedCommittedContent } from '../../presentation/PresentationRuntime';
import AchbitShellIcon from '../shared/AchbitShellIcon';
import { JumpToLatest } from './JumpToLatest';
import ProjectFolderDialog from '../workspace-open-dialog/ProjectFolderDialog';
import { projectionItems, assistantDraftItems } from './conversationItems';
import { useConversationViewport } from './useConversationViewport';
import { useConversationUpdates, useProfilesUpdated } from './useConversationUpdates';
import { DismissibleError } from './DismissibleError';
import { ProjectQuestions } from '../collaboration/ProjectQuestions';
import { ActiveGraphSession, TeamGraphOutlet } from '../collaboration/TeamGraphRegion';
import { usesProjectQuestionCards } from '../collaboration/projectView';
import { CollaborationControl } from '../collaboration/CollaborationControl';
import { useAgentComposer } from './useAgentComposer';
import { FileChanges, roundChangeActivities } from './FileChanges';
import { useDisplayedConversation } from './ConversationDisplayProvider';
import { useSelectionReview } from './SelectionReview';
import { ConversationComposer } from './ConversationComposer';
import { blockingShells } from './shellProgress';
import { ComposerDecisionPanels } from './ComposerDecisionPanels';
import { isAutomaticApproval, isAutomaticPlanReview } from './composerDecisions';
import { ConversationBodies } from './ConversationBodies';
import { ConversationTranscript } from './ConversationTranscript';
import { PreviewReview } from './PreviewCheckSummary';
import { ConversationLayoutCache } from './conversationVirtualizer';
import { ReaderControls, ResourcePreview, useResourcePreview } from './ResourcePreview';
import { ArtifactLinks, ArtifactShortcuts } from './ArtifactLinks';
import './localAgentPanel.css';
import { AgentNavigationScope, requestAgentOverview } from './agentNavigation';
import { requestReader, type ReaderNavigation } from './readerState';
import { ConversationSurface } from './ConversationSurface';

export interface ConversationReaderLayout {
  visible: boolean;
  expanded: boolean;
  conversationBounds: HTMLElement | null;
}

interface LocalAgentPanelProps {
  mode?: 'panel' | 'workbench';
  headerTarget?: HTMLElement | null;
  onReaderLayoutChange?: (layout: ConversationReaderLayout) => void;
  readerNavigation?: ReaderNavigation;
  whenChatVisible?: React.ReactNode;
  inspectedAttempt?: string;
}

const LocalAgentPanel: React.FC<LocalAgentPanelProps> = ({ mode = 'panel', headerTarget, onReaderLayoutChange, readerNavigation, inspectedAttempt, whenChatVisible }) => {
  const effectiveSettings = useSettingsStore((state) => state.effectiveSettings);
  const showReasoning = effectiveSettings['gui.showReasoning'] === true;
  const language = normalizeUiLanguage(effectiveSettings['workbench.language']);
  const sessionId = useLocalAgentStore((state) => state.sessionId);
  const draftProjectId = useLocalAgentStore((state) => state.draftProjectId);
  const preparedFromProjectId = useLocalAgentStore(state => state.preparedFromProjectId);
  const catalog = useLocalAgentStore((state) => state.catalog);
  const projection = useLocalAgentStore((state) => state.projection);
  const current = projection;
  const content = projection;
  const submissions = useLocalAgentStore(state => state.localInputs);
  const localInputs = useMemo(() => stillLocal(submissions, projection).filter(input => input.sessionId === sessionId),
    [submissions, projection, sessionId]);
  const rememberAnchor = useLocalAgentStore(state => state.rememberReadingAnchor);
  const loading = useLocalAgentStore((state) => state.loading);
  const runtimeReady = useLocalAgentStore((state) => state.runtimeReady);
  const loadingPurpose = useLocalAgentStore((state) => state.loadingPurpose);
  const refresh = useLocalAgentStore((state) => state.refresh);
  const hostReady = useAppStatusStore((state) => state.apiStatus === 'connected');
  const refreshProfiles = useLocalAgentStore((state) => state.refreshProfiles);
  const [uiActionError, setUiActionError] = useState<string | null>(null);
  const conversationLayouts = useRef(new ConversationLayoutCache());
  useEffect(() => setUiActionError(null), [sessionId]);
  const presentation = usePresentedCommittedContent(projection, language);
  const activeSummary = catalog.sessions.find((session) => session.id === sessionId);
  const activeProject = catalog.projects.find((project) => (
    project.id === (activeSummary?.projectId ?? draftProjectId ?? preparedFromProjectId)
  ));
  const storedTitle = activeSummary?.title.trim()
    || (projection && projection.sessionId === sessionId ? projection.display.creationTitle.trim() : '');
  const emptyPreparedChat = preparedFromProjectId && !projection?.run && !projection?.messages.length;
  const initialTitle = t(language, 'agent.session.newTitle');
  const preparedPlaceholder = emptyPreparedChat && [t('zh-CN', 'agent.session.newTitle'), t('en-US', 'agent.session.newTitle')].includes(storedTitle);
  const title = preparedPlaceholder ? '' : storedTitle || (sessionId && !emptyPreparedChat ? initialTitle : '');
  const conversationItems = projectionItems(content);
  const foregroundShells = useMemo(() => current && content && current.sessionId === sessionId ? blockingShells({run: current.run, activities: content.activities}) : [], [sessionId, current, content]);
  const assistantDraft = current?.assistantDraft ?? null;
  const display = useDisplayedConversation();
  const showChangeBar = projection?.run && !display.displaySettledRunIds.has(projection.run.runId)
    && !['failed', 'cancelled', 'indeterminate'].includes(projection.run.status);
  const draftItems = useMemo(
    () => assistantDraftItems(assistantDraft),
    [assistantDraft],
  );
  const assistantDraftLayoutKey = `${assistantDraft?.blocks.map((block) => (
    `${block.kind === 'providerHosted' ? block.outputIndex : block.streamId}:${block.kind}:${block.kind === 'providerHosted'
      ? block.status
      : block.content.length}`
  )).join('|') ?? ''}|${JSON.stringify(assistantDraft?.planPreview ?? null)}`;
  const timelineExtentKey = useMemo(() => content?.timeline.map((item) => (
    item.kind === 'toolGroup' ? `${item.timelineId}:${item.activityIds.length}` : item.timelineId
  )).join('|') ?? '', [content?.timeline]);
  const hasConversationContent = localInputs.length > 0 || conversationItems.length > 0
    || Boolean(assistantDraft)
    || Boolean(projection?.pendingInteraction)
    || Boolean(projection?.pendingApproval)
    || Boolean(projection?.pendingPlan)
    || Boolean(projection?.terminalError);
  useProfilesUpdated(refreshProfiles);
  const updates = useConversationUpdates(refresh, hostReady);
  const watchError = useHostWatchError(updates.error, hostReady);
  const viewport = useConversationViewport({
    sessionId,
    loading,
    projection: content,
    createdAt: activeSummary?.createdAt, rememberAnchor, presentationLayoutKey: presentation.layoutKey,
    assistantDraftLayoutKey,
    localTail: localInputs.at(-1)?.commandId,
    timelineExtentKey,
  });
  const { bodyRef, showJumpToLatest, scrollToLatest } = viewport;
  const [accessoryDock, setAccessoryDock] = useState<HTMLElement | null>(null);
  const composer = useAgentComposer(language, viewport.setLatestFollowMode);
  const review = useSelectionReview(sessionId, language, composer.appendTextReview, setUiActionError);
  const projectQuestions = usesProjectQuestionCards(current);
  const hasQuestionDraft = current?.interactions.some(question => question.status === 'pending');
  const hasUnappliedInput = current?.queuedInputs.some(input => input.status === 'notApplied');
  const automaticApproval = isAutomaticApproval(current?.pendingApproval ?? null, current?.run) ? current!.pendingApproval : null;
  const automaticPlan = isAutomaticPlanReview(current?.pendingPlan ?? null, current?.effectivePermissions) ? current!.pendingPlan : null;
  const automaticReview = automaticApproval || automaticPlan ? <ComposerDecisionPanels language={language} composer={{
    ...composer, pendingApproval: automaticApproval, pendingPlan: automaticPlan, pendingInteraction: null, pendingScopeAddition: null,
  }} /> : null;
  const resourcePreview = useResourcePreview(sessionId, readerNavigation, sessionId ? undefined : composer.conversationKey);
  const readerAvailable = !!sessionId || resourcePreview.tabs.length > 0;
  const activeReader = resourcePreview.tabs.find(tab => tab.id === resourcePreview.activeId)?.target;
  const activeAgent = resourcePreview.visible && activeReader?.kind === 'agent' ? activeReader : null;
  const memberView = resourcePreview.expanded && activeAgent && (activeAgent.agentSessionId || activeAgent.project?.memberId)
    ? JSON.stringify([sessionId, activeAgent.project?.projectId, activeAgent.project?.memberId, activeAgent.agentSessionId]) : null;
  const floatingFor = resourcePreview.pane.displayed === 'expanded'
    ? memberView ?? JSON.stringify([composer.conversationKey]) : null;
  function leaveMember() {
    if (!activeAgent) return;
    if ((activeAgent.returnToConversation || activeAgent.project?.returnToRail) && resourcePreview.activeId) {
      void resourcePreview.closeTab(resourcePreview.activeId);
    } else if (activeAgent.project) {
      requestReader(activeAgent.parentSessionId, { kind: 'agent', parentSessionId: activeAgent.parentSessionId,
        project: { projectId: activeAgent.project.projectId } });
    } else requestAgentOverview(activeAgent.parentSessionId);
  }
  const [readerHeader, setReaderHeader] = useState<HTMLDivElement | null>(null);
  const [conversationBounds, setConversationBounds] = useState<HTMLDivElement | null>(null);
  const [readerTreeWidth, setReaderTreeWidth] = useState(0);
  const readerLayout = { '--reader-width-percent': resourcePreview.width, '--reader-tree-width': `${readerTreeWidth}px` } as React.CSSProperties;
  useLayoutEffect(() => {
    onReaderLayoutChange?.({ visible: resourcePreview.visible, expanded: resourcePreview.expanded, conversationBounds });
  }, [onReaderLayoutChange, resourcePreview.visible, resourcePreview.expanded, conversationBounds]);

  const header = (
      <header key={`header:${sessionId}`} className={`local-agent__header${resourcePreview.pane.displayed ? ' local-agent__header--reading' : ''}${resourcePreview.pane.displayed === 'expanded' ? ' local-agent__header--expanded' : ''}`} style={readerLayout}>
        <UiRegion slot="conversation.header" data={{
          kind: 'conversationHeader', sessionId, title,
          project: activeProject ? { id: activeProject.id, title: activeProject.title } : null,
          reader: { visible: resourcePreview.visible, expanded: resourcePreview.expanded,
            treeVisible: resourcePreview.treeVisible, canOpen: readerAvailable },
        }} debugActions={{
          toggleReader: { unavailableReason: readerAvailable ? null : 'reader_session_required' },
          toggleReaderExpanded: { unavailableReason: resourcePreview.visible ? null : 'reader_not_visible' },
          toggleTree: { unavailableReason: null },
        }} actions={{
          toggleReader: () => { if (readerAvailable) resourcePreview.toggle(); },
          toggleReaderExpanded: () => { if (resourcePreview.visible) resourcePreview.expand(); },
          toggleTree: resourcePreview.toggleTree,
        }} regions={{ heading: <div className="local-agent__header-conversation">
        <div className="local-agent__heading">
          {!headerTarget && <span className="local-agent__heading-mark"><AchbitShellIcon name="session" /></span>}
          {(title || (!headerTarget && activeProject)) && <div>
            {title && <strong>{title}</strong>}
            {!headerTarget && activeProject && <span>{activeProject.title}</span>}
          </div>}
          {mode!=='workbench' && <CollaborationControl language={language} disabled={loading || composer.submitting} />}
        </div>
        </div>, reader: <div className="local-agent__header-preview">
          {resourcePreview.visible && <div className="reader-header-tabs" ref={setReaderHeader} />}
          <div className="local-agent__header-actions">
          <ReaderControls sessionId={sessionId} language={language} preview={resourcePreview} disabled={!readerAvailable} />
          </div>
        </div> }} />
      </header>
  );

  // The transcript still owns following and the action, even if a layout plugin replaces the editor.
  const graphOpen = React.useContext(ActiveGraphSession) === sessionId && !!sessionId;
  const jump = !graphOpen && showJumpToLatest && hasConversationContent && (!resourcePreview.expanded || memberView) &&
    <JumpToLatest language={language} onClick={scrollToLatest}/>;

  return (
    <AgentNavigationScope sessionId={sessionId} activeAgent={activeAgent} onCloseAgent={() => { if (activeAgent) requestAgentOverview(activeAgent.parentSessionId); }} tasks={current?.agentTasks} activities={current?.activities} pendingDecisions={current?.pendingAgentDecisions}><section onContextMenuCapture={review.capture} className={`local-agent local-agent--${mode}${headerTarget ? ' local-agent--external-header' : ''}${graphOpen || hasConversationContent || (sessionId && (loading || !projection)) ? '' : ' local-agent--empty'}${resourcePreview.pane.displayed ? ' local-agent--reading' : ''}${resourcePreview.pane.displayed === 'expanded' ? ' local-agent--expanded' : ''}`} style={readerLayout}>
      {review.layer}
      {headerTarget ? createPortal(header, headerTarget) : header}
      <ConversationSurface floatingFor={floatingFor} title={title || t(language, 'agent.conversation.main')} language={language}
        whenVisible={!graphOpen && whenChatVisible}
        input={composer.textareaRef} leaveMember={memberView ? leaveMember : undefined}
        nativePage={activeReader?.kind === 'browser' && hasNativeBrowser()}
        hasDraft={Boolean(composer.draft || composer.editingMessage)}
        attachmentCount={composer.pendingFilesystemPaths.length + composer.pastedTexts.length + composer.pastedImages.length + composer.recoveredContent.filesystemReferences.length}
        needsReply={Boolean(composer.pendingApproval || composer.pendingPlan || composer.pendingInteraction || composer.pendingScopeAddition
          || (projectQuestions && hasQuestionDraft) || current?.pendingAgentDecisions?.length)}
        modelRequest={composer.modelPanelRequest?.sequence}>
      <div className="local-agent__viewport">
      <ConversationBodies covered={graphOpen} sessionId={sessionId} createdAt={activeSummary?.createdAt} projection={projection} viewport={viewport} draftCommand={localInputs[0]?.commandId}>
        <PreviewReview.Provider value={review.edit}>
          <ConversationTranscript
            layoutCache={conversationLayouts.current}
            displaySettledRunIds={display.displaySettledRunIds}
            onDisplayed={display.onDisplayed}
            showReasoning={showReasoning}
            language={language}
            loading={loading && loadingPurpose === 'session'}
            projection={projection}
            activeProject={activeProject}
            hasConversationContent={hasConversationContent}
            conversationItems={conversationItems}
            localInputs={localInputs}
            draftItems={draftItems}
            presentation={presentation}
            viewport={viewport.reading}
            openWorkspaceResource={resourcePreview.openWorkspaceResource}
            openAttachment={resourcePreview.openAttachment}
            setUiActionError={setUiActionError}
            canEditMessage={composer.canEditMessage}
            onEditMessage={composer.beginMessageEdit}
            unappliedRecovery={hasUnappliedInput ? composer.unappliedRecovery : undefined}
            automaticReview={automaticReview}
            foregroundShells={foregroundShells}
            separatePendingQuestions={projectQuestions}
            foregroundInteractionId={composer.foregroundInteractionId}
            onFocusInteraction={hasQuestionDraft ? composer.focusInteraction : undefined}
            readInteractionDraft={hasQuestionDraft ? composer.readInteractionDraft : undefined}
            onInteractionDraftChange={hasQuestionDraft ? composer.updateInteractionDraft : undefined}
          />
        </PreviewReview.Provider>
        {mode === 'panel' && !!display.artifacts.length && <ArtifactLinks location="conversation" artifacts={display.artifacts} />}
        {mode !== 'panel' && !!display.artifacts.length && <ArtifactShortcuts location="shortcuts"
          title={t(language, 'achbitGui.outputs.title')} artifacts={display.artifacts} />}
      </ConversationBodies>
      {sessionId && <TeamGraphOutlet sessionId={sessionId}/>}
      {jump && (accessoryDock?.isConnected ? createPortal(jump, accessoryDock) : jump)}
      </div>

      {watchError && <DismissibleError language={language} onDismiss={updates.dismiss}>{watchError}
        <button type="button" onClick={updates.retry}>{t(language, 'achbitGui.statusAction.retry')}</button>
      </DismissibleError>}
      <ConversationComposer key={`composer:${sessionId}`}
        projectQuestions={projectQuestions && current && <ProjectQuestions key={current.sessionId} source={current} language={language}
          drafts={{read:composer.readInteractionDraft,write:composer.updateInteractionDraft}}/>}
        showChildDecisions={hostReady && current?.sessionId === sessionId}
        foregroundShells={foregroundShells}
        conversationBodyRef={bodyRef} onAccessoryDock={setAccessoryDock}
        readerExpanded={resourcePreview.pane.displayed !== null} floating={floatingFor !== null}
        inspection={activeAgent?.agentSessionId ?? activeAgent?.project?.memberId ?? activeAgent?.project?.attempt?.attemptId ?? inspectedAttempt}
        onEditTextReview={review.edit}
        onEditBrowserReview={resourcePreview.editBrowserReview}
        onOpenAttachment={async (...args) => {
          try { setUiActionError(null); await resourcePreview.openAttachment(...args); }
          catch (reason) { setUiActionError(reason instanceof Error ? reason.message : String(reason)); }
        }}
        changeBar={showChangeBar && <FileChanges key={`${sessionId}:${projection.run!.runId}`} activities={roundChangeActivities(projection, projection.run!.runId)}
          compact onScrollPastList={viewport.scrollFromAccessory} />}
        language={language}
        composer={composer}
        uiActionError={uiActionError}
        onDismissUiActionError={() => setUiActionError(null)}
      />
      </ConversationSurface>
      <ResourcePreview key={`reader:${sessionId}`} ready={runtimeReady} language={language} preview={resourcePreview} tabsTarget={readerHeader} onReview={composer.appendBrowserReview}
        onTreeWidthChange={setReaderTreeWidth}
        onAttach={async selections => {
          if (useLocalAgentStore.getState().sessionId !== sessionId) throw new Error('conversation_session_changed');
          await composer.selectMessageAttachments(selections);
        }} />
      {onReaderLayoutChange && <div ref={setConversationBounds} className="local-agent__conversation-overlay-bounds" aria-hidden="true" />}
      {composer.attachmentDialogOpen && (
        <ProjectFolderDialog key={`attachments:${sessionId}`}
          language={language}
          selectionMode="messageAttachment"
            onSelectMany={paths => void composer.selectMessageAttachments(paths)}
          onCancel={() => composer.setAttachmentDialogOpen(false)}
          onSelect={(absolutePath, type) => {
            void composer.selectMessageAttachments([{ path: absolutePath, kind: type }]);
          }}
        />
      )}
    </section></AgentNavigationScope>
  );
};

export default LocalAgentPanel;
