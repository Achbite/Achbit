import { CONVERSATION_COMMAND_VERSION, type CommandReply, type PlanResponse } from '@achbit/protocol';
import { selectPendingApproval } from '../../components/local-agent/composerDecisions';
import { normalizeUiLanguage, t } from '../../i18n';
import { useSettingsStore } from '../settingsStore';
import type { LocalAgentState, PlanTarget, SubmissionView } from './types';
import type { CommandQueue } from './commandQueue';
import { isLiveRun, nextId, requiredSession } from './selectors';

type DecisionActions = Pick<LocalAgentState,
  | 'setMessageFeedback' | 'editMessage' | 'rebindHost' | 'respondInteraction'
  | 'setPermissions' | 'revokeAuthorization' | 'respondApproval' | 'respondPlan'
  | 'cancelTool' | 'continueProvider' | 'reassessRun' | 'cancelRun'
>;

export function createDecisionActions(access: SubmissionView, commands: CommandQueue): DecisionActions {
  const { getState: get, setState: set, freshRun } = access;
  const { submitDecision, submitExisting, submitCommandAndReconcile } = commands;
  async function submitPlanResponse(
    response: PlanResponse,
    target: PlanTarget,
    submissionId?: string,
  ): Promise<CommandReply> {
    const { sessionId, runId, planId, revision } = target;
    const plan = (await freshRun(sessionId))?.pendingPlan;
    if (get().sessionId !== sessionId || !plan || plan.runId !== runId || plan.planId !== planId || plan.revision !== revision) {
      const message = t(normalizeUiLanguage(useSettingsStore.getState().effectiveSettings['workbench.language']), 'tui.childDecisionChanged');
      if (get().sessionId === sessionId) set({ error: message, errorSource: submissionId ? { kind: 'input', submissionId } : 'command' });
      throw new Error(message);
    }
    return await submitDecision(
      `plan:${sessionId}:${plan.runId}:${plan.planId}:${plan.revision}`,
      () => ({
        schemaVersion: CONVERSATION_COMMAND_VERSION,
        type: 'plan.respond',
        commandId: nextId('command'),
        sessionId,
        runId, planId, revision,
        response,
      }),
      submissionId,
    );
  }

  return {
    setMessageFeedback: async (messageId, feedback) => {
      const state = get();
      const sessionId = requiredSession(state);
      const target = state.projection?.messages.find((message) => message.messageId === messageId);
      if (!target || target.role !== 'assistant') throw new Error('message_feedback_target_invalid');
      return await submitExisting({
        schemaVersion: CONVERSATION_COMMAND_VERSION,
        type: 'message.feedback.set',
        commandId: nextId('command'),
        sessionId,
        messageId,
        feedback,
      });
    },

    editMessage: async (messageId, text, expectedRevision, submissionId) => {
      const state = get();
      const sessionId = requiredSession(state);
      const target = state.projection?.messages.find((message) => message.messageId === messageId);
      if (!target || target.role !== 'user' || target.replyToInteraction) throw new Error('message_edit_target_invalid');
      return await submitExisting({
        schemaVersion: CONVERSATION_COMMAND_VERSION, type: 'message.edit', commandId: nextId('command'),
        sessionId, messageId, text, expectedRevision,
      }, submissionId);
    },

    rebindHost: async (hostBinding, { sessionId, runId, binding }) => {
      const run = (await freshRun(sessionId))?.run;
      if (run?.status !== 'waiting' || run.runId !== runId || !run.hostBinding
        || run.hostBinding.hostInstanceId !== binding.hostInstanceId || run.hostBinding.windowLabel !== binding.windowLabel) throw new Error('host_rebind_not_waiting');
      return submitCommandAndReconcile({
        schemaVersion: CONVERSATION_COMMAND_VERSION, type: 'run.host.rebind', commandId: `command:${crypto.randomUUID()}`,
        sessionId, runId: run.runId, expectedHostBinding: run.hostBinding, hostBinding,
      });
    },
    respondInteraction: async (response, interactionId, submissionId) => {
      const state = get();
      const sessionId = requiredSession(state);
      const owner = access.currentGeneration();
      const id = interactionId ?? state.projection?.pendingInteraction?.interactionId;
      const shown = state.projection?.interactions.find(item => item.interactionId === id && item.status === 'pending');
      const changed = () => {
        const error = 'interaction_response_missing';
        if (access.currentGeneration() === owner && get().sessionId === sessionId) set({ error, errorSource: submissionId ? { kind: 'input', submissionId } : 'command' });
        return new Error(error);
      };
      if (!shown || state.projection?.sessionId !== sessionId || !response.trim()) throw changed();
      const current = await freshRun(sessionId, shown.runId);
      const interaction = current?.interactions.find(item => item.interactionId === id && item.status === 'pending');
      if (access.currentGeneration() !== owner || get().sessionId !== sessionId) throw new Error('conversation_session_changed');
      if (!interaction || current?.run?.runId !== shown.runId || !['running', 'waiting'].includes(current.run.status)
        || interaction.runId !== shown.runId || interaction.callId !== shown.callId) throw changed();
      return await submitDecision(
        `interaction:${sessionId}:${interaction.runId}:${interaction.interactionId}`,
        () => ({
          schemaVersion: CONVERSATION_COMMAND_VERSION,
          type: 'interaction.respond',
          commandId: nextId('command'),
          sessionId,
          runId: interaction.runId,
          interactionId: interaction.interactionId,
          response: response.trim(),
        }),
        submissionId,
      );
    },

    setPermissions: async (patches) => {
      const sessionId = requiredSession(get());
      return submitDecision(`permissions:${sessionId}`, () => ({
        schemaVersion: CONVERSATION_COMMAND_VERSION, type: 'session.permissions.set',
        commandId: nextId('command'), sessionId, patches,
      }));
    },
    revokeAuthorization: async (authorityId) => {
      const sessionId = requiredSession(get());
      const grant = get().projection?.shellAuthorizations.find(item => item.authorityId === authorityId);
      if (!grant) throw new Error('approval_grant_missing');
      return submitDecision(`revoke:${sessionId}:${authorityId}`, () => ({
        schemaVersion: CONVERSATION_COMMAND_VERSION, type: 'approval.revoke',
        commandId: nextId('command'), sessionId, runId: grant.runId, authorityId,
      }));
    },

    respondApproval: async (decision, authorizationScope, target) => {
      const state = get();
      const sessionId = requiredSession(state);
      if (sessionId !== target.sessionId) throw new Error('approval_response_missing');
      const view = await freshRun(sessionId);
      const approval = selectPendingApproval(view, target);
      if (!approval || view?.run?.approvalRecovery) throw new Error('approval_response_missing');
      return await submitDecision(
        `approval:${sessionId}:${approval.runId}:${approval.approvalId}`,
        () => ({
          schemaVersion: CONVERSATION_COMMAND_VERSION,
          type: 'approval.respond',
          commandId: nextId('command'),
          sessionId,
          runId: approval.runId,
          callId: approval.callId,
          approvalId: approval.approvalId,
          decision,
          ...(authorizationScope ? { authorizationScope } : {}),
        }),
      );
    },

    respondPlan: async (response, target, submissionId) => submitPlanResponse(response, target, submissionId),

    cancelTool: async (sessionId, runId, callId) => {
      const view = await freshRun(sessionId);
      if (view?.run?.runId !== runId || !view.activities.some(a => a.kind === 'tool' && a.runId === runId
        && a.callId === callId && a.status === 'active')) throw new Error('tool_not_active');
      return submitDecision(`cancel-tool:${sessionId}:${runId}:${callId}`, () => ({
        schemaVersion: CONVERSATION_COMMAND_VERSION, type: 'tool.cancel', commandId: nextId('command'), sessionId, runId, callId,
      }));
    },

    continueProvider: async (sessionId, runId) => {
      const run = (await freshRun(sessionId))?.run;
      if (run?.runId !== runId || run.status !== 'failed') throw new Error('run_not_current');
      return submitDecision(`continue-provider:${sessionId}:${runId}`, () => ({
        schemaVersion: CONVERSATION_COMMAND_VERSION, type: 'provider.continue', commandId: nextId('command'), sessionId, runId,
      }));
    },

    reassessRun: async (sessionId, runId) => {
      const run = (await freshRun(sessionId))?.run;
      if (run?.runId !== runId || (run.approvalRecovery !== 'reassess' && run.approvalRecovery !== 'retry')) throw new Error('run_not_current');
      return submitDecision(`reassess:${sessionId}:${runId}`, () => ({
        schemaVersion: CONVERSATION_COMMAND_VERSION, type: 'run.reassess', commandId: nextId('command'), sessionId, runId,
      }));
    },

    cancelRun: async (sessionId, runId) => {
      const run = (await freshRun(sessionId))?.run;
      if (!run || run.runId !== runId || (!isLiveRun(run) && run.status !== 'releaseFailed')) {
        if (get().sessionId === sessionId) set({ error: t(normalizeUiLanguage(useSettingsStore.getState().effectiveSettings['workbench.language']), 'tui.childDecisionChanged'), errorSource: 'command' });
        throw new Error('run_not_current');
      }
      return await submitDecision(`cancel:${sessionId}:${runId}`, () => ({
        schemaVersion: CONVERSATION_COMMAND_VERSION,
        type: 'run.cancel',
        commandId: nextId('command'),
        sessionId,
        runId,
      }));
    },
  };
}
