import { isObservationTrigger, isObservationId } from '../observationDelivery.js';
import type { RunInputPort, AgentAssignmentStart, RunInput } from './commandPorts.js';
import {
  type ConversationCommand, type CommandReply, providerNeedsContinuation, type NewSessionEvent,
  type ProviderContinuation, type WorkspaceBindingDisplay, SESSION_EVENT_VERSION,
  type SessionProjection,
} from '@achbit/protocol';
import { acceptedReply, isTerminal, CommandConfirmationFailure } from './receipts.js';
import { validProfileId, validReasoningOverride, validateFilesystemReferences } from './validation.js';
import { loopSnapshot, type LoopSnapshot } from '../loop.js';
import { recipeForMode } from '../sessionMode.js';
import { appendResourceBindings, directoryBindingEvents } from '../workspaceBindings.js';
import { linkedReaderUris, legacySkillEntries, continuingPluginSelection } from '../pluginActivation.js';
import { skillScopeInputs } from '../skillDiscovery.js';
import { savedSessionEnvironment } from '../sessionEnvironment.js';
import { sameModelContext } from '../modelContext.js';
import { queueInputIfActive } from './queuedInputs.js';
import { responseStyleForRun } from '../responseStyle.js';


export async function handleProviderContinuation(
  port: RunInputPort,
  command: Extract<ConversationCommand, { type: 'provider.continue' }>,
): Promise<CommandReply> {
  const { state, events } = await port.loadSnapshot();
  const alreadyAccepted = events.some(event => event.type === 'run.started' && event.payload.continuation?.runId === command.runId);
  if (alreadyAccepted) return port.commitCommand(command, [], acceptedReply(command));
  const run = state.run;
  const failure = state.failureSnapshots[command.runId];
  const started = events.find(event => event.type === 'run.started' && event.runId === command.runId);
  const turn = failure?.providerRequestId ? state.providerTurns[failure.providerRequestId] : undefined;
  if (run?.runId !== command.runId || run.status !== 'failed' || !failure || failure.pendingCallIds.length
    || !providerNeedsContinuation(failure.error) || !turn || turn.purpose === 'approvalReview' || turn.outcome !== 'failed'
    || started?.type !== 'run.started') {
    return port.recordRejection(command, 'provider_continuation_unavailable', 'There is no resumable failure receipt for this model request.');
  }
  const runtime = state.runRuntimeSnapshots[command.runId]!;
  const messageId = started.payload.inputMessageId;
  const original = state.messages.find(message => message.messageId === messageId
    && (message.role === 'user' || isObservationTrigger(message) || message.role === 'system' && (runtime.projectAssignment || started.payload.continuation)));
  if (!original) throw new Error('run_input_message_missing');
  const continuation = { runId: command.runId, providerRequestId: turn.providerRequestId,
    retryAt: failure.error.diagnostics?.providerError?.retryAt ?? 0 };
  return handleRunInput(port, { ...command, type: 'message.submit', runId: undefined, text: original.content,
    profileId: runtime.provider.profileId, reasoningEffortOverride: runtime.provider.reasoningEffortOverride ?? null,
    ...(runtime.planMode ? { planMode: runtime.planMode } : {}),
    ...(run.hostBinding ? { hostBinding: run.hostBinding } : {}),
  }, { continuation: { command, messageId, continuation } });
}

export async function handleMessageEdit(
  port: RunInputPort,
  command: Extract<ConversationCommand, { type: 'message.edit' }>,
): Promise<CommandReply> {
  const snapshot = await port.loadSnapshot();
  if (snapshot.state.run && !isTerminal(snapshot.state.run.status)) {
    return await port.recordRejection(command, 'message_edit_run_active', 'Wait for the current task to end before editing and rerunning.');
  }
  if (command.expectedRevision !== snapshot.state.revision) {
    return await port.recordRejection(command, 'message_edit_stale', 'The conversation changed. Select the message to edit again.');
  }
  const original = snapshot.state.messages.find((message) => message.messageId === command.messageId);
  const accepted = snapshot.events.find((event) => event.type === 'input.accepted'
    && event.payload.messageId === command.messageId);
  const started = snapshot.events.find((event) => event.type === 'run.started'
    && event.payload.inputMessageId === command.messageId);
  if (!original || original.role !== 'user' || original.replyToInteraction || !accepted || !started) {
    return await port.recordRejection(command, 'message_edit_target_invalid', 'Only the initial user message of a finished task can be edited.');
  }
  const revised: Extract<NewSessionEvent, { type: 'conversation.revised' }> = {
    type: 'conversation.revised', sessionId: port.sessionId,
    payload: { commandId: command.commandId, messageId: command.messageId,
      fromSequence: accepted.sequence, throughSequence: snapshot.state.revision },
  };
  return await handleRunInput(port, {
    schemaVersion: command.schemaVersion, type: 'message.submit', commandId: command.commandId,
    sessionId: port.sessionId, text: command.text,
    ...(started.type === 'run.started' && started.payload.runtimeSnapshot.planMode ? { planMode: started.payload.runtimeSnapshot.planMode } : {}),
    filesystemReferences: original.filesystemReferences,
    pluginSelections: original.pluginSelections,
    ...(original.guidanceReferences ? { guidanceReferences: original.guidanceReferences } : {}),
    ...(command.hostBinding ? { hostBinding: command.hostBinding } : {}),
  }, { edit: { command, revised } });
}

interface RunInputOptions {
  edit?: { command: Extract<ConversationCommand, { type: 'message.edit' }>; revised: Extract<NewSessionEvent, { type: 'conversation.revised' }> };
  assignment?: AgentAssignmentStart;
  continuation?: { command: Extract<ConversationCommand, { type: 'provider.continue' }>; messageId: string; continuation: ProviderContinuation };
  projectRunId?: string;
  requiresPlanner?: boolean;
  dutyReadOnly?: boolean;
  projectOpinion?: boolean;
  classicWorker?: boolean;
  projectWorkspaceBindings?: readonly WorkspaceBindingDisplay[];
}

export async function handleRunInput(
  port: RunInputPort,
  command: RunInput,
  options: RunInputOptions = {},
): Promise<CommandReply> {
  const { edit, assignment, continuation } = options;
  const submittedText = command.type === 'message.submit' ? command.text : command.task;
  const journalCommand = continuation?.command ?? edit?.command ?? command;
  const manualPlan = command.type === 'message.submit' && command.planMode === 'manual';
  if (manualPlan && !submittedText.trim()) {
    return await port.recordRejection(journalCommand, 'plan_task_empty', 'Describe the work to plan after /plan.');
  }
  if (!continuation && !submittedText.trim() && (command.type === 'context.focus' || !command.filesystemReferences?.length)) {
    if (command.type === 'context.focus') {
      return await port.recordRejection(
        command,
        'context_focus_task_empty',
        'Specify what to focus on after /focus.',
      );
    }
    return await port.recordRejection(journalCommand, 'message_empty', 'A user message cannot be empty.');
  }
  if (command.profileId !== undefined && !validProfileId(command.profileId)) {
    return await port.recordRejection(command, 'llm_profile_invalid', 'Invalid model profile ID.');
  }
  if (command.reasoningEffortOverride !== undefined && !validReasoningOverride(command.reasoningEffortOverride)) {
    return await port.recordRejection(command, 'session_model_settings_invalid', 'Invalid reasoning effort.');
  }
  const filesystemReferenceError = validateFilesystemReferences(command.filesystemReferences);
  if (filesystemReferenceError) {
    return await port.recordRejection(
      command,
      'message_filesystem_reference_invalid',
      filesystemReferenceError,
    );
  }
  const queued = await queueInputIfActive(port, command, options);
  if (queued) return queued;
  // A final turn may already be releasing its runtime; wait for that owned task
  // before admitting the next run, without blocking other Sessions.
  if (port.active) await port.active.task;
  const current = await port.loadSnapshot();
  const before = edit ? loopSnapshot(port.sessionId, [...current.journalEvents, {
    ...edit.revised, schemaVersion: SESSION_EVENT_VERSION, eventId: `preflight:${command.commandId}`,
    sequence: current.state.revision + 1, occurredAt: '1970-01-01T00:00:00.000Z',
  }]) : current;
  if (before.state.run && !isTerminal(before.state.run.status)) {
    return await port.recordRejection(command, 'run_release_pending', 'Resource release for the current run is still pending.');
  }
  if (manualPlan) {
    const recipe = recipeForMode(before.state.recipe, before.state.mode);
    const controls = recipe.tools?.controls;
    if ((controls && !controls.includes('plan.publish'))
      || (recipe.configuration ?? before.state.agentContext?.configuration)?.controls.id === 'none') {
      return await port.recordRejection(journalCommand, 'plan_tool_unavailable', 'The current agent cannot submit plans.');
    }
  }
  const prepared = await prepareInputRun(port, before, options, command);
  if (prepared.error) return port.recordRejection(journalCommand, prepared.error.code, prepared.error.message);
  const { runId, runtimeSnapshot } = prepared;
  const events = runStartEvents(port, command, options, before, prepared);
  const reply = await admitPreparedRun(port, runId, runtimeSnapshot.kernelCatalogSnapshotRef,
    () => port.commitCommand(journalCommand, events, acceptedReply(command)));
  await assignment?.beforeRunStart(runId);
  port.startLoop({ type: 'start', runId });
  return reply;
}

/** Use the same runtime preparation for user commands and trusted mailbox wakeups.
 * Mailbox content is never scanned for links, overrides or resource references. */
export async function prepareInputRun(port: RunInputPort, before: LoopSnapshot, options: RunInputOptions & { observationId?: string },
  command?: RunInput) {
  const { assignment, continuation, projectRunId, dutyReadOnly, projectOpinion, projectWorkspaceBindings } = options;
  const submittedText = command?.type === 'message.submit' ? command.text : command?.task ?? '';
  const manualPlan = command?.type === 'message.submit' && command.planMode === 'manual';
  const recipe = recipeForMode(before.state.recipe, before.state.mode);
  await port.configureMode(before.state.mode);
  const messageId = continuation?.messageId ?? options.observationId ?? port.nextId('message');
  const runId = projectRunId ?? port.nextId('run');
  const profileId = command?.profileId ?? before.state.modelSettings?.profileId ?? port.profileId;
  const reasoningEffortOverride = command?.reasoningEffortOverride !== undefined
    ? command.reasoningEffortOverride
    : before.state.modelSettings && profileId === before.state.modelSettings.profileId
      ? before.state.modelSettings.reasoningEffortOverride : null;
  // The originating assignment owns the scope, including an explicitly empty list.
  // Recover it by input identity even when an older continuation copied the Session defaults.
  const original = continuation && before.events.find(event => event.type === 'run.started'
    && event.payload.inputMessageId === messageId && event.payload.runtimeSnapshot?.projectAssignment);
  const assignmentStart = original?.type === 'run.started' ? original.payload : undefined;
  const continuedAssignment = assignmentStart?.runtimeSnapshot;
  const assignedBindings = projectWorkspaceBindings ?? assignmentStart?.workspaceBindings;
  // A delegated resource is a readable address, not a new working directory.
  const directoryReferences = assignment || projectRunId ? [] : command?.filesystemReferences?.filter(reference => reference.kind === 'directory') ?? [];
  const runWorkspaceBindings = appendResourceBindings(assignedBindings ?? before.state.workspaceBindings, directoryReferences);
  const previousRun = before.state.run?.runId;
  const previousView = previousRun ? before.state.runToolViews[previousRun] ?? before.state.runRuntimeSnapshots[previousRun] : undefined;
  const pluginRun = before.events.findLast(event => event.type === 'run.started'
    && event.payload.runtimeSnapshot.toolSelection?.plugins !== false);
  const pluginView = pluginRun?.type === 'run.started'
    ? before.state.runToolViews[pluginRun.runId] ?? pluginRun.payload.runtimeSnapshot : undefined;
  const readerSelections = recipe.tools?.plugins === false ? [] : [...new Set([
    ...(pluginView?.selectedPlugins.plugins.map(plugin => plugin.uri) ?? []), ...linkedReaderUris(submittedText, recipe),
  ])];
  const prepared = await port.prepareRun({
    sessionId: port.sessionId,
    runId,
    workspaceBindingIds: runWorkspaceBindings.map(binding => binding.workspaceId),
    projectInstructionBindingIds: (assignedBindings ?? before.state.creationWorkspaceBindings).map(binding => binding.workspaceId),
    ...skillScopeInputs(before.events, before.state.creationWorkspaceBindings),
    previousProviderToolAliases: previousView?.providerToolAliases,
    ...legacySkillEntries(pluginView),
    ...(readerSelections.length ? {
      inheritedPluginSelections: readerSelections.flatMap(uri => {
        const selection = { selectionId: port.nextId('plugin-selection'), uri, label: uri.slice(0, 160) };
        const previous = pluginView?.selectedPlugins.plugins.find(plugin => plugin.uri === uri);
        return previous ? continuingPluginSelection(previous, selection) : [selection];
      }),
    } : {}),
    environment: savedSessionEnvironment(before.events),
    ...(command?.hostBinding ? { hostBinding: { ...command.hostBinding } } : {}),
    ...(profileId ? { profileId } : {}),
    ...(reasoningEffortOverride ? { reasoningEffortOverride } : {}),
    ...(command?.pluginSelections?.length
      ? { pluginSelections: command.pluginSelections.map((selection) => ({ ...selection })) }
      : {}),
  });
  if (prepared.runtimeSnapshot.mode !== undefined && prepared.runtimeSnapshot.mode !== before.state.mode) {
    await port.releaseRun({ sessionId: port.sessionId, runId,
      kernelCatalogSnapshotRef: prepared.runtimeSnapshot.kernelCatalogSnapshotRef });
    return { error: { code: 'session_mode_preparation_mismatch', message: 'The run mode differs from the saved session mode.' } };
  }
  const worker = (options.classicWorker && projectRunId || continuedAssignment?.classicWorker) && !dutyReadOnly;
  const settings = prepared.runtimeSnapshot.subagentSettings;
  const runtimeSnapshot = { ...prepared.runtimeSnapshot, mode: before.state.mode,
    ...(worker && settings ? { classicWorker: true as const, subagentSettings: {
      ...settings, enabled: true, maxConcurrent: Math.min(3, settings.maxConcurrent),
      maxMembersPerSession: Math.min(3, settings.maxMembersPerSession),
    } } : {}),
    collaborationRole: before.state.mode === 'minimal' || isObservationId(messageId) ? 'standard' as const : before.state.collaborationRole,
    ...(projectRunId || continuedAssignment ? { projectAssignment: true as const } : {}),
    ...(dutyReadOnly || continuedAssignment?.dutyReadOnly ? { dutyReadOnly: true as const } : {}),
    ...(projectOpinion || continuedAssignment?.projectOpinion ? { projectOpinion: true as const } : {}),
    ...(manualPlan ? { planMode: 'manual' as const } : {}),
    ...(!port.agentsEnabled && prepared.runtimeSnapshot.agentToolsEnabled ? { agentToolsEnabled: false } : {}),
  };
  runtimeSnapshot.instructions = responseStyleForRun(runtimeSnapshot, Boolean(before.state.agentContext),
    options.requiresPlanner, continuedAssignment);
  const previousProvider = previousRun ? before.state.runRuntimeSnapshots[previousRun]?.provider : undefined;
  const contextStart = previousProvider && !sameModelContext(previousProvider, runtimeSnapshot.provider)
    ? { historyThroughSequence: before.state.revision, previousProfileId: previousProvider.profileId } : undefined;
  if (continuation && contextStart) {
    await port.releaseRun({ sessionId: port.sessionId, runId,
      kernelCatalogSnapshotRef: runtimeSnapshot.kernelCatalogSnapshotRef });
    return { error: { code: 'provider_continuation_model_changed', message: 'The model connection changed. Select a current model to continue.' } };
  }
  if ((contextStart || before.state.contextHandoff?.status === 'reading')
    && !runtimeSnapshot.tools.some(tool => tool.name === 'session.read' && tool.availability === 'callable')) {
    await port.releaseRun({ sessionId: port.sessionId, runId,
      kernelCatalogSnapshotRef: runtimeSnapshot.kernelCatalogSnapshotRef });
    return { error: { code: 'model_handoff_reader_unavailable', message: 'The current agent cannot take over without access to session history.' } };
  }
  return { runId, messageId, runtimeSnapshot, reasoningEffortOverride, runWorkspaceBindings, directoryReferences, contextStart };
}

export async function admitPreparedRun<T>(port: RunInputPort, runId: string, kernelCatalogSnapshotRef: string,
  commit: () => Promise<T>): Promise<T> {
  try {
    return await commit();
  } catch (error) {
    if (error instanceof CommandConfirmationFailure) {
      // We verified this exact run.started batch, but still cannot verify
      // admission. Settle that run with the original failure; never execute it.
      return port.failAdmission(runId, error);
    }
    try {
      await port.releaseRun({
        sessionId: port.sessionId,
        runId,
        kernelCatalogSnapshotRef,
      });
    } catch (releaseError) {
      throw new AggregateError([error, releaseError], 'run_admission_release_failed');
    }
    throw error;
  }
}

function runStartEvents(
  port: Pick<RunInputPort, 'sessionId' | 'nextId'>,
  command: RunInput,
  { edit, assignment, continuation, projectRunId }: RunInputOptions,
  before: LoopSnapshot,
  { runId, messageId, runtimeSnapshot, reasoningEffortOverride, runWorkspaceBindings, directoryReferences, contextStart }: {
    runId: string;
    messageId: string;
    runtimeSnapshot: Extract<NewSessionEvent, { type: 'run.started' }>['payload']['runtimeSnapshot'];
    reasoningEffortOverride: NonNullable<SessionProjection['modelSettings']>['reasoningEffortOverride'];
    runWorkspaceBindings: WorkspaceBindingDisplay[];
    directoryReferences: Parameters<typeof directoryBindingEvents>[3];
    contextStart?: Extract<NewSessionEvent, { type: 'run.started' }>['payload']['contextStart'];
  },
): NewSessionEvent[] {
  const submittedText = command.type === 'message.submit' ? command.text : command.task;
  const focusTask = command.type === 'context.focus' ? command.task : null;
  const inputEvents: NewSessionEvent[] = [
    ...(edit ? [edit.revised] : []),
    {
      type: 'session.model-settings.updated',
      sessionId: port.sessionId,
      payload: { commandId: command.commandId, settings: { profileId: runtimeSnapshot.provider.profileId,
        reasoningEffortOverride: before.state.agentContext ? runtimeSnapshot.provider.reasoningEffort ?? null : reasoningEffortOverride } },
    },
    {
      type: 'input.accepted',
      sessionId: port.sessionId,
      payload: {
        commandId: command.commandId,
        messageId,
        text: submittedText,
        ...(command.guidanceReferences?.length ? {guidanceReferences:structuredClone(command.guidanceReferences)} : {}),
        ...(command.pluginSelections?.length
          ? { pluginSelections: command.pluginSelections.map((selection) => ({ ...selection })) }
          : {}),
      },
    },
    {
      type: 'message.committed',
      sessionId: port.sessionId,
      payload: {
        messageId,
        role: projectRunId ? 'system' : 'user',
        ...(assignment ? { assignmentTaskId: assignment.taskId } : {}),
        content: submittedText,
        ...(command.guidanceReferences?.length ? {guidanceReferences:structuredClone(command.guidanceReferences)} : {}),
        ...(command.filesystemReferences?.length
          ? {
              filesystemReferences: command.filesystemReferences.map((reference) => ({
                ...reference,
              })),
            }
          : {}),
        ...(command.pluginSelections?.length
          ? { pluginSelections: command.pluginSelections.map((selection) => ({ ...selection })) }
          : {}),
      },
    },
    ...directoryBindingEvents(port.sessionId, command.commandId, before.state.workspaceBindings, directoryReferences),
  ];
  const events: NewSessionEvent[] = [
    ...(continuation ? [] : inputEvents),
    {
      type: 'run.started',
      sessionId: port.sessionId,
      runId,
      payload: {
        inputMessageId: messageId,
        workspaceBindings: runWorkspaceBindings,
        runtimeSnapshot,
        ...(contextStart ? { contextStart } : {}),
        ...(continuation ? { continuation: continuation.continuation } : {}),
      },
    },
  ];
  if (focusTask !== null && !contextStart && before.state.contextHandoff?.status !== 'reading') {
    events.push({
      type: 'context.compaction.requested',
      sessionId: port.sessionId,
      runId,
      payload: {
        compactionId: port.nextId('compaction'),
        providerRequestId: port.nextId('provider-request'),
        trigger: 'userFocus',
        coveredThroughSequence: before.state.revision,
        focus: focusTask,
        commandId: command.commandId,
      },
    });
  }
  return events;
}
