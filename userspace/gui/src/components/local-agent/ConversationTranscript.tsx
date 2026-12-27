import { consumeMessageAnchor, openConversationMessage, useMessageAnchor } from '../../achbit-gui/openConversationMessage';
import { branchConversation } from '../../services/localAgentApi';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import { artifactLinkId, parseLocalTarget, type SourcePosition } from './resourceLinks';
import { workspaceResourceLink } from './documentResources';
import { FileLocationMenu } from './FileLocationMenu';
import { ConversationBodyLinkScope, useConversationBodyLinks } from './useConversationBodyLinks';
import React, { useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { MessageFeedback, SessionProjection } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import { useConversationHost } from './ConversationHost';
import { useLocalAgentStore } from '../../state/localAgentStore';
import type { PresentedCommittedContent } from '../../presentation/PresentationRuntime';
import { useAutoDismiss } from '../shared/useAutoDismiss';
import { FileChanges, roundChangeActivities } from './FileChanges';
import { ReasoningDetails, useReasoningHistory } from './ReasoningDetails';
import { PlanPreviewCard } from './PlanPreviewCard';
import ProviderStageStatus from './ProviderStageStatus';
import { ConversationProcessToggle } from './ConversationProcess';
import { SourceReferences } from './SourceReferences';
import { MarkdownReading } from './MarkdownReading';
import { BufferedMarkdown, MarkdownContent } from './BufferedMarkdown';
import PlanCard from './PlanCard';
import { ToolActivityGroup } from './ToolActivityDetails';
import type { BlockingShell } from './shellProgress';
import { openingRows } from './openingRows';
import type { LocalInput } from '../../state/localInputs';
import { appendLocalInputs, rowMountKey, conversationRounds, projectionItems, isConversationProcessRow, type ProjectionItem, type AssistantDraftItem, type ConversationRow, type ConversationRound } from './conversationItems';
import type { ConversationViewport } from './useConversationViewport';
import { ConversationNavigation } from './ConversationNavigation';
import { ReadingBodyActive } from './ConversationBodies';
import { useConversationSessionId } from './ConversationSessionScope';
import { conversationNavigation } from './conversationWindow';
import { ConversationLayoutCache, ConversationVirtualizer } from './conversationVirtualizer';
import { ConversationVirtualRow } from './ConversationVirtualRow';
import { MessageActions } from './MessageActions';
import { HistoryReferences, historyByRun } from './HistoryReferences';
import { MessageAttachments } from './MessageAttachments';
import { retainedAttachment } from './attachmentPreview';
import type { OpenAttachment } from './fileOpening';
import { RunFailureDetails, StoppedRunStatus, providerRetryAttempt, ProviderRetryStatus } from './RunFailureDetails';
import { UiEventStack } from './UiEventStack';
import { InteractionCard } from './InteractionCard';
import { UnappliedInputs, type UnappliedRecovery } from './UnappliedInputs';
import { messageDisplayText } from './interactionPresentation';
import { isAutomaticApproval, selectPendingApproval } from './composerDecisions';
import { PreviewArtifactsScope } from './InteractivePreview';
import { RichContentScope } from './RichContentIdentity';
import { InteractionReplyQuote } from './InteractionReplyQuote';
export { InteractionReplyQuote } from './InteractionReplyQuote';

// Session switching preserves message objects. Bind their operations once per visible state.
const TranscriptMessageActions = React.memo(function TranscriptMessageActions({ message, onCopy, onFeedback, onEdit, ...state }:
  Omit<React.ComponentProps<typeof MessageActions>, 'onCopy' | 'onFeedback' | 'onEdit'> & {
    onCopy(message: SessionProjection['messages'][number]): void;
    onFeedback(messageId: string, feedback: MessageFeedback | null): void;
    onEdit(message: SessionProjection['messages'][number]): void;
  }) {
  return <MessageActions {...state} message={message} onCopy={() => onCopy(message)}
    onFeedback={feedback => onFeedback(message.messageId, feedback)} onEdit={() => onEdit(message)} />;
});

const noLocalInputs: LocalInput[] = [];

interface ConversationTranscriptProps {
  layoutCache: ConversationLayoutCache;
  language: UiLanguage;
  loading: boolean;
  showReasoning?: boolean;
  automaticReview?: React.ReactNode;
  foregroundShells?: readonly BlockingShell[];
  separatePendingQuestions?: boolean;
  foregroundInteractionId?: string | null;
  onFocusInteraction?: () => void;
  readInteractionDraft?: (interactionId: string) => string;
  onInteractionDraftChange?: (interactionId: string, text: string) => void;
  displaySettledRunIds: Set<string>;
  onDisplayed(identity: string, text: string): void;
  projection: SessionProjection | null;
  activeProject: { title: string } | undefined;
  hasConversationContent: boolean;
  conversationItems: ProjectionItem[];
  localInputs?: LocalInput[];
  draftItems: AssistantDraftItem[];
  presentation: PresentedCommittedContent;
  viewport: ConversationViewport['reading'];
  openAttachment: OpenAttachment;
  openWorkspaceResource: (workspaceId: string, logicalPath: string, position?: SourcePosition) => Promise<void>;
  setUiActionError: React.Dispatch<React.SetStateAction<string | null>>;
  unappliedRecovery?: UnappliedRecovery;
  canEditMessage?: boolean;
  onEditMessage?: (message: SessionProjection['messages'][number], restored?: SessionProjection) => void;
}

export const ConversationTranscript = React.memo(function ConversationTranscript({
  layoutCache,
  language,
  showReasoning = false,
  automaticReview,
  foregroundShells = [],
  separatePendingQuestions,
  foregroundInteractionId,
  onFocusInteraction,
  readInteractionDraft,
  onInteractionDraftChange,
  displaySettledRunIds,
  onDisplayed,
  loading,
  projection,
  activeProject,
  hasConversationContent,
  conversationItems,
  localInputs = noLocalInputs,
  draftItems,
  presentation,
  viewport,
  openWorkspaceResource, openAttachment,
  setUiActionError,
  canEditMessage = false,
  unappliedRecovery,
  onEditMessage,
}: ConversationTranscriptProps) {
  const active = useContext(ReadingBodyActive);
  const host = useConversationHost();
  const content = projection;
  const runView = projection;
  const sourceChats = useMemo(() => historyByRun(projection?.activities ?? []), [projection?.activities]);
  const sessionKey = projection?.sessionId ?? '';
  const referencesIdentity = useUiOwner('conversation.references', undefined, { sessionId: sessionKey });
  const { transcriptRef, messageEndRef, setLatestFollowMode } = viewport;
  const previewScope = useMemo(() => projection && ({
    sessionId: projection.sessionId, artifacts: projection.artifacts,
    anchorPreview(node: HTMLElement, focusOffset?: number) {
      const body = viewport.bodyRef.current, key = node.dataset.conversationDisclosure;
      if (!body || !key || !body.contains(node)) return;
      // A long collapse can clamp native scrollTop to the end before layout observers run.
      viewport.anchors.invalidate();
      viewport.scrollToAnchor(key, focusOffset === undefined
        ? node.getBoundingClientRect().top - body.getBoundingClientRect().top
        : body.clientHeight * 0.4 - focusOffset);
    },
  }), [projection?.sessionId, projection?.artifacts, viewport.bodyRef, viewport.anchors, viewport.scrollToAnchor]);
  const onPlanToggle = (card: HTMLElement, expanded: boolean) => {
    const body = viewport.bodyRef.current;
    if (body && !expanded) {
      // Bring the summary back into view before removing the long document.
      const cardTop = body.scrollTop + card.getBoundingClientRect().top - body.getBoundingClientRect().top;
      body.scrollTop = Math.min(body.scrollTop, Math.max(0, cardTop));
    }
    setLatestFollowMode(false);
  };
  const selectedSession = useConversationSessionId();
  const assistantDraft = runView?.assistantDraft ?? null;
  const { index: history, loadEarlier } = useReasoningHistory(showReasoning && active ? content?.sessionId : undefined,
    showReasoning ? content?.timeline?.at(-1)?.timelineId : undefined, assistantDraft?.turnId, runView?.run?.status);
  const submitting = useLocalAgentStore(state => state.sessionId === sessionKey && state.submitting);
  const welcomeIndex = useLocalAgentStore((state) => state.welcomeIndex);
  const welcomeSuffix = welcomeIndex === 0 ? '' : `.${welcomeIndex}`;
  const setMessageFeedback = useLocalAgentStore((state) => state.setMessageFeedback);
  const [copyFeedback, setCopyFeedback] = useState<{ messageId: string } | null>(null);
  const copiedMessageId = copyFeedback?.messageId ?? null;
  useAutoDismiss(copyFeedback, () => setCopyFeedback(null), 1500);
  const [pathMenu, setPathMenu] = useState<{ href: string; path: string; x: number; y: number } | null>(null);
  const pathTriggerRef = useRef<HTMLAnchorElement>(null);
  const bodyLinks = useConversationBodyLinks(active ? projection : null, language, setUiActionError, true);
  const activeId = active ? sessionKey : null;
  const currentSessionRef = useRef({ sessionId: activeId });
  if (currentSessionRef.current.sessionId !== activeId) currentSessionRef.current = { sessionId: activeId };
  useLayoutEffect(() => {
    setCopyFeedback(null);
    setPathMenu(null);
  }, [activeId]);
  const committedProviderContent = (identity: string | undefined, content: string, committed: React.ReactNode): React.ReactNode => {
    if (!identity) throw new Error('conversation_timeline_stream_missing');
    // Custom presentation renderers retain their output; the builtin Markdown keeps its stream node.
    if (!React.isValidElement(committed) || committed.type !== MarkdownContent) return <CommittedPresentation identity={identity} text={content} onDisplayed={onDisplayed}>{committed}</CommittedPresentation>;
    return <BufferedMarkdown active={active} text={content} streamIdentity={identity} streaming={false} onDisplayed={onDisplayed} />;
  };

  const copyMessage = useCallback(async (messageId: string, content: string) => {
    const requestedView = currentSessionRef.current;
    try {
      await host.copyText(content);
      if (currentSessionRef.current !== requestedView) return;
      setCopyFeedback({ messageId });
      setUiActionError(null);
    } catch (copyError) {
      if (currentSessionRef.current !== requestedView) return;
      setUiActionError(copyError instanceof Error ? copyError.message : String(copyError));
    }
  }, [host, setUiActionError]);

  const copyVisibleMessage = useCallback((message: SessionProjection['messages'][number]) => {
    void copyMessage(message.messageId, messageDisplayText(message, content?.interactions ?? []));
  }, [copyMessage, content?.interactions]);

  const editAction = useRef(onEditMessage);
  useLayoutEffect(() => { editAction.current = onEditMessage; }, [onEditMessage]);
  const editMessage = useCallback((message: SessionProjection['messages'][number]) => editAction.current?.(message), []);

  const updateMessageFeedback = useCallback(async (
    messageId: string,
    feedback: MessageFeedback | null,
  ) => {
    const requestedView = currentSessionRef.current;
    try {
      await setMessageFeedback(messageId, feedback);
      if (currentSessionRef.current !== requestedView) return;
      setUiActionError(null);
    } catch (feedbackError) {
      if (currentSessionRef.current !== requestedView) return;
      setUiActionError(feedbackError instanceof Error
        ? feedbackError.message
        : String(feedbackError));
    }
  }, [setMessageFeedback, setUiActionError]);

  const createBranch = useCallback(async (messageId: string) => {
    const requestedView = currentSessionRef.current;
    try {
      const created = await branchConversation(sessionKey, messageId);
      await useLocalAgentStore.getState().refreshCatalog();
      if (currentSessionRef.current !== requestedView || useLocalAgentStore.getState().sessionId !== sessionKey) return;
      setUiActionError(null);
      openConversationMessage(created.sessionId);
    } catch (error) {
      if (currentSessionRef.current === requestedView) setUiActionError(error instanceof Error ? error.message : String(error));
    }
  }, [sessionKey, setUiActionError]);

  const renderItem = (item: Exclude<ProjectionItem, { type: 'toolGroup' }>): React.ReactNode => item.type === 'reasoning' ? (
    <ReasoningDetails sessionId={sessionKey} requestId={item.value.spans[0]!.requestId} spans={item.value.spans} />
  ) : item.type === 'message' ? (
        <article
          data-message-id={item.value.messageId}
          className={`local-agent__message local-agent__message--${item.value.role}${item.value.replyToInteraction ? ' local-agent__message--answer' : ''}`}
        >
          <div className="local-agent__message-content">
            {item.value.publicationKind && <small>{t(language, `collaboration.publication.${item.value.publicationKind}`)}</small>}
            {item.value.branchOrigin?.question && <blockquote>{item.value.branchOrigin.question}</blockquote>}
            {item.value.replyToInteraction && <InteractionReplyQuote sessionId={sessionKey} interactionId={item.value.replyToInteraction.interactionId}
              prompt={item.value.replyToInteraction.prompt} language={language} onToggle={viewport.anchorDisclosure} />}
            {(item.value.content.trim() || item.value.replyToInteraction) && (
              <div className="local-agent__message-text">
                {item.value.role === 'assistant'
                  ? committedProviderContent(
                      item.streamId,
                      item.value.displayContent ?? item.value.content,
                      presentation.content(`message:${item.value.messageId}:content`),
                    )
                  : item.value.replyToInteraction || item.value.branchOrigin?.choice ? <MarkdownContent>{messageDisplayText(item.value, content?.interactions ?? [])}</MarkdownContent>
                  : presentation.content(`message:${item.value.messageId}:content`)}
              </div>
            )}
            <SourceReferences references={item.value.sourceReferences} language={language} />
            {item.value.filesystemReferences.length > 0 && (
              <MessageAttachments sessionId={sessionKey} references={item.value.filesystemReferences} language={language}
                identity={reference => referencesIdentity.action('open', 'click', { messageId: item.value.messageId, referenceId: reference.referenceId })}
                onOpen={ref => openAttachment(retainedAttachment(sessionKey, ref), ref.kind, ref.mediaType,
                  viewport.followingLatest ? () => setLatestFollowMode(false) : undefined)} onError={setUiActionError} />
            )}
          </div>
          {(item.value.role === 'assistant' || item.value.role === 'user') && (
            <TranscriptMessageActions sessionId={sessionKey} message={item.value} language={language} copied={copiedMessageId === item.value.messageId}
              busy={item.value.role === 'assistant' && submitting}
              canEdit={item.value.role === 'user' && !item.value.runId && canEditMessage} onCopy={copyVisibleMessage}
              history={active && item.value.role === 'assistant' && sourceChats.has(item.value.runId)
                ? <HistoryReferences sources={sourceChats.get(item.value.runId)!} language={language} /> : undefined}
              onBranch={projection?.agentContext || !sessionKey ? undefined : createBranch}
              onFeedback={updateMessageFeedback} onEdit={editMessage} />
          )}
        </article>
      ) : item.type === 'narrative' ? (
        <article className="local-agent__narrative">
          <div>
            {committedProviderContent(
              item.streamId,
              item.value.displayContent ?? item.value.content,
              presentation.content(`narrative:${item.value.narrativeId}`),
            )}
            <SourceReferences references={item.value.sourceReferences} language={language} />
          </div>
        </article>
      ) : item.type === 'plan' ? (
        <PlanCard
          key={`plan:${item.value.planId}:${item.value.revision}`}
          plan={item.value}
          previousPlan={content?.plans.find((plan) => plan.planId === item.value.planId && plan.revision === item.value.revision - 1)}
          workspaceBindings={content?.workspaceBindings}
          active={samePlanReference(projection?.activePlanRef, item.value)}
          language={language}
          onToggle={onPlanToggle}
        />
      ) : separatePendingQuestions && item.value.status==='pending' && item.value.runId===projection?.run?.runId ? null : (
        <InteractionCard interaction={item.value} language={language}
          answerInComposer={item.value.interactionId === foregroundInteractionId}
          onFocusComposer={onFocusInteraction} draft={readInteractionDraft?.(item.value.interactionId)}
          onDraftChange={onInteractionDraftChange} />
      );
  const renderDraft = (item: Exclude<AssistantDraftItem, { type: 'providerHostedGroup' }>): React.ReactNode => item.type === 'text' ? (
        <article
          className={item.block.kind === 'narrative'
            ? 'local-agent__narrative local-agent__narrative--draft'
            : 'local-agent__message local-agent__message--assistant local-agent__message--draft'}
        >
          <div className={item.block.kind === 'narrative'
            ? undefined
            : 'local-agent__message-content'}
          >
            {item.block.kind === 'narrative' ? <BufferedMarkdown active={active}
              text={item.block.displayContent ?? item.block.content} streamIdentity={item.block.streamId} />
              : <div className="local-agent__message-text"><BufferedMarkdown active={active}
                text={item.block.displayContent ?? item.block.content} streamIdentity={item.block.streamId} /></div>}
          </div>
        </article>
      ) : <PlanPreviewCard preview={item.value} key={item.key} language={language} onToggle={onPlanToggle} />;
  const renderRow = ({ item, draft, local }: ConversationRow) => {
    if (local) return <article data-local-command={local.commandId} className="local-agent__message local-agent__message--user">
      <div className="local-agent__message-content">
        {local.text.trim() && <div className="local-agent__message-text"><div className="conversation-plain">{local.text}</div></div>}
        {!!local.attachmentNames.length && <div className="local-agent__message-attachments">
          {local.attachmentNames.map((name, i) => <span key={i}>{name}</span>)}
        </div>}
      </div>
      <div className="local-agent__message-actions" aria-hidden="true" />
    </article>;
    if (item?.type === 'toolGroup' || draft?.type === 'providerHostedGroup') {
      const group = item?.type === 'toolGroup' ? item : undefined;
      // The matching live decision has its own card. Show its record here only after handoff.
      const approval = selectPendingApproval(runView);
      const activities = group?.values ?? [];
      const visible = approval ? activities.filter(a => a.runId !== approval.runId || a.callId !== approval.callId
        || (a.kind !== 'approval' && a.kind !== 'tool') || !['waiting','requested','active'].includes(a.status)) : activities;
      if (!visible.length && !draft) return null;
      return <ToolActivityGroup run={runView?.run}
        activities={visible} foregroundShells={foregroundShells} hostedKeys={group?.hostedKeys} batchConflicts={group?.batchConflicts}
        hostedDraft={draft?.type === 'providerHostedGroup' ? draft : undefined} artifacts={content?.artifacts}
        pendingApprovals={runView?.pendingApprovals} pendingApproval={runView?.pendingApproval} reviewingApproval={isAutomaticApproval(runView?.pendingApproval ?? null, projection?.run)}
        language={language} onExpand={node => node ? viewport.anchorDisclosure(node) : setLatestFollowMode(false)}
        onOpenWorkspaceResource={openWorkspaceResource} />;
    }
    return item ? renderItem(item) : renderDraft(draft!);
  };
  const currentActivity = assistantDraft?.runId === runView?.run?.runId ? assistantDraft?.activity : undefined;
  const toolPending = !!content?.activities.some(activity => activity.runId === runView?.run?.runId
    && activity.kind === 'tool' && !activity.notExecuted && ['requested', 'active', 'waiting'].includes(activity.status));
  const providerStatus = <>
      {automaticReview}
      {runView && providerRetryAttempt(runView, currentActivity) !== null
        ? <ProviderRetryStatus projection={runView} language={language} activity={currentActivity} />
        : runView?.run && runView.run.status !== 'completed'
          && !(automaticReview && (currentActivity?.purpose === 'approvalReview' || !currentActivity))
          && !(runView.pendingApproval && runView.run.status === 'waiting' && runView.run.waitingReason === 'approval')
          && !((toolPending || foregroundShells.length) && !currentActivity && runView.run.status === 'running') && (
        <ProviderStageStatus run={runView.run} language={language}
          reasoning={showReasoning && assistantDraft ? { sessionId: runView.sessionId, requestId: assistantDraft.turnId } : undefined}
          key={`${runView.run.runId}:${assistantDraft?.turnId ?? 'idle'}`}
          activity={currentActivity}
          toolPending={toolPending} />
      )}
</>;
  const items = useMemo(() => {
    if (!history?.spans.length || !content) return conversationItems;
    // The live disclosure already owns this turn until the draft hands off to history.
    return projectionItems(content, history.spans.filter(span => span.requestId !== assistantDraft?.turnId || span.runId !== assistantDraft.runId));
  }, [conversationItems, content, history?.spans, assistantDraft?.runId, assistantDraft?.turnId]);
  const committedRounds = useMemo(() => conversationRounds(items, draftItems, runView?.run?.runId), [items, draftItems, runView?.run?.runId]);
  const rounds = useMemo(() => appendLocalInputs(committedRounds, active ? localInputs : noLocalInputs), [committedRounds, active, localInputs]);
  useEffect(() => {
    const observe = globalThis.window?.__ACHBIT_DEBUG_UI__?.observe;
    if (!observe || !active || !localInputs.length) return;
    const mounted = new Set([...transcriptRef.current?.querySelectorAll<HTMLElement>('[data-local-command]') ?? []].map(node => node.dataset.localCommand));
    for (const input of localInputs) if (mounted.has(input.commandId)) observe('conversation.composer', 'send.feedback-dom', {
      sessionId: input.sessionId, submissionId: input.submissionId, commandId: input.commandId, phase: 'local',
    });
  }, [active, localInputs, transcriptRef]);
  const timingsByRun = useMemo(() => {
    const timings = new Map<string, NonNullable<SessionProjection['runTimings']>[number]>();
    for (const timing of content?.runTimings ?? []) {
      if (!timings.has(timing.runId)) timings.set(timing.runId, timing);
    }
    return timings;
  }, [content?.runTimings]);
  const preservePosition = useRef(viewport.preserveReadingPosition);
  useLayoutEffect(() => { preservePosition.current = viewport.preserveReadingPosition; }, [viewport.preserveReadingPosition]);
  const virtualizer = useMemo(() => new ConversationVirtualizer(layoutCache.session(sessionKey), () => preservePosition.current()), [layoutCache, sessionKey]);
  const navigation = useMemo(() => conversationNavigation(committedRounds, projection?.interactions), [committedRounds, projection?.interactions]);
  const latestUserRow = navigation.at(-1)?.key;
  const requestedAnchor = useMessageAnchor(sessionKey);
  const requestedRow = useMemo(() => {
    if (requestedAnchor) for (const round of committedRounds) {
      const row = round.rows.find(candidate => candidate.item?.type === 'message'
        && candidate.item.value.messageId === requestedAnchor.messageId);
      if (row) return row.key;
    }
  }, [committedRounds, requestedAnchor]);
  const rowKey = requestedRow ?? viewport.openingAnchor ?? committedRounds.at(-1)?.rows.at(-1)?.key;
  const markdownReading = useMemo(() => ({ rowKey, beforeLayout: active ? viewport.beforeHistoryLayout : undefined }),
    [rowKey, active, viewport.beforeHistoryLayout]);
  useEffect(() => {
    if (!active || loading || !requestedAnchor || !projection) return;
    const frame = window.requestAnimationFrame(() => {
      if (useLocalAgentStore.getState().sessionId !== sessionKey) return;
      if (requestedRow) viewport.scrollToAnchor(requestedRow);
      else setUiActionError(t(language, 'agent.message.unavailable'));
      consumeMessageAnchor(requestedAnchor);
    });
    return () => window.cancelAnimationFrame(frame);
  }, [active, loading, requestedAnchor, projection, requestedRow, sessionKey, viewport, language, setUiActionError]);
  useEffect(() => {
    const diagnostics = globalThis.window?.__ACHBIT_DEBUG_UI__;
    const body = viewport.bodyRef.current;
    if (!diagnostics?.observe || !active || !body || !latestUserRow) return;
    const row = viewport.anchors.read(body).byKey.get(latestUserRow);
    const article = row?.querySelector<HTMLElement>('article[data-message-id]');
    if (!row || !article) return;
    const view = body.getBoundingClientRect();
    const content = article.getBoundingClientRect();
    diagnostics.observe('conversation.transcript', 'reading.latest-user-dom', {
      sessionId: sessionKey, messageId: article.dataset.messageId, rowKey: latestUserRow, sequence: Number(row.dataset.transcriptSequence),
      inViewport: content.height > 0 && content.bottom > view.top && content.top < view.bottom,
      documentVisible: document.visibilityState === 'visible',
    });
  }, [active, latestUserRow, sessionKey, viewport.anchors, viewport.bodyRef]);
  const eagerRows = useMemo(() => openingRows(rounds, viewport.openingAnchor), [rounds, viewport.openingAnchor]);
  // The scroll body belongs to a parent host node; its ref is attached after
  // child layout effects on a fresh mount (including cached session switches).
  useEffect(() => {
    if (!active) return;
    if (viewport.bodyRef.current) virtualizer.connect(viewport.bodyRef.current);
    return () => virtualizer.disconnect();
  }, [active, virtualizer, viewport.bodyRef]);

  const renderRound = (round: ConversationRound, eager = eagerRows) => {
    const current = runView?.run?.runId === round.runId;
    const displaySettled = displaySettledRunIds.has(round.runId);
    const terminal = current && ['failed', 'cancelled', 'indeterminate'].includes(runView!.run!.status);
    // Fold finished work when the final answer starts. Keep settlement, actions
    // and the display acknowledgement tied to the actual end of the run.
    const answering = current && !displaySettled && !runView?.pendingApproval
      && !foregroundShells.length && !toolPending && (
        (runView?.run?.status === 'running' && round.rows.some(row =>
          row.draft?.type === 'text' && row.draft.block.kind === 'finalMessage' && Boolean(row.draft.block.content)))
        || (runView?.run?.status === 'completed' && round.rows.some(row =>
          row.item?.type === 'message' && row.item.value.role === 'assistant')));
    const timing = timingsByRun.get(round.runId);
    const rows: React.ComponentProps<typeof ConversationRoundView>['rows'] = round.rows.map((row) => ({
      key: row.key, mountKey: rowMountKey(row), transient: !!row.local, sequence: row.item?.sequence,
      process: isConversationProcessRow(row),
      required: row.item?.type === 'plan' && samePlanReference(runView?.pendingPlan, row.item.value)
        || row.item?.type === 'interaction' && row.item.value.status === 'pending',
      live: Boolean(row.draft) || (current && !displaySettled && row.item?.type === 'message' && row.item.value.role === 'assistant'),
      content: () => <RichContentScope.Provider value={row.item?.type === 'message' || row.item?.type === 'narrative' || row.draft?.type === 'text'
        ? { sessionId: sessionKey, rowKey: row.key, contentKey: 'body' } : null}>{renderRow(row)}</RichContentScope.Provider>,
    }));
    // Recovery, cleanup and cancellation have one persistent status below the transcript.
    if (current && !displaySettled && (runView?.run?.status === 'running' || runView?.run?.status === 'waiting')) {
      rows.push({ key: `${round.key}:provider-status`, sequence: undefined, process: !answering, required: false, live: true, content: () => providerStatus });
    }
    const changeActivities = displaySettled || terminal
      ? roundChangeActivities(content, round.runId)
      : [];
    return <ConversationRoundView sessionId={sessionKey} language={language} key={round.runId ? JSON.stringify(['run', round.key]) : rowMountKey(round.rows[0]!)} roundKey={round.key} virtualizer={virtualizer} eagerRows={eager}
      displaySettled={displaySettled || answering} timing={timing} onToggleProcess={viewport.anchorDisclosure} rows={rows}
      eagerFooter={(current && !viewport.openingAnchor && round === rounds.at(-1)) || eager.has(`${round.key}:file-changes`)}>
      {changeActivities.some(activity => activity.tool?.fileChanges?.length) ? <FileChanges activities={changeActivities}
        onRevealFile={(target, end) => viewport.revealReadingTarget(target, end && round === rounds.at(-1))} /> : null}
    </ConversationRoundView>;
  };

  return (
    <ConversationBodyLinkScope.Provider value={bodyLinks.open}><PreviewArtifactsScope.Provider value={previewScope}>
    {bodyLinks.selection}
    {active && <ConversationNavigation key={sessionKey} sessionId={sessionKey} entries={navigation} viewport={viewport} language={language}
      onNavigate={entry => viewport.scrollToAnchor(entry.key)} />}
    <div
      ref={active ? transcriptRef : undefined}
      className="local-agent__transcript"
      onClick={bodyLinks.open}
      onAuxClick={bodyLinks.open}
      onContextMenu={(event) => {
        if (event.defaultPrevented || !active) return;
        const anchor = event.target instanceof Element ? event.target.closest<HTMLAnchorElement>('a[href], a[data-artifact-link]') : null;
        if (!anchor || !event.currentTarget.contains(anchor)) return;
        const href = anchor.getAttribute('data-artifact-link') ?? anchor.getAttribute('href') ?? '';
        const artifactId = artifactLinkId(href);
        const artifact = artifactId && projection?.artifacts.find(item => item.sessionId === sessionKey && item.artifactId === artifactId);
        const path = parseLocalTarget(href)?.path ?? workspaceResourceLink(href)?.logicalPath
          ?? (artifact && artifact.workspaceId && artifact.logicalPath);
        if (!path) return;
        event.preventDefault();
        pathTriggerRef.current = anchor;
        const rect = anchor.getBoundingClientRect();
        setPathMenu({ href, path, x: event.clientX || rect.left, y: event.clientY || rect.bottom });
      }}
    >
      {pathMenu && <FileLocationMenu x={pathMenu.x} y={pathMenu.y} anchor={pathTriggerRef}
        locate={host.locatePath ? () => void bodyLinks.showInFolder(pathMenu.href) : undefined}
        copy={() => {
          const requestedView = currentSessionRef.current;
          void host.copyText(pathMenu.path).catch((reason) => { if (currentSessionRef.current === requestedView) setUiActionError(String(reason)); });
        }} close={() => setPathMenu(null)} />}
      {loading && !content && <div role="status" className="local-agent__empty">{t(language, 'agent.chat.opening')}</div>}
      {!hasConversationContent && !loading && (!selectedSession || content) && (
        <div className="local-agent__empty local-agent__empty--welcome">
          <strong>
            {activeProject
              ? t(language, `agent.chat.welcomeProject${welcomeSuffix}`, { project: activeProject.title })
              : t(language, `agent.chat.welcomeDefault${welcomeSuffix}`)}
          </strong>
        </div>
      )}
      {history?.error && <p role="alert">{history.error}</p>}
      {history?.earlier && <button type="button" onClick={loadEarlier}>{t(language, 'agent.reasoning.earlier')}</button>}
      <MarkdownReading.Provider value={markdownReading}>
        {rounds.map(round => renderRound(round))}
      </MarkdownReading.Provider>
      {content && <UiEventStack sessionId={content.sessionId} language={language} />}
      {runView && <StoppedRunStatus projection={runView} language={language} onError={setUiActionError} />}
      {runView && <RunFailureDetails key={runView.run?.runId} projection={runView} language={language} onError={setUiActionError} />}
      {active && runView && <UnappliedInputs key={`unapplied:${runView.sessionId}`} sessionId={runView.sessionId} inputs={runView.queuedInputs} language={language} recovery={unappliedRecovery}
        copiedId={copiedMessageId} onCopy={(id, text) => void copyMessage(id, text)}
        onOpenReference={reference => { void openAttachment(retainedAttachment(runView.sessionId, reference), reference.kind, reference.mediaType).catch(reason => setUiActionError(String(reason))); }} />}
      <div ref={active ? messageEndRef : undefined} />
    </div>
    </PreviewArtifactsScope.Provider></ConversationBodyLinkScope.Provider>
  );
});

function samePlanReference(
  reference: { planId: string; revision: number } | null | undefined,
  plan: { planId: string; revision: number },
): boolean {
  return reference?.planId === plan.planId && reference.revision === plan.revision;
}

function ConversationRoundView({ sessionId, language, roundKey, virtualizer, eagerRows, eagerFooter, displaySettled, timing, onToggleProcess, rows, children }: {
  sessionId: string; language: UiLanguage; roundKey: string; virtualizer: ConversationVirtualizer; eagerRows: Set<string>;
  eagerFooter: boolean; displaySettled: boolean; onToggleProcess(node: HTMLElement): void;
  timing: NonNullable<SessionProjection['runTimings']>[number] | undefined;
  rows: Array<{ key: string; mountKey?: string; transient?: boolean; sequence?: number; process: boolean; required: boolean; live: boolean; content(): React.ReactNode }>;
  children: React.ReactNode;
}) {
  const [disclosure, updateDisclosure] = useState(() =>
    (virtualizer.layout(`${roundKey}:disclosure`).state.get('process') as { displaySettled: boolean; open: boolean } | undefined)
      ?? { displaySettled, open: false });
  const setDisclosure = (value: typeof disclosure) => {
    virtualizer.layout(`${roundKey}:disclosure`).state.set('process', value);
    updateDisclosure(value);
  };
  if (disclosure.displaySettled !== displaySettled) setDisclosure({ displaySettled, open: false });
  const expanded = !displaySettled || disclosure.open;
  const firstProcess = rows.find(row => row.process)?.key;
  return <section className="conversation-round" data-transcript-sequence={rows.find(row => row.sequence)?.sequence}>
    {rows.map(row => <React.Fragment key={row.mountKey ?? row.key}>
      {displaySettled && row.key === firstProcess && <ConversationProcessToggle sessionId={sessionId} roundKey={roundKey}
        language={language} expanded={expanded} elapsedMs={timing?.responseElapsedMs} sequence={row.sequence} onToggle={node => {
        onToggleProcess(node);
        setDisclosure({ displaySettled, open: !expanded });
      }}/>}
      <ConversationVirtualRow rowKey={row.key} sequence={row.sequence} transient={row.transient} virtualizer={virtualizer} virtualize={row.process && !row.required} hidden={row.process && !expanded && !row.required}
        eager={eagerRows.has(row.key)} live={row.live || row.required}>{row.content}</ConversationVirtualRow>
    </React.Fragment>)}
    {children && <ConversationVirtualRow rowKey={`${roundKey}:file-changes`} sequence={rows.findLast(row => row.sequence !== undefined)?.sequence} eager={eagerFooter} virtualizer={virtualizer} virtualize={false}>
      {() => children}
    </ConversationVirtualRow>}
  </section>;
}

function CommittedPresentation({ identity, text, onDisplayed, children }: { identity: string; text: string; onDisplayed(identity: string, text: string): void; children: React.ReactNode }) {
  useLayoutEffect(() => onDisplayed(identity, text), [identity, text, onDisplayed]);
  return <>{children}</>;
}
