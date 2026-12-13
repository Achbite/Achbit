import type { CommandReply, ConversationCommand } from '@achbit/protocol';
import { useSettingsStore } from '../settingsStore';
import { normalizeUiLanguage } from '../../i18n';
import { uiEvents } from '../uiEvents';
import { dismissUnappliedInputs } from '../unappliedInputReminders';
import { ConversationRequestError, submitLocalAgentCommand } from '../../services/localAgentApi';
import type { StoreAccess } from './types';
import { projectModelSettings, commandRejectionMessage, shouldApplyProjection, errorMessage } from './selectors';
import type { ProjectionCache } from './projectionCache';

interface CommandView extends StoreAccess {
  currentGeneration(): number;
  readonly signal: AbortSignal;
  readonly refresh: { sessionId: string | null; generation: number; promise: Promise<void> } | null;
}

/** Command receipts and subsequent projection reads share a per-window owner. */
export function createCommandQueue(context: CommandView, cache: ProjectionCache) {
  const { readSessionView, invalidateProjection } = cache;
  const { getState: get, setState: set } = context;
  let activeSubmissionCount = 0;
  const decisionSubmissions = new Map<string, { sessionId: string; promise: Promise<CommandReply> }>();
  async function submitDecision(
    decisionKey: string,
    command: () => ConversationCommand,
    submissionId?: string,
  ): Promise<CommandReply> {
    const existing = decisionSubmissions.get(decisionKey);
    if (existing) return await existing.promise;
    const input = command();
    const submission = { sessionId: input.sessionId, promise: submitExisting(input, submissionId) };
    decisionSubmissions.set(decisionKey, submission);
    try {
      return await submission.promise;
    } finally {
      if (decisionSubmissions.get(decisionKey) === submission) {
        decisionSubmissions.delete(decisionKey);
      }
    }
  }

  async function submitExisting(
    command: ConversationCommand,
    submissionId?: string,
  ): Promise<CommandReply> {
    const submissionGeneration = beginSubmission();
    try {
      return await submitCommandAndReconcile(command);
    } catch (error) {
      if (context.currentGeneration() === submissionGeneration) set({ error: errorMessage(error),
        errorSource: submissionId ? { kind: 'input', submissionId } : 'command' });
      throw error;
    } finally {
      endSubmission(submissionGeneration);
    }
  }

  async function submitCommandAndReconcile(
    command: ConversationCommand,
  ): Promise<CommandReply> {
    const owner = context.currentGeneration();
    const id = command.sessionId;
    if (command.type === 'message.submit' && get().sessionId === id) set({ messageSubmission: {
      sessionId: id, commandId: command.commandId, text: command.text.trim().slice(0, 180), phase: 'sending',
    } });
    const clearReceipt = () => {
      if (context.currentGeneration() !== owner) return;
      const pending = get().messageSubmission;
      if (pending?.sessionId === id && pending.commandId === command.commandId) set({ messageSubmission: null });
    };
    try { return await sendAndReconcile(command, clearReceipt); }
    catch (error) { clearReceipt(); throw error; }
  }

  const acceptedInputs = new Map<string, Promise<void>>();
  async function sendAndReconcile(command: ConversationCommand, clearReceipt: () => void): Promise<CommandReply> {
    const commandGeneration = context.currentGeneration();
    const fullOwner = get().projection?.sessionId === command.sessionId;
    const previousProjection = get().projection;
    const previousReminders = (command.type === 'message.submit' || command.type === 'context.focus')
      && previousProjection?.sessionId === command.sessionId
      ? previousProjection.queuedInputs?.filter(input => input.status === 'notApplied').map(input => input.commandId) ?? []
      : [];
    const reply = await submitLocalAgentCommand(command).catch(async error => {
      if (command.type === 'message.submit') globalThis.window?.__ACHBIT_DEBUG_UI__?.observe?.('conversation.composer', 'send.transport-failed',
        { sessionId: command.sessionId, commandId: command.commandId });
      // This Host error acknowledges a Session edit while reporting a failed save of future defaults.
      if ((command.type === 'session.subagent-settings.set' || command.type === 'session.model-settings.set')
        && error instanceof ConversationRequestError && error.code === 'conversation_defaults_save_failed') {
        try { await reconcileProjectionAfterReply(command.sessionId, 0, commandGeneration); }
        catch (readError) { throw new Error(`${errorMessage(error)};conversation_projection_reconcile_failed:${errorMessage(readError)}`); }
      }
      throw error;
    });
    if (command.type === 'message.submit') globalThis.window?.__ACHBIT_DEBUG_UI__?.observe?.('conversation.composer', 'send.receipt',
      { sessionId: reply.sessionId, commandId: reply.commandId, revision: reply.revision, phase: reply.status });
    const pending = get().messageSubmission;
    if (context.currentGeneration() === commandGeneration && pending?.commandId === reply.commandId && pending.sessionId === reply.sessionId) {
      set({ messageSubmission: reply.status === 'rejected' ? null : { ...pending, phase: 'accepted', revision: reply.revision } });
    }
    if ((reply.status === 'accepted' || reply.status === 'replayed') && previousReminders.length) {
      try {
        dismissUnappliedInputs(command.sessionId, previousReminders);
      } catch (error) {
        // The message is already accepted; a UI receipt failure must never turn it into a failed send.
        const zh = normalizeUiLanguage(useSettingsStore.getState().effectiveSettings['workbench.language']) === 'zh-CN';
        uiEvents.publish({ key: `unapplied-dismissal:${command.commandId}`, sessionId: command.sessionId, tone: 'warning',
          text: `${zh ? '消息已提交，但未能保存旧提醒的关闭状态' : 'Message submitted, but the previous reminders could not be dismissed'}: ${errorMessage(error)}` });
      }
    }
    const rejection = reply.status === 'rejected' ? commandRejectionMessage(reply) : null;
    const isSendReceipt = command.type === 'message.submit' && !rejection;
    const covered = () => {
      const s = get();
      const current = s.projection;
      return isSendReceipt && context.currentGeneration() === commandGeneration && s.sessionId === command.sessionId
        && !s.statusError && s.errorSource !== 'projection' && current?.sessionId === reply.sessionId
        && current.revision >= reply.revision && current !== previousProjection;
    };
    const reconcile = async () => {
      if (isSendReceipt && (context.currentGeneration() !== commandGeneration || get().sessionId !== command.sessionId)) {
        invalidateProjection(command.sessionId, true);
        globalThis.window?.__ACHBIT_DEBUG_UI__?.observe?.('conversation.composer', 'send.projection', {
          sessionId: reply.sessionId, commandId: reply.commandId, replyRevision: reply.revision, phase: 'inactive' });
        return;
      }
      const refresh = context.refresh;
      if (isSendReceipt && refresh?.generation === commandGeneration && refresh.sessionId === command.sessionId && !covered()) await refresh.promise;
      if (!covered()) await reconcileProjectionAfterReply(command.sessionId, reply.revision, commandGeneration, fullOwner);
      const diagnostics = globalThis.window?.__ACHBIT_DEBUG_UI__;
      if (isSendReceipt && diagnostics?.observe) {
        const state = get();
        const current = context.currentGeneration() === commandGeneration && state.sessionId === command.sessionId;
        const projection = state.projection;
        const adopted = current && projection?.sessionId === reply.sessionId && projection.revision >= reply.revision;
        diagnostics.observe('conversation.composer', 'send.projection', {
          sessionId: reply.sessionId, commandId: reply.commandId, replyRevision: reply.revision,
          revision: current ? projection?.revision : undefined, phase: adopted ? 'adopted' : current ? 'uncovered' : 'inactive',
        });
      }
    };
    if (isSendReceipt) {
      const publication = reconcile().catch(error => {
        globalThis.window?.__ACHBIT_DEBUG_UI__?.observe?.('conversation.composer', 'send.projection', {
          sessionId: reply.sessionId, commandId: reply.commandId, replyRevision: reply.revision, phase: 'failed' });
        if (context.currentGeneration() === commandGeneration) set({ error: `conversation_projection_reconcile_failed:${errorMessage(error)}`, errorSource: 'projection' });
      }).finally(() => {
        if (acceptedInputs.get(command.sessionId) === publication) acceptedInputs.delete(command.sessionId);
        clearReceipt();
      });
      if (context.currentGeneration() === commandGeneration) acceptedInputs.set(command.sessionId, publication);
      return reply;
    }
    try { await reconcile(); }
    catch (error) {
      const message = `conversation_projection_reconcile_failed:${errorMessage(error)}`;
      throw new Error(rejection ? `${rejection};${message}` : message);
    }
    clearReceipt();
    if (rejection) throw new Error(rejection);
    if (context.currentGeneration() === commandGeneration) set({ error: null, errorSource: null });
    return reply;
  }

  async function reconcileProjectionAfterReply(
    sessionId: string,
    replyRevision: number,
    commandGeneration: number,
    completeSnapshot = false,
  ): Promise<void> {
    if (get().sessionId !== sessionId || context.currentGeneration() !== commandGeneration) {
      if (completeSnapshot) await readSessionView(sessionId);
      return;
    }
    const view = await readSessionView(sessionId, context.signal);
    if (view.projection.revision < replyRevision) {
      throw new Error(
        `conversation_projection_behind_command_reply:${view.projection.revision}:${replyRevision}`,
      );
    }
    if (get().sessionId !== sessionId || context.currentGeneration() !== commandGeneration) return;
    set((state) => {
      return shouldApplyProjection(state.projection, view.projection)
        ? { ...view, ...projectModelSettings(view.projection) } : projectModelSettings(state.projection);
    });
  }

  function beginSubmission(): number {
    activeSubmissionCount += 1;
    set({ submitting: true, error: null, errorSource: null });
    return context.currentGeneration();
  }

  function endSubmission(submissionGeneration: number): void {
    if (context.currentGeneration() !== submissionGeneration) return;
    activeSubmissionCount -= 1;
    set({ submitting: activeSubmissionCount > 0 });
  }

  return {
    beginSubmission, endSubmission, submitDecision, submitExisting, submitCommandAndReconcile,
    reconcileProjectionAfterReply,
    resetSubmissions: () => { activeSubmissionCount = 0; },
    retireSession(id: string) {
      acceptedInputs.delete(id);
      for (const [key, decision] of decisionSubmissions) {
        if (decision.sessionId === id) decisionSubmissions.delete(key);
      }
    },
    resetHost() {
      acceptedInputs.clear();
      decisionSubmissions.clear();
    },
    pendingInput: (id: string) => acceptedInputs.get(id),
  };
}

export type CommandQueue = ReturnType<typeof createCommandQueue>;
