import { addAnnotation, removeAnnotation } from './annotationDraft';
import { nextPanelId } from './panelId';
import { isRemoteHost } from '../../services/hostTarget';
import useAppStatusStore from '../../state/appStatusStore';
import { usesProjectQuestionCards } from '../collaboration/projectView';
import type { SessionProjection } from '@achbit/protocol';
import { composerContentKey, readResubmittedInputs, rememberResubmittedInputs, restoreUnappliedInputs } from './composerRecovery';
import type { QueuedInputProjection } from '@achbit/protocol';
import { formatTextReview, type TextReview } from './textReview';
import { formatBrowserAnnotation, type BrowserAnnotation } from './browserReview';
import { localizePlugin, pluginSearchTerms, retiredDraftSkillNotice } from '../../pluginLocalization';
import { nextEnabledIndex } from '../shared/keyboardNavigation';
import { focusOpenedPanel, returnFocusTo, useInteractionFocus } from '../shared/interactionFocus';
import { useDismissibleLayer } from '../shared/useDismissibleLayer';
import type React from 'react';
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { connectedModelReasoningEfforts, type PlanResponse, type PluginSelectionInput, type ProjectionMessage } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { shouldSubmitComposerKey } from './composerKeyboard';
import { composerCommands, parseComposerCommand, suggestComposerCommands, type ComposerCommand } from './composerCommands';
import { requestAgentOverview } from './agentNavigation';
import { planScopeAddition } from './planReview';
import { composerDecisionView, selectPendingApproval, foregroundInteractions, foregroundPlan } from './composerDecisions';
import { clipboardImages, readPastedImage } from '../../services/pastedImage';
import { isLongPastedText } from '../../services/pastedText';
import { supportsNativeFileInput } from '../../services/modelFileInput';
import { cloneComposerState, composerStateIsEmpty, emptyComposerState, submitComposerState, type ComposerState } from './composerSubmission';
import { readComposerDraft, saveComposerDraft } from './composerDraftStorage';

function readSelection(input: HTMLTextAreaElement | null, length: number, previous?: ComposerState) {
  return {
    selectionStart: input?.selectionStart ?? previous?.selectionStart ?? length,
    selectionEnd: input?.selectionEnd ?? previous?.selectionEnd ?? length,
    selectionDirection: input?.selectionDirection ?? previous?.selectionDirection,
  };
}

type PastedTextDraft = ComposerState['pastedTexts'][number];
function recoveredDraftContent(state: ComposerState) {
  return { filesystemReferences: state.filesystemReferences ?? [], guidanceReferences: state.guidanceReferences ?? [],
    restoredInputIds: state.restoredInputIds ?? [], submissionId: state.submissionId };
}

interface DraftAttachments {
  key: string;
  pending: number;
  error: string | null;
}

interface PendingFilesystemPath {
  path: string;
  kind: 'file' | 'directory';
}

export function useAgentComposer(
  language: UiLanguage,
  setLatestFollowMode: (following: boolean) => void,
) {
  const interaction = useInteractionFocus();
  const sessionId = useLocalAgentStore((state) => state.sessionId);
  const draftProjectId = useLocalAgentStore((state) => state.draftProjectId);
  const pluginCatalog = useLocalAgentStore((state) => state.pluginCatalog);
  const profiles = useLocalAgentStore((state) => state.profiles);
  const connections = useLocalAgentStore((state) => state.connections);
  const selectedProfileId = useLocalAgentStore((state) => state.selectedProfileId);
  const projection = useLocalAgentStore((state) => state.projection);
  const retainedContextWindow = useLocalAgentStore(state => {
    const p = state.projection;
    if (!p) return null;
    const usage = p.contextUsage;
    if (!usage || usage.runId !== p.run?.runId) return state.contextWindowReading;
    const last = p.contextCompositions.at(-1);
    return last?.purpose === 'agent' && last.sequence > usage.sequence ? state.contextWindowReading : null;
  });
  const current = projection;
  const conversationKey = sessionId ?? `new:${draftProjectId ?? 'independent'}`;
  const pendingInteractions = useMemo(() => usesProjectQuestionCards(projection) ? [] : foregroundInteractions(projection), [projection]);
  const [interactionSelection, setInteractionSelection] = useState<{ conversationKey: string; interactionId: string } | null>(null);
  const selectedInteractionIndex = pendingInteractions.findIndex(item => (
    interactionSelection?.conversationKey === conversationKey && item.interactionId === interactionSelection.interactionId
  ));
  const interactionIndex = selectedInteractionIndex >= 0 ? selectedInteractionIndex : Math.max(0,
    pendingInteractions.findIndex(item => item.interactionId === current?.pendingInteraction?.interactionId));
  const pendingInteraction = pendingInteractions.at(interactionIndex) ?? null;
  const pendingApproval = selectPendingApproval(current);
  const pendingPlan = foregroundPlan(current?.pendingPlan ?? null, current?.effectivePermissions);
  const pendingScopeAddition = pendingPlan ? planScopeAddition(projection?.plans.find((plan) => (
    plan.planId === pendingPlan.planId && plan.revision === pendingPlan.revision - 1
  )), pendingPlan) : null;
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const [selectedView, setSelectedView] = useState<string | null>(null);
  const offer = { conversationKey, pendingApproval, pendingPlan, pendingInteraction };
  const { messageViewKey, stacked } = composerDecisionView(offer);
  const previousView = useRef({ conversationKey, messageViewKey, ordinary: false });
  // Keep a mounted, focused ordinary editor (including an active IME) through a new human handoff.
  const keepEditing = !stacked && messageViewKey !== null && previousView.current.messageViewKey !== messageViewKey
    && previousView.current.conversationKey === conversationKey && previousView.current.ordinary
    && textareaRef.current !== null && textareaRef.current === document.activeElement;
  const selectedTextDecision = keepEditing ? messageViewKey : stacked && selectedView === messageViewKey ? null : selectedView;
  const { foregroundInteractionId, showMessage, showApproval } = composerDecisionView(offer, selectedTextDecision);
  // The card owns its answer. The mounted editor keeps the ordinary draft, selection and IME.
  const messageDuringDecision = stacked || showMessage;
  const textDecision = !messageDuringDecision && Boolean(pendingPlan);
  useLayoutEffect(() => {
    previousView.current = { conversationKey, messageViewKey, ordinary: !showApproval && !textDecision };
    if (keepEditing) setSelectedView(messageViewKey);
  }, [conversationKey, messageViewKey, showApproval, textDecision, keepEditing]);
  const [messageEdit, setMessageEdit] = useState<{ sessionId: string; message: ProjectionMessage; revision: number } | null>(null);
  const editingMessage = !messageDuringDecision && messageEdit?.sessionId === sessionId ? messageEdit : null;
  const composerStateKey = textDecision && pendingPlan
    ? `${conversationKey}:plan:${pendingPlan.planId}:${pendingPlan.revision}`
    : editingMessage ? `${conversationKey}:edit:${editingMessage.message.messageId}` : conversationKey;
  const loading = useLocalAgentStore((state) => state.loading);
  const hostReady = useAppStatusStore(state => state.apiStatus === 'connected');
  const runtimeReady = useLocalAgentStore((state) => state.runtimeReady) && (!isRemoteHost() || hostReady);
  const submitting = useLocalAgentStore((state) => state.submitting);
  const selectInteraction = (index: number) => {
    const interaction = pendingInteractions[index];
    if (interaction && !submitting) setInteractionSelection({ conversationKey, interactionId: interaction.interactionId });
  };
  const catalogBusy = useLocalAgentStore((state) => state.catalogBusy);
  const error = useLocalAgentStore((state) => state.error);
  const clearError = useLocalAgentStore((state) => state.clearError);
  const sendMessage = useLocalAgentStore((state) => state.sendMessage);
  const editMessage = useLocalAgentStore((state) => state.editMessage);
  const focusContext = useLocalAgentStore((state) => state.focusContext);
  const respondInteraction = useLocalAgentStore((state) => state.respondInteraction);
  const submitApproval = useLocalAgentStore((state) => state.respondApproval);
  const respondApproval = (decision: 'allow' | 'deny', scope?: Parameters<typeof submitApproval>[1]) => {
    if (!sessionId || !pendingApproval) return Promise.reject(new Error('approval_response_missing'));
    return submitApproval(decision, scope, { sessionId, runId: pendingApproval.runId, callId: pendingApproval.callId, approvalId: pendingApproval.approvalId });
  };
  const submitPlan = useLocalAgentStore((state) => state.respondPlan);
  const respondPlan = useCallback((response: PlanResponse, submissionId?: string) => {
    if (!sessionId || !pendingPlan) return Promise.reject(new Error('plan_response_missing'));
    const { runId, planId, revision } = pendingPlan;
    return submitPlan(response, { sessionId, runId, planId, revision }, submissionId);
  }, [pendingPlan, sessionId, submitPlan]);
  const stop = useLocalAgentStore((state) => state.cancelRun);
  const visibleRunId = projection?.run?.runId;
  const cancelRun = useCallback(async () => {
    if (!sessionId || !visibleRunId) throw new Error('conversation_run_missing');
    return stop(sessionId, visibleRunId);
  }, [sessionId, visibleRunId, stop]);
  const reassess = useLocalAgentStore(state => state.reassessRun);
  const reassessRun = async () => {
    if (!sessionId || !visibleRunId) throw new Error('conversation_run_missing');
    return reassess(sessionId, visibleRunId);
  };
  const saveModelChoice = useLocalAgentStore(state => state.selectModel);
  const reasoningEffortOverride = useLocalAgentStore((state) => state.reasoningEffortOverride);
  const modelSettingsBusy = useLocalAgentStore((state) => state.modelSettingsBusy);
  const [initialComposer] = useState(()=>readComposerDraft(composerStateKey));
  const [draft, setDraft] = useState(initialComposer.draft);
  const [recoveredContent, setRecoveredContent] = useState(() => recoveredDraftContent(initialComposer));
  const [recoveryUndo, setRecoveryUndo] = useState<{ key: string; before: ComposerState; after: string } | null>(null);
  const [resubmittedInputs, setResubmittedInputs] = useState<Record<string, string[]>>({});
  const resubmittedIds = useMemo(() => sessionId && current?.queuedInputs?.some(input => input.status === 'notApplied')
    ? resubmittedInputs[sessionId] ?? readResubmittedInputs(sessionId) : [], [sessionId, current?.queuedInputs, resubmittedInputs]);
  const [pastedImages, setPastedImages] = useState(initialComposer.pastedImages);
  const [pastedTexts, setPastedTexts] = useState<PastedTextDraft[]>(initialComposer.pastedTexts);
  const [pendingFilesystemPaths, setPendingFilesystemPaths] = useState<
    PendingFilesystemPath[]
  >(initialComposer.filesystemPaths);
  const [pluginSelections, setPluginSelections] = useState<PluginSelectionInput[]>(initialComposer.pluginSelections);
  const [pluginPickerOpen, setPluginPickerOpen] = useState(false);
  const pluginMenuOpener = useRef<HTMLButtonElement | null>(null);
  const [pluginQuery, setPluginQuery] = useState('');
  const [pluginTrigger, setPluginTrigger] = useState<{ start: number; end: number } | null>(null);
  const [pluginActiveIndex, setPluginActiveIndex] = useState(0);
  const [attachmentMenuOpen, setAttachmentMenuOpen] = useState(false);
  const [attachmentDialogOpen, setAttachmentDialogOpen] = useState(false);
  const [permissionMenuOpen, setPermissionMenuOpen] = useState(false);
  const [commandActiveIndex, setCommandActiveIndex] = useState(0);
  const [commandDismissed, setCommandDismissed] = useState(false);
  const [modelPanelRequest, setModelPanelRequest] = useState<{ kind: 'model' | 'context'; sequence: number } | null>(null);
  const attachmentControlRef = useRef<HTMLDivElement | null>(null);
  const pluginPickerRef = useRef<HTMLDivElement | null>(null);
  const permissionControlRef = useRef<HTMLDivElement | null>(null);
  const permissionMenuRef = useRef<HTMLDivElement | null>(null);
  const composerStatesRef = useRef(new Map<string, ComposerState>());
  const attachmentsByDraft = useRef(new Map<string, DraftAttachments>());
  const attachmentState = attachmentsByDraft.current.get(composerStateKey);
  const attachmentsFor = (key: string): DraftAttachments =>
    attachmentsByDraft.current.get(key) ?? { key, pending: 0, error: null };
  const [, refreshDrafts] = useState(0);
  const updateAttachments = (owner: DraftAttachments) => {
    if (owner.pending || owner.error) attachmentsByDraft.current.set(owner.key, owner);
    else attachmentsByDraft.current.delete(owner.key);
    refreshDrafts(value => value + 1);
  };
  const setAttachmentError = (error: string | null) => {
    const owner = attachmentsFor(composerStateKey);
    if (owner.error === error) return;
    owner.error = error;
    updateAttachments(owner);
  };
  const pendingSubmissionsRef = useRef(new Map<string, { key: string; restoredInputIds?: string[] }>());
  const [failedDrafts, setFailedDrafts] = useState<Record<string, ComposerState[]>>({});
  const currentComposerStateRef = useRef<ComposerState>(emptyComposerState());
  currentComposerStateRef.current = { ...recoveredContent, draft, pastedTexts, pastedImages, filesystemPaths: pendingFilesystemPaths,
    pluginSelections, ...readSelection(textareaRef.current, draft.length),
    focused: typeof document !== 'undefined' && document.activeElement === textareaRef.current };
  const activeComposerStateKeyRef = useRef(composerStateKey);
  useEffect(()=>{
    saveComposerDraft(activeComposerStateKeyRef.current,currentComposerStateRef.current);
  },[draft,pastedTexts,pastedImages,pendingFilesystemPaths,pluginSelections,recoveredContent,composerStateKey]);
  const pendingComposerRestoreRef = useRef<{
    key: string;
    state: ComposerState;
  } | null>(null);
  const compositionActiveRef = useRef(false);
  const compositionCommitPendingRef = useRef(false);
  const compositionGuardFrameRef = useRef<number | null>(null);
  const recordComposerElementState = (
    element: HTMLTextAreaElement,
    focused: boolean,
  ) => {
    composerStatesRef.current.set(activeComposerStateKeyRef.current, {
      ...recoveredContent,
      draft: element.value,
      pastedTexts: pastedTexts.map((item) => ({ ...item })),
      pastedImages: pastedImages.map((item) => ({ ...item })),
      filesystemPaths: pendingFilesystemPaths.map((item) => ({ ...item })),
      pluginSelections: pluginSelections.map((item) => ({ ...item })),
      ...readSelection(element, element.value.length),
      focused,
    });
  };

  const setComposerStateForKey = useCallback((key: string, state: ComposerState) => {
    const copy = cloneComposerState(state);
    composerStatesRef.current.set(key, copy);
    saveComposerDraft(key,copy);
    if (activeComposerStateKeyRef.current !== key) return;
    currentComposerStateRef.current = copy;
    setDraft(copy.draft);
    setRecoveredContent(recoveredDraftContent(copy));
    setPastedTexts(copy.pastedTexts);
    setPastedImages(copy.pastedImages);
    setPendingFilesystemPaths(copy.filesystemPaths);
    setPluginSelections(copy.pluginSelections);
    pendingComposerRestoreRef.current = { key, state: copy };
  }, []);

  const readInteractionDraft = (interactionId: string) => {
    const key = `${conversationKey}:interaction:${interactionId}`;
    return (activeComposerStateKeyRef.current === key ? currentComposerStateRef.current
      : composerStatesRef.current.get(key) ?? readComposerDraft(key)).draft;
  };
  const updateInteractionDraft = (interactionId: string, text: string) => {
    const key = `${conversationKey}:interaction:${interactionId}`;
    const previous = activeComposerStateKeyRef.current === key ? currentComposerStateRef.current
      : composerStatesRef.current.get(key) ?? readComposerDraft(key);
    setComposerStateForKey(key, { ...previous, draft: text, selectionStart: text.length, selectionEnd: text.length });
    refreshDrafts(value => value + 1);
  };

  const canEditMessage = Boolean(sessionId && projection && !loading && !submitting && !catalogBusy
    && !pendingPlan && !pendingInteraction && !pendingApproval
    && (!projection.run || ['completed', 'failed', 'cancelled', 'indeterminate'].includes(projection.run.status)));
  const beginMessageEdit = useCallback((message: ProjectionMessage, restored?: SessionProjection) => {
    const live = useLocalAgentStore.getState();
    // A click on a retained window may be awaiting its original full read. Recheck
    // selection and the exact canonical message before letting that click open an edit.
    const owner = restored ?? projection;
    const allowed = restored ? live.projection === restored && !live.loading && !live.submitting && !live.catalogBusy
      && !restored.pendingApproval && !restored.pendingInteraction && !restored.pendingPlan
      && (!restored.run || ['completed','failed','cancelled','indeterminate'].includes(restored.run.status)) : canEditMessage;
    if (!allowed || !sessionId || !owner || live.sessionId !== sessionId || message.role !== 'user' || message.replyToInteraction || message.runId) return;
    const key = `${conversationKey}:edit:${message.messageId}`;
    // The ordinary composer keeps its own draft, attachments and selection.
    setComposerStateForKey(key, { ...emptyComposerState(), draft: message.content,
      selectionStart: message.content.length, selectionEnd: message.content.length, focused: true });
    setMessageEdit({ sessionId, message, revision: owner.revision });
  }, [projection, sessionId, conversationKey, canEditMessage, setComposerStateForKey]);
  const cancelMessageEdit = () => { if (!submitting) setMessageEdit(null); };

  // Preparation and the first send both promote a temporary draft to a Session.
  // A paste may still be reading, and the user may already be editing the next message.
  const adoptComposerDraft = (previousKey: string, key: string, state: ComposerState) => {
    composerStatesRef.current.delete(previousKey);
    saveComposerDraft(previousKey, emptyComposerState());
    composerStatesRef.current.set(key, state);
    saveComposerDraft(key, state);
    const attachments = attachmentsByDraft.current.get(previousKey);
    if (attachments) {
      attachmentsByDraft.current.delete(previousKey);
      attachments.key = key;
      attachmentsByDraft.current.set(key, attachments);
    }
    const pending = pendingSubmissionsRef.current.get(previousKey);
    if (pending) {
      pending.key = key;
      pendingSubmissionsRef.current.set(key, pending);
      pendingSubmissionsRef.current.delete(previousKey);
    }
    setFailedDrafts(current => {
      if (!current[previousKey]) return current;
      const next = { ...current, [key]: current[previousKey] };
      delete next[previousKey];
      return next;
    });
  };

  useLayoutEffect(() => {
    const previousKey = activeComposerStateKeyRef.current;
    if (previousKey === composerStateKey) return;
    const textarea = textareaRef.current;
    const previous = composerStatesRef.current.get(previousKey);
    const outgoing: ComposerState = pendingComposerRestoreRef.current?.key === previousKey
      ? cloneComposerState(pendingComposerRestoreRef.current.state)
      : {
          ...recoveredContent,
          draft: textarea?.value ?? draft,
          pastedTexts: pastedTexts.map((item) => ({ ...item })),
          pastedImages: pastedImages.map((item) => ({ ...item })),
          filesystemPaths: pendingFilesystemPaths.map((item) => ({ ...item })),
          pluginSelections: pluginSelections.map((item) => ({ ...item })),
          ...readSelection(textarea, draft.length, previous),
          focused: document.activeElement === textarea || previous?.focused === true,
        };
    const { preparedFromProjectId, independentDraftSessionId, sessionId: preparedSessionId, projection } = useLocalAgentStore.getState();
    const preparedIndependent = !!preparedSessionId && independentDraftSessionId === preparedSessionId && projection?.collaborationRole==='planner';
    const preparingSameDraft = (preparedFromProjectId || preparedIndependent) && composerStateKey === preparedSessionId
      && previousKey === `new:${preparedFromProjectId ?? 'independent'}`;
    const incoming = cloneComposerState(preparingSameDraft ? outgoing :
      composerStatesRef.current.get(composerStateKey) ?? { ...readComposerDraft(composerStateKey), focused: outgoing.focused });
    if (preparingSameDraft) adoptComposerDraft(previousKey, composerStateKey, incoming);
    else {
      composerStatesRef.current.set(previousKey, outgoing);
      saveComposerDraft(previousKey, outgoing);
    }
    activeComposerStateKeyRef.current = composerStateKey;
    pendingComposerRestoreRef.current = { key: composerStateKey, state: incoming };
    setDraft(incoming.draft);
    setRecoveredContent(recoveredDraftContent(incoming));
    setPastedTexts(incoming.pastedTexts);
    setPastedImages(incoming.pastedImages);
    setPendingFilesystemPaths(incoming.filesystemPaths);
    setPluginSelections(incoming.pluginSelections);
    setPluginPickerOpen(false);
    setAttachmentMenuOpen(false);
    setAttachmentDialogOpen(false);
    setPermissionMenuOpen(false);
    setModelPanelRequest(null);
    setCommandDismissed(false);
    setCommandActiveIndex(0);
  }, [composerStateKey]);

  useEffect(() => {
    const pending = pendingComposerRestoreRef.current;
    if (!pending || pending.key !== activeComposerStateKeyRef.current) return;
    const textarea = textareaRef.current;
    if (!textarea || textarea.value !== pending.state.draft) return;
    // Restore after the controlled value and the switching pointer event settle.
    const frame = window.requestAnimationFrame(() => {
      if (pendingComposerRestoreRef.current !== pending
        || activeComposerStateKeyRef.current !== pending.key
        || textareaRef.current !== textarea || textarea.value !== pending.state.draft) return;
      const selectionStart = Math.min(pending.state.selectionStart, textarea.value.length);
      const selectionEnd = Math.min(
        Math.max(selectionStart, pending.state.selectionEnd),
        textarea.value.length,
      );
      if (pending.state.focused && !textarea.disabled) textarea.focus({ preventScroll: true });
      textarea.setSelectionRange(selectionStart, selectionEnd, selectionStart === selectionEnd ? undefined : pending.state.selectionDirection);
      pendingComposerRestoreRef.current = null;
    });
    return () => window.cancelAnimationFrame(frame);
  });

  useEffect(() => () => {
    if (compositionGuardFrameRef.current !== null) {
      window.cancelAnimationFrame(compositionGuardFrameRef.current);
    }
  }, []);

  useDismissibleLayer({ open: permissionMenuOpen, roots: [permissionControlRef, permissionMenuRef], onDismiss: reason => {
    setPermissionMenuOpen(false);
    if (reason === 'escape') returnFocusTo(permissionControlRef.current?.querySelector('button'), interaction, permissionMenuRef.current);
  } });
  useDismissibleLayer({ open: attachmentMenuOpen, roots: [attachmentControlRef], onDismiss: reason => {
    setAttachmentMenuOpen(false);
    if (reason === 'escape') returnFocusTo(attachmentControlRef.current?.querySelector('button[aria-haspopup="menu"]'), interaction,
      attachmentControlRef.current?.querySelector('[role="menu"]'));
  } });
  useDismissibleLayer({ open: pluginPickerOpen, roots: [pluginPickerRef, textareaRef], onDismiss: () => setPluginPickerOpen(false) });

  useEffect(() => {
    if (!attachmentMenuOpen) return;
    const menu = attachmentControlRef.current?.querySelector<HTMLElement>('[role="menu"]');
    if (menu) focusOpenedPanel(menu, menu.querySelector<HTMLButtonElement>('[role="menuitem"]:not(:disabled)'), interaction);
  }, [attachmentMenuOpen, interaction]);

  const submitDraft = async (input?: Event) => {
    const submittedText = draft;
    if ((showApproval && !stacked) || activeComposerStateKeyRef.current !== composerStateKey || compositionActiveRef.current || compositionCommitPendingRef.current) return;
    if (!textDecision && !editingMessage && !pendingApproval && !pendingInteraction) {
      const command = parseComposerCommand(submittedText);
      if (command && ['simloop', 'fullloop'].includes(command.name) && command.argument) {
        setAttachmentError(t(language, 'agent.commands.modeUsage'));
        return;
      }
      if (command && !((command.name === 'focus' || command.name === 'plan') && command.argument)) {
        await selectCommand(command.name);
        return;
      }
    }
    const submittedComposerKey = activeComposerStateKeyRef.current;
    if (!canSend || pendingSubmissionsRef.current.has(submittedComposerKey)) return;
    setAttachmentError(null);
    const submission = { key: submittedComposerKey, restoredInputIds: recoveredContent.restoredInputIds };
    const onSessionCreated = (createdSessionId: string) => {
      const previousKey = submission.key;
      if (previousKey === createdSessionId) return;
      const active = activeComposerStateKeyRef.current === previousKey;
      adoptComposerDraft(previousKey, createdSessionId, active ? currentComposerStateRef.current
        : composerStatesRef.current.get(previousKey) ?? readComposerDraft(previousKey));
      if (active) activeComposerStateKeyRef.current = createdSessionId;
    };
    const submittedFilesystemPaths = pendingFilesystemPaths;
    const submittedPluginSelections = pluginSelections;
    const submittedTextarea = textareaRef.current;
    const submittedComposerState: ComposerState = {
      ...recoveredContent,
      submissionId: nextPanelId('submission'),
      draft: submittedText,
      pastedTexts: pastedTexts.map((item) => ({ ...item })),
      pastedImages: pastedImages.map((item) => ({ ...item })),
      filesystemPaths: submittedFilesystemPaths.map((item) => ({ ...item })),
      pluginSelections: submittedPluginSelections.map((item) => ({ ...item })),
      ...readSelection(submittedTextarea, submittedText.length),
      focused: document.activeElement === submittedTextarea,
    };
    globalThis.window?.__ACHBIT_DEBUG_UI__?.observe?.('conversation.composer', 'send.input', {
      submissionId: submittedComposerState.submissionId, sessionId, source: input?.type ?? 'callback',
      reason: input ? (input.isTrusted ? 'trusted' : 'synthetic') : 'programmatic',
    });
    setPluginPickerOpen(false);
    setLatestFollowMode(true);
    pendingSubmissionsRef.current.set(submission.key, submission);
    const sent = await submitComposerState(submittedComposerKey, submittedComposerState, {
      read: () => activeComposerStateKeyRef.current === submission.key
        ? { ...currentComposerStateRef.current, draft: textareaRef.current?.value ?? currentComposerStateRef.current.draft }
        : composerStatesRef.current.get(submission.key) ?? emptyComposerState(),
      write: (_key, state) => setComposerStateForKey(submission.key, state),
      retainFailed: (_key, state) => setFailedDrafts((current) => ({ ...current, [submission.key]: [...(current[submission.key] ?? []), state] })),
      send: async () => {
        if (editingMessage && !textDecision) {
          await editMessage(editingMessage.message.messageId, submittedText, editingMessage.revision, submittedComposerState.submissionId);
          return;
        }
        if (textDecision && pendingPlan) {
          await respondPlan({ kind: 'requestRevision', text: submittedText }, submittedComposerState.submissionId);
          return;
        }
        // Messages queued during a decision are literal, even when they start with /plan or /focus.
        const command = messageDuringDecision ? null : parseComposerCommand(submittedText);
        const planTask = command?.name === 'plan' ? command.argument : undefined;
        const reply = command?.name === 'focus' && command.argument
          ? await focusContext(command.argument, submittedFilesystemPaths, submittedPluginSelections, submittedComposerState.pastedTexts, onSessionCreated, submittedComposerState.pastedImages, submittedComposerState)
          : await sendMessage(planTask ?? submittedText, submittedFilesystemPaths, submittedPluginSelections,
            submittedComposerState.pastedTexts, onSessionCreated, submittedComposerState.pastedImages, planTask ? 'manual' : undefined, submittedComposerState);
        const restoredIds = submittedComposerState.restoredInputIds ?? [];
        if (restoredIds.length && (reply.status === 'accepted' || reply.status === 'replayed')) {
          const ids = rememberResubmittedInputs(reply.sessionId, restoredIds);
          setResubmittedInputs(current => ({ ...current, [reply.sessionId]: ids }));
        }
      },
    }).finally(() => pendingSubmissionsRef.current.delete(submission.key));
    if (sent && editingMessage && activeComposerStateKeyRef.current === submission.key) setMessageEdit(null);
  };

  const beginComposition = () => {
    if (compositionGuardFrameRef.current !== null) {
      window.cancelAnimationFrame(compositionGuardFrameRef.current);
      compositionGuardFrameRef.current = null;
    }
    compositionCommitPendingRef.current = false;
    compositionActiveRef.current = true;
  };

  const endComposition = () => {
    compositionActiveRef.current = false;
    compositionCommitPendingRef.current = true;
    if (compositionGuardFrameRef.current !== null) {
      window.cancelAnimationFrame(compositionGuardFrameRef.current);
    }
    compositionGuardFrameRef.current = window.requestAnimationFrame(() => {
      compositionGuardFrameRef.current = null;
      compositionCommitPendingRef.current = false;
    });
  };

  const insertFocusCommand = () => {
    const nextDraft = /^\/focus(?:\s|$)/u.test(draft)
      ? draft
      : `/focus ${draft}`;
    focusComposerDraft(nextDraft);
  };

  const focusComposerDraft = (nextDraft: string) => {
    setDraft(nextDraft);
    setAttachmentMenuOpen(false);
    window.requestAnimationFrame(() => {
      const textarea = textareaRef.current;
      if (!textarea) return;
      textarea.focus();
      textarea.setSelectionRange(nextDraft.length, nextDraft.length);
    });
  };

  const filteredPlugins = useMemo(() => {
    const query = pluginQuery.trim().toLocaleLowerCase();
    return pluginCatalog.plugins.map((plugin) => localizePlugin(plugin, language)).filter((plugin) => {
      if (!query) return plugin.discovery !== 'searchOnly';
      return [plugin.displayName, plugin.shortDescription, plugin.uri, pluginSearchTerms(plugin.uri)]
        .some((value) => value.toLocaleLowerCase().includes(query));
    });
  }, [pluginCatalog.plugins, pluginQuery, language]);

  useEffect(() => {
    setPluginActiveIndex((current) => filteredPlugins[current]?.enabled && filteredPlugins[current]?.available ? current : nextEnabledIndex(filteredPlugins.map((plugin) => plugin.enabled && plugin.available), -1, 'Home'));
  }, [filteredPlugins]);

  const openPluginPicker = () => {
    pluginMenuOpener.current = attachmentMenuOpen
      ? attachmentControlRef.current?.querySelector('button[aria-haspopup="menu"]') ?? null : null;
    setAttachmentMenuOpen(false);
    setPluginTrigger(null);
    setPluginQuery('');
    setPluginActiveIndex(0);
    setPluginPickerOpen(true);
    window.requestAnimationFrame(() => pluginPickerRef.current?.querySelector<HTMLInputElement>('[role="combobox"]')?.focus());
  };

  const updateDraft = (value: string, cursor: number) => {
    pendingComposerRestoreRef.current = null;
    setCommandDismissed(false);
    setCommandActiveIndex(0);
    setDraft(value);
    if (textDecision || editingMessage) return;
    setPluginSelections((current) => current.filter((selection) => (
      !draft.includes(`@${selection.label}`) || value.includes(`@${selection.label}`)
    )));
    const prefix = value.slice(0, cursor);
    // Chinese prose does not require a space before a mention. Keep addresses and paths literal.
    const match = prefix.match(/(?:^|[\s\p{Script_Extensions=Han}，。！？：；、（）【】《》「」『』“”‘’…—])[@＠]([^\s@＠/]*)$/u);
    if (!match) {
      setPluginPickerOpen(false);
      setPluginTrigger(null);
      setPluginQuery('');
      setPluginActiveIndex(0);
      return;
    }
    const query = match[1]!;
    setPluginTrigger({ start: cursor - query.length - 1, end: cursor });
    setPluginQuery(query);
    setPluginActiveIndex(0);
    setPluginPickerOpen(true);
  };

  const selectPlugin = (plugin: (typeof pluginCatalog.plugins)[number]) => {
    if (!plugin.enabled || !plugin.available) return;
    // A click in the search field must still replace just the original @query in the draft.
    const before = pluginTrigger ? draft.slice(0, pluginTrigger.start) : draft;
    const after = pluginTrigger ? draft.slice(pluginTrigger.end) : '';
    const gap = !pluginTrigger && before && !/\s$/u.test(before) ? ' ' : '';
    const alreadySelected = pluginSelections.some(selection => selection.uri === plugin.uri);
    const inserted = alreadySelected ? '' : `${gap}@${plugin.displayName} `;
    const nextDraft = before + inserted + after;
    const nextCursor = before.length + inserted.length;
    setDraft(nextDraft);
    setPluginSelections((current) => (
      current.some((selection) => selection.uri === plugin.uri)
        ? current
        : [...current, {
            selectionId: nextPanelId('plugin-selection'),
            uri: plugin.uri,
            label: plugin.displayName,
          }]
    ));
    setPluginPickerOpen(false);
    setPluginTrigger(null);
    setPluginQuery('');
    setPluginActiveIndex(0);
    window.requestAnimationFrame(() => {
      textareaRef.current?.focus();
      textareaRef.current?.setSelectionRange(nextCursor, nextCursor);
    });
  };

  const canCancel = Boolean(current?.run && ['running', 'waiting'].includes(current.run.status));
  const commandEnabled = (id: ComposerCommand): boolean => {
    if (loading || submitting) return false;
    if (id === 'cancel') return canCancel;
    if (id === 'plan') return !canCancel;
    if (id === 'agents') return Boolean(sessionId);
    if (id === 'context') return Boolean(projection?.contextUsage || retainedContextWindow);
    if (id === 'model') return !modelSettingsBusy;
    if (id === 'attach' || id === 'plugins') return !catalogBusy;
    return true;
  };
  const commandSuggestions = !textDecision && !editingMessage && !pendingApproval && !pendingInteraction && !commandDismissed
    ? suggestComposerCommands(draft).map(command => ({ ...command, enabled: commandEnabled(command.id) })) : [];
  const selectedCommandIndex = commandSuggestions[commandActiveIndex]?.enabled ? commandActiveIndex
    : nextEnabledIndex(commandSuggestions.map(command => command.enabled), -1, 'Home');
  const selectCommand = async (id: ComposerCommand) => {
    if (!commandEnabled(id)) return;
    setAttachmentError(null);
    if (id === 'focus' || id === 'plan' || id === 'help') {
      setCommandDismissed(false);
      focusComposerDraft(id === 'help' ? '/' : `/${id} `);
      setCommandActiveIndex(0);
      return;
    }
    const submittedKey = activeComposerStateKeyRef.current;
    const submittedDraft = currentComposerStateRef.current.draft;
    setAttachmentMenuOpen(false); setPermissionMenuOpen(false); setPluginPickerOpen(false);
    try {
      switch (id) {
        case 'new': {
          const store = useLocalAgentStore.getState();
          const projectId = store.catalog.sessions.find(item => item.id === sessionId)?.projectId ?? draftProjectId;
          store.startNewSession(projectId);
          break;
        }
        case 'simloop': case 'fullloop':
          if (!sessionId) throw new Error(t(language, 'agent.commands.modeSessionRequired'));
          await useLocalAgentStore.getState().setMode(id === 'simloop' ? 'minimal' : 'full');
          break;
        case 'model': case 'context':
          setModelPanelRequest(current => ({ kind: id, sequence: (current?.sequence ?? 0) + 1 })); break;
        case 'permissions': setPermissionMenuOpen(true); break;
        case 'attach': setAttachmentDialogOpen(true); break;
        case 'plugins': openPluginPicker(); break;
        case 'agents': requestAgentOverview(sessionId!); break;
        case 'cancel': await cancelRun(); break;
      }
      // Clear only after success, in the original view, without erasing newer edits.
      const current = activeComposerStateKeyRef.current === submittedKey
        ? currentComposerStateRef.current : composerStatesRef.current.get(submittedKey);
      if (current?.draft === submittedDraft) {
        setComposerStateForKey(submittedKey, { ...current, draft: '', selectionStart: 0, selectionEnd: 0, focused: false });
      }
    } catch (reason) { setAttachmentError(reason instanceof Error ? reason.message : String(reason)); }
  };

  const handlePluginPickerKey = (event: React.KeyboardEvent<HTMLElement>, allowTab = false): boolean => {
    if (!pluginPickerOpen || event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229
      || compositionActiveRef.current || compositionCommitPendingRef.current) return false;
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      setPluginPickerOpen(false);
      if (!pluginTrigger && pluginMenuOpener.current) {
        returnFocusTo(pluginMenuOpener.current, interaction, pluginPickerRef.current);
      } else textareaRef.current?.focus({ preventScroll: true });
      return true;
    }
    if (['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) {
      event.preventDefault();
      setPluginActiveIndex((current) => nextEnabledIndex(filteredPlugins.map((plugin) => plugin.enabled && plugin.available), current, event.key));
      return true;
    }
    if ((event.key === 'Enter' && !event.shiftKey) || (allowTab && event.key === 'Tab' && !event.shiftKey)) {
      event.preventDefault();
      const plugin = filteredPlugins[pluginActiveIndex];
      if (plugin?.enabled && plugin.available) selectPlugin(plugin);
      return true;
    }
    return false;
  };
  const submitOnComposerEnter = (event: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (handlePluginPickerKey(event, true)) return;
    if (commandSuggestions.length && !event.nativeEvent.isComposing && event.nativeEvent.keyCode !== 229
      && !compositionActiveRef.current && !compositionCommitPendingRef.current) {
      if (event.key === 'Escape') {
        event.preventDefault(); event.stopPropagation(); setCommandDismissed(true); return;
      }
      if (['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) {
        event.preventDefault();
        setCommandActiveIndex(nextEnabledIndex(commandSuggestions.map(command => command.enabled), selectedCommandIndex, event.key));
        return;
      }
      if ((event.key === 'Enter' || event.key === 'Tab') && !event.shiftKey && !event.repeat) {
        event.preventDefault();
        const command = commandSuggestions[selectedCommandIndex];
        if (command?.enabled) void selectCommand(command.id);
        return;
      }
    }
    if (textDecision && pendingPlan && event.key === 'Escape' && !event.repeat
      && !event.nativeEvent.isComposing && !compositionActiveRef.current
      && !compositionCommitPendingRef.current) {
      event.preventDefault();
      void submitPlanDecision({ kind: 'cancel' });
      return;
    }
    if (!shouldSubmitComposerKey({
      key: event.key,
      shiftKey: event.shiftKey,
      repeat: event.repeat,
      isComposing: event.nativeEvent.isComposing,
      keyCode: event.nativeEvent.keyCode,
    }, {
      active: compositionActiveRef.current,
      commitPending: compositionCommitPendingRef.current,
    })) return;
    event.preventDefault();
    void submitDraft(event.nativeEvent);
  };

  const submitPlanDecision = useCallback(async (
    response: Extract<PlanResponse, { kind: 'confirm' | 'cancel' }>,
  ) => {
    if (!pendingPlan || submitting) return;
    // Resume at the user's confirmation, not after the asynchronous reply:
    // scrolling up while the command is pending must still detach the viewport.
    if (response.kind === 'confirm') setLatestFollowMode(true);
    try {
      await respondPlan(response);
    } catch {
      // The store preserves the authoritative command error for the shared error panel.
    }
  }, [pendingPlan, respondPlan, setLatestFollowMode, submitting]);

  const selectMessageAttachments = async (
    selections: { path: string; kind: 'directory' | 'file' }[],
  ) => {
    setAttachmentDialogOpen(false);
    try {
      const unique = selections.filter((item, index) => selections.findIndex(other => other.path === item.path && other.kind === item.kind) === index);
      if (unique.some(item => item.kind !== unique[0].kind)) throw new Error(t(language, 'agent.attachment.error.mixedSelection'));
      const additions = unique.filter(item => !pendingFilesystemPaths.some(current => current.path === item.path && current.kind === item.kind));
      if (recoveredContent.filesystemReferences.length + pendingFilesystemPaths.length + pastedTexts.length + pastedImages.length + additions.length > 8) {
        throw new Error(t(language, 'agent.attachment.error.maxFiles'));
      }
      if (additions.some(item => item.kind === 'file' && mediaTypeForPath(item.path) === 'application/pdf')
        && !supportsNativeFileInput('application/pdf', selectedProfile,
          parseComposerCommand(draft)?.name === 'focus' ? null : current?.run)) {
        const matches = pluginCatalog.plugins.filter((plugin) => (
          plugin.activationMediaTypes.includes('application/pdf')
        ));
        if (matches.length !== 1) {
          throw new Error('plugin_selection_unavailable:application/pdf');
        }
        const plugin = matches[0]!;
        if (!plugin.enabled || !plugin.available) {
          throw new Error(plugin.error ? `${plugin.error.code}: ${plugin.error.message}` : `plugin_selection_unavailable:${plugin.uri}`);
        }
        setPluginSelections((current) => (
          current.some((selection) => selection.uri === plugin.uri)
            ? current
            : [...current, {
                selectionId: nextPanelId('plugin-selection'),
                uri: plugin.uri,
                label: plugin.displayName,
              }]
        ));
        setDraft((current) => {
          const mention = `@${plugin.displayName}`;
          return current.includes(mention)
            ? current
            : `${current}${current && !/\s$/u.test(current) ? ' ' : ''}${mention} `;
        });
      }
      setPendingFilesystemPaths(current => [...current, ...additions.filter(item => !current.some(other => other.path === item.path && other.kind === item.kind))]);
      setAttachmentError(null);
    } catch (selectionError) {
      setAttachmentError(selectionError instanceof Error
        ? selectionError.message
        : String(selectionError));
    }
  };

  const appendReview = (item: PastedTextDraft) => {
    if (!sessionId) throw new Error(t(language, 'agent.annotation.openFirst'));
    // An annotation belongs to the normal message draft, including during a pending decision.
    const current = activeComposerStateKeyRef.current === sessionId
      ? currentComposerStateRef.current : composerStatesRef.current.get(sessionId) ?? readComposerDraft(sessionId);
    const next = addAnnotation(current, item);
    if ((next.filesystemReferences?.length ?? 0) + next.filesystemPaths.length + next.pastedTexts.length + next.pastedImages.length > 8)
      throw new Error(t(language, 'agent.attachment.error.maxFiles'));
    setComposerStateForKey(sessionId, { ...next, focused: !!item.textReview && sessionId === activeComposerStateKeyRef.current });
  };
  const appendBrowserReview = (annotation: BrowserAnnotation, previewId: string, screenshot?: string) =>
    appendReview({ inputId: nextPanelId('annotation'), text: formatBrowserAnnotation(annotation, previewId, language === 'zh-CN', screenshot),
      expanded: false, browserReview: { annotation, previewId, screenshot } });
  const appendTextReview = (note: TextReview) =>
    appendReview({ inputId: nextPanelId('annotation'), text: formatTextReview(note, language), expanded: false, textReview: note });
  const removeReview = (inputId: string) => {
    const current = currentComposerStateRef.current;
    const next = removeAnnotation(current, inputId);
    if (current !== next) {
      const focused = !next.pastedTexts.some(paste => paste.browserReview || paste.textReview);
      setComposerStateForKey(activeComposerStateKeyRef.current, { ...next, focused });
    }
  };
  const pasteText = (event: React.ClipboardEvent<HTMLTextAreaElement>) => {
    pendingComposerRestoreRef.current = null;
    if (textDecision || editingMessage) return;
    const images = clipboardImages(event.clipboardData);
    if (images.length) {
      event.preventDefault();
      const key = activeComposerStateKeyRef.current;
      const owner = attachmentsFor(key);
      const read = () => activeComposerStateKeyRef.current === owner.key
        ? currentComposerStateRef.current : composerStatesRef.current.get(owner.key) ?? readComposerDraft(owner.key);
      const fits = (state: ComposerState) => state.filesystemPaths.length + state.pastedTexts.length
        + state.pastedImages.length + (state.filesystemReferences?.length ?? 0) + images.length <= 8;
      if (!fits(read())) {
        setAttachmentError(t(language, 'agent.attachment.error.maxFiles'));
        return;
      }
      owner.pending++;
      owner.error = null;
      updateAttachments(owner);
      void Promise.all(images.map((image) => readPastedImage(image, nextPanelId('image'), language === 'zh-CN')))
        .then((additions) => {
          const current = read();
          if (!fits(current)) throw new Error(t(language, 'agent.attachment.error.maxFiles'));
          setComposerStateForKey(owner.key, { ...current, pastedImages: [...current.pastedImages, ...additions] });
        }).catch((error) => { owner.error = error instanceof Error ? error.message : String(error); })
        .finally(() => {
          owner.pending--;
          updateAttachments(owner);
        });
      return;
    }
    const text = event.clipboardData.getData('text/plain');
    if (!isLongPastedText(text)) return;
    event.preventDefault();
    if (recoveredContent.filesystemReferences.length + pendingFilesystemPaths.length + pastedTexts.length + pastedImages.length >= 8) {
      setAttachmentError(t(language, 'agent.attachment.error.maxFiles'));
      return;
    }
    const element = event.currentTarget;
    const start = element.selectionStart;
    const end = element.selectionEnd;
    setDraft(element.value.slice(0, start) + element.value.slice(end));
    setPastedTexts((current) => [...current, { inputId: nextPanelId('paste'), text, expanded: false }]);
    setAttachmentError(null);
  };
  const editPastedText = (inputId: string, text: string) => setPastedTexts((current) => current.map((item) => (
    item.inputId === inputId ? { ...item, viewId: item.viewId ?? item.inputId, inputId: nextPanelId('paste'), text } : item
  )));
  const selectedProfile = profiles.find(profile => profile.id === selectedProfileId);
  // A null Session override inherits the Profile, as it does in Provider binding.
  // Models with adjustable effort require a selected level; fixed-effort models use their service default.
  const modelSelectionConfirmed = Boolean(selectedProfile?.enabled
    && (selectedProfile.thinking === 'disabled' || connectedModelReasoningEfforts(selectedProfile, connections).length === 0 || (reasoningEffortOverride ?? selectedProfile.reasoningEffort)));
  const selectModel = async (profileId: string, effort: import('@achbit/protocol').LlmReasoningEffort | null) => {
    await saveModelChoice(profileId, effort);
  };
  const draftCommand = !textDecision && !editingMessage && !pendingApproval && !pendingInteraction ? parseComposerCommand(draft) : null;
  const guiCommand = draftCommand && !draftCommand.argument && composerCommands.find(command => command.id === draftCommand.name);
  const retiredSkillNotice = guiCommand || textDecision || editingMessage || pendingApproval || pendingInteraction ? null
    : retiredDraftSkillNotice(pluginCatalog, pluginSelections, recoveredContent.guidanceReferences, language);
  const recovery = current?.run?.approvalRecovery;
  const draftOnly = recovery === 'reassess' || recovery === 'stop';
  const canSend = draftOnly || !runtimeReady || (sessionId !== null && !projection) || attachmentState?.pending ? false : guiCommand ? commandEnabled(guiCommand.id) : !loading && !submitting && (!editingMessage || canEditMessage) && (textDecision
    ? Boolean(draft.trim())
    : Boolean(draft.trim() || pastedTexts.length || pastedImages.length || pendingFilesystemPaths.length || recoveredContent.filesystemReferences.length || editingMessage?.message.filesystemReferences.length)
      && !retiredSkillNotice && !modelSettingsBusy && !catalogBusy
      && Boolean(canCancel || (modelSelectionConfirmed && profiles.some((profile) => profile.id === selectedProfileId && profile.enabled))));
  const showStopAction = !draftOnly && canCancel && (!pendingPlan || showMessage) && (!draft.trim() && !pastedTexts.length && !pastedImages.length && !pendingFilesystemPaths.length && !recoveredContent.filesystemReferences.length);
  const canRestoreFailedDraft = composerStateIsEmpty(currentComposerStateRef.current);
  const restoreFailedDraft = (index: number) => {
    const saved = failedDrafts[composerStateKey]?.[index];
    if (!saved || !composerStateIsEmpty(currentComposerStateRef.current)) return;
    setComposerStateForKey(composerStateKey, { ...saved, focused: true });
    useLocalAgentStore.getState().clearInputError(saved.submissionId);
    setFailedDrafts((current) => ({ ...current, [composerStateKey]: current[composerStateKey]!.filter((_, candidate) => candidate !== index) }));
  };

  const ordinaryDraft = () => activeComposerStateKeyRef.current === conversationKey
    ? currentComposerStateRef.current : composerStatesRef.current.get(conversationKey) ?? readComposerDraft(conversationKey);
  const unappliedRecovery = {
    resubmittedIds,
    restoredIds: [...new Set([
      ...(ordinaryDraft().restoredInputIds ?? []),
      ...(pendingSubmissionsRef.current.get(conversationKey)?.restoredInputIds ?? []),
      ...(failedDrafts[conversationKey] ?? []).flatMap(item => item.restoredInputIds ?? []),
    ])],
    inDecision: composerStateKey !== conversationKey,
    canUndo: recoveryUndo?.key === conversationKey && composerContentKey(ordinaryDraft()) === recoveryUndo.after,
    restore: (inputs: readonly QueuedInputProjection[], append = false) => {
      if (!sessionId || useLocalAgentStore.getState().sessionId !== sessionId) throw new Error('conversation_session_changed');
      const eligible = inputs.filter(input => !resubmittedIds.includes(input.commandId) && current?.queuedInputs.some(item => item.commandId === input.commandId && item.status === 'notApplied'));
      const before = cloneComposerState(ordinaryDraft());
      const next = restoreUnappliedInputs(before, eligible, append);
      if (next === before) return;
      setComposerStateForKey(conversationKey, next);
      setRecoveryUndo({ key: conversationKey, before, after: composerContentKey(next) });
    },
    undo: () => {
      if (recoveryUndo?.key !== conversationKey || composerContentKey(ordinaryDraft()) !== recoveryUndo.after) return;
      setComposerStateForKey(conversationKey, recoveryUndo.before);
      setRecoveryUndo(null);
    },
  };
  return {
    unappliedRecovery,
    recoveredContent,
    removeRecoveredReference: (referenceId: string) => setRecoveredContent(current => ({ ...current,
      filesystemReferences: current.filesystemReferences.filter(item => item.referenceId !== referenceId) })),
    removeRecoveredGuidance: (referenceId: string) => setRecoveredContent(current => ({ ...current,
      guidanceReferences: current.guidanceReferences.filter(item => item.referenceId !== referenceId) })),
    conversationKey,
    editingMessage,
    canEditMessage,
    beginMessageEdit,
    cancelMessageEdit,
    textDecision,
    selectedTextDecision,
    setSelectedTextDecision: (next: string | null) => {
      if (stacked) { setSelectedView(next); return; }
      const currentKey = activeComposerStateKeyRef.current, el = textareaRef.current;
      if (next !== null && next === selectedTextDecision && el) { el.focus({ preventScroll: true }); return; }
      if (el) recordComposerElementState(el, true);
      const incomingKey = next === messageViewKey && next !== null ? conversationKey
        : pendingPlan ? `${conversationKey}:plan:${pendingPlan.planId}:${pendingPlan.revision}`
        : conversationKey;
      if (next !== null) {
        const saved = { ...(composerStatesRef.current.get(incomingKey) ?? readComposerDraft(incomingKey)), focused: true };
        composerStatesRef.current.set(incomingKey, saved);
        if (incomingKey === currentKey) pendingComposerRestoreRef.current = { key: incomingKey, state: saved };
      }
      setSelectedView(next);
    },
    foregroundInteractionId,
    readInteractionDraft,
    updateInteractionDraft,
    focusInteraction: () => {
      const textarea = stacked ? document.querySelector<HTMLTextAreaElement>('#conversation-interaction textarea') : textareaRef.current;
      if (textarea && !textarea.disabled) textarea.focus({ preventScroll: true });
      else document.getElementById('conversation-interaction')?.focus({ preventScroll: true });
    },
    pendingPlan,
    pendingScopeAddition,
    pendingInteraction,
    interactionNavigation: pendingInteraction ? {
      index: interactionIndex,
      count: pendingInteractions.length,
      previous: () => selectInteraction(interactionIndex - 1),
      next: () => selectInteraction(interactionIndex + 1),
    } : null,
    pendingApproval,
    projection,
    retainedContextWindow,
    loading,
    submitting,
    catalogBusy,
    error,
    clearError,
    profiles,
    selectedProfileId,
    reasoningEffortOverride,
    modelSettingsBusy,
    respondInteraction: async (response: string, id?: string, submissionId?: string) => {
      // Project cards and history keep ownership of their own submissions and drafts.
      if (!id || pendingInteraction?.interactionId !== id) return respondInteraction(response, id, submissionId);
      const reply = await respondInteraction(response, id, submissionId ?? nextPanelId('submission'));
      updateInteractionDraft(id, '');
      return reply;
    },
    respondApproval,
    respondPlan,
    cancelRun,
    reassessRun,
    selectModel,
    modelSelectionConfirmed,
    appendBrowserReview,
    appendTextReview,
    removeReview,
    draft,
    pastedTexts,
    setPastedTexts,
    pastedImages,
    setPastedImages,
    pasteText,
    editPastedText,
    setDraft,
    pendingFilesystemPaths,
    setPendingFilesystemPaths,
    pluginSelections,
    setPluginSelections,
    pluginPickerOpen,
    pluginActiveIndex,
    setPluginActiveIndex,
    attachmentError: attachmentState?.error ?? null,
    clearAttachmentError: () => setAttachmentError(null),
    attachmentMenuOpen,
    setAttachmentMenuOpen,
    attachmentDialogOpen,
    setAttachmentDialogOpen,
    permissionMenuOpen,
    setPermissionMenuOpen,
    attachmentControlRef,
    pluginPickerRef,
    permissionControlRef,
    permissionMenuRef,
    textareaRef,
    recordComposerElementState,
    beginComposition,
    endComposition,
    submitOnComposerEnter,
    handlePluginPickerKey,
    submitPlanDecision,
    filteredPlugins,
    pluginQuery,
    setPluginQuery,
    selectPlugin,
    commandSuggestions,
    commandActiveIndex: selectedCommandIndex,
    setCommandActiveIndex,
    selectCommand,
    modelPanelRequest,
    updateDraft,
    openPluginPicker,
    insertFocusCommand,
    submitDraft,
    selectMessageAttachments,
    canSend,
    retiredSkillNotice,
    draftOnly,
    showStopAction,
    failedDrafts: failedDrafts[composerStateKey] ?? [],
    canRestoreFailedDraft,
    restoreFailedDraft,
  };
}

export type AgentComposer = ReturnType<typeof useAgentComposer>;

function mediaTypeForPath(absolutePath: string): string {
  return absolutePath.toLocaleLowerCase().endsWith('.pdf')
    ? 'application/pdf'
    : 'application/octet-stream';
}
