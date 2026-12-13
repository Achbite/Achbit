import type { LoopSnapshot } from '../loop.js';
import type { PreparedPluginSelection, SessionEvent, ConversationCommand, CommandReply } from '@achbit/protocol';
import { continuingPluginSelection, legacySkillEntries, preparedToolView } from '../pluginActivation.js';
import type { RunInputPort } from './commandPorts.js';
import { capturedPresentation } from '../codingPrompt.js';
import { errorFact } from '../loopFailure.js';
import { asError, acceptedReply } from './receipts.js';


export function viewPluginSelections(
  snapshot: LoopSnapshot,
  runId: string,
  view: Pick<LoopSnapshot['state']['runRuntimeSnapshots'][string], 'selectedPlugins'>,
  restoreBoundView = false,
): PreparedPluginSelection[] {
  const started = snapshot.events.find((event): event is Extract<
    SessionEvent,
    { type: 'run.started' }
  > => event.type === 'run.started' && event.runId === runId);
  if (!started) throw new Error('run_started_event_missing');
  const input = snapshot.events.find((event): event is Extract<
    SessionEvent,
    { type: 'input.accepted' }
  > => (
    event.type === 'input.accepted'
    && event.payload.messageId === started.payload.inputMessageId
  ));
  return view.selectedPlugins.plugins.flatMap((plugin, index) => {
    const selection = input?.payload.pluginSelections?.find(item => item.uri === plugin.uri)
      ?? { selectionId: `plugin-selection:${runId}:${index}`, uri: plugin.uri, label: plugin.uri.slice(0, 160) };
    return restoreBoundView ? [selection] : continuingPluginSelection(plugin, selection);
  });
}

export async function handleHostRebind(
  port: RunInputPort,
  command: Extract<ConversationCommand, { type: 'run.host.rebind' }>,
): Promise<CommandReply> {
  const snapshot = await port.loadSnapshot();
  const run = snapshot.state.run;
  if (port.active || run?.runId !== command.runId || run.status !== 'waiting') {
    return port.recordRejection(command, 'host_rebind_not_waiting', '仅可为已暂停等待用户的任务重新选择窗口。');
  }
  const same = (a: typeof run.hostBinding, b: typeof run.hostBinding) => a?.hostInstanceId === b?.hostInstanceId && a?.windowLabel === b?.windowLabel;
  if (!run.hostBinding || !same(run.hostBinding, command.expectedHostBinding)) {
    return port.recordRejection(command, 'host_rebind_target_changed', '任务绑定已变化，请查看当前状态后再选择窗口。');
  }
  if (same(run.hostBinding, command.hostBinding)) {
    return port.recordRejection(command, 'host_rebind_unchanged', '任务已经使用当前窗口。');
  }
  const runtime = snapshot.state.runRuntimeSnapshots[command.runId];
  let prepared;
  try {
    prepared = await port.prepareRun({
      sessionId: port.sessionId, runId: command.runId, profileId: runtime.provider.profileId,
      environment: runtime.environment,
      ...(runtime.provider.reasoningEffortOverride ? { reasoningEffortOverride: runtime.provider.reasoningEffortOverride } : {}),
      pluginSelections: viewPluginSelections(snapshot, command.runId, snapshot.state.runToolViews[command.runId] ?? runtime),
      ...legacySkillEntries(snapshot.state.runToolViews[command.runId] ?? runtime),
      refreshPlugins: true,
      workspaceBindingIds: run.workspaceBindings.map(binding => binding.workspaceId),
      previousProviderToolAliases: (snapshot.state.runToolViews[command.runId] ?? runtime).providerToolAliases,
      existingPresentation: capturedPresentation(runtime),
      rebindHost: { commandId: command.commandId, expectedBinding: command.expectedHostBinding, hostBinding: command.hostBinding },
    });
  } catch (error) {
    const failure = errorFact(asError(error));
    return port.recordRejection(command, failure.code, failure.message);
  }
  const preparedBinding = prepared.runtimeSnapshot.environment.hostBinding as typeof command.hostBinding | undefined;
  if (!same(preparedBinding, command.hostBinding)) {
    return port.recordRejection(command, 'host_rebind_preparation_mismatch', '准备的工具目录未绑定到所选窗口。');
  }
  return port.commitCommand(command, [{ type: 'run.host.rebound', sessionId: port.sessionId, runId: command.runId,
    payload: { commandId: command.commandId, previousBinding: command.expectedHostBinding, hostBinding: command.hostBinding,
      toolView: preparedToolView(prepared.runtimeSnapshot) },
  }], acceptedReply(command));
}
