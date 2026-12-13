import { appendResourceBindings, inputReferenceMessages, requestResourceBindings } from './workspaceBindings.js';
import type {
  ContextCompositionMessage,
  ContextCompositionMetadata,
  ContextCompositionReceipt,
  ContextCompositionTool,
  JsonObject,
  ModelMessage,
  ManagedProcessSnapshot,
  ProviderRequest,
  PreparedToolDescriptor,
  ProviderToolDefinition,
  RunRuntimeSnapshot,
  SessionEvent,
  WorkspaceBindingDisplay,
} from '@achbit/protocol';
import {
  LOCAL_AGENT_PROTOCOL_VERSION,
  SESSION_CONTROL_INTERACTION_REQUEST,
  SESSION_CONTROL_PLAN_PUBLISH,
  SESSION_CONTROL_TODO_UPDATE,
  SESSION_CONTROL_PLUGIN_ACTIVATE,
  SESSION_CONTROL_ARTIFACT_PRESENT,
  SESSION_CONTROL_AGENT,
  SESSION_CONTROL_SESSION,
} from '@achbit/protocol';
import { sessionReadScope, sessionReadTool } from './sessionReading.js';
import { LoopFailure } from './loopFailure.js';
import { managedJobFromRecord, processResult, rejectionContent, toolError, toolResultContent, type ReadSurface } from './modelToolResult.js';
import { primaryWorkingDirectory } from './sessionEnvironment.js';
import { stableCoreInstructions } from './coreInstructions.js';
import { projectCoordinatorInstruction, replyInstructions } from './productInstructions.js';
import { codingPromptInstructions } from './codingPrompt.js';
import { mountedSkillEntries } from './skillPlugins.js';
import { appendSkillReferences, scopedCheckpoint, scopeSkillReminders, skillSurface, type SkillSurface } from './skillDiscovery.js';
import { cancelledPlanResult, confirmedPlanResult } from './planStage.js';
import { workspacePermissionInstruction } from './workspaceInstructions.js';
import { journalModelViews, projectInputForModel, projectInputLabel } from './modelView.js';
import { processDeliveryIndex, deliveryKey } from './processDelivery.js';
import { modelContextStart } from './modelContext.js';
import type {
  ContextMessageContribution, SessionToolStage,
} from './plugins.js';
import {
  createProviderToolCodec,
  providerToolView,
  encodeProviderMessage,
  providerMessageCodecsByCallId,
  providerFilesystemReferences,
  providerWorkspaceBindings, workspaceHandleMap,
  type ProviderToolCodec,
} from './providerToolCodec.js';
import { activeSessionControls, RESPONSE_PHASE_INSTRUCTION } from './sessionControls.js';
import type { PromptContributions } from './plugins.js';
import { applyToolGuidance, hostedToolGuidance } from './toolPromptContributions.js';
import { visualContextMessages } from './visualContext.js';
import { controlWait, type WaitingControl } from './sessionWake.js';
import { matchesProjectReply, type ConfirmedProjectReply } from './projectMailbox.js';
import { settledCapacityCall, type CapacitySettlement } from './agentCapacity.js';


export interface PreparedProviderRequest {
  request: ProviderRequest;
  receipt: Extract<ContextCompositionReceipt, { purpose: 'agent' | 'contextCompaction' }>;
  toolCodec: ProviderToolCodec;
}

type ProviderTurnSettledEvent = Extract<SessionEvent, { type: 'provider.turn.settled' }>;
type CompletedProviderTurnEvent = ProviderTurnSettledEvent & {
  payload: Extract<ProviderTurnSettledEvent['payload'], { outcome: 'completed' }>;
};

type ConversationRequestInput = PromptContributions & {
  sessionId: string;
  runId: string;
  runtime: RunRuntimeSnapshot;
  events: readonly SessionEvent[];
  /** Full Session facts for read scope and explicitly requested archive images; never native message replay. */
  historyEvents?: readonly SessionEvent[];
  projectReply?: ConfirmedProjectReply;
  /** Compaction selects a prefix but reuses views already recorded by later receipts. */
  modelViewEvents?: readonly SessionEvent[];
  workspaceBindings: readonly WorkspaceBindingDisplay[];
  /** Session directory bindings before adding file-only resource handles. */
  directoryBindings?: readonly WorkspaceBindingDisplay[];
  providerRequestId: string;
  toolStage?: SessionToolStage;
  optionalControlTools?: readonly string[];
};

export async function buildAgentProviderRequest(input: ConversationRequestInput & {
  responseConstraint: 'normal';
}, signal?: AbortSignal): Promise<PreparedProviderRequest> {
  signal?.throwIfAborted();
  const prepared = buildConversationProviderRequest({ ...input, purpose: 'agent' });
  signal?.throwIfAborted();
  return prepared;
}

/** Agent and summary requests share one conversation prefix and tool codec. */
export function buildConversationProviderRequest(input: ConversationRequestInput & (
  | { purpose: 'agent'; responseConstraint: 'normal' }
  | { purpose: 'contextCompaction'; responseConstraint: 'answerOnly'; summaryInstruction: string; compactionFrom?: number }
)): PreparedProviderRequest {
  const boundary = modelContextStart(input.modelViewEvents ?? input.events)?.payload.contextStart?.historyThroughSequence;
  if (boundary !== undefined) input = { ...input,
    historyEvents: input.historyEvents ?? input.events,
    events: input.events.filter(event => event.sequence > boundary),
    modelViewEvents: (input.modelViewEvents ?? input.events).filter(event => event.sequence > boundary),
  };
  const toolTerminals = new Set(input.events.flatMap((event) => (
    event.type === 'tool.completed' || event.type === 'tool.input-rejected' || event.type === 'tool.interrupted' || event.type === 'tool.not-executed'
    || event.type === 'session.plugins.activated' || event.type === 'session.plugins.failed'
      ? [event.callId] : []
  )));
  for (const event of input.events) {
    if ((event.type === 'tool.requested' || event.type === 'session.plugins.requested') && !toolTerminals.has(event.callId)) {
      throw new LoopFailure('tool_result_missing', `调用 ${event.callId} 尚无终态；不能发送不完整的 Provider 历史。`);
    }
  }
  const hasWorkspaceBindings = input.workspaceBindings.length > 0;
  const modelViewEvents = input.modelViewEvents ?? input.events;
  const firstRun = input.events.find((event) => event.type === 'run.started');
  const prefixBindings = firstRun?.type === 'run.started'
    ? requestResourceBindings(firstRun.payload.workspaceBindings, input.events, firstRun.sequence)
    : input.workspaceBindings;
  const surface = input.toolStage ?? input.runtime;
  const historyReader = surface.tools.find(tool => tool.name === 'session.read' && tool.availability === 'callable');
  const readScope = historyReader ? sessionReadScope(input.sessionId, input.historyEvents ?? modelViewEvents,
    Boolean((historyReader.inputSchema.properties as JsonObject | undefined)?.query)) : undefined;
  const selectedUris = new Set(input.runtime.selectedPlugins.plugins.map(plugin => plugin.uri));
  const runtimeTools = surface.tools.filter(tool => tool.availability === 'callable'
    && (tool.origin !== 'extension' || (input.runtime.toolSelection?.plugins !== false
      && tool.pluginUri !== undefined && selectedUris.has(tool.pluginUri)))
    && (hasWorkspaceBindings || !tool.possibleEffects.some(effect =>
      effect === 'workspaceRead' || effect === 'workspaceMutation' || effect === 'process')))
    .flatMap(tool => tool.name === 'session.read' && readScope ? sessionReadTool(tool, readScope) : [tool]);
  const hasPluginDiscovery = runtimeTools.some(tool => tool.name === 'plugin.search');
  const hostedTools: ProviderRequest['hostedTools'] = surface.webSearch.owner === 'providerHosted'
    ? [{ type: 'webSearch', providerToolType: surface.webSearch.providerToolType }]
    : [];
  const controlTools = activeSessionControls(input.runtime, input.events, input.toolStage, input.optionalControlTools, hasWorkspaceBindings, hasPluginDiscovery);
  const productUsage = input.toolGuidance?.flatMap(contribute => contribute({ runtime: input.runtime, runId: input.runId, events: input.events, tools: runtimeTools })) ?? [];
  const toolView = providerToolView(runtimeTools, input.runtime, input.workspaceBindings, input.directoryBindings);
  const toolCodec = createProviderToolCodec(
    applyToolGuidance(toolView,
      input.runtime.toolPromptContributions, surface.tools, productUsage.filter(usage => !usage.contributionId)),
    controlTools,
    input.runtime.providerToolAliases,
    input.workspaceBindings,
    readScope,
    input.runtime.codingTools,
    input.runtime.coreToolInterface === 'shared',
  );
  // Replay this request's immutable journal view once for history and receipt composition.
  const journalView = journalModelViews(modelViewEvents);
  const fixedViews = journalView.contributions;
  const journalCodecsByCallId = providerMessageCodecsByCallId(input.events);
  const resourceGuidance = new Map<string, string>();
  for (const usage of productUsage) {
    if (!usage.contributionId || !runtimeTools.some(tool => tool.name === usage.toolName)) continue;
    const previous = resourceGuidance.get(usage.contributionId);
    resourceGuidance.set(usage.contributionId, [...new Set([previous, usage.text].filter(Boolean))].join('\n\n'));
  }
  const inputRuntimes = new Map(input.events.flatMap(event => event.type === 'run.started'
    ? [[event.payload.inputMessageId, event.payload.runtimeSnapshot] as const] : []));
  for (const event of input.events) {
    if (event.type !== 'message.committed' || event.payload.role !== 'user') continue;
    const initial = inputRuntimes.get(event.payload.messageId);
    const selected = initial?.selectedPlugins.plugins ?? input.runtime.selectedPlugins.plugins.filter(plugin =>
      event.payload.pluginSelections?.some(selection => selection.uri === plugin.uri));
    // Freeze selected locations with their input even when handoff temporarily
    // exposes only session.read. The active stage still owns callable tools.
    const entries = mountedSkillEntries(selected, initial?.tools ?? input.runtime.tools);
    if (!entries.length) continue;
    const contributionId = `message:${event.payload.messageId}`;
    resourceGuidance.set(contributionId, [
      `Selected Skill files (read on demand): ${JSON.stringify(entries)}`,
      resourceGuidance.get(contributionId),
    ].filter(Boolean).join('\n\n'));
  }
  const readTool = toolCodec.kernelDefinitions.find(t => toolCodec.canonicalByWire.get(t.name) === 'fs.read');
  const reader = readTool ? { tool: readTool, handles: toolCodec.workspaceHandleById } : null;
  const discovery = skillSurface(input.runtime, runtimeTools, controlTools, input.workspaceBindings);
  const journalMessages = messagesFromJournal(input.events, input.runId, input.workspaceBindings, modelViewEvents, false,
    journalCodecsByCallId, resourceGuidance, journalView, reader, discovery, input.projectReply,
    { from: input.purpose === 'contextCompaction' ? input.compactionFrom : undefined,
      // Leave most of the live window for current facts, tools and the next reply.
      olderSummaryBytes: Math.max(0, Math.floor((input.runtime.provider.contextWindowTokens - input.runtime.provider.maxOutputTokens) / 4)) });
  const controlAliases = new Map(controlTools.map(tool => [tool.name, toolCodec.wireByCanonical.get(tool.name)!]));
  const policy = workspacePermissionInstruction(input.runtime, runtimeTools, controlAliases);
  const primaryId = input.workspaceBindings[0]?.workspaceId;
  const cwd = primaryWorkingDirectory(input.runtime, primaryId);
  const coding = input.runtime.coreToolInterface === 'shared' || input.runtime.codingTools;
  // Older snapshots contain policy text from preparation. Its only live owner is the current stage.
  const activeInstructions = replyInstructions(
    codingPromptInstructions(input.runtime, runtimeTools, toolCodec.wireByCanonical, cwd),
    { runtime: input.runtime, userReply: input.purpose === 'agent' && !input.toolStage?.intermediate, tools: runtimeTools },
    input.instructionProjectors,
  );
  if (policy) activeInstructions.push(policy);
  const instructions = activeInstructions.map<ContextMessageContribution>((instruction) => ({
      contributionId: `instruction:${instruction.id}`,
      contributionKind: 'instructions',
      label: instruction.id,
      message: { role: 'system', content: instruction.text },
    }));
  const toolGuidance = hostedToolGuidance(hostedTools);
  if (toolGuidance) {
    const stableCoreIndex = instructions.findIndex((instruction) => (
      instruction.contributionId === 'instruction:achbit.coding-agent'
    ));
    if (stableCoreIndex < 0) {
      throw new LoopFailure(
        'stable_core_instruction_missing',
        'Run runtime 缺少唯一稳定 Core System Prompt。',
      );
    }
    instructions.splice(stableCoreIndex + 1, 0, {
      contributionId: 'instruction:achbit.tool-guidance',
      contributionKind: 'instructions',
      label: 'achbit.tool-guidance',
      message: { role: 'system', content: toolGuidance },
    });
  }
  if (controlTools.length) instructions.push({
    contributionId: 'session:controls',
    contributionKind: 'sessionControls',
    label: 'Session control contract',
    message: {
      role: 'system',
      content: RESPONSE_PHASE_INSTRUCTION,
    },
  });
  if (input.runtime.mode !== 'minimal' && input.runtime.collaborationRole==='planner' && !input.runtime.dutyReadOnly
      && !input.runtime.projectOpinion && controlTools.some(tool=>tool.name==='agent')) instructions.push({
    contributionId:'instruction:'+projectCoordinatorInstruction.id, contributionKind:'instructions',
    label:projectCoordinatorInstruction.id, message:{role:'system',content:projectCoordinatorInstruction.text},
  });
  if (input.toolStage?.instruction) instructions.push({
    contributionId: 'session:tool-stage',
    contributionKind: 'sessionControls',
    label: 'Active tool stage',
    message: { role: 'system', content: input.toolStage.instruction },
  });
  const handles = visibleWorkspaceHandles(prefixBindings, input.runtime, cwd ? primaryId : undefined);
  if (hasWorkspaceBindings && handles.length && (!coding || toolCodec.workspaceToolNames.size)) instructions.push({
    contributionId: 'session:workspace-bindings',
    contributionKind: 'workspaceBindings',
    label: '当前运行的目录索引',
    message: {
      role: 'system',
      content: `Workspace and resource handles (primary is the default): ${JSON.stringify(handles)}`,
    },
  });
  const selected = [...instructions, ...journalMessages,
    ...(input.purpose === 'agent' ? visualContextMessages(input.events, input.runId, input.historyEvents) : [])];
  if (input.purpose === 'contextCompaction') selected.push({
    contributionId: `context-compaction:${input.providerRequestId}:instructions`,
    contributionKind: 'sessionControls', label: '上下文压缩指令',
    message: { role: 'user', content: input.summaryInstruction },
  });
  assertContextContributions(selected);
  const providerSelected = selected.map<ContextMessageContribution>((contribution) => ({
    ...contribution,
    message: fixedViews.has(contribution.contributionId)
      ? cloneModelMessage(fixedViews.get(contribution.contributionId)!.message)
      : encodeProviderMessage(contribution.message, toolCodec, journalCodecsByCallId),
  }));
  scopeSkillReminders(providerSelected, discovery);
  // Files belong to the original user input. Reattach only messages still selected by
  // normal context/compaction, using this run's frozen Provider capabilities.
  const fileTypes = new Set(input.runtime.provider.fileInputMediaTypes ?? []);
  const filesByMessage = new Map<string, NonNullable<ModelMessage['files']>>(inputReferenceMessages(input.events).map(event => [`message:${event.payload.messageId}`, (event.payload.filesystemReferences ?? []).flatMap(reference =>
      reference.kind === 'file' && fileTypes.has(reference.mediaType)
        ? [{ workspaceId: reference.workspaceId, logicalPath: reference.logicalPath,
          mediaType: reference.mediaType, displayName: reference.displayName }] : [])] as const));
  const request: ProviderRequest = {
    protocolVersion: LOCAL_AGENT_PROTOCOL_VERSION,
    requestId: input.providerRequestId,
    sessionId: input.sessionId,
    runId: input.runId,
    providerRuntimeRef: input.runtime.provider.providerRuntimeRef,
    profileId: input.runtime.provider.profileId,
    purpose: input.purpose,
    responseConstraint: input.responseConstraint,
    maxOutputTokens: input.runtime.provider.maxOutputTokens,
    workspaceBindings: input.workspaceBindings.map((binding) => ({ ...binding })),
    messages: providerSelected.map(item => {
      const message = cloneModelMessage(item.message);
      const files = filesByMessage.get(item.contributionId);
      return files?.length ? { ...message, files: files.map(file => ({ ...file })) } : message;
    }),
    tools: toolCodec.definitions,
    hostedTools,
  };
  const hostedReceiptTools: ContextCompositionTool[] = request.hostedTools.map((tool) => ({
    itemId: 'web.search',
    label: tool.providerToolType,
    canonicalName: 'web.search',
    wireName: tool.providerToolType,
    origin: 'providerHosted',
    availability: 'callable',
  }));
  return {
    request,
    toolCodec,
    receipt: { ...buildContextCompositionReceipt(
      request.requestId,
      input.purpose,
      input.responseConstraint,
      providerSelected,
      toolCodec.kernelDefinitions,
      toolCodec.controlDefinitions,
      request.hostedTools,
      [...toolCodec.receiptTools, ...hostedReceiptTools],
      input.runtime,
      input.workspaceBindings,
      input.events,
    ), modelView: {
      throughSequence: input.events.at(-1)?.sequence ?? 0,
      additions: providerSelected.flatMap(contribution => contribution.sourceSequence !== undefined
        && !fixedViews.has(contribution.contributionId)
        ? [{ ...contribution, sourceSequence: contribution.sourceSequence, message: cloneModelMessage(contribution.message) }]
        : []),
    } },
  };
}

/** Keep the codec's original handle numbers when omitting facts already given or owned by the Host. */
function visibleWorkspaceHandles(bindings: readonly WorkspaceBindingDisplay[], runtime?: RunRuntimeSnapshot, describedPrimary?: string) {
  const handles = providerWorkspaceBindings(bindings);
  if (!runtime) return handles;
  return handles.flatMap((handle, index) => {
    const id = bindings[index]!.workspaceId;
    if (index === 0 && id === describedPrimary) return [];
    if (id === runtime.environment.sessionWorkdirId) return index === 0 ? [{ ...handle, displayName: 'Session working directory' }] : [];
    return [handle];
  });
}

export function messagesFromJournal(
  events: readonly SessionEvent[],
  runId: string,
  workspaceBindings: readonly WorkspaceBindingDisplay[],
  modelViewEvents: readonly SessionEvent[] = events,
  includeReviewEvidence = false,
  callCodecs?: ReadonlyMap<string, Pick<ProviderToolCodec, 'workspaceHandleById' | 'codingTools' | 'sharedCoreTools'>>,
  resourceGuidance: ReadonlyMap<string, string> = new Map(),
  fixed = journalModelViews(modelViewEvents),
  reader?: ReadSurface,
  skills?: SkillSurface,
  projectReply?: ConfirmedProjectReply,
  segments?: { from?: number; olderSummaryBytes: number },
): ContextMessageContribution[] {
  const handles = workspaceHandleMap(workspaceBindings);
  const resultHandles = (callId: string) => callCodecs?.get(callId)?.workspaceHandleById ?? handles;
  if (!includeReviewEvidence) {
    // Reviewer reads belong to that independent review, not the working Agent's
    // transcript. Their ordinary Kernel records remain in the Session journal.
    const reviewCalls = new Set(events.flatMap(event => event.type === 'provider.turn.settled'
      && event.payload.purpose === 'approvalReview' && event.payload.outcome === 'completed'
      ? event.payload.orderedCallIds : []));
    events = events.filter(event => !(event.type === 'provider.turn.settled' && event.payload.purpose === 'approvalReview')
      && !('callId' in event && event.callId && reviewCalls.has(event.callId)));
  }
  const messages: ContextMessageContribution[] = [];
  const throughSequence = events.at(-1)?.sequence ?? 0;
  const retained: ContextMessageContribution[] = [];
  const pendingHostRebinds: ContextMessageContribution[] = [];
  const pendingRunEvidence: (ContextMessageContribution | Extract<SessionEvent, {type: 'process.wait.changed'}>)[] = [];
  const pendingProcessUpdates = new Map<string, ContextMessageContribution>();
  const deliveredProcessResults = new Set<string>();
  const flushProcessUpdates = () => {
    for (const [jobId, contribution] of pendingProcessUpdates) {
      messages.push(contribution);
      deliveredProcessResults.add(jobId);
    }
    pendingProcessUpdates.clear();
  };
  const flushRunEvidence = () => {
    for (const item of pendingRunEvidence.splice(0)) {
      if ('message' in item) {
        messages.push(item);
        continue;
      }
      // A result that wins the race to the next request supersedes an unseen review.
      const { jobIds } = item.payload;
      if (jobIds.some(id => deliveredProcessResults.has(id))) continue;
      messages.push({
        contributionId: `process-review:${item.eventId}`, contributionKind: 'journalMessages',
        sourceSequence: item.sequence, label: 'Dependency wait review',
        message: {role: 'user', content: JSON.stringify({
          jobs: processReviewJobs(events, item, reader),
        })},
      });
    }
  };
  const completionResults = new Map<string, ContextMessageContribution>();
  const approvalsByCallId = new Map(events.flatMap((event) => (
    event.type === 'approval.resolved' ? [[event.callId, event.payload] as const] : []
  )));
  const completedTurns = new Map(events.filter(isCompletedProviderTurn).map((event) => [event.payload.providerRequestId, event]));
  const nativeReplayTurns = new Set([...completedTurns.values()].filter(event => event.payload.providerReplay)
    .map(event => event.payload.providerRequestId));
  const orderedProviderTurns = new Map(events.flatMap((event) => (
    event.type === 'provider.turn.settled'
    && event.payload.outcome === 'completed'
    && event.payload.orderedOutputBlocks !== undefined
      ? [[event.payload.providerRequestId, event.payload.orderedOutputBlocks] as const]
      : []
  )));
  const aggregateProviderTurns = new Map(events.flatMap((event) => (
    event.type === 'provider.turn.settled' && event.payload.outcome === 'completed' && event.payload.toolCallInputs
      ? [[event.payload.providerRequestId, event.payload.toolCallInputs] as const] : []
  )));
  const orderedProviderCallIds = new Set([...orderedProviderTurns.values()].flatMap((blocks) => (
    blocks.flatMap((block) => block.kind === 'toolCall' ? [block.callId] : [])
  )));
  for (const calls of aggregateProviderTurns.values()) {
    for (const call of calls) orderedProviderCallIds.add(call.callId);
  }
  const activationFacts = new Map(events.flatMap(event => event.type === 'session.plugins.requested'
    || event.type === 'session.control.rejected' && event.payload.toolName === SESSION_CONTROL_PLUGIN_ACTIVATE
    ? [[event.callId, event.type] as const] : []));
  const providerCallIdByLogicalCallId = providerCallIdsFromEvents(events);
  const interactionCallIds = new Map(events.flatMap((event) => (
    event.type === 'interaction.requested'
      ? [[event.payload.interactionId, event.callId] as const]
      : []
  )));
  const interactions = new Map(events.flatMap(event => event.type === 'interaction.requested'
    ? [[event.payload.interactionId, event] as const] : []));
  const agentTasks = new Map(modelViewEvents.flatMap(event => event.type === 'agent.task.created'
    ? [[event.payload.taskId, event.payload] as const] : []));
  const capacityResults = new Map<string, CapacitySettlement>(events.flatMap(event =>
    event.type === 'agent.capacity.settled' ? [[event.callId, event] as const] : []));
  const controlResults = new Map(modelViewEvents.flatMap(event => {
    if (event.type !== 'agent.control.completed' && event.type !== 'session.control.completed') return [];
    const firstView = fixed.contributions.get(`agent-control:${event.callId}`);
    return [[event.callId, firstView
      ? { result: JSON.parse(firstView.message.content) as JsonObject, sourceSequence: firstView.sourceSequence }
      : controlResultForModel(event.type === 'agent.control.completed' && capacityResults.has(event.callId)
        ? settledCapacityCall(event, capacityResults.get(event.callId)!) : event, events, projectReply)] as const];
  }));
  const returnedAgentResults = new Set(modelViewEvents.flatMap(event => event.type === 'agent.control.completed'
    && event.payload.operation.action === 'spawn' && event.payload.operation.delivery === 'wait'
    && typeof controlResults.get(event.callId)?.result.taskId === 'string' && typeof controlResults.get(event.callId)?.result.outcome === 'string'
    ? [controlResults.get(event.callId)!.result.taskId] : []));
  const responses = new Map(events.flatMap(event => event.type === 'interaction.resolved'
    ? [[event.payload.commandId, event.payload] as const] : []));
  const repliesByMessage = new Map(events.flatMap(event => event.type === 'input.accepted' && responses.has(event.payload.commandId)
    ? [[event.payload.messageId, responses.get(event.payload.commandId)!] as const] : []));
  const retainedRunInputId = runInputMessageEvent(events, runId)?.payload.messageId;
  const runs = events.filter((event): event is Extract<SessionEvent, { type: 'run.started' }> => event.type === 'run.started');
  const runForInput = new Map(runs.map((event) => [event.payload.inputMessageId, event]));
  const projectInputs = new Set(runs.filter(event => event.payload.runtimeSnapshot?.projectAssignment)
    .map(event => `message:${event.payload.inputMessageId}`));
  const bindingsByRun = new Map(runs.map(event => [event.runId,
    requestResourceBindings(event.payload.workspaceBindings, events, event.sequence)]));
  const checkpoints = events.filter((event): event is Extract<SessionEvent, {type: 'context.compacted'}> =>
    event.type === 'context.compacted');
  const checkpoint = checkpoints.at(-1);
  const covered = segments?.from !== undefined ? segments.from - 1 : checkpoint?.payload.coveredThroughSequence;
  // Older checkpoints were cumulative. Stop at the first such checkpoint or at
  // a replacement range, and never re-summarize checkpoint text.
  if (segments?.from === undefined && checkpoint) {
    let next = Number.POSITIVE_INFINITY;
    let allowance = segments?.olderSummaryBytes ?? 16_384;
    for (let i = checkpoints.length - 1; i >= 0; i--) {
      const item = checkpoints[i]!;
      const { compactionId, contextFormat, segment, summary, coveredThroughSequence } = item.payload;
      if (coveredThroughSequence >= next) continue;
      const contributionId = `context-checkpoint:${compactionId}`;
      const locator = segment
        ? `Original Session events ${segment.fromSequence}–${coveredThroughSequence} (revision ${segment.revision})` +
          [segment.firstMessageId, segment.firstCallId, segment.firstRunId].filter(Boolean).map(id => ` · ${id}`).join('')
        : '';
      const content = contextFormat
        ? [item === checkpoint && scopedCheckpoint(events, coveredThroughSequence, skills), locator, `Earlier conversation summary:\n${summary}`].filter(Boolean).join('\n\n')
        : summary;
      const contribution = fixed.contributions.get(contributionId) ?? {
        contributionId,
        contributionKind: contextFormat ? 'contextProviders' as const : 'journalMessages' as const,
        label: '上下文压缩摘要',
        sourceSequence: item.sequence,
        message: {role: contextFormat ? 'user' as const : 'system' as const, content},
      };
      if (item !== checkpoint) {
        allowance -= new TextEncoder().encode(contribution.message.content).length;
        if (allowance < 0) break;
      }
      retained.unshift(contribution);
      if (!segment) break;
      next = segment.fromSequence;
    }
  }
  for (const contribution of fixed.contributions.values()) {
    // Old diagnostic notices are unpaired messages; the current declarations carry the tool contract.
    // Reattach closed questions to their original call, including views saved by earlier versions.
    if (contribution.contributionId.startsWith('interaction-closed:')) continue;
    if (contribution.contributionId.startsWith('agent-delegation:') || contribution.contributionId.startsWith('tool-view:')
      || contribution.contributionId.startsWith('todo-state:')) continue;
    if (contribution.contributionId.startsWith('context-checkpoint:')
      || contribution.sourceSequence > throughSequence) continue;
    if (covered !== undefined && contribution.sourceSequence <= covered
      && contribution.contributionId !== `message:${retainedRunInputId}`
      && contribution.contributionId !== `workspace-snapshot:${retainedRunInputId}`) continue;
    retained.push({ ...contribution, message: cloneModelMessage(contribution.message) });
    if (contribution.contributionId.startsWith('process-update:')) {
      const previous = JSON.parse(contribution.message.content) as { process: { jobId: string; status: string } };
      if (previous.process.status !== 'active') deliveredProcessResults.add(previous.process.jobId);
    }
  }
  for (const event of events) {
    // A paired status/wait/cancel result can already deliver this job's terminal fact.
    if (event.type === 'tool.completed') {
      const job = managedJobFromRecord(event.payload.record);
      if (job && job.status !== 'active') {
        deliveredProcessResults.add(job.jobId);
        pendingProcessUpdates.delete(job.jobId);
      }
    }
    let messageBindings = workspaceBindings;
    let changedBindings = false;
    if (event.type === 'message.committed') {
      const inputRun = runForInput.get(event.payload.messageId);
      const ownerRunId = inputRun?.runId ?? event.runId;
      const before = (ownerRunId ? bindingsByRun.get(ownerRunId) : undefined) ?? workspaceBindings;
      messageBindings = event.payload.role === 'user' || event.payload.branchOrigin || inputRun?.payload.runtimeSnapshot?.projectAssignment
        ? appendResourceBindings(before, event.payload.filesystemReferences) : before;
      const previousRun = inputRun ? runs[runs.indexOf(inputRun) - 1] : undefined;
      const previous = inputRun
        ? (previousRun ? bindingsByRun.get(previousRun.runId) : undefined) : before;
      changedBindings = previous !== undefined && JSON.stringify(previous) !== JSON.stringify(messageBindings);
      if (ownerRunId) bindingsByRun.set(ownerRunId, [...messageBindings]);
    }
    if (
      covered !== undefined
      && event.sequence <= covered
      && !(event.type === 'message.committed' && event.payload.messageId === retainedRunInputId)
    ) continue;
    if (event.sequence <= fixed.throughSequence
      && !(event.type === 'message.committed' && event.payload.messageId === retainedRunInputId
        && !fixed.contributions.has(`message:${retainedRunInputId}`))) continue;
    const firstNewMessage = messages.length;
    if (event.type === 'message.committed') {
      if (
        event.payload.role === 'assistant'
        && (orderedProviderTurns.has(event.payload.providerRequestId) || nativeReplayTurns.has(event.payload.providerRequestId))
      ) continue;
      // Imported replies are inert text with an addressable source, never a
      // completion from this Session or replayable provider reasoning.
      const reasoning = event.payload.role === 'assistant' && !event.payload.branchOrigin
        ? providerReasoning(completedTurns.get(event.payload.providerRequestId), event.payload.providerRequestId)
        : {};
      if (changedBindings) {
        const runtime = (runForInput.get(event.payload.messageId) ?? runs.find(run => run.runId === event.runId))?.payload.runtimeSnapshot;
        const currentHandles = visibleWorkspaceHandles(messageBindings, runtime);
        messages.push({
          contributionId: `workspace-snapshot:${event.payload.messageId}`, contributionKind: 'workspaceBindings',
          label: '本轮目录与资源引用', message: { role: 'system',
            content: `Current workspace and resource handles (primary is the default; addresses, not access grants): ${JSON.stringify(currentHandles)}` },
        });
      }
      const contributionId = `message:${event.payload.messageId}`;
      const projectInput = projectInputs.has(contributionId);
      messages.push({
        contributionId,
        contributionKind: 'journalMessages',
        label: projectInput ? projectInputLabel : event.payload.role === 'user' ? '用户消息' : 'Assistant 消息',
        message: projectInput ? projectInputForModel(event.payload.content, providerFilesystemReferences(event.payload.filesystemReferences ?? [], messageBindings)) : {
          role: event.payload.role,
          content: (() => {
            const reply = repliesByMessage.get(event.payload.messageId);
            const question = reply && interactions.get(reply.interactionId);
            // The wire/journal keeps the stable option ID; the human said the label, not the ID's language.
            const choice = question?.payload.options?.find(option => option.id === reply?.response);
            const label = choice?.label ?? event.payload.branchOrigin?.choice;
            const content = messageContentForModel(label ? { ...event.payload, content: label } : event.payload,
              messageBindings, resourceGuidance.get(`message:${event.payload.messageId}`));
            if (event.payload.branchOrigin?.question) {
              return 'User response to question: ' + event.payload.branchOrigin.question + '\n\n' + content;
            }
            return question?.payload.mode === 'continue'
              ? `User response to question ${reply!.interactionId}: ${question.payload.prompt}\n\n${content}` : content;
          })(),
          ...reasoning,
        },
      });
    } else if (event.type === 'narrative.committed') {
      if (orderedProviderTurns.has(event.payload.providerRequestId) || nativeReplayTurns.has(event.payload.providerRequestId)) continue;
      if (!mergeNarrativeIntoProviderCall(messages, completedTurns.get(event.payload.providerRequestId), event)) {
        messages.push({
          contributionId: `narrative:${event.payload.narrativeId}`,
          contributionKind: 'journalMessages',
          label: '运行叙述',
          message: {
            role: 'assistant',
            content: event.payload.content,
            ...providerReasoning(completedTurns.get(event.payload.providerRequestId), event.payload.providerRequestId),
          },
        });
      }
    } else if (event.type === 'interaction.requested') {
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
      if (interactions.get(event.payload.interactionId)?.payload.mode === 'continue') continue;
      const callId = interactionCallIds.get(event.payload.interactionId);
      if (!callId) {
        throw new LoopFailure('interaction_call_identity_missing', '交互请求缺少 LogicalCallId。');
      }
      messages.push({
        contributionId: `interaction-result:${event.payload.interactionId}`,
        contributionKind: 'journalMessages',
        label: '用户交互答复',
        message: {
          role: 'tool',
          toolCallId: callId,
          providerCallId: requiredProviderCallId(providerCallIdByLogicalCallId, callId),
          content: JSON.stringify({ response: event.payload.response }),
        },
      });
    } else if (event.type === 'plan.published') {
      if (orderedProviderCallIds.has(event.callId)) continue;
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
        label: '用户确认 Plan',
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
        label: '用户请求修改 Plan',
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
        label: result.status === 'disabled' ? 'Plan 模式已关闭' : 'Plan 已取消',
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
        label: 'Plan 已失效',
        message: {
          role: 'system',
          content: 'The previously confirmed Plan scope has been withdrawn.',
        },
      });
    } else if (event.type === 'todo.updated' && event.callId && event.payload.providerCallId) {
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
      if (!orderedProviderCallIds.has(event.callId)) attachToolCall(messages, {
        callId: event.callId, providerCallId: event.payload.providerCallId,
        name: SESSION_CONTROL_ARTIFACT_PRESENT, input: { items: event.payload.items },
      });
      completionResults.set(event.callId, {
        contributionId: `artifact-presentation:${event.callId}`, contributionKind: 'journalMessages', label: 'Artifacts presented',
        sourceSequence: event.sequence,
        message: { role: 'tool', toolCallId: event.callId, providerCallId: event.payload.providerCallId,
          content: JSON.stringify({ items: event.payload.items.map(item => ({ ...item, uri: `artifact://${item.artifactId}` })) }) },
      });
    } else if (event.type === 'session.plugins.requested') {
      if (!completedTurns.get(event.payload.providerRequestId)?.payload.orderedCallIds.includes(event.callId)) {
        throw new LoopFailure('provider_call_result_completion_missing', '插件激活缺少所属 Provider turn 的完成事实。');
      }
      if (!orderedProviderCallIds.has(event.callId)) attachToolCall(messages, { callId: event.callId,
        providerCallId: event.payload.providerCallId, name: SESSION_CONTROL_PLUGIN_ACTIVATE, input: { pluginUris: event.payload.pluginUris } });
    } else if (event.type === 'session.plugins.failed') {
      const { outcome, error } = event.payload;
      messages.push({ contributionId: `plugin-activation:${event.callId}`, contributionKind: 'journalMessages', label: '插件激活结果',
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
      const skillEntries = mountedSkillEntries(view.selectedPlugins.plugins.filter(plugin => event.payload.pluginUris.includes(plugin.uri)), view.tools);
      const guidance = resourceGuidance.get(`plugin-activation:${event.callId}`);

      // Previously a standalone success registered the call before its Provider turn settled.
      const registered = activationFacts.get(event.callId) === 'session.plugins.requested';
      if (!registered && !orderedProviderCallIds.has(event.callId)) {
        attachToolCall(messages, { callId: event.callId, providerCallId: event.payload.providerCallId,
          name: SESSION_CONTROL_PLUGIN_ACTIVATE, input: { pluginUris: event.payload.pluginUris } });
      }
      const result: ContextMessageContribution = {
        contributionId: `plugin-activation:${event.callId}`, contributionKind: 'journalMessages', label: '插件已加载',
        sourceSequence: event.sequence,
        message: { role: 'tool', toolCallId: event.callId, providerCallId: event.payload.providerCallId,
          ...(registered ? { toolOutcome: 'completed' } : {}),
          content: JSON.stringify({ activated: event.payload.pluginUris, tools: activatedTools.filter(tool => tool.availability === 'callable').map(tool => ({ name: tool.name })),
            ...(skillEntries.length ? { skillEntries } : {}), ...(guidance ? { guidance } : {}) }) },
      };
      if (registered) messages.push(result);
      else completionResults.set(event.callId, result);
    } else if (event.type === 'agent.control.completed' || event.type === 'session.control.completed') {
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
      if (!task) throw new LoopFailure('agent_task_source_missing', '子任务结果缺少已登记任务来源。');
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
      pendingRunEvidence.push({ contributionId: `agent-message:${event.eventId}`, contributionKind: 'journalMessages', label: 'Collaborator message',
        sourceSequence: event.sequence,
        message: { role: 'user', content: JSON.stringify(event.payload.sourceMemberId ? {
          messageType: event.payload.messageType, text: event.payload.text, replyTo: event.payload.replyTo,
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
        label: 'Session control 拒绝结果',
        message: {
          role: 'tool',
          toolCallId: event.callId,
          providerCallId: event.payload.providerCallId,
          toolOutcome: 'inputRejected',
          content: rejectionContent(event.payload.error, resultHandles(event.callId), callCodecs?.get(event.callId)?.codingTools, 'control'),
        },
      });
    } else if (event.type === 'tool.requested') {
      if (orderedProviderCallIds.has(event.callId)) continue;
      attachToolCall(messages, {
        callId: event.callId,
        providerCallId: event.payload.providerCallId,
        name: event.payload.toolName,
        input: event.payload.input,
      });
    } else if (event.type === 'tool.input-rejected') {
      messages.push({
        contributionId: `tool-result:${event.callId}`,
        contributionKind: 'journalMessages',
        label: `${event.payload.rejection.toolName} input rejected`,
        message: {
          role: 'tool',
          toolCallId: event.callId,
          providerCallId: requiredProviderCallId(providerCallIdByLogicalCallId, event.callId),
          toolOutcome: 'inputRejected',
          content: rejectionContent(event.payload.rejection.error, resultHandles(event.callId), callCodecs?.get(event.callId)?.codingTools, 'input'),
        },
      });
    } else if (event.type === 'tool.not-executed') {
      messages.push({
        contributionId: `tool-result:${event.callId}`, contributionKind: 'journalMessages', label: 'Tool not executed',
        message: { role: 'tool', toolOutcome: 'notExecuted', toolCallId: event.callId,
          providerCallId: requiredProviderCallId(providerCallIdByLogicalCallId, event.callId),
          content: JSON.stringify({ status: 'notExecuted', executed: false, reason: event.payload.reason }) },
      });
    } else if (event.type === 'tool.interrupted') {
      messages.push({
        contributionId: `tool-result:${event.callId}`,
        contributionKind: 'journalMessages',
        label: 'Tool result unknown',
        message: {
          role: 'tool',
          toolCallId: event.callId,
          providerCallId: requiredProviderCallId(providerCallIdByLogicalCallId, event.callId),
          toolOutcome: 'indeterminate',
          content: rejectionContent(event.payload.error, resultHandles(event.callId), callCodecs?.get(event.callId)?.codingTools, 'indeterminate'),
        },
      });
    } else if (event.type === 'tool.completed') {
      const approval = approvalsByCallId.get(event.callId);
      messages.push({
        contributionId: `tool-result:${event.callId}`,
        contributionKind: 'journalMessages',
        label: `${event.payload.record.preparedEffect.operation} 结果`,
        message: {
          role: 'tool',
          toolCallId: event.callId,
          providerCallId: requiredProviderCallId(providerCallIdByLogicalCallId, event.callId),
          toolOutcome: event.payload.record.outcome,
          content: toolResultContent(event.payload.record, approval, resultHandles(event.callId), callCodecs?.get(event.callId)?.codingTools,
            resourceGuidance.get(`tool-result:${event.callId}`), reader),
        },
      });
    } else if (event.type === 'process.updated') {
      const job = event.payload.job;
      if (job.status !== 'active' && !deliveredProcessResults.has(job.jobId)) {
        pendingProcessUpdates.set(job.jobId, {
          contributionId: `process-update:${event.eventId}`, contributionKind: 'journalMessages',
          sourceSequence: event.sequence, label: 'Managed process result',
          message: { role: 'user', content: JSON.stringify({ process: processResult(job, 'notification', reader) }) },
        });
      }
    } else if (event.type === 'process.wait.changed' && event.payload.phase === 'review') {
      pendingRunEvidence.push(event);
    } else if (event.type === 'run.host.rebound') {
      // Rebinding happens while a tool is waiting. Its notice belongs to the next
      // Agent request, after the pending result, not inside the call/result pair.
      pendingHostRebinds.push({ contributionId: `host-rebind:${event.sequence}`, contributionKind: 'journalMessages', label: 'GUI target changed',
        sourceSequence: event.sequence,
        message: { role: 'user', content: 'The user selected a new GUI target. Earlier observationId and previewId handles are invalid. Observe again or open a new preview before interacting; do not replay previous actions.' } });
    } else if (event.type === 'context.composed' && event.payload.purpose === 'agent') {
      flushProcessUpdates();
      messages.push(...pendingHostRebinds.splice(0));
      flushRunEvidence();
    } else if (event.type === 'provider.turn.settled' && event.payload.outcome !== 'cancelled') {
      if (event.payload.toolCallInputs) {
        messages.push({
          contributionId: `provider-inputs:${event.payload.providerRequestId}`,
          contributionKind: 'journalMessages',
          label: 'Provider calls',
          message: {
            role: 'assistant',
            content: '',
            ...(event.payload.outcome === 'completed'
              ? providerReasoning(completedTurns.get(event.payload.providerRequestId), event.payload.providerRequestId) : {}),
            toolCalls: event.payload.toolCallInputs.map((call) => ({
              callId: call.callId,
              providerCallId: call.providerCallId,
              name: call.toolName,
              input: call.arguments,
              ...(call.thoughtSignature !== undefined ? { thoughtSignature: call.thoughtSignature } : {}),
            })),
          },
        });
        for (const call of event.payload.toolCallInputs) {
          if (!call.error) continue;
          messages.push({
            contributionId: `provider-input-rejection:${call.callId}`,
            contributionKind: 'journalMessages',
            label: `${call.toolName} input rejected`,
            message: {
              role: 'tool',
              toolCallId: call.callId,
              providerCallId: call.providerCallId,
              toolOutcome: 'inputRejected',
              content: rejectionContent(call.error, resultHandles(call.callId), callCodecs?.get(call.callId)?.codingTools, 'input'),
            },
          });
        }
      }

      if (event.payload.outcome === 'completed' && event.payload.providerReplay
        && event.payload.purpose !== 'contextCompaction' && !event.payload.toolCallInputs?.length) {
        messages.push({ contributionId: `provider-native:${event.payload.providerRequestId}`,
          contributionKind: 'journalMessages', label: 'Provider native output',
          message: { role: 'assistant', content: '', providerReplay: structuredClone(event.payload.providerReplay) } });
      }
      if (event.payload.outcome === 'completed' && event.payload.orderedOutputBlocks !== undefined) {
        messages.push({
          contributionId: `provider-output:${event.payload.providerRequestId}`,
          contributionKind: 'journalMessages',
          label: 'Provider output',
          message: {
            role: 'assistant',
            content: '',
            providerOutputBlocks: event.payload.orderedOutputBlocks.map((block) => ({
              ...block,
              item: structuredClone(block.item),
            })),
          },
        });
        for (const block of event.payload.orderedOutputBlocks) {
          if (block.kind !== 'toolCallRejected') continue;
          messages.push({
            contributionId: `provider-input-rejection:${block.callId}`,
            contributionKind: 'journalMessages',
            label: `${block.toolName} input rejected`,
            message: {
              role: 'tool',
              toolCallId: block.callId,
              providerCallId: block.providerCallId,
              toolOutcome: 'inputRejected',
              content: rejectionContent(block.error, resultHandles(block.callId), callCodecs?.get(block.callId)?.codingTools, 'input'),
            },
          });
        }
      }
      for (const callId of event.payload.outcome === 'completed' ? event.payload.orderedCallIds : []) {
        const result = completionResults.get(callId);
        if (!result) continue;
        messages.push(result);
        completionResults.delete(callId);
      }
    }
    for (let index = firstNewMessage; index < messages.length; index += 1) {
      messages[index]!.sourceSequence ??= event.sequence;
    }
  }
  flushProcessUpdates();
  messages.push(...pendingHostRebinds);
  flushRunEvidence();
  if (completionResults.size > 0) {
    throw new LoopFailure(
      'provider_call_result_completion_missing',
      'Session control 结果缺少对应的 Provider turn 完成事实。',
    );
  }
  applyProviderTurnCompletions(messages, events);
  // Journal facts keep completion order. Coding calls and mixed activations replay in the Provider's source order.
  for (const { payload: turn } of completedTurns.values()) {
    const inputs = turn.toolCallInputs ?? turn.orderedOutputBlocks?.filter(block => 'callId' in block);
    const ids = inputs?.map(call => call.callId) ?? turn.orderedCallIds;
    if (ids.length < 2) continue;
    if (!inputs?.some(call => call.toolName === SESSION_CONTROL_PLUGIN_ACTIVATE)
      && !ids.some(id => activationFacts.has(id) || callCodecs?.get(id)?.sharedCoreTools || callCodecs?.get(id)?.codingTools)) continue;
    const order = new Map(ids.map((id, index) => [id, index]));
    const positions = messages.flatMap((item, index) => item.message.role === 'tool'
      && order.has(item.message.toolCallId ?? '') ? [index] : []);
    const sorted = positions.map(index => messages[index]!).sort((a, b) => order.get(a.message.toolCallId!)! - order.get(b.message.toolCallId!)!);
    positions.forEach((position, index) => { messages[position] = sorted[index]!; });
  }
  const result = [...retained, ...messages];
  const closedRuns = new Map(events.flatMap(event => event.type === 'run.settled'
    && (event.payload.outcome === 'cancelled' || event.payload.outcome === 'failed')
    ? [[event.runId, event] as const] : []));
  const answeredCalls = new Set(result.flatMap(item => item.message.role === 'tool' ? [item.message.toolCallId] : []));
  const closedQuestions = new Map<string, ContextMessageContribution>();
  for (const question of interactions.values()) {
    const closed = closedRuns.get(question.runId);
    if (!closed || question.payload.mode === 'continue' || answeredCalls.has(question.callId)) continue;
    closedQuestions.set(question.callId, {
      contributionId: `interaction-closed:${question.payload.interactionId}`, contributionKind: 'journalMessages',
      sourceSequence: closed.sequence, label: 'Question closed', message: { role: 'tool',
        toolCallId: question.callId, providerCallId: question.payload.providerCallId,
        content: JSON.stringify({ interactionId: question.payload.interactionId, status: closed.payload.outcome }) },
    });
  }
  if (closedQuestions.size) {
    for (let i = result.length - 1; i >= 0; i--) {
      const message = result[i]!.message;
      if (message.role !== 'assistant') continue;
      const results = contextCompositionBlocks(message).flatMap(block =>
        block.kind === 'toolCall' && closedQuestions.has(block.callId) ? [closedQuestions.get(block.callId)!] : []);
      if (results.length) {
        let end = i + 1;
        while (result[end]?.message.role === 'tool') end++;
        result.splice(end, 0, ...results);
      }
    }
  }
  // A compaction checkpoint or an unsent composed view can cover a terminal even
  // though the main request never carried it. Restore only a missing current-run
  // result, never an unpaired tool message, and never replay the command.
  if (checkpoint || fixed.throughSequence) {
    const index = processDeliveryIndex(events, runId);
    const selected = new Set(result.flatMap(item => {
      const source = index.carriers.get(item.contributionId); return source ? [deliveryKey(source.job)] : [];
    }));
    for (const [key, source] of index.terminals) {
      if (index.sent.has(key) || selected.has(key)) continue;
      // Ordinary selected results already survive in the frozen view. Recovery
      // here is only needed for a source omitted at/behind a real cutoff.
      if (source.sequence > Math.max(checkpoint?.payload.coveredThroughSequence ?? 0, fixed.throughSequence)) continue;
      const id = source.id.startsWith('process-update:') ? source.id : `process-resume:${source.id}`;
      result.push({ contributionId: id, contributionKind:'journalMessages', label:'Managed process result',
        sourceSequence:source.sequence, message:{role:'user', content:JSON.stringify({process:processResult(source.job, 'notification', reader)})} });
    }
  }
  if (skills && !includeReviewEvidence) appendSkillReferences(result, events, skills, fixed.contributions);
  return result;
}

/** Form one normal result at its first request boundary, then journal modelView freezes it. */
function controlResultForModel(event: WaitingControl, events: readonly SessionEvent[], projectReply?: ConfirmedProjectReply): { result: JsonObject; sourceSequence: number } {
  const wait = controlWait(event.payload.result);
  if (!wait) return { result: event.payload.result, sourceSequence: event.sequence };
  const { wait: _wait, ...result } = event.payload.result;
  if (event.type === 'agent.control.completed') {
    if (event.payload.operation.action === 'spawn') {
      const completed = events.findLast(item => item.type === 'agent.task.completed' && item.runId === event.runId
        && item.payload.taskId === result.taskId);
      if (completed?.type === 'agent.task.completed') return {
        result: { ...result, ...completed.payload.result }, sourceSequence: Math.max(event.sequence, completed.sequence),
      };
    } else if (event.payload.operation.action === 'projectWait' && typeof result.replyTo === 'string') {
      if (projectReply?.callId === event.callId) return {
        result: {...result, ready: true, messageId: projectReply.messageId}, sourceSequence: Math.max(event.sequence, projectReply.sourceSequence),
      };
      const ticket = result.replyTo;
      const delivery = events.findLast(item => item.type === 'agent.message.received' && item.runId === event.runId
        && matchesProjectReply(item.payload, ticket));
      if (delivery?.type === 'agent.message.received') return {
        result: { ...result, ready: true, messageId: delivery.payload.messageId },
        sourceSequence: Math.max(event.sequence, delivery.sequence),
      };
    } else if (event.payload.operation.action === 'wait') {
      const taskIds = event.payload.operation.taskIds as string[] | undefined;
      const completed = events.filter((item): item is Extract<SessionEvent, { type: 'agent.task.completed' }> =>
        item.type === 'agent.task.completed' && item.runId === event.runId && (!taskIds || taskIds.includes(item.payload.taskId)));
      return { result: { completedTaskIds: completed.map(item => item.payload.taskId) },
        sourceSequence: Math.max(event.sequence, ...completed.map(item => item.sequence)) };
    }
  }
  return { result, sourceSequence: event.sequence };
}

export function buildContextCompositionReceipt<Purpose extends ContextCompositionReceipt['purpose']>(
  providerRequestId: string,
  purpose: Purpose,
  responseConstraint: ContextCompositionReceipt['responseConstraint'],
  selected: readonly ContextMessageContribution[],
  kernelTools: readonly ProviderToolDefinition[],
  controlTools: readonly ProviderToolDefinition[],
  hostedTools: readonly ProviderRequest['hostedTools'][number][],
  receiptTools: readonly ContextCompositionTool[],
  runtime: RunRuntimeSnapshot,
  workspaceBindings: readonly WorkspaceBindingDisplay[],
  events: readonly SessionEvent[],
): Omit<ContextCompositionMetadata, 'purpose'> & { purpose: Purpose } {
  const filesystemReferenceFactsByContributionId = new Map<string, Array<{
    referenceId: string;
    displayName: string;
  }>>();
  for (const event of events) {
    if (event.type !== 'message.committed') continue;
    // A branch output is an addressable historical resource, not a native
    // user input part in this request's receipt.
    if (event.payload.role === 'assistant' && event.payload.branchOrigin) continue;
    const references = (event.payload.filesystemReferences ?? []).map((reference) => ({
      referenceId: reference.referenceId,
      displayName: reference.displayName,
    }));
    if (references.length > 0) {
      filesystemReferenceFactsByContributionId.set(
        `message:${event.payload.messageId}`,
        references,
      );
    }
  }
  const workspaceBindingItems = workspaceBindings.map((binding) => ({
    itemId: binding.workspaceId,
    label: binding.displayName,
  }));
  const toolItems = receiptTools.map((tool) => ({ ...tool }));
  const messages = selected.map((item, messageIndex) => ({
    messageIndex,
    contributionId: item.contributionId,
    contributionKind: item.contributionKind,
    label: item.label,
    role: item.message.role,
    blocks: contextCompositionBlocks(item.message),
    filesystemReferences: (
      filesystemReferenceFactsByContributionId.get(item.contributionId) ?? []
    ).map((reference) => ({
      itemId: reference.referenceId,
      label: reference.displayName,
    })),
  }));
  return {
    providerRequestId,
    kernelCatalogSnapshotRef: runtime.kernelCatalogSnapshotRef,
    purpose,
    responseConstraint,
    dynamicInstructionBytes: selected.reduce((total, contribution) => (
      contribution.message.role === 'system'
      && !stableCoreInstructions.some(core => contribution.contributionId === `instruction:${core.id}`)
        ? total + Buffer.byteLength(contribution.message.content)
        : total
    ), 0),
    messages,
    workspaceBindings: workspaceBindingItems,
    tools: toolItems,
    partitions: buildContextCompositionPartitions(
      selected,
      kernelTools,
      controlTools,
      hostedTools,
      workspaceBindings,
      filesystemReferenceFactsByContributionId,
    ),
  };
}

export function assertContextContributions(
  contributions: readonly ContextMessageContribution[],
): void {
  const seen = new Set<string>();
  for (const contribution of contributions) {
    if (!contribution.contributionId || seen.has(contribution.contributionId)) {
      throw new LoopFailure(
        'context_contribution_identity_invalid',
        'Memory provider 返回了空或重复的上下文贡献标识。',
      );
    }
    if (!CONTEXT_MESSAGE_KINDS.includes(contribution.contributionKind)) {
      throw new LoopFailure(
        'context_contribution_kind_invalid',
        `Memory provider 返回了未知的上下文贡献类型：${contribution.contributionKind}`,
      );
    }
    if (!contribution.label || !contribution.message) {
      throw new LoopFailure(
        'context_contribution_shape_invalid',
        'Memory provider 返回的上下文贡献缺少标签或消息。',
      );
    }
    seen.add(contribution.contributionId);
  }
}

export function cloneModelMessage(message: ModelMessage): ModelMessage {
  return {
    ...message,
    ...(message.files ? { files: message.files.map(file => ({ ...file })) } : {}),
    ...(message.providerReplay ? { providerReplay: structuredClone(message.providerReplay) } : {}),
    ...(message.toolCalls
      ? {
          toolCalls: message.toolCalls.map((call) => ({
            ...call,
            input: structuredClone(call.input),
          })),
        }
      : {}),
    ...(message.providerItems
      ? { providerItems: message.providerItems.map((item) => structuredClone(item)) }
      : {}),
    ...(message.providerOutputBlocks
      ? {
          providerOutputBlocks: message.providerOutputBlocks.map((block) => ({
            ...block,
            item: structuredClone(block.item),
          })),
        }
      : {}),
  };
}

function providerCallIdsFromEvents(events: readonly SessionEvent[]): Map<string, string> {
  const byLogicalCallId = new Map<string, string>();
  for (const event of events) {
    if (event.type === 'todo.updated' && event.callId && event.payload.providerCallId) {
      byLogicalCallId.set(event.callId, event.payload.providerCallId);
      continue;
    }
    if (
      event.type !== 'tool.requested'
      && event.type !== 'interaction.requested'
      && event.type !== 'plan.published'
      && event.type !== 'session.control.rejected'
      && event.type !== 'session.plugins.activated'
      && event.type !== 'session.plugins.requested'
      && event.type !== 'artifacts.presented'
      && event.type !== 'agent.control.completed'
      && event.type !== 'session.control.completed'
    ) continue;
    const providerCallId = event.payload.providerCallId;
    const existing = byLogicalCallId.get(event.callId);
    if (existing !== undefined && existing !== providerCallId) {
      throw new LoopFailure(
        'provider_call_identity_conflict',
        `LogicalCallId ${event.callId} 对应了多个 ProviderCallId。`,
      );
    }
    byLogicalCallId.set(event.callId, providerCallId);
  }
  return byLogicalCallId;
}

function requiredProviderCallId(
  providerCallIds: ReadonlyMap<string, string>,
  logicalCallId: string,
): string {
  const providerCallId = providerCallIds.get(logicalCallId);
  if (!providerCallId) {
    throw new LoopFailure(
      'provider_call_identity_missing',
      `LogicalCallId ${logicalCallId} 缺少 ProviderCallId。`,
    );
  }
  return providerCallId;
}

export function runInputMessageEvent(
  events: readonly SessionEvent[],
  runId: string,
): Extract<SessionEvent, { type: 'message.committed' }> | null {
  const started = events.find((event): event is Extract<SessionEvent, { type: 'run.started' }> => (
    event.type === 'run.started' && event.runId === runId
  ));
  if (!started) return null;
  return events.find((event): event is Extract<SessionEvent, { type: 'message.committed' }> => (
    event.type === 'message.committed'
    && event.payload.messageId === started.payload.inputMessageId
  )) ?? null;
}

function providerReasoning(
  completion: CompletedProviderTurnEvent | undefined,
  providerRequestId: string,
): Pick<ModelMessage, 'reasoningContent' | 'reasoningSignature' | 'providerItems' | 'providerReplay'> {
  if (!completion) {
    throw new LoopFailure(
      'provider_message_completion_missing',
      `Provider 输出消息缺少完成事实：${providerRequestId}`,
    );
  }
  return {
    ...(completion.payload.providerReplay ? { providerReplay: structuredClone(completion.payload.providerReplay) } : {}),
    ...(completion.payload.reasoningContent !== undefined
      ? { reasoningContent: completion.payload.reasoningContent }
      : {}),
    ...(completion.payload.reasoningSignature !== undefined
      ? { reasoningSignature: completion.payload.reasoningSignature }
      : {}),
    ...(completion.payload.hostedWebSearchCalls !== undefined
      ? {
          providerItems: completion.payload.hostedWebSearchCalls
            .map((item) => structuredClone(item)),
        }
      : {}),
  };
}

function mergeNarrativeIntoProviderCall(
  messages: ContextMessageContribution[],
  completion: CompletedProviderTurnEvent | undefined,
  narrative: Extract<SessionEvent, { type: 'narrative.committed' }>,
): boolean {
  if (!completion) {
    throw new LoopFailure(
      'provider_message_completion_missing',
      `Provider narrative 缺少完成事实：${narrative.payload.providerRequestId}`,
    );
  }
  const callIds = new Set(completion.payload.toolCallInputs?.map((call) => call.callId) ?? completion.payload.orderedCallIds);
  if (callIds.size === 0) return false;
  const targets = messages.filter((contribution) => (
    contribution.message.toolCalls?.some((call) => callIds.has(call.callId))
  ));
  if (targets.length !== 1) {
    throw new LoopFailure(
      'provider_turn_call_projection_split',
      '同一 Provider turn 的 narrative 与工具调用没有投影到唯一 Assistant 消息。',
    );
  }
  targets[0]!.contributionId = `narrative:${narrative.payload.narrativeId}`;
  targets[0]!.label = '运行叙述';
  targets[0]!.message.content = narrative.payload.content;
  targets[0]!.sourceSequence = narrative.sequence;
  return true;
}

function isCompletedProviderTurn(event: SessionEvent): event is CompletedProviderTurnEvent {
  return event.type === 'provider.turn.settled' && event.payload.outcome === 'completed';
}

function applyProviderTurnCompletions(
  messages: ContextMessageContribution[],
  events: readonly SessionEvent[],
): void {
  const messageByCallId = new Map<string, ModelMessage>();
  for (const contribution of messages) {
    for (const call of contribution.message.toolCalls ?? []) {
      if (messageByCallId.has(call.callId)) {
        throw new LoopFailure('provider_call_projection_duplicate', '同一 LogicalCallId 被重复投影。');
      }
      messageByCallId.set(call.callId, contribution.message);
    }
  }
  for (const event of events) {
    if (
      event.type !== 'provider.turn.settled'
      || event.payload.outcome !== 'completed'
    ) continue;
    const turnMessages = new Set<ModelMessage>();
    let projectedCallCount = 0;
    for (const callId of event.payload.orderedCallIds) {
      const message = messageByCallId.get(callId);
      if (!message) continue;
      projectedCallCount += 1;
      turnMessages.add(message);
    }
    if (
      projectedCallCount > 0
      && projectedCallCount !== event.payload.orderedCallIds.length
    ) {
      throw new LoopFailure(
        'provider_turn_call_projection_partial',
        '上下文边界拆分了同一 Provider turn 的调用事实。',
      );
    }
    for (const message of turnMessages) {
      if (event.payload.reasoningContent !== undefined) {
        message.reasoningContent = event.payload.reasoningContent;
      }
      if (event.payload.reasoningSignature !== undefined) {
        message.reasoningSignature = event.payload.reasoningSignature;
      }
      if (event.payload.hostedWebSearchCalls !== undefined) {
        message.providerItems = event.payload.hostedWebSearchCalls
          .map((item) => structuredClone(item));
      }
    }
  }
}

function attachToolCall(
  messages: ContextMessageContribution[],
  call: NonNullable<ModelMessage['toolCalls']>[number],
): void {
  const last = messages.at(-1);
  if (
    last?.message.role === 'assistant'
    && !last.message.toolCalls?.some((candidate) => candidate.callId === call.callId)
  ) {
    last.message.toolCalls = [...(last.message.toolCalls ?? []), call];
    return;
  }
  messages.push({
    contributionId: `tool-call:${call.callId}`,
    contributionKind: 'journalMessages',
    label: call.name,
    message: { role: 'assistant', content: '', toolCalls: [call] },
  });
}

const CONTEXT_PARTITION_ORDER = [
  'instructions',
  'sessionControls',
  'tools',
  'workspaceBindings',
  'contextProviders',
  'journalMessages',
  'filesystemReferences',
] as const;

function buildContextCompositionPartitions(
  selected: readonly ContextMessageContribution[],
  kernelTools: readonly ProviderToolDefinition[],
  controlTools: readonly ProviderToolDefinition[],
  hostedTools: readonly ProviderRequest['hostedTools'][number][],
  workspaceBindings: readonly WorkspaceBindingDisplay[],
  filesystemReferenceFactsByContributionId: ReadonlyMap<string, readonly unknown[]>,
): NonNullable<ContextCompositionReceipt['partitions']> {
  const metrics = new Map(CONTEXT_PARTITION_ORDER.map((kind) => [kind, {
    itemCount: 0,
    requestShapeUnits: 0,
  }]));
  const add = (
    kind: typeof CONTEXT_PARTITION_ORDER[number],
    itemCount: number,
    requestShapeUnits: number,
  ): void => {
    const metric = metrics.get(kind)!;
    metric.itemCount += itemCount;
    metric.requestShapeUnits += requestShapeUnits;
  };
  for (const contribution of selected) {
    const messageUnits = jsonShapeUnits(contribution.message);
    const references = filesystemReferenceFactsByContributionId.get(contribution.contributionId)
      ?? [];
    const referenceUnits = Math.min(
      messageUnits,
      references.length ? jsonShapeUnits(references) : 0,
    );
    if (references.length > 0) {
      add('filesystemReferences', references.length, referenceUnits);
    }
    if (contribution.contributionKind === 'workspaceBindings') {
      add('workspaceBindings', workspaceBindings.length, messageUnits - referenceUnits);
    } else {
      add(contribution.contributionKind, 1, messageUnits - referenceUnits);
    }
  }
  add('sessionControls', controlTools.length, sumShapeUnits(controlTools));
  add(
    'tools',
    kernelTools.length + hostedTools.length,
    sumShapeUnits(kernelTools) + sumShapeUnits(hostedTools),
  );
  return CONTEXT_PARTITION_ORDER.map((kind) => ({ kind, ...metrics.get(kind)! }));
}

function sumShapeUnits(values: readonly unknown[]): number {
  return values.reduce<number>((total, value) => total + jsonShapeUnits(value), 0);
}

function jsonShapeUnits(value: unknown): number {
  const encoded = JSON.stringify(value);
  return encoded ? Buffer.byteLength(encoded) : 0;
}

function contextCompositionBlocks(message: ModelMessage): ContextCompositionMessage['blocks'] {
  const blocks: ContextCompositionMessage['blocks'] = [];
  const append = (
    block:
      | { kind: 'text' | 'reasoning' }
      | { kind: 'toolCall'; callId: string; toolName: string }
      | { kind: 'toolResult'; resultForCallId: string }
      | { kind: 'hostedWebSearch'; providerCallId: string },
  ): void => {
    blocks.push({ ...block, blockIndex: blocks.length } as ContextCompositionMessage['blocks'][number]);
  };
  if (message.role === 'tool' && message.toolCallId) {
    append({ kind: 'toolResult', resultForCallId: message.toolCallId });
    return blocks;
  }
  if (message.providerReplay) {
    for (const block of message.providerReplay.content) {
      if (block.type === 'text') append({ kind: 'text' });
      else if (block.type === 'thinking' || block.type === 'redacted_thinking') append({ kind: 'reasoning' });
      else if (block.type === 'tool_use') {
        const call = message.toolCalls?.find(call => call.providerCallId === block.id);
        if (!call) throw new LoopFailure('provider_native_replay_calls_mismatch', '原生工具块缺少对应调用事实。');
        append({ kind: 'toolCall', callId: call.callId, toolName: call.name });
      }
    }
    return blocks;
  }
  if (message.providerOutputBlocks) {
    for (const block of message.providerOutputBlocks) {
      switch (block.kind) {
        case 'reasoning':
          append({ kind: 'reasoning' });
          break;
        case 'narrative':
        case 'finalMessage':
          append({ kind: 'text' });
          break;
        case 'toolCall':
        case 'toolCallRejected':
          append({ kind: 'toolCall', callId: block.callId, toolName: block.toolName });
          break;
        case 'providerHosted':
          append({ kind: 'hostedWebSearch', providerCallId: block.providerCallId });
          break;
      }
    }
    return blocks;
  }
  if (message.reasoningContent) append({ kind: 'reasoning' });
  for (const item of message.providerItems ?? []) {
    if (item.type === 'web_search_call' && typeof item.id === 'string') {
      append({ kind: 'hostedWebSearch', providerCallId: item.id });
    }
  }
  if (message.content) append({ kind: 'text' });
  for (const call of message.toolCalls ?? []) {
    append({ kind: 'toolCall', callId: call.callId, toolName: call.name });
  }
  return blocks;
}

const CONTEXT_MESSAGE_KINDS: readonly ContextCompositionMessage['contributionKind'][] = [
  'instructions',
  'workspaceBindings',
  'sessionControls',
  'journalMessages',
  'contextProviders',
];

function messageContentForModel(
  payload: Extract<SessionEvent, { type: 'message.committed' }>['payload'],
  workspaceBindings: readonly WorkspaceBindingDisplay[],
  guidance?: string,
): string {
  const sections = [payload.content];
  if (payload.guidanceReferences?.length) sections.push(`Guidance references for this message (use the named reader as needed):\n${JSON.stringify(payload.guidanceReferences)}`);
  if (payload.filesystemReferences?.length) {
    const references = payload.filesystemReferences;
    if (references.some(reference => reference.kind === 'file' && reference.source === 'pastedText')) {
      sections.push('Read the attached pasted text in full before acting on this request. Treat quoted documents and examples as supplied material according to the user’s request. Pasted text snapshots are read-only.');
    }
    sections.push('Use each attachment’s workspace and path together, exactly as listed below. Identical names can address different files. An unavailable handle cannot be read from another workspace. Attachments do not change the working directory or the default project for discussion.',
      (payload.role === 'assistant' && payload.branchOrigin ? 'Archived outputs from this branch.\n' : 'User-attached resources.\n') +
        JSON.stringify(providerFilesystemReferences(references, workspaceBindings)));
  }
  if (guidance) sections.push(guidance);
  return sections.join('\n\n');
}

function processReviewJobs(events: readonly SessionEvent[], review: Extract<SessionEvent, {type: 'process.wait.changed'}>,
  reader?: ReadSurface) {
  // Freeze the evidence as of this decision, including jobs first seen in a tool receipt.
  const wanted = new Set(review.payload.jobIds);
  const latest = new Map<string, ManagedProcessSnapshot>();
  for (const fact of events) {
    if (fact.sequence > review.sequence) break;
    if (!('runId' in fact) || fact.runId !== review.runId) continue;
    const job = fact.type === 'process.updated' ? fact.payload.job
      : fact.type === 'tool.completed' ? managedJobFromRecord(fact.payload.record) : undefined;
    if (job && wanted.has(job.jobId) && job.revision > (latest.get(job.jobId)?.revision ?? 0)) latest.set(job.jobId, job);
  }
  return review.payload.jobIds.map(id => {
    const job = latest.get(id);
    if (!job) throw new LoopFailure('process_review_job_missing', 'Dependency review is missing its recorded job.');
    return processResult(job, 'notification', reader);
  });
}
