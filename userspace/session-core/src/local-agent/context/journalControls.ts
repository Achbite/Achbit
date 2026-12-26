import { isObservationMail, observationForModel } from '../observationDelivery.js';
import {
  type SessionEvent, SESSION_CONTROL_INTERACTION_REQUEST, SESSION_CONTROL_PLAN_PUBLISH,
  SESSION_CONTROL_TODO_UPDATE, SESSION_CONTROL_ARTIFACT_PRESENT, SESSION_CONTROL_PLUGIN_ACTIVATE,
  SESSION_CONTROL_AGENT, SESSION_CONTROL_SESSION,
} from '@achbit/protocol';
import type { JournalReplay } from './journalIndex.js';
import { attachToolCall, requiredProviderCallId } from './providerMessages.js';
import { LoopFailure } from '../loopFailure.js';
import { confirmedPlanResult, cancelledPlanResult } from '../planStage.js';
import { toolError, rejectionContent } from '../modelToolResult.js';
import { mountedSkillEntries } from '../skillPlugins.js';
import type { ContextMessageContribution } from '../plugins.js';


export function appendInteraction(
  event: Extract<SessionEvent, { type: 'interaction.requested' |
    'interaction.resolved' }>,
  replay: JournalReplay,
): void {
  const {
    messages, completionResults, orderedProviderCallIds, providerCallIdByLogicalCallId,
    interactionCallIds, interactions,
  } = replay;
  if (event.type === 'interaction.requested') {
    if (!orderedProviderCallIds.has(event.callId)) attachToolCall(messages, {
      callId: event.callId,
      providerCallId: event.payload.providerCallId,
      name: SESSION_CONTROL_INTERACTION_REQUEST,
      input: {
        kind: event.payload.kind,
        prompt: event.payload.prompt,
        options: event.payload.options,
        allowFreeform: event.payload.allowFreeform,
        ...(event.payload.mode ? { mode: event.payload.mode } : {}),
      },
    });
    if (event.payload.mode === 'continue') completionResults.set(event.callId, {
      contributionId: `interaction-pending:${event.payload.interactionId}`, contributionKind: 'journalMessages',
      sourceSequence: event.sequence,
      label: 'Question awaiting user', message: { role: 'tool', toolCallId: event.callId, providerCallId: event.payload.providerCallId,
        content: JSON.stringify({ interactionId: event.payload.interactionId, status: 'pending' }) },
    });
  } else if (event.type === 'interaction.resolved') {
    if (interactions.get(event.payload.interactionId)?.payload.mode === 'continue') return;
    const callId = interactionCallIds.get(event.payload.interactionId);
    if (!callId) {
      throw new LoopFailure('interaction_call_identity_missing', 'Missing LogicalCallId for the interaction.');
    }
    messages.push({
      contributionId: `interaction-result:${event.payload.interactionId}`,
      contributionKind: 'journalMessages',
      label: 'User response',
      message: {
        role: 'tool',
        toolCallId: callId,
        providerCallId: requiredProviderCallId(providerCallIdByLogicalCallId, callId),
        content: JSON.stringify({ response: event.payload.response }),
      },
    });
  }
}

export function appendPlanUpdate(
  event: Extract<SessionEvent, { type: 'plan.published' |
    'plan.confirmed' |
    'plan.revision.requested' |
    'plan.cancelled' |
    'plan.invalidated' }>,
  replay: JournalReplay,
): void {
  const { messages, events, orderedProviderCallIds, providerCallIdByLogicalCallId } = replay;
  if (event.type === 'plan.published') {
    if (orderedProviderCallIds.has(event.callId)) return;
    attachToolCall(messages, {
      callId: event.callId,
      providerCallId: event.payload.providerCallId,
      name: SESSION_CONTROL_PLAN_PUBLISH,
      input: {
        title: event.payload.title,
        summary: event.payload.summary,
        steps: event.payload.steps,
        mutationManifest: event.payload.mutationManifest,
      },
    });
  } else if (event.type === 'plan.confirmed') {
    messages.push({
      contributionId: `plan-result:${event.payload.planId}:${event.payload.revision}`,
      contributionKind: 'journalMessages',
      label: 'Plan confirmed by user',
      message: {
        role: 'tool',
        toolCallId: event.callId,
        providerCallId: requiredProviderCallId(providerCallIdByLogicalCallId, event.callId),
        content: JSON.stringify(confirmedPlanResult(event.payload)),
      },
    });
  } else if (event.type === 'plan.revision.requested') {
    messages.push({
      contributionId: `plan-revision-result:${event.payload.planId}:${event.payload.revision}`,
      contributionKind: 'journalMessages',
      label: 'Plan revision requested by user',
      message: {
        role: 'tool',
        toolCallId: event.callId,
        providerCallId: requiredProviderCallId(providerCallIdByLogicalCallId, event.callId),
        content: JSON.stringify({
          response: { kind: 'requestRevision', text: event.payload.text },
          planId: event.payload.planId,
          revision: event.payload.revision,
        }),
      },
    });
  } else if (event.type === 'plan.cancelled') {
    const result = cancelledPlanResult(event, events);
    messages.push({
      contributionId: `plan-cancel-result:${event.payload.planId}:${event.payload.revision}`,
      contributionKind: 'journalMessages',
      label: result.status === 'disabled' ? 'Plan mode disabled' : 'Plan cancelled',
      message: {
        role: 'tool',
        toolCallId: event.callId,
        providerCallId: requiredProviderCallId(providerCallIdByLogicalCallId, event.callId),
        content: JSON.stringify(result),
      },
    });
  } else if (event.type === 'plan.invalidated') {
    messages.push({
      contributionId: `plan-invalidated:${event.payload.planId}:${event.payload.revision}:${event.eventId}`,
      contributionKind: 'journalMessages',
      label: 'Plan expired',
      message: {
        role: 'system',
        content: 'The previously confirmed Plan scope has been withdrawn.',
      },
    });
  }
}

export function appendSessionUpdate(
  event: Extract<SessionEvent, { type: 'todo.updated' |
    'artifacts.presented' |
    'session.plugins.requested' |
    'session.plugins.failed' |
    'session.plugins.activated' }>,
  replay: JournalReplay,
): void {
  const {
    resultHandles, messages, completionResults, events, resourceGuidance, completedTurns,
    orderedProviderCallIds, activationFacts, providerCallIdByLogicalCallId,
  } = replay;
  if (event.type === 'todo.updated' && event.callId && event.payload.providerCallId) {
    if (!orderedProviderCallIds.has(event.callId)) attachToolCall(messages, {
      callId: event.callId, providerCallId: event.payload.providerCallId,
      name: SESSION_CONTROL_TODO_UPDATE,
      input: { items: event.payload.items },
    });
    completionResults.set(event.callId, {
      contributionId: `todo-update:${event.callId}`,
      sourceSequence: event.sequence,
      contributionKind: 'journalMessages', label: 'Todo update result',
      message: {
        role: 'tool', toolCallId: event.callId, providerCallId: event.payload.providerCallId,
        content: JSON.stringify({ accepted: true }),
      },
    });
  } else if (event.type === 'artifacts.presented') {
    const guidance = resourceGuidance.get(`artifact-presentation:${event.callId}`);
    if (!orderedProviderCallIds.has(event.callId)) attachToolCall(messages, {
      callId: event.callId, providerCallId: event.payload.providerCallId,
      name: SESSION_CONTROL_ARTIFACT_PRESENT, input: { items: event.payload.items },
    });
    completionResults.set(event.callId, {
      contributionId: `artifact-presentation:${event.callId}`, contributionKind: 'journalMessages', label: 'Artifacts presented',
      sourceSequence: event.sequence,
      message: { role: 'tool', toolCallId: event.callId, providerCallId: event.payload.providerCallId,
        content: JSON.stringify({ items: event.payload.items.map(item => ({ ...item, uri: `artifact://${item.artifactId}` })),
          ...(guidance ? { guidance } : {}) }) },
    });
  } else if (event.type === 'session.plugins.requested') {
    if (!completedTurns.get(event.payload.providerRequestId)?.payload.orderedCallIds.includes(event.callId)) {
      throw new LoopFailure('provider_call_result_completion_missing', 'Missing provider turn completion for plugin activation.');
    }
    if (!orderedProviderCallIds.has(event.callId)) attachToolCall(messages, { callId: event.callId,
      providerCallId: event.payload.providerCallId, name: SESSION_CONTROL_PLUGIN_ACTIVATE, input: { pluginUris: event.payload.pluginUris } });
  } else if (event.type === 'session.plugins.failed') {
    const { outcome, error } = event.payload;
    messages.push({ contributionId: `plugin-activation:${event.callId}`, contributionKind: 'journalMessages', label: 'Plugin activation result',
      message: { role: 'tool', toolCallId: event.callId, providerCallId: requiredProviderCallId(providerCallIdByLogicalCallId, event.callId),
        toolOutcome: outcome, content: JSON.stringify({ status: outcome, ...(outcome === 'notExecuted' ? { executed: false } : {}),
          error: toolError(error, resultHandles(event.callId)) }) },
    });
  } else if (event.type === 'session.plugins.activated') {
    const prepared = events.find(candidate => candidate.type === 'run.tools.prepared'
      && candidate.runId === event.runId
      && candidate.payload.toolView.kernelCatalogSnapshotRef === event.payload.kernelCatalogSnapshotRef);
    if (prepared?.type !== 'run.tools.prepared') throw new LoopFailure('plugin_activation_tool_view_missing', 'Plugin activation has no matching execution tool view.');
    const view = prepared.payload.toolView;
    const activatedTools = view.tools.filter(tool => tool.pluginUri && event.payload.pluginUris.includes(tool.pluginUri));
    const skillEntries = mountedSkillEntries(view.selectedPlugins.plugins.filter(plugin => event.payload.pluginUris.includes(plugin.uri)),
      view.tools, replay.reader?.tool.name);
    const guidance = resourceGuidance.get(`plugin-activation:${event.callId}`);

    // Previously a standalone success registered the call before its Provider turn settled.
    const registered = activationFacts.get(event.callId) === 'session.plugins.requested';
    if (!registered && !orderedProviderCallIds.has(event.callId)) {
      attachToolCall(messages, { callId: event.callId, providerCallId: event.payload.providerCallId,
        name: SESSION_CONTROL_PLUGIN_ACTIVATE, input: { pluginUris: event.payload.pluginUris } });
    }
    const result: ContextMessageContribution = {
      contributionId: `plugin-activation:${event.callId}`, contributionKind: 'journalMessages', label: 'Plugin loaded',
      sourceSequence: event.sequence,
      message: { role: 'tool', toolCallId: event.callId, providerCallId: event.payload.providerCallId,
        ...(registered ? { toolOutcome: 'completed' } : {}),
        content: JSON.stringify({ activated: event.payload.pluginUris, tools: activatedTools.filter(tool => tool.availability === 'callable').map(tool => ({ name: tool.name })),
          ...(skillEntries.length ? { skillEntries } : {}), ...(guidance ? { guidance } : {}) }) },
    };
    if (registered) messages.push(result);
    else completionResults.set(event.callId, result);
  }
}

export function appendAgentUpdate(
  event: Extract<SessionEvent, { type: 'agent.control.completed' |
    'session.control.completed' |
    'agent.task.completed' |
    'wake.triggered' |
    'agent.message.received' |
    'session.control.rejected' }>,
  replay: JournalReplay,
): void {
  const {
    resultHandles, messages, pendingRunEvidence, completionResults, callCodecs, orderedProviderCallIds,
    agentTasks, capacityResults, controlResults, returnedAgentResults,
  } = replay;
  if (event.type === 'agent.control.completed' || event.type === 'session.control.completed') {
    const view = controlResults.get(event.callId)!;
    if (!orderedProviderCallIds.has(event.callId)) {
      attachToolCall(messages, { callId: event.callId, providerCallId: event.payload.providerCallId,
        name: event.type === 'agent.control.completed' ? SESSION_CONTROL_AGENT : SESSION_CONTROL_SESSION, input: event.payload.operation });
    }
    completionResults.set(event.callId, {
      contributionId: `agent-control:${event.callId}`, contributionKind: 'journalMessages', label: 'Control result',
      sourceSequence: view.sourceSequence,
      message: { role: 'tool', toolCallId: event.callId, providerCallId: event.payload.providerCallId,
        ...(event.type === 'agent.control.completed' && event.payload.operation.action === 'send' && view.result.status === 'indeterminate'
          ? { toolOutcome: 'indeterminate' as const } : capacityResults.has(event.callId) && view.result.executed === false
            ? { toolOutcome: view.result.status === 'denied' ? 'denied' as const : view.result.status === 'cancelled' ? 'cancelled' as const : 'notExecuted' as const } : {}),
        content: JSON.stringify(view.result) },
    });
  } else if (event.type === 'agent.task.completed') {
    const task = agentTasks.get(event.payload.taskId);
    if (!task) throw new LoopFailure('agent_task_source_missing', 'Missing registered task source for subtask result.');
    if (!returnedAgentResults.has(event.payload.taskId)) pendingRunEvidence.push({
      contributionId: `agent-result:${event.payload.taskId}`, contributionKind: 'journalMessages', label: 'Subtask result',
      sourceSequence: event.sequence,
      message: { role: 'user', content: JSON.stringify({ type: 'agent.result', taskId: event.payload.taskId,
        agentId: task.agentSessionId, result: event.payload.result }) },
    });
  } else if (event.type === 'wake.triggered') {
    pendingRunEvidence.push({ contributionId: `scheduled-input:${event.eventId}`, contributionKind: 'journalMessages', label: 'Scheduled follow-up',
      sourceSequence: event.sequence, message: { role: 'user', content: event.payload.text } });
  } else if (event.type === 'agent.message.received') {
    if (isObservationMail(event.payload)) {
      const { sourceMemberId, deliveryId, text } = event.payload;
      pendingRunEvidence.push({ contributionId: `agent-message:${event.eventId}`, contributionKind: 'journalMessages',
        label: 'Attached instance observation', sourceSequence: event.sequence,
        message: observationForModel(sourceMemberId, deliveryId, text) });
      return;
    }
    if (replay.deliveredByWait.has(event.eventId)) return;
    pendingRunEvidence.push({ contributionId: `agent-message:${event.eventId}`, contributionKind: 'journalMessages', label: 'Collaborator message',
      sourceSequence: event.sequence,
      message: { role: 'user', content: JSON.stringify(event.payload.sourceMemberId ? {
        messageType: event.payload.messageType, deliveryMode: event.payload.deliveryMode, reviewStatus: event.payload.reviewStatus,
        text: event.payload.text, replyTo: event.payload.replyTo,
        resultRef: event.payload.resultRef, outcome: event.payload.outcome, replyMessageId: event.payload.replyMessageId,
        ...(event.payload.messageType === 'question' && event.payload.messageId ? {
          replyInstruction: 'To answer this question, call agent with replyWith and add your answer in text.',
          replyWith: { action: 'projectSend', to: [], type: 'answer', replyTo: event.payload.messageId },
        } : event.payload.senderAwaitingReply && event.payload.messageId ? {
          replyWith: { replyTo: event.payload.messageId },
        } : {}),
      } : { type: 'agent.message', agentId: event.payload.sourceSessionId, fromName: event.payload.sourceMemberName, messageId: event.payload.messageId,
        replyTo: event.payload.replyTo, messageType: event.payload.messageType, resultRef:event.payload.resultRef, outcome:event.payload.outcome,
        replyMessageId:event.payload.replyMessageId, tags:event.payload.tags, text: event.payload.text }) } });
  } else if (event.type === 'session.control.rejected') {
    if (!orderedProviderCallIds.has(event.callId)) {
      attachToolCall(messages, {
        callId: event.callId,
        providerCallId: event.payload.providerCallId,
        name: event.payload.toolName,
        input: event.payload.input,
      });
    }
    completionResults.set(event.callId, {
      contributionId: `session-control-rejection:${event.callId}`,
      sourceSequence: event.sequence,
      contributionKind: 'journalMessages',
      label: 'Session control rejection',
      message: {
        role: 'tool',
        toolCallId: event.callId,
        providerCallId: event.payload.providerCallId,
        toolOutcome: 'inputRejected',
        content: rejectionContent(event.payload.error, resultHandles(event.callId), callCodecs?.get(event.callId)?.codingTools, 'control'),
      },
    });
  }
}
