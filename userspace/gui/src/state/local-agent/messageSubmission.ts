import type { PastedImageInput } from '../../services/pastedImage';
import {
  type CommandReply,
  type ConversationCommand,
  type PluginSelectionInput,
  CONVERSATION_COMMAND_VERSION,
} from '@achbit/protocol';
import { useSettingsStore } from '../settingsStore';
import { normalizeUiLanguage } from '../../i18n';
import { retiredDraftSkillNotice } from '../../pluginLocalization';
import { pastedTextTitle, shouldUploadMessageText, type PastedTextInput } from '../../services/pastedText';
import { resourceFilename } from '../../components/local-agent/resourceLinks';
import type { LocalInput } from '../localInputs';
import { supportsNativeFileInput } from '../../services/modelFileInput';
import {
  resolveConversationFilesystemReferences,
  uploadConversationPastedText,
  uploadConversationPastedImage,
} from '../../services/localAgentApi';
import type { RetainedMessageResources, PendingFilesystemPath, SubmissionView } from './types';
import { idleForEcho, nextId, errorMessage } from './selectors';
import { createDraftSession, requiredFilesystemPluginSelections } from './draftSession';
import type { ProjectionCache } from './projectionCache';
import type { CommandQueue } from './commandQueue';

interface DraftView extends SubmissionView {
  readonly draftPreparation: Promise<void> | null;
  readonly draftPreparationId?: string;
}

export function createMessageSubmission(context: DraftView, cache: ProjectionCache, commands: CommandQueue) {
  const { beginSubmission, endSubmission, submitCommandAndReconcile } = commands;
  const { observationAtRead, cacheProjection } = cache;
  const { getState: get, setState: set, freshRun } = context;
  async function submitNewRun(
    type: 'message.submit' | 'context.focus',
    text: string,
    filesystemPaths: PendingFilesystemPath[],
    pluginSelections: PluginSelectionInput[],
    pastedTexts: PastedTextInput[],
    onSessionCreated?: (sessionId: string) => void,
    pastedImages: PastedImageInput[] = [],
    planMode?: 'manual',
    retained: RetainedMessageResources = {},
  ): Promise<CommandReply> {
    if (context.draftPreparation) {
      const owner = context.currentGeneration();
      await context.draftPreparation;
      const sessionId = get().sessionId;
      if (owner !== context.currentGeneration() || !sessionId) throw new Error('conversation_session_changed');
      onSessionCreated?.(sessionId);
    }
    const initial = get();
    const commandId = nextId('command');
    const local: LocalInput | undefined = type === 'message.submit' && !planMode && retained.submissionId ? {
      sessionId: initial.sessionId, commandId, submissionId: retained.submissionId, text,
      attachmentNames: [...(retained.filesystemReferences ?? []).map(ref => ref.displayName),
        ...filesystemPaths.map(file => resourceFilename(file.path)), ...pastedTexts.map(paste => pastedTextTitle(paste.text)),
        ...pastedImages.map(image => image.name)],
    } : undefined;
    const showLocal = () => {
      if (local && !get().localInputs.some(input => input.commandId === commandId)) {
        set(state => ({ localInputs: [...state.localInputs, local] }));
      }
    };
    const hideLocal = () => {
      if (local && get().localInputs.some(input => input.commandId === commandId)) {
        set(state => ({ localInputs: state.localInputs.filter(input => input.commandId !== commandId) }));
      }
    };
    const submissionGeneration = beginSubmission();
    // Do not mistake an earlier send awaiting publication for an idle Session.
    if (!initial.submitting && (!initial.sessionId || !commands.pendingInput(initial.sessionId)) && idleForEcho(initial)) showLocal();
    try {
      shouldUploadMessageText(text, filesystemPaths.length + pastedTexts.length + pastedImages.length
        + (retained.filesystemReferences?.length ?? 0));
      if (pluginSelections.length || retained.guidanceReferences?.length) {
        const notice = retiredDraftSkillNotice(get().pluginCatalog, pluginSelections, retained.guidanceReferences,
          normalizeUiLanguage(useSettingsStore.getState().effectiveSettings['workbench.language']));
        if (notice) throw new Error(notice);
      }
      const messageProfileId = get().selectedProfileId;
      const profile = get().profiles.find(item => item.id === messageProfileId);
      const reasoningEffortOverride = get().reasoningEffortOverride
        ?? (!get().sessionId && profile?.thinking !== 'disabled' ? profile?.reasoningEffort ?? null : null);
      const selected = get().sessionId;
      const shownRun = initial.projection?.sessionId === selected ? initial.projection?.run : null;
      const insertRunId = type === 'message.submit' && !retained.afterRun && !planMode && shownRun
        && ['running', 'waiting'].includes(shownRun.status) ? shownRun.runId : undefined;
      const controls = selected ? await freshRun(selected, insertRunId) : null;
      if (context.currentGeneration() !== submissionGeneration || get().sessionId !== selected) throw new Error('conversation_session_changed');
      const activeRun = controls?.run;
      if (activeRun?.approvalRecovery && (activeRun.approvalRecovery !== 'retry' || retained.afterRun)) {
        throw new Error('run_binding_lost');
      }
      if (insertRunId && (activeRun?.runId !== insertRunId || !['running', 'waiting'].includes(activeRun.status))) {
        throw new Error('queued_input_run_unavailable'); // Never retarget an insert to a successor or start a new run.
      }
      if (retained.afterRun && (selected !== retained.afterRun.sessionId || activeRun?.runId !== retained.afterRun.runId
        || !['failed', 'cancelled'].includes(activeRun.status))) throw new Error('run_not_current');
      const queuedMessage = type === 'message.submit' && activeRun && ['running', 'waiting'].includes(activeRun.status);
      if (queuedMessage || !idleForEcho(get())) hideLocal();
      else showLocal();
      if (queuedMessage && planMode) throw new Error('plan_run_active');
      if (!queuedMessage && (!messageProfileId || !get().profiles.some((profile) => profile.id === messageProfileId && profile.enabled))) throw new Error('llm_profile_unavailable');
      const pluginCatalog = get().pluginCatalog;
      const effectivePluginSelections = requiredFilesystemPluginSelections(
        pluginCatalog,
        filesystemPaths,
        pluginSelections,
        supportsNativeFileInput('application/pdf', get().profiles.find(profile => profile.id === messageProfileId),
          queuedMessage ? activeRun : null),
        retained.filesystemReferences,
      );
      for (const selection of effectivePluginSelections) {
        const plugin = pluginCatalog.plugins.find((item) => item.uri === selection.uri);
        if (!plugin?.enabled || !plugin.available) {
          throw new Error(plugin?.error ? `${plugin.error.code}: ${plugin.error.message}` : `plugin_selection_unavailable:${selection.uri}`);
        }
      }
      let { sessionId } = get();
      let intendedRole: 'planner' | 'standard' | null = get().draftCollaborationRole === 'planner' ? 'planner' : null;
      if (!sessionId) {
        // Materialize the visible draft, not a newer profile from another window before the first message.
        const observedAt = observationAtRead();
        const created = await createDraftSession(get(), messageProfileId, reasoningEffortOverride, context.draftPreparationId ?? get().independentDraftSessionId ?? undefined);
        if (created.collaborationRole === 'planner' && !intendedRole) intendedRole = 'standard';
        if (context.currentGeneration() !== submissionGeneration) throw new Error('conversation_session_changed');
        sessionId = created.sessionId;
        onSessionCreated?.(sessionId);
        const view = cacheProjection(created, observedAt, sessionId);
        set(state => ({ sessionId, ...view, draftProjectId: null, draftSubagentSettings: null,
          localInputs: state.localInputs.map(input => input.commandId === commandId ? { ...input, sessionId } : input) }));
        void get().refreshCatalog();
      }
      // A new project draft chooses its Session role before its first runnable message.
      // Keep the intent through a failed command so a retry cannot execute as a standard run.
      if (intendedRole) {
        await get().setCollaborationRole(intendedRole);
        if (context.currentGeneration() !== submissionGeneration || get().sessionId !== sessionId) throw new Error('conversation_session_changed');
      }
      const filesystemReferences = [...(retained.filesystemReferences ?? []), ...(filesystemPaths.length
        ? await resolveConversationFilesystemReferences(sessionId, filesystemPaths)
        : [])];
      for (const paste of pastedTexts) {
        filesystemReferences.push(await uploadConversationPastedText(sessionId, paste.inputId, paste.text));
      }
      for (const image of pastedImages) {
        filesystemReferences.push(await uploadConversationPastedImage(sessionId, image));
      }
      if (context.currentGeneration() !== submissionGeneration || get().sessionId !== sessionId) throw new Error('conversation_session_changed');
      const guidanceReferences = [...(retained.guidanceReferences ?? []), ...effectivePluginSelections.flatMap((selection) => {
        const reference = pluginCatalog.plugins.find((item)=>item.uri===selection.uri)?.reference;
        return reference ? [{referenceId:selection.selectionId,uri:selection.uri,label:selection.label,...reference}] : [];
      })];
      const executionSelections = effectivePluginSelections.filter((selection)=>!pluginCatalog.plugins.find((item)=>item.uri===selection.uri)?.reference);
      const common = {
        schemaVersion: CONVERSATION_COMMAND_VERSION,
        commandId,
        sessionId,
        ...(filesystemReferences.length
          ? {
              filesystemReferences: filesystemReferences.map((reference) => ({
                ...reference,
              })),
            }
          : {}),
        ...(!queuedMessage ? { profileId: messageProfileId!, reasoningEffortOverride } : {}),
        ...(guidanceReferences.length ? {guidanceReferences} : {}),
        ...(executionSelections.length
          ? {
              pluginSelections: executionSelections.map((selection) => ({ ...selection })),
            }
          : {}),
      };
      const command: ConversationCommand = type === 'message.submit'
        ? { ...common, type, text, ...(planMode ? { planMode } : {}), ...(queuedMessage ? { runId: activeRun.runId } : {}) }
        : { ...common, type, task: text };
      if (type === 'message.submit') globalThis.window?.__ACHBIT_DEBUG_UI__?.observe?.('conversation.composer', 'send.command',
        { sessionId, submissionId: retained.submissionId, commandId: command.commandId });
      const reply = await submitCommandAndReconcile(command);
      if (get().sessionId !== reply.sessionId) hideLocal(); // Returning to this Session reads its own journal.
      else if (local && get().localInputs.some(input => input.commandId === commandId)) {
        set(state => ({ localInputs: state.localInputs.map(input => input.commandId === commandId
          ? { ...input, acceptedRevision: reply.revision } : input) }));
      }
      return reply;
    } catch (error) {
      hideLocal();
      if (type === 'message.submit') globalThis.window?.__ACHBIT_DEBUG_UI__?.observe?.('conversation.composer', 'send.failed',
        { submissionId: retained.submissionId, reason: context.currentGeneration() === submissionGeneration ? 'submission-failed' : 'session-changed' });
      if (errorMessage(error).includes('plugin_selection_stale')) {
        void get().refreshPluginCatalog();
      }
      if (context.currentGeneration() === submissionGeneration) set({ error: errorMessage(error),
        errorSource: retained.submissionId ? { kind: 'input', submissionId: retained.submissionId } : 'command' });
      throw error;
    } finally {
      endSubmission(submissionGeneration);
    }
  }

  return submitNewRun;
}
