import { PluginSettingsNavigation } from '../settings-center/modelSettingsNavigation';
import { UiRegion } from '../../ui-plugins/UiRegion';
import { ComposerPet } from '../../ui-plugins/composer-pet/ComposerPet';
import { baselineForRun } from '../../ui-plugins/composer-pet/motion';
import { Button, DisclosureSummary, IconButton } from '../../ui-components';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import { AnnotationIcon, AnnotationList } from './AnnotationList';
import type { BrowserAnnotationDraft } from './browserReview';
import React, { useCallback, useId, useLayoutEffect, useRef, useState } from 'react';
import { localizedError, t, type UiLanguage } from '../../i18n';
import AchbitShellIcon from '../shared/AchbitShellIcon';
import SessionModelSelector from './SessionModelSelector';
import TotalCacheUsage from './TotalCacheUsage';
import { ComposerDecisionPanels, ComposerQuestionPrompt } from './ComposerDecisionPanels';
import { BlockingShellPrompt } from './BlockingShellPrompt';
import type { BlockingShell } from './shellProgress';
import { ProjectWorkMenuItem } from '../collaboration/CollaborationControl';
import { ComposerPermissionControl } from './ComposerPermissionControl';
import { AgentPlanReview } from './AgentPlanReview';
import { useLocalAgentStore } from '../../state/localAgentStore';
import type { AgentComposer } from './useAgentComposer';
import { pastedTextTitle } from '../../services/pastedText';
import { DismissibleError } from './DismissibleError';
import { HostRebind } from './HostRebind';
import { useDismissibleLayer } from '../shared/useDismissibleLayer';
import { ComposerImageAttachment } from './ComposerImageAttachment';
import { FileAttachmentCard } from './FileAttachmentCard';
import { attachmentPath, retainedAttachment, type AttachmentSource } from './attachmentPreview';
import { resourceFilename } from './resourceLinks';
import { imageMediaType } from './documentResources';
import type { OpenAttachment } from './fileOpening';
import { QueuedInputPreview } from './QueuedInputPreview';
import { isComposerInputTarget, observeComposerTextareaWidth, observeConversationComposerBoundary, resizeComposerTextarea } from './conversationComposerBoundary';
import { composerDecisionView } from './composerDecisions';
import { observeComposerAccessories } from './composerAccessoryLayout';
import { readViewState, saveViewState } from './readerState';

interface ConversationComposerProps {
  foregroundShells?: readonly BlockingShell[];
  showChildDecisions?: boolean;
  changeBar?: React.ReactNode;
  projectQuestions?: React.ReactNode;
  onAccessoryDock?(dock: HTMLElement | null): void;
  conversationBodyRef?: React.RefObject<HTMLDivElement | null>;
  readerExpanded?: boolean;
  floating?: boolean;
  inspection?: string;
  language: UiLanguage;
  composer: AgentComposer;
  uiActionError: string | null;
  onDismissUiActionError(): void;
  onEditTextReview?(review: import('./textReview').TextReview, anchor: HTMLElement): void;
  onEditBrowserReview(review: BrowserAnnotationDraft): void;
  onOpenAttachment: OpenAttachment;
}

export function ConversationComposer({
  foregroundShells, showChildDecisions = false, changeBar, projectQuestions, onAccessoryDock,
  conversationBodyRef,
  readerExpanded = false,
  floating = false,
  inspection,
  language,
  composer,
  uiActionError,
  onDismissUiActionError,
  onEditTextReview, onEditBrowserReview, onOpenAttachment,
}: ConversationComposerProps) {
  const identity = useUiOwner('composer.controls', undefined, { conversationKey: composer.conversationKey });
  const [childInline, setChildInline] = useState(false);
  const editorSurface = useRef<HTMLDivElement>(null);
  const mountAccessories = useCallback((dock: HTMLDivElement | null) => {
    if (dock) return observeComposerAccessories(dock, onAccessoryDock);
  }, [onAccessoryDock]);
  const refresh = useLocalAgentStore(state => state.refresh);
  const canRetryProjection = useLocalAgentStore(state => state.errorSource === 'projection' && !!state.projection);
  const { concurrentDecisionKey, messageViewKey, showApproval, showMessage, stacked } = composerDecisionView(composer, composer.selectedTextDecision);
  const hasAccessory = stacked || Boolean(foregroundShells?.length);
  const boundaryCleanup = useRef<(() => void) | undefined>(undefined);
  const setComposerShell = useCallback((shell: HTMLElement | null) => {
    boundaryCleanup.current?.();
    boundaryCleanup.current = shell
      ? observeConversationComposerBoundary(shell, conversationBodyRef?.current?.parentElement ?? null, hasAccessory, childInline)
      : undefined;
  }, [conversationBodyRef, hasAccessory, childInline]);
  const connections = useLocalAgentStore(state => state.connections);
  const { setSelectedTextDecision } = composer;
  // Select a view only. Both decisions and the answer draft stay in their existing owners.
  const decisionComposer = showApproval || showMessage
    ? { ...composer, pendingApproval: showApproval ? composer.pendingApproval : null, pendingPlan: null, pendingScopeAddition: null, pendingInteraction: null }
    : { ...composer, pendingApproval: null };
  const visibleComposer = stacked ? { ...decisionComposer, pendingApproval: null, pendingInteraction: null } : decisionComposer;
  const decisionContentId = useId();
  const inputId = useId();
  const [readerInputExpanded, setReaderInputExpanded] = useState(false);
  const floatingInputKey = composer.conversationKey + ':floating-input-expanded';
  const [expandedInspection, setExpandedInspection] = useState<string>();
  useLayoutEffect(() => setExpandedInspection(floating ? inspection : undefined), [inspection, floating]);
  useLayoutEffect(() => {
    setReaderInputExpanded(floating && readViewState(floatingInputKey, true));
  }, [readerExpanded, floating, floatingInputKey]);
  const lastModelRequest = useRef(composer.modelPanelRequest);
  useLayoutEffect(() => {
    if (lastModelRequest.current !== composer.modelPanelRequest) {
      lastModelRequest.current = composer.modelPanelRequest;
      if (composer.modelPanelRequest) {
        if (inspection) setExpandedInspection(inspection);
        else if (readerExpanded) setReaderInputExpanded(true);
      }
    }
  }, [readerExpanded, inspection, composer.modelPanelRequest]);
  const {
    pendingPlan,
    pendingInteraction,
    pendingApproval,
    projection,
    loading,
    submitting,
    catalogBusy,
    error,
    profiles,
    selectedProfileId,
    reasoningEffortOverride,
    modelSettingsBusy,
    cancelRun,
    selectModel,
    modelSelectionConfirmed,
    draft,
    setDraft,
    pendingFilesystemPaths,
    setPendingFilesystemPaths,
    pluginSelections,
    setPluginSelections,
    pluginPickerOpen,
    pluginActiveIndex,
    setPluginActiveIndex,
    attachmentError,
    attachmentMenuOpen,
    setAttachmentMenuOpen,
    setAttachmentDialogOpen,
    setPermissionMenuOpen,
    attachmentControlRef,
    pluginPickerRef,
    textareaRef,
    recordComposerElementState,
    beginComposition,
    endComposition,
    submitOnComposerEnter,
    filteredPlugins,
    pluginQuery,
    setPluginQuery,
    selectPlugin,
    commandSuggestions,
    commandActiveIndex,
    setCommandActiveIndex,
    selectCommand,
    updateDraft,
    openPluginPicker,
    insertFocusCommand,
    submitDraft,
    canSend,
    showStopAction,
  } = visibleComposer;
  const parentInputKey = JSON.stringify([composer.conversationKey, pendingPlan?.planId, pendingPlan?.revision,
    pendingInteraction?.interactionId, composer.editingMessage?.message.messageId]);
  const parentInputKeyRef = useRef(parentInputKey);
  parentInputKeyRef.current = parentInputKey;
  const priorSelection = useRef<{ key: string; text: string; start: number; end: number; direction: HTMLTextAreaElement['selectionDirection'] } | null>(null);
  const onChildInlineChange = useCallback((visible: boolean) => {
    const input = textareaRef.current;
    if (visible && input) priorSelection.current = { key: parentInputKeyRef.current, text: input.value,
      start: input.selectionStart, end: input.selectionEnd, direction: input.selectionDirection };
    setChildInline(visible);
  }, [textareaRef]);
  const wasInline = useRef(false);
  useLayoutEffect(() => {
    const returning = wasInline.current && !childInline;
    wasInline.current = childInline;
    if (!returning) return;
    const prior = priorSelection.current, input = textareaRef.current;
    priorSelection.current = null;
    if (input && prior?.key === parentInputKey && prior.text === input.value) {
      input.setSelectionRange(prior.start, prior.end, prior.direction); // Never steal focus from the user's new control.
    }
  }, [childInline, parentInputKey, textareaRef]);
  const managePlugins = React.useContext(PluginSettingsNavigation);
  const regionData = { kind: 'composer' as const, draft, canSend: !childInline && !pendingApproval && canSend, canStop: !childInline && showStopAction, attachments: pendingFilesystemPaths };
  const regionActions = {
    updateDraft: (text: string) => { if (!childInline) updateDraft(text, text.length); },
    submitDraft: async () => { if (!childInline) await submitDraft(); },
    stopRun: async () => { if (!childInline && showStopAction) await cancelRun(); },
    pickAttachments: () => { if (!childInline) setAttachmentDialogOpen(true); },
    addAttachments: async (...args: Parameters<typeof composer.selectMessageAttachments>) => { if (!childInline) await composer.selectMessageAttachments(...args); },
  };
  const debugActions = {
    submitDraft: { unavailableReason: regionData.canSend ? null : 'composer_cannot_send' },
    stopRun: { unavailableReason: regionData.canStop ? null : 'composer_no_stoppable_run' },
    updateDraft: { unavailableReason: childInline ? 'composer_child_decision' : null },
    pickAttachments: { unavailableReason: childInline ? 'composer_child_decision' : null },
    addAttachments: { unavailableReason: childInline ? 'composer_child_decision' : null },
  };
  const pickerId = useId();
  const commandMenuId = useId();
  const [pressFeedback, setPressFeedback] = useState<'a' | 'b' | null>(null);
  const editedDraft = useRef<string | null>(null);
  // Alternating names restarts the surface pulse, including rapid repeat clicks.
  const playPressFeedback = () => setPressFeedback(current => current === 'a' ? 'b' : 'a');
  const hasDraftAttachments = Boolean(pendingFilesystemPaths.length
    || composer.pastedTexts.length || composer.pastedImages.length || pluginSelections.length
    || composer.recoveredContent.filesystemReferences.length || composer.recoveredContent.guidanceReferences.length);
  const draftEmpty = !draft && !hasDraftAttachments;
  useLayoutEffect(() => {
    // Sending clears the draft; deleting the last character is still editing.
    if (draftEmpty && editedDraft.current !== draft) setPressFeedback(null);
    editedDraft.current = null;
  }, [draftEmpty, draft]);
  const commandMenuRef = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    commandMenuRef.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest' });
  }, [commandActiveIndex, draft]);
  const annotations = composer.pastedTexts.filter(item => item.browserReview || item.textReview);
  const annotationId = useId();
  const annotationButton = useRef<HTMLButtonElement>(null);
  const annotationList = useRef<HTMLOListElement>(null);
  const [annotationsOpen, showAnnotations] = useState(false);
  const attachmentRail = useRef<HTMLDivElement>(null);
  const previousAttachments = useRef(new Set<string>());
  const inputMode = pendingApproval ? 'approval' : pendingPlan ? 'plan' : 'message';
  const compactInput = inputMode !== 'message';
  // Decisions and message edits stay complete; attachments do not expand a reading draft.
  const canCollapseInput = (readerExpanded || Boolean(inspection)) && !childInline && !stacked && !compactInput && !composer.editingMessage;
  const readerInputCollapsed = canCollapseInput && (inspection ? expandedInspection !== inspection : !readerInputExpanded);
  const [readerAttachmentsOpen, setReaderAttachmentsOpen] = useState(false);
  const attachmentSummary = useRef<HTMLButtonElement>(null);
  const attachmentListId = useId();
  const visibleAttachmentCount = composer.pastedTexts.length + composer.pastedImages.length + pluginSelections.length
    + composer.recoveredContent.filesystemReferences.length + composer.recoveredContent.guidanceReferences.length
    + pendingFilesystemPaths.filter(item => !annotations.some(note => note.browserReview?.screenshot === item.path)).length;
  const onlyAnnotations = readerInputCollapsed && hasDraftAttachments && annotations.length === visibleAttachmentCount;
  useLayoutEffect(() => showAnnotations(false), [onlyAnnotations, readerInputCollapsed, composer.conversationKey, annotations.length === 0]);
  useLayoutEffect(() => setReaderAttachmentsOpen(false), [readerInputCollapsed, composer.conversationKey, hasDraftAttachments, onlyAnnotations]);
  const removeAnnotation = (id: string) => {
    if (annotations.length === 1) {
      showAnnotations(false);
      setReaderAttachmentsOpen(false);
    }
    composer.removeReview(id);
  };
  useDismissibleLayer({ open: readerAttachmentsOpen, roots: [attachmentRail, attachmentSummary, annotationList], trigger: attachmentSummary,
    onDismiss: () => setReaderAttachmentsOpen(false) });
  const attachmentCard = (id: string, name: string, kind: 'file' | 'directory', source: AttachmentSource,
    onRemove: () => void, mediaType?: string, byteLength?: number) => {
    const image = kind === 'file' && (mediaType?.startsWith('image/') || imageMediaType(attachmentPath(source)));
    const openIdentity = identity.action(image ? 'open-image' : 'open-attachment', 'click', { attachmentId: id });
    const removeIdentity = identity.action(image ? 'remove-image' : 'remove-attachment', 'click', { attachmentId: id });
    const open = () => {
      setReaderAttachmentsOpen(false);
      void onOpenAttachment(source, kind, mediaType);
    };
    return image ? <ComposerImageAttachment key={id} attachmentId={id} name={name} source={source} language={language}
      openIdentity={openIdentity} removeIdentity={removeIdentity} onRemove={onRemove} />
      : <FileAttachmentCard key={id} attachmentId={id} name={name} source={source} kind={kind} mediaType={mediaType} byteLength={byteLength}
        language={language} openIdentity={openIdentity} removeIdentity={removeIdentity} onClick={open} onRemove={onRemove} />;
  };
  const current = projection;
  const currentRequest = projection?.contextCompositions.filter((item)=>item.runId===projection.run?.runId).at(-1);
  const readyPlugins = new Set(currentRequest?.tools.filter((tool)=>tool.availability==='callable').map((tool)=>tool.pluginUri));

  useLayoutEffect(() => {
    const rail = attachmentRail.current;
    const items = [...(rail?.querySelectorAll<HTMLElement>('[data-attachment-id]') ?? [])];
    const added = items.filter(item => !previousAttachments.current.has(item.dataset.attachmentId!));
    previousAttachments.current = new Set(items.map(item => item.dataset.attachmentId!));
    const latest = added.at(-1);
    if (!rail || !latest) return;
    const bounds = rail.getBoundingClientRect(), item = latest.getBoundingClientRect();
    if (item.left < bounds.left) rail.scrollLeft -= bounds.left - item.left + 13;
    else if (item.right > bounds.right) rail.scrollLeft += item.right - bounds.right + 13;
  }, [composer.pastedTexts, composer.pastedImages, pendingFilesystemPaths, pluginSelections, composer.recoveredContent]);

  useLayoutEffect(() => {
    if (textareaRef.current) resizeComposerTextarea(textareaRef.current);
  }, [draft, inputMode, readerInputCollapsed, textareaRef, childInline]);

  useLayoutEffect(() => observeComposerTextareaWidth(textareaRef.current), [inputMode, textareaRef, childInline]);

  return (
    <UiRegion slot="composer.layout" data={regionData} actions={regionActions} debugActions={debugActions}><footer ref={setComposerShell} data-message-editor={inputMode === 'message' && !readerInputCollapsed ? (hasAccessory ? 'stacked' : 'single') : undefined}
      className={`local-agent__composer-shell${stacked || pendingPlan || pendingInteraction || pendingApproval || childInline
      ? ' local-agent__composer-shell--decision'
      : ''}${canCollapseInput ? ' local-agent__composer-shell--reader' : ''}${readerInputCollapsed ? ' local-agent__composer-shell--collapsed' : ''}`} onKeyDown={(event) => {
          if (event.target instanceof Element && event.target.closest('.project-questions')) return;
          if (childInline) return; // A child's keys must never cancel or submit the parent's decision or edit.
          if (composer.editingMessage && event.key === 'Escape' && !event.repeat
            && !event.nativeEvent.isComposing && !event.defaultPrevented) {
            event.preventDefault();
            composer.cancelMessageEdit();
          }
          if (pendingPlan && event.target !== textareaRef.current && event.key === 'Escape'
            && !event.repeat && !event.nativeEvent.isComposing && !event.defaultPrevented) {
            event.preventDefault();
            void composer.submitPlanDecision({ kind: 'cancel' });
          }
        }}>
      {error && <DismissibleError language={language} onDismiss={composer.clearError}>{canRetryProjection
        ? <>{localizedError(language, error)} <Button size="compact" onClick={() => void refresh()}>{t(language, 'achbitGui.statusAction.retry')}</Button></>
        : localizedError(language, error)}</DismissibleError>}
      {composer.retiredSkillNotice && <p className="local-agent__profile-notice" role="status">{composer.retiredSkillNotice}</p>}
      {composer.pdfIssue && <div className="local-agent__profile-notice" role="status">
        {t(language, 'settings.pdf.' + composer.pdfIssue)}{' '}
        {composer.pdfIssue !== 'choose' && managePlugins && <Button size="compact" variant="outline"
          onClick={event => managePlugins(composer.textareaRef.current ?? event.currentTarget)}>{t(language, 'settings.pdf.manage')}</Button>}
      </div>}
      {composer.implicitReader && <p className="local-agent__profile-notice" role="status">
        {t(language, 'settings.pdf.using', { name: composer.implicitReader })}
      </p>}
      {attachmentError && <DismissibleError language={language} onDismiss={composer.clearAttachmentError}>{attachmentError}</DismissibleError>}
      {uiActionError && <DismissibleError language={language} onDismiss={onDismissUiActionError}>{uiActionError.includes('\n')
        ? <details><DisclosureSummary>{uiActionError.split('\n')[0]}</DisclosureSummary><pre>{uiActionError.slice(uiActionError.indexOf('\n') + 1)}</pre></details>
        : uiActionError}</DismissibleError>}
      {composer.unappliedRecovery?.canUndo && <div className="local-agent__continuity-line">
        <Button size="compact" {...identity.action('undo-recovery', 'click')} onClick={() => composer.unappliedRecovery.undo()}>
          {t(language, 'conversation.conversationComposer.undoRecovery')}
        </Button>
      </div>}
      {projectQuestions}
      {!current?.run?.approvalRecovery && <HostRebind run={current?.run ?? null} />}
      {current?.run?.approvalRecovery === 'retry' && <div className="local-agent__continuity-line">
        <span role="status">{t(language, 'agent.approval.retry')}</span>
        <Button size="compact" variant="secondary" disabled={submitting} {...identity.action('retry-reassess', 'click')}
          onClick={() => void composer.reassessRun().catch(() => { /* Store displays failures. */ })}>
          {t(language, 'agent.approval.reassess')}
        </Button>
      </div>}
      {composer.failedDrafts.map((failed, index) => <details className="local-agent__failed-draft" key={index}>
        <DisclosureSummary>{t(language, 'conversation.conversationComposer.unsentDraftSaved')}</DisclosureSummary>
        <pre>{[failed.draft, ...failed.pastedTexts.map((item) => item.text)].filter(Boolean).join('\n\n')}</pre>
        {failed.pastedImages.map((image) => <div key={image.inputId}>{image.name}</div>)}
        {failed.filesystemPaths.map((item) => <div key={item.path}>{item.path}</div>)}
        {failed.filesystemReferences?.map(item => <div key={item.referenceId}>{item.displayName}</div>)}
        {failed.guidanceReferences?.map(item => <div key={item.referenceId}>{item.label}</div>)}
        {failed.pluginSelections.map((item) => <div key={item.selectionId}>@{item.label}</div>)}
        <button type="button" disabled={!composer.canRestoreFailedDraft} onClick={() => composer.restoreFailedDraft(index)}>
          {t(language, 'conversation.conversationComposer.restoreDraft')}
        </button>
        {!composer.canRestoreFailedDraft && <small>{t(language, 'conversation.conversationComposer.pendingDraft')}</small>}
      </details>)}
      <div className="conversation-change-dock" ref={mountAccessories} aria-live="polite">
        {changeBar}
        {canCollapseInput && <span className="local-agent__disclosure-slot">
          <IconButton
            {...identity.action('toggle-expanded', 'click')}
            className="local-agent__composer-disclosure"
            icon="chevronDown"
            size="compact"
            aria-label={t(language, readerInputCollapsed ? 'agent.composer.expandInput' : 'agent.composer.collapseInput')}
            aria-expanded={!readerInputCollapsed}
            aria-controls={inputId}
            onMouseDown={event => { if (event.button === 0) event.preventDefault(); }}
            onClick={() => {
              setAttachmentMenuOpen(false);
              setPermissionMenuOpen(false);
              if (inspection) setExpandedInspection(value => value === inspection ? undefined : inspection);
              else {
                setReaderInputExpanded(!readerInputExpanded);
                if (floating) saveViewState(floatingInputKey, !readerInputExpanded);
              }
            }}
          />
        </span>}
      </div>
      {current?.queuedInputs.filter(input => input.status === 'queued').map(input => <QueuedInputPreview
        key={input.commandId} sessionId={current!.sessionId} input={input} language={language} />)}
      {showChildDecisions && Boolean(current?.pendingAgentDecisions?.length) && <AgentPlanReview
        key={composer.conversationKey} decisions={current!.pendingAgentDecisions!} language={language} refresh={refresh}
        preferParent={Boolean(composer.pendingApproval || pendingPlan || pendingInteraction || composer.editingMessage || !draftEmpty
          || submitting || hasAccessory || pluginPickerOpen || attachmentMenuOpen || composer.attachmentDialogOpen || composer.permissionMenuOpen
          || (typeof document !== 'undefined' && textareaRef.current && document.activeElement === textareaRef.current))}
        drafts={{ read: composer.readInteractionDraft, write: composer.updateInteractionDraft }} onInlineChange={onChildInlineChange} />}
      {!childInline && messageViewKey && (!stacked || concurrentDecisionKey) && <div className="local-agent__decision-switcher" role="group"
        aria-label={t(language, 'agent.decision.pending')}>
        <Button {...identity.action('show-approval', 'click')} aria-pressed={showApproval} aria-controls={decisionContentId}
          onClick={() => setSelectedTextDecision(null)}>
          <AchbitShellIcon name="shield" size={16} />{t(language, 'agent.approval.toolPermission')}
        </Button>
        {concurrentDecisionKey && <Button {...identity.action('show-text-decision', 'click')} aria-pressed={!showApproval && !showMessage} aria-controls={decisionContentId}
          onClick={() => setSelectedTextDecision(concurrentDecisionKey)}>
          <AchbitShellIcon name={composer.pendingPlan ? 'artifact' : 'question'} size={16} />
          {t(language, composer.pendingPlan ? 'agent.plan.review'
            : composer.pendingInteraction?.kind === 'confirmation' ? 'agent.interaction.confirmation' : 'agent.interaction.question')}
        </Button>}
        {!stacked && <Button {...identity.action('show-message', 'click')} aria-pressed={showMessage} aria-controls={decisionContentId}
          title={t(language, 'agent.decision.queueMessage')} onClick={() => setSelectedTextDecision(messageViewKey)}>
          <AchbitShellIcon name="compose" size={16} />{t(language, 'agent.decision.writeMessage')}
        </Button>}
      </div>}
      {!childInline && <div id={decisionContentId} className="local-agent__composer-content">
      {stacked && showApproval && <div className="local-agent__interaction-panel local-agent__decision-card">
        <ComposerDecisionPanels language={language} composer={decisionComposer} />
      </div>}
      <ComposerQuestionPrompt language={language} composer={decisionComposer} drafts={stacked ? composer : undefined} />
      {projection && foregroundShells && foregroundShells.length > 0 && <BlockingShellPrompt key={`${projection.sessionId}:${projection.run?.runId}`} sessionId={projection.sessionId} shells={foregroundShells} language={language} />}
      {inputMode === 'message' && !readerInputCollapsed && !hasAccessory && !composer.editingMessage &&
        <ComposerPet key={composer.conversationKey} editor={editorSurface} language={language} baseline={baselineForRun(projection?.run?.status)} />}
      <div
        ref={editorSurface}
        className={`local-agent__composer local-agent__composer--${inputMode}${readerInputCollapsed ? ' local-agent__composer--collapsed' : ''}`}
        data-press-feedback={pressFeedback ?? undefined}
        onMouseDown={(event) => {
          const textarea = textareaRef.current;
          if (event.button !== 0 || !textarea || textarea.disabled) return;
          const target = event.target as HTMLElement;
          if (target === textarea) {
            playPressFeedback();
            return;
          }
          // Keep the draft as the native dialog's return target. Keyboard activation
          // still starts at the thumbnail, and controls inside the viewer own focus.
          if (document.activeElement === textarea && !target.closest('dialog')
            && (attachmentSummary.current?.contains(target) || (attachmentRail.current?.contains(target) && target.closest('button')))) {
            event.preventDefault();
            return;
          }
          if (!isComposerInputTarget(target, textarea)) return;
          event.preventDefault();
          textarea.focus({ preventScroll: true });
          playPressFeedback();
        }}
      >
        {!stacked && <ComposerDecisionPanels language={language} composer={visibleComposer} />}
        {!pendingApproval && <>
        {composer.editingMessage && !composer.textDecision && <>
          <div className="local-agent__message-edit-notice">
            <div><strong>{t(language, 'agent.message.edit')}</strong><p>{t(language, 'agent.message.editDescription')}</p></div>
            <button type="button" disabled={submitting} onClick={composer.cancelMessageEdit} aria-keyshortcuts="Escape">
              {t(language, 'agent.message.cancelEdit')}
            </button>
          </div>
          <div className="local-agent__message-edit-references">
            {composer.editingMessage.message.filesystemReferences.map((reference) => <span key={reference.referenceId}>{reference.displayName}</span>)}
          </div>
        </>}
        {pluginPickerOpen && (
          <div
            ref={pluginPickerRef}
            className="local-agent__plugin-picker"
            role="group"
            aria-label={t(language, 'agent.plugin.picker')}
            data-native-overlay
          >
            <div className="local-agent__plugin-picker-heading">
              {t(language, 'agent.plugin.picker')}
            </div>
            <input className="local-agent__plugin-search" aria-label={t(language, 'agent.plugin.search')} placeholder={t(language, 'agent.plugin.search')}
              value={pluginQuery} onChange={event => setPluginQuery(event.target.value)} role="combobox" aria-expanded="true" aria-autocomplete="list"
              aria-controls={pickerId} aria-activedescendant={filteredPlugins[pluginActiveIndex] ? `${pickerId}-${pluginActiveIndex}` : undefined}
              onCompositionStart={beginComposition} onCompositionEnd={endComposition} onKeyDown={event => composer.handlePluginPickerKey(event)} />
            <div id={pickerId} role="listbox" aria-label={t(language, 'agent.plugin.picker')}>
            {filteredPlugins.length ? filteredPlugins.map((plugin, index) => (
              <button
                type="button"
                role="option"
                id={`${pickerId}-${index}`} tabIndex={-1}
                data-active={index === pluginActiveIndex}
                aria-selected={pluginSelections.some((selection) => selection.uri === plugin.uri)}
                key={plugin.uri}
                disabled={!plugin.enabled || !plugin.available}
                onClick={() => selectPlugin(plugin)}
                onMouseEnter={() => { if (plugin.enabled && plugin.available) setPluginActiveIndex(index); }}
              >
                <AchbitShellIcon name="extension" />
                <span>
                  <b>{plugin.displayName}</b>
                  <small>{plugin.shortDescription}</small>
                  {(!plugin.enabled || !plugin.available) && <small>{plugin.error
                    ? `${plugin.error.code}: ${plugin.error.message}`
                    : t(language, 'conversation.conversationComposer.pluginDisabled')}</small>}
                </span>
                <span className="plugin-selection-mark" title={readyPlugins.has(plugin.uri) ? (t(language, 'conversation.conversationComposer.readyInThisTask')) : pluginSelections.some(selection=>selection.uri===plugin.uri) ? (t(language, 'conversation.conversationComposer.selectedPreparedOnSend')) : undefined}>{pluginSelections.some(selection=>selection.uri===plugin.uri)||readyPlugins.has(plugin.uri)? <AchbitShellIcon name="check" size={14} /> : null}</span>
              </button>
            )) : (
              <div className="local-agent__plugin-picker-empty">
                {t(language, 'agent.plugin.empty')}
              </div>
            )}
            </div>
          </div>
        )}
        {commandSuggestions.length > 0 && (
          <div
            id={commandMenuId}
            ref={commandMenuRef}
            className="local-agent__command-suggestions"
            role="listbox"
            aria-label={t(language, 'agent.commands.title')}
          >
            {commandSuggestions.map((command, index) => <button
              key={command.id}
              id={`${commandMenuId}-${index}`}
              type="button"
              role="option"
              aria-selected={index === commandActiveIndex}
              disabled={!command.enabled}
              onMouseEnter={() => { if (command.enabled) setCommandActiveIndex(index); }}
              onMouseDown={event => event.preventDefault()}
              onClick={() => void selectCommand(command.id)}
            >
              <AchbitShellIcon name={command.icon} />
              <span>
                <b>{t(language, command.id === 'focus' ? 'agent.context.focusCommand' : `agent.commands.${command.id}`)}</b>
                <small>{t(language, command.id === 'focus' ? 'agent.context.focusCommandDescription' : `agent.commands.${command.id}Description`)}</small>
              </span>
              <kbd>/{command.id}</kbd>
            </button>)}
          </div>
        )}
        {selectedProfileId && !profiles.some((profile) => profile.id === selectedProfileId && profile.enabled) && (
          <p className="local-agent__profile-notice" role="status">{t(language, 'agent.profile.boundUnavailable')}</p>
        )}
        {readerInputCollapsed && hasDraftAttachments && <Button ref={attachmentSummary} size="compact" variant="secondary"
          {...identity.action('attachment-summary', 'click')}
          className="local-agent__attachment-summary" aria-expanded={onlyAnnotations ? annotationsOpen : readerAttachmentsOpen}
          aria-controls={onlyAnnotations ? annotationId : attachmentListId}
          aria-label={t(language, 'conversation.conversationComposer.viewAttachments', { visibleAttachmentCount })}
          onClick={() => onlyAnnotations ? showAnnotations(value => !value) : setReaderAttachmentsOpen(value => !value)}>
          {onlyAnnotations
            ? <AnnotationIcon notes={annotations}><AchbitShellIcon name="compose" size={14} /></AnnotationIcon>
            : <AchbitShellIcon name="paperclip" size={14} />}
          {t(language, annotations.length === visibleAttachmentCount ? 'conversation.attachments.annotations' : 'conversation.attachments.files')} {visibleAttachmentCount}
        </Button>}
        {annotationsOpen && annotations.length > 0 && <AnnotationList id={annotationId}
          list={annotationList} notes={annotations} chinese={language === 'zh-CN'} trigger={onlyAnnotations ? attachmentSummary : annotationButton}
          onClose={() => showAnnotations(false)} onRemove={removeAnnotation}
          onEdit={(note, anchor) => {
            showAnnotations(false);
            setReaderAttachmentsOpen(false);
            if (note.textReview) onEditTextReview?.(note.textReview, anchor);
            else if (note.browserReview) onEditBrowserReview(note.browserReview);
          }} />}
        {hasDraftAttachments && !onlyAnnotations && (
          <div id={attachmentListId} ref={attachmentRail} className="local-agent__draft-attachments" role="group" tabIndex={0}
            data-reader-open={readerInputCollapsed && readerAttachmentsOpen || undefined}
            data-native-overlay={readerInputCollapsed && readerAttachmentsOpen || undefined}
            aria-label={t(language, 'conversation.conversationComposer.attachmentScroller')}>
            {annotations.length > 0 && <div className="annotation-count" data-attachment-id={annotations.at(-1)!.inputId}>
              <Button ref={annotationButton} size="compact" aria-expanded={annotationsOpen} aria-controls={annotationId}
                onClick={() => showAnnotations(value => !value)}>
                <AnnotationIcon notes={annotations}><AchbitShellIcon name="message" size={14} /></AnnotationIcon>
                {t(language, annotations.length === 1 ? 'conversation.attachments.single' : 'conversation.attachments.multiple', { count: annotations.length })}
              </Button>
              {annotations.length === 1 && <IconButton size="compact" icon="close"
                aria-label={t(language, 'conversation.conversationComposer.removeAnnotation')}
                onClick={() => removeAnnotation(annotations[0].inputId)} />}
            </div>}
            {composer.pastedTexts.filter(paste => !paste.browserReview && !paste.textReview).map(paste => (
              <div className="local-agent__pasted-text" key={paste.viewId ?? paste.inputId} data-attachment-id={paste.viewId ?? paste.inputId}>
                <div className="local-agent__pasted-text-header">
                  <AchbitShellIcon name="artifact" />
                  <span><strong>{pastedTextTitle(paste.text)}</strong><small>TXT · {(new TextEncoder().encode(paste.text).byteLength / 1024).toFixed(1)} KiB</small></span>
                  <button type="button" aria-label={t(language, 'agent.paste.remove')} onClick={() => composer.setPastedTexts((current) => current.filter((item) => item.inputId !== paste.inputId))}><AchbitShellIcon name="close" size={14} /></button>
                </div>
                <button type="button" className="local-agent__paste-toggle" aria-expanded={paste.expanded} onClick={() => composer.setPastedTexts((current) => current.map((item) => item.inputId === paste.inputId ? { ...item, expanded: !item.expanded } : item))}>
                  {t(language, paste.expanded ? 'agent.paste.collapse' : 'agent.paste.expand')}
                </button>
                {paste.expanded && <textarea aria-label={t(language, 'agent.paste.original')} value={paste.text} onChange={(event) => composer.editPastedText(paste.inputId, event.target.value)} rows={8} />}
              </div>
            ))}
            {composer.pastedImages.map(image => <ComposerImageAttachment key={image.inputId} attachmentId={image.inputId}
              name={image.name} source={{ dataUrl: image.dataUrl }} language={language}
              openIdentity={identity.action('open-image', 'click', { attachmentId: image.inputId, inputId: image.inputId })}
              removeIdentity={identity.action('remove-image', 'click', { attachmentId: image.inputId, inputId: image.inputId })}
              onRemove={() => composer.setPastedImages(current => current.filter(item => item.inputId !== image.inputId))} />)}
            {pluginSelections.map((selection) => (
              <span className="local-agent__draft-plugin" key={selection.selectionId} data-attachment-id={selection.selectionId}>
                <AchbitShellIcon name="extension" />
                <span className="local-agent__attachment-name" title={selection.label}>@{selection.label}</span>
                <button
                  type="button"
                  aria-label={t(language, 'agent.plugin.remove', { name: selection.label })}
                  onClick={() => {
                    setPluginSelections((current) => current.filter((item) => (
                      item.selectionId !== selection.selectionId
                    )));
                    setDraft((current) => current.replace(`@${selection.label}`, '').trimStart());
                  }}
                ><AchbitShellIcon name="close" size={14} /></button>
              </span>
            ))}
            {composer.recoveredContent.filesystemReferences.map(ref => attachmentCard(ref.referenceId, ref.displayName, ref.kind,
              retainedAttachment(projection?.sessionId ?? null, ref), () => composer.removeRecoveredReference(ref.referenceId), ref.mediaType, ref.byteLength))}
            {composer.recoveredContent.guidanceReferences.map(reference => <span key={reference.referenceId} data-attachment-id={reference.referenceId}>
              <AchbitShellIcon name="extension" /><span className="local-agent__attachment-name">{reference.label}</span>
              <IconButton size="compact" icon="close" aria-label={t(language, 'agent.attachment.remove', { name: reference.label })}
                onClick={() => composer.removeRecoveredGuidance(reference.referenceId)} />
            </span>)}
            {pendingFilesystemPaths.filter(ref => !annotations.some(note => note.browserReview?.screenshot === ref.path)).map(ref =>
              attachmentCard(`${ref.kind}:${ref.path}`, resourceFilename(ref.path), ref.kind, { path: ref.path },
                () => setPendingFilesystemPaths(current => current.filter(item => item.path !== ref.path || item.kind !== ref.kind))))}
          </div>
        )}
        <textarea
          {...identity.action('input', 'type')}
          id={inputId}
          ref={textareaRef}
          value={draft}
          aria-controls={pluginPickerOpen ? pickerId : commandSuggestions.length ? commandMenuId : undefined}
          aria-activedescendant={pluginPickerOpen && filteredPlugins[pluginActiveIndex] ? `${pickerId}-${pluginActiveIndex}`
            : commandSuggestions.length && commandActiveIndex >= 0 ? `${commandMenuId}-${commandActiveIndex}` : undefined}
          rows={compactInput || readerInputCollapsed ? 1 : 3}
          wrap={readerInputCollapsed ? 'off' : 'soft'}
          placeholder={t(language, composer.draftOnly ? 'agent.approval.draftOnly' : pendingPlan ? 'agent.composer.placeholder.plan'
            : stacked && !showApproval ? 'agent.decision.queueDuringQuestion' : stacked || showMessage ? 'agent.decision.queueMessage' : 'agent.composer.placeholder.task')}
          disabled={Boolean(composer.editingMessage && submitting)}
          onChange={(event) => {
            // Typing after a send re-engages the surface even when focus was retained.
            editedDraft.current = event.target.value;
            setPressFeedback(current => current ?? 'a');
            updateDraft(event.target.value, event.target.selectionStart ?? event.target.value.length);
          }}
          onFocus={(event) => {
            setPressFeedback(current => current ?? 'a');
            recordComposerElementState(event.currentTarget, true);
          }}
          onBlur={(event) => {
            setPressFeedback(null);
            recordComposerElementState(event.currentTarget, false);
          }}
          onSelect={(event) => recordComposerElementState(
            event.currentTarget,
            document.activeElement === event.currentTarget,
          )}
          onCompositionStart={beginComposition}
          onCompositionEnd={endComposition}
          onKeyDown={submitOnComposerEnter}
          onPaste={composer.pasteText}
        />
        <div className="local-agent__composer-footer">
          {!composer.textDecision && !composer.editingMessage && <UiRegion slot="composer.attachments" data={regionData} actions={regionActions} debugActions={debugActions}><div className="local-agent__composer-tools">
            <div ref={attachmentControlRef} className="local-agent__attachment-control">
              <button
                {...identity.action('attachments', 'click')}
                type="button"
                className="local-agent__attach"
                aria-label={t(language, 'agent.attachment.menu')}
                title={t(language, 'agent.attachment.menu')}
                aria-expanded={attachmentMenuOpen}
                aria-haspopup="menu"
                disabled={catalogBusy}
                onClick={() => {
                  setAttachmentMenuOpen((open) => !open);
                  setPermissionMenuOpen(false);
                }}
              >
                <AchbitShellIcon name="plus" />
              </button>
              {attachmentMenuOpen && (
                <div className="local-agent__attachment-menu" role="menu" aria-label={t(language, 'agent.attachment.menu')} tabIndex={-1} onKeyDown={event => {
                  if (event.nativeEvent.isComposing || event.defaultPrevented || !['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
                  const items = [...event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)')];
                  if (!items.length) return;
                  event.preventDefault(); event.stopPropagation();
                  const index = items.indexOf(document.activeElement as HTMLButtonElement);
                  const next = event.key === 'Home' ? 0 : event.key === 'End' ? items.length - 1
                    : index < 0 ? (event.key === 'ArrowDown' ? 0 : items.length - 1)
                    : (index + (event.key === 'ArrowDown' ? 1 : -1) + items.length) % items.length;
                  items[next]?.focus();
                }}>
                  <button
                    {...identity.action('choose-files', 'click')}
                    type="button"
                    role="menuitem"
                    onClick={() => {
                      setAttachmentMenuOpen(false);
                      setAttachmentDialogOpen(true);
                    }}
                  >
                    <AchbitShellIcon name="paperclip" />
                    <span>
                      <b>{t(language, 'agent.attachment.filesAndFolders')}</b>
                      <small>{t(language, 'agent.attachment.pickerDescription')}</small>
                    </span>
                  </button>
                  <button
                    {...identity.action('plugins', 'click')}
                    type="button"
                    role="menuitem"
                    onClick={openPluginPicker}
                  >
                    <AchbitShellIcon name="extension" />
                    <span>
                      <b>{t(language, 'agent.plugin.menu')}</b>
                      <small>{t(language, 'agent.plugin.menuDescription')}</small>
                    </span>
                  </button>
                  <ProjectWorkMenuItem language={language} onOpen={() => setAttachmentMenuOpen(false)} />
                  <button
                    {...identity.action('focus-command', 'click')}
                    type="button"
                    role="menuitem"
                    onClick={insertFocusCommand}
                  >
                    <AchbitShellIcon name="activity" />
                    <span>
                      <b>{t(language, 'agent.context.focusCommand')}</b>
                      <small>{t(language, 'agent.context.focusCommandDescription')}</small>
                    </span>
                  </button>
                </div>
              )}
            </div>
            <ComposerPermissionControl language={language} composer={composer} />
          </div></UiRegion>}
          <UiRegion slot="composer.actions" data={regionData} actions={regionActions} debugActions={debugActions}><div className="local-agent__composer-actions">
            {!composer.textDecision && !composer.editingMessage && <SessionModelSelector
              key={composer.conversationKey}
              language={language}
              profiles={profiles}
              connections={connections}
              selectedProfileId={selectedProfileId}
              reasoningEffortOverride={reasoningEffortOverride}
              contextUsage={composer.retainedContextWindow ? null : projection?.contextUsage ?? null}
              contextCompositions={projection?.contextCompositions ?? []}
              retainedReading={composer.retainedContextWindow}
              busy={loading || submitting || modelSettingsBusy}
              requestedPanel={composer.modelPanelRequest}
              confirmed={modelSelectionConfirmed}
              onSelect={selectModel}
            />}
            <div className="local-agent__composer-primary-actions">
              {pendingPlan && <button
                {...identity.action('skip', 'click')}
                type="button"
                className="local-agent__interaction-secondary"
                disabled={submitting}
                aria-keyshortcuts="Escape"
                onClick={() => composer.submitPlanDecision({ kind: 'cancel' })}
              >
                <span>{t(language, 'agent.plan.ignoreAndStop')}</span>
              </button>}
              {showStopAction && <button
                {...identity.action('stop', 'click')}
                type="button"
                className="local-agent__send local-agent__send--stop"
                aria-label={t(language, 'agent.composer.stopCurrentRun')}
                title={t(language, 'agent.composer.stop')}
                onClick={() => void cancelRun().catch(() => { /* The store owns the stop or revalidation error. */ })}
              ><AchbitShellIcon name="stop" /></button>}
              {(!showStopAction || composer.textDecision) && <button
                {...identity.action('submit', 'click')}
                type="button"
                className={`local-agent__send${composer.editingMessage ? ' local-agent__send--decision' : ''}`}
                aria-label={submitting
                    ? t(language, 'agent.composer.sending')
                    : pendingPlan ? t(language, 'conversation.conversationComposer.requestChanges')
                      : t(language, composer.editingMessage ? 'agent.message.regenerate' : 'agent.composer.send')}
                title={t(language, composer.draftOnly ? 'agent.approval.draftOnly' : 'agent.composer.sendEnter')}
                disabled={!canSend}
                onClick={event => void submitDraft(event?.nativeEvent)}
              >
                {composer.editingMessage ? t(language, 'agent.message.regenerate') : <AchbitShellIcon name="arrowUp" />}
              </button>}
            </div>
          </div></UiRegion>
        </div>
        </>}
      </div>
      </div>}
      {!childInline && !pendingPlan && !pendingApproval && (
        <div className="local-agent__composer-hint">
          <TotalCacheUsage projection={projection} language={language} />
        </div>
      )}
    </footer></UiRegion>
  );
}
