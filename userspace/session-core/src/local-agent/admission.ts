import { decodeAgentCapabilities, decodeAgentSettings, decodeContextManagementSettings, isManagedProcessSnapshot } from '@achbit/protocol';
import { isSessionAuthorizationScope } from '@achbit/protocol';
import { isLocalAgentErrorValue, SESSION_CONTROL_PLUGIN_ACTIVATE, SESSION_EVENT_VERSION } from '@achbit/protocol';
import type { CommandReply, ConversationCommand, NewSessionEvent, SessionEvent } from '@achbit/protocol';
import { pendingToolRequests, type LoopSnapshot } from './loop.js';
import { activeSessionEvents } from './conversationHistory.js';
import { recoverSession, reduceSession } from './reducer.js';
import { admitModelView } from './modelView.js';
import { deliveredByRequest, deliveryKey } from './processDelivery.js';
import { capacityTicket, type CapacityCall } from './agentCapacity.js';
import { approvalNeedsAgentReview } from './approvalReview.js';
import { controlWait, pendingWakeups, projectTicket } from './sessionWake.js';
import { requestResourceBindings } from './workspaceBindings.js';
import { activationDirectoryIds } from './resourceProjection.js';
import { setupInputError, setupRequestError, isPluginSetup } from './pluginSetup.js';
import { decodeSessionControlCall } from './sessionControls.js';

/** New writes are admitted here; replay preserves already-recorded failure facts. */
export function admitSessionEvents(
  current: LoopSnapshot,
  events: readonly NewSessionEvent[],
  command?: { input: ConversationCommand; reply: Omit<CommandReply, 'revision'> },
): void {
  if (command) admitCommandBatch(current, command.input, events, command.reply);
  // Only subsequent events need the tentative history. Never append to the caller's snapshot.
  let state = current.state;
  let journal: SessionEvent[] | undefined;
  let active: SessionEvent[] | undefined;
  for (const [index, event] of events.entries()) {
    admitEvent({ state, journalEvents: journal ?? current.journalEvents, events: active ?? current.events }, event, events, index);
    const candidate = {
      ...event, schemaVersion: SESSION_EVENT_VERSION,
      eventId: 'admission', sequence: state.revision + 1,
      occurredAt: '1970-01-01T00:00:00.000Z',
    } as SessionEvent;
    if (event.type === 'conversation.revised') {
      (journal ??= [...current.journalEvents]).push(candidate);
      active = activeSessionEvents(journal);
      state = recoverSession(state.sessionId, journal);
    } else {
      state = reduceSession(state, candidate);
      if (index + 1 < events.length) {
        (journal ??= [...current.journalEvents]).push(candidate);
        (active ??= [...current.events]).push(candidate);
      }
    }
  }
}

function admitCommandBatch(current: LoopSnapshot, command: ConversationCommand, events: readonly NewSessionEvent[], reply: Omit<CommandReply, 'revision'>): void {
  if (reply.sessionId !== command.sessionId || reply.commandId !== command.commandId
    || events.some((event) => event.sessionId !== command.sessionId)) throw new Error('session_command_identity_mismatch');
  if (reply.status === 'rejected') {
    if (events.length) throw new Error('rejected_command_event_batch_invalid');
    return;
  }
  if (command.type === 'run.reassess') {
    const [start, timing] = events;
    if (events.length !== 2 || start?.type !== 'run.started' || start.payload.reassessedRunId !== command.runId
      || timing?.type !== 'run.timing.updated' || timing.runId !== start.runId) throw new Error('run_reassessment_batch_invalid');
    return;
  }
  if (command.type === 'provider.continue') {
    const [start, timing] = events;
    if (events.length && (events.length !== 2 || start?.type !== 'run.started'
      || start.payload.continuation?.runId !== command.runId || timing?.type !== 'run.timing.updated'
      || timing.runId !== start.runId)) throw new Error('provider_continuation_batch_invalid');
    return;
  }
  if (command.type === 'run.host.rebind') {
    const event = events[0];
    if (events.length !== 1 || event?.type !== 'run.host.rebound' || event.runId !== command.runId
      || event.payload.commandId !== command.commandId
      || event.payload.previousBinding.hostInstanceId !== command.expectedHostBinding.hostInstanceId
      || event.payload.previousBinding.windowLabel !== command.expectedHostBinding.windowLabel
      || event.payload.hostBinding.hostInstanceId !== command.hostBinding.hostInstanceId
      || event.payload.hostBinding.windowLabel !== command.hostBinding.windowLabel) throw new Error('host_rebind_command_event_invalid');
    return;
  }
  if (command.type === 'session.collaboration.set') {
    const restoreFull = command.role === 'planner' && current.state.mode === 'minimal';
    const first = events[0];
    if (restoreFull && (first?.type !== 'session.mode.updated' || first.payload.commandId !== command.commandId
      || first.payload.mode !== 'full')) throw new Error('session_role_command_event_invalid');
    const roleEvents = restoreFull ? events.slice(1) : events;
    if (roleEvents.length !== Number(current.state.collaborationRole !== command.role) || roleEvents.some(event =>
      event.type !== 'session.collaboration.updated' || event.payload.commandId !== command.commandId
      || event.payload.role !== command.role)) throw new Error('session_role_command_event_invalid');
    return;
  }
  if (command.type === 'session.mode.set') {
    if (events.length > 1 || events.some(event => event.type !== 'session.mode.updated'
      || event.payload.commandId !== command.commandId || event.payload.mode !== command.mode)) {
      throw new Error('session_mode_command_event_invalid');
    }
    return;
  }
  if (command.type !== 'plan.respond') return;
  const decisions = events.filter((event) => (event.type === 'plan.confirmed'
    || event.type === 'plan.revision.requested' || event.type === 'plan.cancelled')
    && event.payload.planId === command.planId && event.payload.revision === command.revision
    && event.payload.commandId === command.commandId);
  const todos = events.filter(event => event.type === 'todo.updated');
  const expected = { confirm: 'plan.confirmed', requestRevision: 'plan.revision.requested', cancel: 'plan.cancelled' } as const;
  if (decisions.length !== 1 || decisions[0].type !== expected[command.response.kind]
    || todos.length !== 0) throw new Error('plan_command_event_batch_invalid');
}

function admitActivationRequest({ state, events }: LoopSnapshot,
  event: Extract<NewSessionEvent, { type: 'session.plugins.requested' | 'session.plugins.activated' }>, batch: readonly NewSessionEvent[], index: number): void {
  const { providerCallId, pluginUris } = event.payload;
  const receipt = state.contextCompositions.find(item => item.runId === event.runId && !state.providerTurns[item.providerRequestId]);
  const runtime = state.runRuntimeSnapshots[event.runId];
  const view = state.runToolViews[event.runId] ?? runtime;
  const offered = receipt?.tools.find(tool => tool.canonicalName === SESSION_CONTROL_PLUGIN_ACTIVATE);
  if (!receipt || receipt.purpose !== 'agent' || receipt.responseConstraint !== 'normal'
    || event.type === 'session.plugins.requested' && (event.payload.providerRequestId !== receipt.providerRequestId
      || receipt.kernelCatalogSnapshotRef !== view.kernelCatalogSnapshotRef)
    || runtime.mode === 'minimal' || runtime.toolSelection?.plugins === false
    || runtime.toolSelection?.controls && !runtime.toolSelection.controls.includes(SESSION_CONTROL_PLUGIN_ACTIVATE)
    || !offered || offered.origin !== 'sessionControl' || offered.availability !== 'callable' || offered.itemId !== offered.canonicalName
    || !view.providerToolAliases.some(alias => alias.canonicalName === offered.canonicalName && alias.wireName === offered.wireName)) {
    throw new Error('plugin_activation_source_missing');
  }
  if (event.type === 'session.plugins.requested'
    && JSON.stringify(event.payload.workspaceBindingIds) !== JSON.stringify(activationDirectoryIds(events, receipt.sequence))) {
    throw new Error('plugin_activation_directory_mismatch');
  }
  decodeSessionControlCall(event.callId, SESSION_CONTROL_PLUGIN_ACTIVATE, { pluginUris });
  // Registration and the completed provider reply are one append. A declared name or an
  // ordered logical ID alone is not evidence that the provider requested these URIs.
  const completion = batch.find((fact, i) => i > index && fact.type === 'provider.turn.settled' && fact.runId === event.runId
    && fact.payload.providerRequestId === receipt.providerRequestId);
  if (completion?.type !== 'provider.turn.settled' || completion.payload.outcome !== 'completed' || completion.payload.purpose !== 'agent') {
    throw new Error('plugin_activation_turn_missing');
  }
  const turn = completion.payload;
  const calls = turn.toolCallInputs?.map(call => ({ ...call, wireName: undefined })) ?? turn.orderedOutputBlocks?.flatMap(block =>
    block.kind === 'toolCall' || block.kind === 'toolCallRejected' ? [{ callId: block.callId, providerCallId: block.providerCallId,
      toolName: block.toolName, wireName: block.item.name, arguments: block.item.arguments, error: block.kind === 'toolCallRejected' ? block.error : undefined }] : []);
  const source = calls?.find(call => call.callId === event.callId);
  if (!calls || !source || event.type === 'session.plugins.activated' && calls.length !== 1
    || source.error || source.toolName !== offered.canonicalName || source.providerCallId !== providerCallId
    || source.wireName !== undefined && source.wireName !== offered.wireName || typeof source.arguments !== 'string'
    || new Set(calls.map(call => call.callId)).size !== calls.length || new Set(calls.map(call => call.providerCallId)).size !== calls.length
    || calls.some(call => !call.callId || !call.providerCallId || call.providerCallId === call.callId)) throw new Error('plugin_activation_call_mismatch');
  const nativeCalls = new Map(turn.providerReplay?.content.filter(block => block.type === 'tool_use').map(block => [block.id, block]));
  const native = nativeCalls.get(providerCallId);
  const input = JSON.stringify({ pluginUris });
  let original: unknown;
  try { original = JSON.parse(source.arguments); } catch { throw new Error('plugin_activation_input_mismatch'); }
  if (JSON.stringify(original) !== input
    || turn.providerReplay && (native?.name !== offered.wireName || JSON.stringify(native.input) !== input)) throw new Error('plugin_activation_input_mismatch');
  const kernelRequests = new Set(batch.flatMap(fact => fact.type === 'tool.requested' && fact.runId === event.runId ? [fact.callId] : []));
  // Hosted capabilities share the request receipt, not the local function-call namespace.
  const localFunctions = receipt.tools.filter(tool => tool.origin !== 'providerHosted');
  const declarations = new Map(localFunctions.map(tool => [tool.canonicalName, tool]));
  const setups: { name: string; registrationId: string }[] = [];
  for (const call of calls) {
    if (call === source) continue;
    const wire = call.wireName ?? nativeCalls.get(call.providerCallId)?.name;
    if (call.error?.code === 'provider_tool_alias_unknown') {
      if (localFunctions.some(tool => tool.wireName === (wire ?? call.toolName))) throw new Error('plugin_activation_batch_invalid');
      continue;
    }
    const tool = declarations.get(call.toolName);
    if (!tool || !['coreBuiltin', 'extension'].includes(tool.origin) || tool.availability !== 'callable'
      || wire !== undefined && wire !== tool.wireName) {
      throw new Error('plugin_activation_batch_invalid');
    }
    if (isPluginSetup(call.toolName) && typeof call.arguments === 'string') {
      let input: unknown;
      try { input = JSON.parse(call.arguments); } catch { /* already rejected during decoding */ }
      const id = input && typeof input === 'object' && 'registrationId' in input ? input.registrationId : undefined;
      const expected = setupRequestError(events, event.runId, setups, call.toolName, id);
      if (expected) {
        if (kernelRequests.has(call.callId) || JSON.stringify(call.error) !== JSON.stringify(setupInputError(expected, call.providerCallId))) {
          throw new Error('plugin_activation_batch_invalid');
        }
      } else if (call.error?.code.startsWith('plugin_setup_')) throw new Error('plugin_activation_batch_invalid');
      else if (!call.error && typeof id === 'string') setups.push({ name: call.toolName, registrationId: id });
    }
    if (!call.error && !kernelRequests.has(call.callId)) throw new Error('plugin_activation_batch_invalid');
  }
}

function admitEvent(snapshot: LoopSnapshot, event: NewSessionEvent, batch: readonly NewSessionEvent[], index: number): void {
  const { state, events } = snapshot;
  if (event.sessionId !== state.sessionId) throw new Error('session_event_identity_mismatch');
  const runId = 'runId' in event ? event.runId : undefined;
  const hasPendingProvider = () => state.contextCompositions.some((receipt) => receipt.runId === runId
    && !state.providerTurns[receipt.providerRequestId]);
  const userInput = event.type === 'input.accepted' || event.type === 'message.committed' && event.payload.role !== 'assistant';
  const revokedGrant = event.type === 'approval.revoked'
    ? state.shellAuthorizations.find((grant) => grant.authorityId === event.payload.authorityId && grant.runId === event.runId)
    : undefined;
  if (event.type === 'approval.revoked' && !revokedGrant) throw new Error('approval_grant_missing');
  if (runId && event.type !== 'run.started' && !userInput && !(revokedGrant && isSessionAuthorizationScope(revokedGrant.scope))
    && (state.run?.runId !== runId || state.tokenUsageHistory[runId]?.outcome)) {
    throw new Error('session_event_run_not_active');
  }
  switch (event.type) {
    case 'session.collaboration.updated':
      if (!['standard', 'planner'].includes(event.payload.role)) throw new Error('session_role_invalid');
      break;
    case 'session.mode.updated':
      if (!['minimal', 'full'].includes(event.payload.mode)) throw new Error('session_mode_invalid');
      break;
    case 'session.subagent-settings.updated':
      decodeAgentSettings(event.payload.settings);
      break;
    case 'session.created':
      if (state.revision !== 0) throw new Error('session_creation_duplicate');
      if (event.payload.subagentSettings) decodeAgentSettings(event.payload.subagentSettings);
      break;
    case 'run.started':
      if (event.payload.reassessedRunId !== undefined) {
        const source = state.run;
        if (source?.runId !== event.payload.reassessedRunId || source.status !== 'cancelled'
          || source.approvalRecovery !== 'retry' || event.payload.continuation || event.payload.contextStart
          || state.tokenUsageHistory[source.runId]?.inputMessageId !== event.payload.inputMessageId) {
          throw new Error('run_reassessment_source_invalid');
        }
      }
      if (event.payload.continuation) {
        const { runId, providerRequestId, retryAt } = event.payload.continuation;
        const failure = state.failureSnapshots[runId];
        if (state.run?.runId !== runId || state.run.status !== 'failed' || failure?.providerRequestId !== providerRequestId
          || failure.pendingCallIds.length || failure.error.diagnostics?.providerError?.retryDirective !== 'NO_MORE_RETRY'
          || retryAt !== (failure.error.diagnostics.providerError.retryAt ?? 0)) throw new Error('provider_continuation_source_invalid');
      }
      if (event.payload.contextStart) {
        const boundary = event.payload.contextStart.historyThroughSequence;
        const input = events.find(item => item.type === 'message.committed' && item.payload.messageId === event.payload.inputMessageId);
        if (!Number.isSafeInteger(boundary) || boundary < 1 || !input || boundary >= input.sequence
          || event.payload.contextStart.previousProfileId !== (state.run ? state.runRuntimeSnapshots[state.run.runId]?.provider.profileId : undefined)) {
          throw new Error('model_context_boundary_invalid');
        }
      }
      decodeAgentCapabilities(event.payload.runtimeSnapshot.agentCapabilities);
      if (event.payload.runtimeSnapshot.subagentSettings !== undefined || event.payload.runtimeSnapshot.agentToolsEnabled === true) {
        decodeAgentSettings(event.payload.runtimeSnapshot.subagentSettings);
      }
      decodeContextManagementSettings(event.payload.runtimeSnapshot.contextManagement);
      if (state.run && ['running', 'waiting', 'releasing', 'releaseFailed'].includes(state.run.status)) {
        throw new Error('session_run_already_active');
      }
      break;
    case 'conversation.revised': {
      const source = snapshot.journalEvents.find((item) => item.sequence === event.payload.fromSequence);
      if (event.payload.throughSequence !== state.revision || source?.type !== 'input.accepted'
        || source.payload.messageId !== event.payload.messageId) {
        throw new Error('conversation_revision_range_invalid');
      }
      break;
    }
    case 'message.committed':
      if (event.payload.branchOrigin) throw new Error('branch_import_creation_only');
      if ('assignmentTaskId' in event.payload && (event.payload.role !== 'user' || !state.agentContext)) {
        throw new Error('agent_assignment_input_invalid');
      }
      if (event.payload.role === 'user' && event.runId && event.payload.filesystemReferences?.length) {
        if (hasPendingProvider() || pendingToolRequests(events, event.runId).length) throw new Error('input_resources_turn_active');
      }
    case 'narrative.committed':
      if ('providerRequestId' in event.payload) {
        const requestId = event.payload.providerRequestId;
        if (state.messages.some((message) => message.role === 'assistant' && message.runId === runId
          && message.providerRequestId === requestId)) throw new Error('provider_output_duplicate');
      }
      break;
    case 'interaction.requested':
      if (state.activities['interaction:' + event.payload.interactionId]) throw new Error('interaction_identity_duplicate');
      // Provider-origin calls must belong to the unfinished composition.
    case 'tool.requested':
    case 'plan.published':
    case 'session.control.rejected':
    case 'agent.control.completed':
    case 'session.control.completed':
      if (event.type === 'agent.control.completed' || event.type === 'session.control.completed') {
        const wait = controlWait(event.payload.result);
        if (wait) {
          const operation = event.payload.operation;
          const composition = events.findLast(item => item.type === 'context.composed' && item.runId === event.runId
            && item.payload.purpose === 'agent');
          if (composition?.type !== 'context.composed' || wait.afterSequence !== composition.payload.modelView?.throughSequence
            || operation.action !== 'wait' && !(event.type === 'agent.control.completed' && projectTicket(operation,event.payload.result))
              && !(event.type === 'agent.control.completed' && operation.action === 'spawn'
              && operation.delivery === 'wait' && typeof event.payload.result.taskId === 'string')
            || wait.deadline !== undefined && (event.type !== 'session.control.completed' || typeof operation.timeoutSeconds !== 'number')) {
            throw new Error('control_wait_identity_invalid');
          }
        }
      }
    case 'artifacts.presented':
      if (!hasPendingProvider()) throw new Error('provider_turn_composition_missing');
      break;
    case 'session.plugins.requested':
      admitActivationRequest(snapshot, event, batch, index);
      break;
    case 'session.plugins.preparing':
    case 'session.plugins.failed': {
      const slot = state.pendingPluginActivation;
      if (!slot || slot.runId !== event.runId || slot.callId !== event.callId
        || !state.providerTurns[slot.providerRequestId]?.orderedCallIds?.includes(slot.callId)) throw new Error('plugin_activation_request_missing');
      if (event.type === 'session.plugins.preparing') {
        if (hasPendingProvider() || pendingToolRequests(events, event.runId).length) throw new Error('plugin_activation_siblings_pending');
      } else if (!isLocalAgentErrorValue(event.payload.error)
        || !state.runRuntimeReleases[event.runId] && !['running', 'waiting'].includes(state.run!.status)) throw new Error('plugin_activation_failure_invalid');
      break;
    }
    case 'session.plugins.activated': {
      const legacy = !state.pendingPluginActivation;
      if (legacy) {
        // Legacy writers put provider settlement between the success and its prepared view.
        if (!hasPendingProvider()) throw new Error('provider_turn_composition_missing');
        admitActivationRequest(snapshot, event, batch, index);
      }
      const publication = legacy ? batch.find((fact, i) => i > index && fact.type === 'run.tools.prepared' && fact.runId === event.runId) : batch[index + 1];
      if (!legacy && hasPendingProvider() || state.run?.status !== 'running' || publication?.type !== 'run.tools.prepared'
        || publication.runId !== event.runId || publication.payload.toolView.kernelCatalogSnapshotRef !== event.payload.kernelCatalogSnapshotRef
        || event.payload.pluginUris.some(uri => !publication.payload.toolView.selectedPlugins.plugins.some(plugin => plugin.uri === uri))) {
        throw new Error('plugin_activation_publication_mismatch');
      }
      break;
    }
    case 'todo.updated': {
      if (event.callId) {
        if (!hasPendingProvider()) throw new Error('provider_turn_composition_missing');
      } else {
        const confirmed = events.at(-1);
        const plan = confirmed?.type === 'plan.confirmed' && state.plans.find(plan =>
          plan.planId === confirmed.payload.planId && plan.revision === confirmed.payload.revision);
        if (!plan || plan.runId !== runId || state.todoList?.runId === runId
          || event.payload.items.length !== plan.steps.length
          || event.payload.items.some((item, index) => item.text !== plan.steps[index].title || item.status !== 'pending')) {
          throw new Error('todo_initialization_invalid');
        }
      }
      break;
    }
    case 'plan.review.requested': {
      const plan = state.pendingPlan;
      if (!plan || plan.planId !== event.payload.planId || plan.revision !== event.payload.revision
        || plan.callId !== event.callId || plan.review?.status === 'reviewing') throw new Error('plan_review_not_pending');
      break;
    }
    case 'plan.reviewed': {
      const plan = state.pendingPlan;
      const turn = state.providerTurns[event.payload.providerRequestId];
      if (!plan || plan.planId !== event.payload.planId || plan.revision !== event.payload.revision
        || plan.review?.providerRequestId !== event.payload.providerRequestId || plan.callId !== event.callId
        || (!event.payload.error && (!turn || turn.purpose !== 'approvalReview' || turn.outcome !== 'completed'))
        || (event.payload.error && event.payload.decision === 'allow')) throw new Error('plan_review_result_invalid');
      break;
    }
    case 'plan.confirmed':
      if (event.payload.source === 'agent' && (state.publishedPermissions?.['agent.permissions.workspaceMutation']
        ?? state.permissionOverrides['agent.permissions.workspaceMutation']
        ?? state.runRuntimeSnapshots[event.runId]?.permissions['agent.permissions.workspaceMutation']) === 'review') {
        const plan = state.plans.find(item => item.planId === event.payload.planId && item.revision === event.payload.revision);
        if (plan?.review?.decision !== 'allow' || plan.review.error) throw new Error('plan_review_authority_missing');
      }
      if (event.payload.source === 'sessionWorkdir' && event.payload.authorities.length) throw new Error('workdir_plan_authority_invalid');
      if (event.payload.source === 'parent' && (!state.agentContext || !event.payload.authorities.length
        || event.payload.authorities.some(authority => authority.sessionId === state.sessionId))) throw new Error('parent_plan_reference_missing');
      break;
    case 'wake.scheduled':
      if (events.some(item => item.type === 'wake.scheduled' && item.payload.scheduleId === event.payload.scheduleId)
        || !Number.isSafeInteger(event.payload.dueAt) || event.payload.dueAt < 0 || !event.payload.text.trim()) throw new Error('schedule_invalid');
      break;
    case 'wake.cancelled':
    case 'wake.triggered': {
      const pending = pendingWakeups(events, event.runId).get(event.payload.scheduleId);
      if (!pending || event.type === 'wake.triggered' && event.payload.text !== pending.payload.text) throw new Error('schedule_not_pending');
      break;
    }
    case 'agent.task.created':
    case 'agent.capacity.settled': {
      const call = events.find((e): e is CapacityCall => e.type === 'agent.control.completed'
        && e.runId === event.runId && e.callId === event.callId);
      const ticket = call && capacityTicket(call.payload.result);
      if (!ticket) {
        if (event.type === 'agent.capacity.settled') throw new Error('agent_capacity_ticket_missing');
        break; // Ordinary dispatches use the original reservation path.
      }
      const decision = events.find(e => e.type === 'approval.resolved' && e.runId === event.runId && e.callId === event.callId
        && e.payload.approvalId === ticket.approvalId);
      const authorized = decision?.type === 'approval.resolved' && decision.payload.decision === 'allow' && !decision.payload.authorizationScope;
      const created = events.find(e => e.type === 'agent.task.created' && e.runId === event.runId && e.callId === event.callId);
      if (events.some(e => e.type === 'agent.capacity.settled' && e.runId === event.runId && e.callId === event.callId)) {
        throw new Error('agent_capacity_already_settled');
      }
      if (event.type === 'agent.task.created') {
        if (!authorized || created || call.payload.operation.task !== event.payload.text
          || (call.payload.operation.action === 'spawn' ? (!event.payload.createsAgent || call.payload.operation.name !== event.payload.displayName
            || call.payload.operation.delivery !== event.payload.delivery) : (event.payload.createsAgent || call.payload.operation.agentId !== event.payload.agentSessionId))) {
          throw new Error('agent_capacity_dispatch_mismatch');
        }
      } else {
        const task = created?.type === 'agent.task.created' && state.agentTasks.find(t => t.taskId === created.payload.taskId);
        const { result } = event.payload;
        const released = !!state.runRuntimeReleases[event.runId];
        const valid = result.executed === false ? !(task && task.childRunId) && (
          result.status === 'denied' ? decision?.type === 'approval.resolved' && decision.payload.decision === 'deny'
            : result.status === 'cancelled' ? released && state.pendingRunSettlements[event.runId]?.outcome === 'cancelled'
              : result.status === 'notStarted' && (authorized || released))
          : authorized && task && task.childRunId && result.taskId === task.taskId && result.agentId === task.agentSessionId;
        if (ticket.approvalId !== event.payload.approvalId || !valid) throw new Error('agent_capacity_result_mismatch');
      }
      break;
    }
    case 'approval.reviewed': {
      const gate = state.pendingApprovals.find(item => item.approvalId === event.payload.approvalId && item.callId === event.callId);
      if (gate?.preview.reviewPolicy?.subject !== 'subagentCapacity') break;
      const call = events.find((e): e is CapacityCall => e.type === 'agent.control.completed' && e.runId === event.runId && e.callId === event.callId);
      const turn = state.providerTurns[event.payload.providerRequestId];
      if (!call || capacityTicket(call.payload.result)?.reviewRequestId !== event.payload.providerRequestId || gate.preview.review
        || (event.payload.error ? event.payload.decision !== 'ask' : turn?.purpose !== 'approvalReview' || turn.outcome !== 'completed')) {
        throw new Error('agent_capacity_review_mismatch');
      }
      break;
    }
    case 'approval.resolved':
      if (event.payload.source === 'agent') {
        const preview = state.pendingApprovals.find(item => item.callId === event.callId)?.preview;
        const scope = event.payload.decision === 'allow' && preview?.reviewPolicy?.reviewGrant === 'runFiles'
          ? 'runFiles' : undefined;
        if (preview?.approvalReviewer !== 'agent' || preview.review?.decision !== event.payload.decision
          || event.payload.authorizationScope !== scope) throw new Error('approval_delegation_missing');
      }
      break;
    case 'plan.superseded':
      if (event.payload.planId === event.payload.supersededByPlanId
        && event.payload.revision === event.payload.supersededByRevision) throw new Error('plan_supersede_invalid');
      break;
    case 'plan.invalidated':
      if (state.activePlanRef?.planId !== event.payload.planId || state.activePlanRef.revision !== event.payload.revision) {
        throw new Error('plan_invalidation_inactive');
      }
      break;
    case 'context.compaction.scheduled':
      if (events.some(item => (item.type === 'context.compaction.scheduled' || item.type === 'context.compaction.requested')
        && item.payload.compactionId === event.payload.compactionId)) throw new Error('context_compaction_identity_duplicate');
      break;
    case 'context.compaction.requested':
      if (event.payload.trigger === 'agent' && !events.some(item => item.type === 'context.compaction.scheduled'
        && item.payload.compactionId === event.payload.compactionId
        && item.payload.focus === ('focus' in event.payload ? event.payload.focus : undefined))) throw new Error('context_compaction_schedule_missing');
      if (event.payload.coveredThroughSequence > state.revision) throw new Error('context_compaction_cutoff_invalid');
      if (events.some((item) => item.type === 'context.compaction.requested'
        && (item.payload.compactionId === event.payload.compactionId
          || item.payload.providerRequestId === event.payload.providerRequestId))) throw new Error('context_compaction_identity_duplicate');
      break;
    case 'context.compacted': {
      const request = events.find((item) => item.type === 'context.compaction.requested'
        && item.runId === runId && item.payload.compactionId === event.payload.compactionId);
      if (!request || request.type !== 'context.compaction.requested') throw new Error('context_compaction_request_missing');
      if (request.payload.providerRequestId !== event.payload.providerRequestId
        || request.payload.trigger !== event.payload.trigger
        || request.payload.coveredThroughSequence !== event.payload.coveredThroughSequence) throw new Error('context_compaction_completion_mismatch');
      const {segment, coveredThroughSequence} = event.payload;
      if (segment && (!Number.isSafeInteger(segment.fromSequence) || segment.fromSequence < 1
        || segment.fromSequence > coveredThroughSequence || segment.revision < coveredThroughSequence
        || segment.revision !== request.sequence - 1)) throw new Error('context_compaction_segment_invalid');
      if (events.some((item) => item.type === 'context.compacted'
        && item.payload.compactionId === event.payload.compactionId)) throw new Error('context_compaction_completion_invalid');
      break;
    }
    case 'run.tools.prepared':
      if (state.pendingPluginActivation) throw new Error('plugin_activation_pending');
      if (hasPendingProvider()) throw new Error('provider_turn_still_active');
      break;
    case 'context.composed': {
      if (state.pendingPluginActivation && event.payload.purpose !== 'approvalReview') throw new Error('plugin_activation_pending');
      if (hasPendingProvider()) throw new Error('provider_turn_still_active');
      admitModelView(event.payload, events);
      if (state.contextHandoff?.status === 'reading' && event.payload.purpose !== 'approvalReview'
        && (event.payload.purpose !== 'agent' || event.payload.tools.length !== 1
          || event.payload.tools[0].canonicalName !== 'session.read')) throw new Error('model_handoff_read_required');
      const compaction = events.some((item) => item.type === 'context.compaction.requested'
        && item.runId === runId && item.payload.providerRequestId === event.payload.providerRequestId);
      const runtime = state.runRuntimeSnapshots[event.runId];
      const view = state.runToolViews[event.runId] ?? runtime;
      if (event.payload.purpose === 'approvalReview') {
        if (state.run?.status === 'waiting' && state.run.waitingReason === 'approval'
          && !state.pendingApprovals.some(item => item.runId === event.runId && approvalNeedsAgentReview(events, item))) {
          throw new Error('approval_review_context_invalid');
        }
        const planReview = state.pendingPlan?.review?.status === 'reviewing'
          && state.pendingPlan.review.providerRequestId === event.payload.providerRequestId;
        const reading = event.payload.responseConstraint === 'normal' && event.payload.tools.length > 0 && !planReview;
        const deciding = event.payload.responseConstraint === 'answerOnly' && event.payload.tools.length === 0;
        if ((!state.pendingApproval && !planReview) || (state.pendingApproval && planReview) || (!reading && !deciding)
          || event.payload.tools.some(tool => {
            const declared = view.tools.find(candidate => candidate.name === tool.canonicalName && candidate.availability === 'callable');
            const alias = view.providerToolAliases.find(candidate => candidate.canonicalName === tool.canonicalName);
            return !['fs.read', 'session.read'].includes(tool.canonicalName) || !declared || !alias
              || tool.itemId !== declared.name || tool.wireName !== alias.wireName
              || tool.origin !== declared.origin || tool.availability !== declared.availability
              || tool.pluginUri !== declared.pluginUri;
          })) throw new Error('approval_review_context_invalid');
      }
      if ((event.payload.purpose === 'contextCompaction') !== compaction) throw new Error('context_composition_purpose_mismatch');
      if (JSON.stringify(event.payload.workspaceBindings.map(binding => binding.itemId))
        !== JSON.stringify(requestResourceBindings(state.run?.workspaceBindings ?? [], events).map(binding => binding.workspaceId))) {
        throw new Error('context_workspace_snapshot_mismatch');
      }
      if (event.payload.kernelCatalogSnapshotRef && event.payload.kernelCatalogSnapshotRef !== view.kernelCatalogSnapshotRef) {
        throw new Error('tool_request_binding_missing');
      }
      const hosted = event.payload.tools.filter((tool) => tool.origin === 'providerHosted').length;
      // Match the Provider boundary: a stage may omit an allowed capability.
      // Admission checks the ceiling, not an exact copy of the frozen tool set.
      if (hosted > Number(event.payload.purpose !== 'approvalReview' && state.contextHandoff?.status !== 'reading' && runtime.webSearch.owner === 'providerHosted')) {
        throw new Error('context_composition_search_owner_mismatch');
      }
      break;
    }
    case 'provider.turn.settled':
      if (event.payload.outcome === 'completed' && event.payload.processResults) {
        const receipt = state.contextCompositions.find(item => item.providerRequestId === event.payload.providerRequestId && item.runId === event.runId);
        const selected = receipt && deliveredByRequest(events, event.runId, receipt.messages).map(deliveryKey);
        const claimed = event.payload.processResults.map(deliveryKey);
        if (receipt?.purpose !== 'agent' || event.payload.purpose !== 'agent' || !selected || claimed.length !== selected.length
          || claimed.some((id, index) => id !== selected[index])) throw new Error('process_delivery_receipt_mismatch');
      }
      if (event.payload.outcome === 'completed' && event.payload.hostedWebSearchCalls
        && state.runRuntimeSnapshots[event.runId].webSearch.owner !== 'providerHosted') throw new Error('provider_hosted_search_owner_mismatch');
      break;
    case 'run.finishing': {
      if (hasPendingProvider() || state.pendingPluginActivation && event.payload.outcome === 'completed') throw new Error('run_finishing_state_invalid');
      const finalMessageId = 'finalMessageId' in event.payload ? event.payload.finalMessageId : undefined;
      if (finalMessageId
        && !state.messages.some((message) => message.role === 'assistant' && message.runId === runId
          && message.messageId === finalMessageId)) throw new Error('run_final_message_missing');
      break;
    }
    case 'run.runtime.released': {
      const view = state.runToolViews[event.runId] ?? state.runRuntimeSnapshots[event.runId];
      if (event.payload.pluginInstanceRefs.length !== view.selectedPlugins.plugins.length) throw new Error('run_runtime_release_plugin_mismatch');
      break;
    }
    case 'process.wait.changed': {
      const wait = event.payload;
      if (!wait.waitId || !wait.jobIds.length || !Number.isSafeInteger(wait.startedAt)
        || !Number.isSafeInteger(wait.reviewAt) || wait.reviewAt < wait.startedAt
        || wait.jobIds.some(id => state.processes[id]?.runId !== event.runId)) throw new Error('process_wait_invalid');
      const previous = events.findLast(e => e.type === 'process.wait.changed' && e.runId === event.runId);
      if (previous?.type === 'process.wait.changed' && previous.payload.waitId === wait.waitId
        && previous.payload.reviewed && !wait.reviewed) throw new Error('process_wait_review_rearmed');
      break;
    }
    case 'process.updated': {
      const job = event.payload.job;
      const request = events.find(item => item.type === 'tool.requested' && item.callId === event.callId && item.runId === event.runId);
      const previous = state.processes[job.jobId];
      if (!isManagedProcessSnapshot(job) || job.sessionId !== event.sessionId || job.runId !== event.runId
        || job.callId !== event.callId || request?.type !== 'tool.requested' || !['process', 'bash', 'powershell', 'container'].includes(request.payload.toolName)
        || job.attemptId !== undefined && job.attemptId !== request.payload.attemptId
        || previous && (previous.callId !== job.callId || previous.runId !== job.runId || previous.attemptId !== job.attemptId
          || previous.revision >= job.revision || previous.status !== 'active')) {
        throw new Error('managed_process_event_invalid');
      }
      break;
    }
    case 'tool.started':
    case 'tool.not-executed':
    case 'tool.interrupted': {
      const request = pendingToolRequests(events, event.runId).find((item) => item.callId === event.callId);
      if (!request || request.payload.attemptId !== event.payload.attemptId
        || event.type === 'tool.started' && state.runRuntimeReleases[event.runId]) throw new Error('tool_attempt_state_invalid');
      if (event.type === 'tool.not-executed') {
        if (state.activities[`tool:${event.callId}`]?.status !== 'requested') throw new Error('tool_not_executed_started');
        const predecessor = event.payload.predecessorCallId;
        if (['dependencyFailed', 'dependencyPending'].includes(event.payload.reason) !== Boolean(predecessor)
          || predecessor && (!state.activities[`tool:${predecessor}`]
            || event.payload.reason === 'dependencyFailed' && ['requested', 'active', 'completed'].includes(state.activities[`tool:${predecessor}`]!.status))) {
          throw new Error('tool_not_executed_dependency_invalid');
        }
      }
      break;
    }
    case 'run.settled':
      if (state.pendingPluginActivation) throw new Error('run_plugin_activation_result_missing');
      if (pendingToolRequests(events, event.runId).length) throw new Error('run_tool_result_missing');
      break;
  }
}
