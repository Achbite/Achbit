import type { CommandPort } from './commandPorts.js';
import { type ConversationCommand, type CommandReply, decodeAgentSettings, type NewSessionEvent } from '@achbit/protocol';
import { acceptedReply } from './receipts.js';
import { validProfileId, validReasoningOverride, validWorkspaceBinding, validSessionIdentity } from './validation.js';
import { agentPresets } from '../agentConfiguration.js';


export async function handleRevoke(
  port: CommandPort,
  command: Extract<ConversationCommand, { type: 'approval.revoke' }>,
): Promise<CommandReply> {
  const snapshot = await port.loadSnapshot();
  if (!snapshot.state.shellAuthorizations.some(grant => grant.runId === command.runId && grant.authorityId === command.authorityId)) {
    return port.recordRejection(command, 'approval_grant_missing', 'The authorization ended or was revoked.');
  }
  return port.commitCommand(command, [{ type: 'approval.revoked', sessionId: port.sessionId, runId: command.runId,
    payload: { commandId: command.commandId, authorityId: command.authorityId } }], acceptedReply(command));
}

export async function handleModelSettings(
  port: CommandPort,
  command: Extract<ConversationCommand, { type: 'session.model-settings.set' }>,
): Promise<CommandReply> {
  if (!command.settings || !validProfileId(command.settings.profileId)
    || !validReasoningOverride(command.settings.reasoningEffortOverride)) {
    return await port.recordRejection(command, 'session_model_settings_invalid', 'Invalid conversation model settings.');
  }
  return await port.commitCommand(command, [{
    type: 'session.model-settings.updated', sessionId: port.sessionId,
    payload: { commandId: command.commandId, settings: { ...command.settings } },
  }], acceptedReply(command));
}

export async function handleSubagentSettings(
  port: CommandPort,
  command: Extract<ConversationCommand, { type: 'session.subagent-settings.set' }>,
): Promise<CommandReply> {
  let settings;
  try {
    settings = decodeAgentSettings(command.settings);
    agentPresets(settings);
  } catch (error) {
    return port.recordRejection(command, 'agent_settings_invalid', error instanceof Error ? error.message : String(error));
  }
  return port.commitCommand(command, [{ type: 'session.subagent-settings.updated', sessionId: port.sessionId,
    payload: { commandId: command.commandId, settings } }], acceptedReply(command));
}

export async function handleWorkspaceBindings(
  port: CommandPort,
  command: Extract<ConversationCommand, { type: 'session.workspaces.set' }>,
): Promise<CommandReply> {
  if (!Array.isArray(command.workspaceBindings) || !command.workspaceBindings.every(validWorkspaceBinding)
    || new Set(command.workspaceBindings.map(binding => binding.workspaceId)).size !== command.workspaceBindings.length) {
    return port.recordRejection(command, 'session_workspace_bindings_invalid', 'Invalid workspace directory.');
  }
  const snapshot = await port.loadSnapshot();
  if (JSON.stringify(command.workspaceBindings) === JSON.stringify(snapshot.state.creationWorkspaceBindings)) {
    return port.commitCommand(command, [], acceptedReply(command));
  }
  const workspaceBindings = [...new Map([...command.workspaceBindings, ...snapshot.state.sessionDirectoryIndexes]
    .map(binding => [binding.workspaceId, { ...binding }])).values()];
  const events: NewSessionEvent[] = [{ type: 'session.workspaces.updated', sessionId: port.sessionId,
    payload: { commandId: command.commandId, baseBindings: structuredClone(command.workspaceBindings), workspaceBindings } }];
  const active = snapshot.state.activePlanRef;
  const plan = active && snapshot.state.plans.find(candidate => candidate.planId === active.planId && candidate.revision === active.revision);
  if (plan && snapshot.state.run && ['running', 'waiting'].includes(snapshot.state.run.status)
    && plan.runId === snapshot.state.run.runId
    && plan.mutationManifest.some(operation => !workspaceBindings.some(binding => binding.workspaceId === operation.workspaceId))) {
    events.push({ type: 'plan.invalidated', sessionId: port.sessionId, runId: plan.runId,
      payload: { planId: plan.planId, revision: plan.revision, reason: 'The workspace directory was removed.', sourceFactRef: command.commandId } });
  }
  return port.commitCommand(command, events, acceptedReply(command));
}

export async function handleDirectoryIndexAttach(
  port: CommandPort,
  command: Extract<ConversationCommand, { type: 'session.directory-index.attach' }>,
): Promise<CommandReply> {
  if (!validWorkspaceBinding(command.workspaceBinding)) {
    return await port.recordRejection(
      command,
      'session_directory_index_invalid',
      'Invalid workspace identity in the directory index.',
    );
  }
  const snapshot = await port.loadSnapshot();
  if (snapshot.state.workspaceBindings.some((binding) => (
    binding.workspaceId === command.workspaceBinding.workspaceId
  ))) {
    return await port.recordRejection(
      command,
      'session_directory_index_duplicate',
      'This directory is already active in the current session.',
    );
  }
  const reply = await port.commitCommand(
    command,
    [{
      type: 'session.directory-index.attached',
      sessionId: port.sessionId,
      payload: {
        commandId: command.commandId,
        workspaceBinding: { ...command.workspaceBinding },
      },
    }],
    acceptedReply(command),
  );
  return reply;
}

export async function handleDirectoryIndexDetach(
  port: CommandPort,
  command: Extract<ConversationCommand, { type: 'session.directory-index.detach' }>,
): Promise<CommandReply> {
  if (!validSessionIdentity(command.workspaceId)) {
    return await port.recordRejection(
      command,
      'session_directory_index_invalid',
      'Invalid workspaceId in the directory index.',
    );
  }
  const snapshot = await port.loadSnapshot();
  if (!snapshot.state.sessionDirectoryIndexes.some((binding) => (
    binding.workspaceId === command.workspaceId
  ))) {
    return await port.recordRejection(
      command,
      'session_directory_index_not_attached',
      'This directory is not a removable index for the current session.',
    );
  }
  const events: NewSessionEvent[] = [{
      type: 'session.directory-index.detached',
      sessionId: port.sessionId,
      payload: { commandId: command.commandId, workspaceId: command.workspaceId },
    }];
  const activePlan = snapshot.state.activePlanRef
    ? snapshot.state.plans.find((candidate) => (
        candidate.planId === snapshot.state.activePlanRef?.planId
        && candidate.revision === snapshot.state.activePlanRef.revision
      ))
    : undefined;
  if (activePlan?.mutationManifest.some((operation) => (
    operation.workspaceId === command.workspaceId
  ))) {
    events.push({
      type: 'plan.invalidated',
      sessionId: port.sessionId,
      runId: activePlan.runId,
      payload: {
        planId: activePlan.planId,
        revision: activePlan.revision,
        reason: `The session no longer includes the workspace binding referenced by the plan: ${command.workspaceId}`,
        sourceFactRef: command.commandId,
      },
    });
  }
  const reply = await port.commitCommand(
    command,
    events,
    acceptedReply(command),
  );
  return reply;
}

export async function handleMessageFeedback(
  port: CommandPort,
  command: Extract<ConversationCommand, { type: 'message.feedback.set' }>,
): Promise<CommandReply> {
  if (!validSessionIdentity(command.messageId)) {
    return await port.recordRejection(
      command,
      'message_feedback_target_invalid',
      'Invalid feedback message ID.',
    );
  }
  const snapshot = await port.loadSnapshot();
  const message = snapshot.state.messages.find((candidate) => (
    candidate.messageId === command.messageId
  ));
  if (!message || message.role !== 'assistant') {
    return await port.recordRejection(
      command,
      'message_feedback_target_missing',
      'Feedback must reference an existing assistant message in this session.',
    );
  }
  const reply = await port.commitCommand(
    command,
    [{
      type: 'message.feedback.updated',
      sessionId: port.sessionId,
      payload: {
        commandId: command.commandId,
        messageId: command.messageId,
        feedback: command.feedback,
      },
    }],
    acceptedReply(command),
  );
  return reply;
}
