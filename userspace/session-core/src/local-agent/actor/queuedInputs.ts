import type { CommandReply, NewSessionEvent } from '@achbit/protocol';
import type { AgentAssignmentStart, DecisionPort, RunCommandPort, RunInput, RunInputPort } from './commandPorts.js';
import type { LoopSnapshot } from '../loop.js';
import { acceptedReply, isTerminal } from './receipts.js';
import { viewPluginSelections } from './hostBinding.js';
import { capturedPresentation } from '../codingPrompt.js';
import { linkedReaderUris, legacySkillEntries, preparedToolView } from '../pluginActivation.js';
import capabilities from '../pluginCapabilities.json' with { type: 'json' };
import { recipeForMode } from '../sessionMode.js';
import { skillScopeInputs } from '../skillDiscovery.js';
import { appendResourceBindings, directoryBindingEvents } from '../workspaceBindings.js';

export async function queueInputIfActive(
  port: RunCommandPort,
  command: RunInput,
  { assignment, projectRunId }: { assignment?: AgentAssignmentStart; projectRunId?: string },
): Promise<CommandReply | null> {
  return port.withWrite(async () => {
    const current = await port.loadSnapshot();
    const run = current.state.run;
    if (command.type === 'message.submit' && command.runId !== undefined
      && (!run || run.runId !== command.runId || !['running', 'waiting'].includes(run.status))) {
      return await port.commitCommandWithinWrite(command, [], {
        ...acceptedReply(command), status: 'rejected',
        error: { code: 'queued_input_run_unavailable', message: 'The run ended or stopped accepting input. No other run received this message.' },
      });
    }
    if (!run || !['running', 'waiting'].includes(run.status)) return null;
    if (projectRunId) throw new Error('project_member_busy');
    if (assignment) return port.commitCommandWithinWrite(command, [], {
      ...acceptedReply(command), status: 'rejected', error: {code:'agent_busy', message:'Agent is already running a different assignment.'},
    });
    if (command.type === 'message.submit' && command.planMode === 'manual') {
      return await port.commitCommandWithinWrite(command, [], {
        ...acceptedReply(command), status: 'rejected',
        error: { code: 'plan_run_active', message: 'This turn is active. Use /plan after it ends to start planning.' },
      });
    }
    if (command.type === 'context.focus') {
      return await port.commitCommandWithinWrite(command, [], {
        ...acceptedReply(command), status: 'rejected',
        error: { code: 'context_focus_run_active', message: 'This turn is active. Regular messages can queue. Use /focus after it ends to compact context.' },
      });
    }
    const runtime = current.state.runRuntimeSnapshots[run.runId];
    if (!runtime) throw new Error('run_runtime_snapshot_missing');
    if (
      command.profileId !== undefined && command.profileId !== runtime.provider.profileId
      || command.reasoningEffortOverride !== undefined
        && command.reasoningEffortOverride !== (runtime.provider.reasoningEffortOverride ?? null)
    ) {
      return await port.commitCommandWithinWrite(command, [], {
        ...acceptedReply(command), status: 'rejected',
        error: { code: 'queued_input_runtime_change', message: 'A queued message cannot override the active run\'s model or reasoning settings.' },
      });
    }
    return await port.commitCommandWithinWrite(command, [{
      type: 'input.queued', sessionId: port.sessionId, runId: run.runId,
      payload: {
        commandId: command.commandId, messageId: port.nextId('message'), text: command.text,
        ...(command.guidanceReferences?.length ? { guidanceReferences: structuredClone(command.guidanceReferences) } : {}),
        ...(command.filesystemReferences?.length ? { filesystemReferences: command.filesystemReferences.map((reference) => ({ ...reference })) } : {}),
        ...(command.pluginSelections?.length ? { pluginSelections: command.pluginSelections.map((selection) => ({ ...selection })) } : {}),
      },
    }], acceptedReply(command));
  });
}

type QueuedInputPort = Pick<RunInputPort & DecisionPort,
  'sessionId' | 'withWrite' | 'loadSnapshot' | 'appendEvents' | 'prepareRun' | 'nextId'>;

function captureBatch(current: LoopSnapshot, runId: string) {
  const { state } = current;
  const runtime = state.runRuntimeSnapshots[runId];
  if (!runtime) throw new Error('run_runtime_snapshot_missing');
  if (state.run?.runId !== runId) throw new Error('run_runtime_preparation_stale');
  const activeView = state.runToolViews[runId] ?? runtime;
  const queued = state.queuedInputs.filter(input => input.runId === runId);
  const explicit = queued.flatMap(input => input.pluginSelections);
  const previous = viewPluginSelections(current, runId, activeView);
  // Some managed plugins retain a legacy URI. Only inherited selections can be dropped.
  const optional = explicit.length ? previous.filter(selection => selection.previousMcpRegistration !== undefined
    || (selection.uri.endsWith('@project') || selection.uri.endsWith('@user') || capabilities.some(plugin => plugin.uri === selection.uri))
      && !explicit.some(item => item.uri === selection.uri)) : [];
  const required = [...previous.filter(selection => !optional.includes(selection)), ...explicit];
  const selections = [...new Map(required.map(selection => [selection.uri, selection])).values()];
  const recipe = recipeForMode(state.recipe, state.mode);
  const linked = [...new Set(queued.flatMap(input => linkedReaderUris(input.text, recipe)))];
  const directories = queued.flatMap(input => input.filesystemReferences.filter(ref => ref.kind === 'directory'));
  const bindingIds = (bindings: typeof state.workspaceBindings) =>
    appendResourceBindings(bindings, directories).map(binding => binding.workspaceId);
  return {
    runId, runtime, activeView, selections, optional, linked, refreshPlugins: !explicit.length,
    commandIds: new Set(queued.map(input => input.commandId)), inputCount: queued.length,
    bindingIds, initialIds: bindingIds(state.run.workspaceBindings),
    discovery: skillScopeInputs(current.events, state.creationWorkspaceBindings),
  };
}

type InputBatch = ReturnType<typeof captureBatch>;

function prepareBatch(port: QueuedInputPort, batch: InputBatch, workspaceBindingIds: string[]) {
  const { runId, runtime, activeView, selections } = batch;
  // Even an empty queue can need a catalog refresh at the next request boundary.
  if (activeView.skillReferences === undefined && !selections.length && !activeView.selectedPlugins.plugins.length
    && !activeView.tools.some(tool => tool.name === 'plugin.search' && tool.availability === 'callable')) return;
  return port.prepareRun({
    sessionId: port.sessionId, runId, profileId: runtime.provider.profileId,
    environment: runtime.environment,
    ...(runtime.provider.reasoningEffortOverride ? { reasoningEffortOverride: runtime.provider.reasoningEffortOverride } : {}),
    workspaceBindingIds,
    ...batch.discovery,
    pluginSelections: selections,
    ...legacySkillEntries(activeView),
    inheritedPluginSelections: [...batch.optional, ...batch.linked.map(uri => ({
      selectionId: port.nextId('plugin-selection'), uri, label: uri.slice(0, 160),
    }))],
    previousProviderToolAliases: activeView.providerToolAliases,
    existingPresentation: capturedPresentation(runtime),
    refreshPlugins: batch.refreshPlugins,
  });
}

function publishBatch(
  port: QueuedInputPort,
  batch: InputBatch,
  prepared: Awaited<ReturnType<typeof prepareBatch>>,
  workspaceBindingIds: string[],
  signal: AbortSignal,
) {
  const { sessionId } = port;
  const { runId, activeView } = batch;
  return port.withWrite(async () => {
    const current = await port.loadSnapshot();
    signal.throwIfAborted();
    const { state } = current;
    const currentView = state.runToolViews[runId] ?? state.runRuntimeSnapshots[runId];
    if (state.run?.runId !== runId || isTerminal(state.run.status)
      || currentView?.kernelCatalogSnapshotRef !== activeView.kernelCatalogSnapshotRef) {
      throw new Error('run_runtime_preparation_stale');
    }
    if (prepared) {
      const ids = batch.bindingIds(state.run.workspaceBindings);
      if (ids.length !== workspaceBindingIds.length || ids.some((id, i) => id !== workspaceBindingIds[i])) {
        return { retryWith: ids };
      }
    }
    // Inputs arriving during preparation belong to a later request boundary.
    const queued = state.queuedInputs.filter(input => input.runId === runId && batch.commandIds.has(input.commandId));
    if (queued.length !== batch.inputCount) throw new Error('run_runtime_preparation_stale');
    const events: NewSessionEvent[] = [];
    if (prepared && prepared.runtimeSnapshot.kernelCatalogSnapshotRef !== activeView.kernelCatalogSnapshotRef) {
      events.push({
        type: 'run.tools.prepared', sessionId, runId, payload: { toolView: preparedToolView(prepared.runtimeSnapshot) },
      });
    }
    for (const input of queued) {
      const { commandId, messageId, text, guidanceReferences, pluginSelections, filesystemReferences } = input;
      events.push({
        type: 'input.accepted', sessionId,
        payload: {
          commandId, messageId, text,
          ...(guidanceReferences?.length ? { guidanceReferences: structuredClone(guidanceReferences) } : {}),
          ...(pluginSelections.length ? { pluginSelections } : {}),
        },
      }, {
        type: 'message.committed', sessionId, runId,
        payload: {
          messageId, role: 'user', content: text,
          ...(guidanceReferences?.length ? { guidanceReferences: structuredClone(guidanceReferences) } : {}),
          ...(filesystemReferences.length ? { filesystemReferences } : {}),
          ...(pluginSelections.length ? { pluginSelections } : {}),
        },
      });
    }
    let bindings = state.workspaceBindings;
    for (const input of queued) {
      const directories = input.filesystemReferences.filter(reference => reference.kind === 'directory');
      events.push(...directoryBindingEvents(sessionId, input.commandId, bindings, directories));
      bindings = appendResourceBindings(bindings, directories);
    }
    if (events.length) await port.appendEvents(events, current);
    return { snapshot: await port.loadSnapshot() };
  });
}

export async function takeQueuedInputs(port: QueuedInputPort, runId: string, signal: AbortSignal): Promise<LoopSnapshot> {
  const batch = await port.withWrite(async () => {
    signal.throwIfAborted();
    return captureBatch(await port.loadSnapshot(), runId);
  });
  let bindingIds = batch.initialIds;
  while (true) {
    signal.throwIfAborted();
    // Preparation owns run resources. Drain admitted I/O before cancellation
    // releases the run, without holding the Actor write queue while it is pending.
    const prepared = await prepareBatch(port, batch, bindingIds);
    const result = await publishBatch(port, batch, prepared, bindingIds, signal);
    if (result.snapshot) return result.snapshot;
    bindingIds = result.retryWith;
  }
}
