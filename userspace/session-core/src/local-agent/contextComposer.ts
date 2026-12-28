import {
  type ProviderRequest, type ContextCompositionReceipt, type RunRuntimeSnapshot, type SessionEvent,
  type WorkspaceBindingDisplay, type JsonObject, type ModelMessage, LOCAL_AGENT_PROTOCOL_VERSION,
  type ContextCompositionTool,
} from '@achbit/protocol';
import {
  type ProviderToolCodec, providerToolView, createProviderToolCodec, providerMessageCodecsByCallId,
  encodeProviderMessage,
} from './providerToolCodec.js';
import type {
  PromptContributions, SessionToolStage, ContextMessageContribution, ResolveAttachmentLocations,
} from './plugins.js';
import type { ConfirmedProjectReply } from './projectMailbox.js';
import { modelContextStart } from './modelContext.js';
import { LoopFailure } from './loopFailure.js';
import { requestResourceBindings, inputReferenceMessages } from './workspaceBindings.js';
import { sessionReadScope, sessionReadTool } from './sessionReading.js';
import { setupRecoveryStep, setupBarriers, isPluginSetup } from './pluginSetup.js';
import { activeSessionControls, RESPONSE_PHASE_INSTRUCTION } from './sessionControls.js';
import { applyToolGuidance, hostedToolGuidance } from './toolPromptContributions.js';
import { journalModelViews } from './modelView.js';
import { mountedSkillEntries } from './skillPlugins.js';
import { skillSurface, scopeSkillReminders } from './skillDiscovery.js';
import { messagesFromJournal } from './context/journal.js';
import { workspacePermissionInstruction } from './workspaceInstructions.js';
import { primaryWorkingDirectory } from './sessionEnvironment.js';
import { replyInstructions, projectCoordinatorInstruction } from './productInstructions.js';
import { codingPromptInstructions } from './codingPrompt.js';
import { conversationBudget } from './contextBudget.js';
import { fileAddresses, type FileAddresses } from './fileAddresses.js';
import { visibleWorkspaceHandles } from './context/journalMessages.js';
import { visualContextMessages } from './visualContext.js';
import { assertContextContributions, cloneModelMessage, buildContextCompositionReceipt } from './context/receipts.js';



export interface PreparedProviderRequest {
  request: ProviderRequest;
  receipt: Extract<ContextCompositionReceipt, { purpose: 'agent' | 'contextCompaction' }>;
  toolCodec: ProviderToolCodec;
}

type ConversationRequestInput = PromptContributions & {
  addresses?: FileAddresses;
  sessionId: string;
  runId: string;
  runtime: RunRuntimeSnapshot;
  events: readonly SessionEvent[];
  /** Full Session facts for read scope and explicitly requested archive images; never native message replay. */
  historyEvents?: readonly SessionEvent[];
  projectReply?: ConfirmedProjectReply;
  child?: boolean;
  outputAudience?: ContextCompositionReceipt['outputAudience'];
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
  resolveAttachmentLocations?: ResolveAttachmentLocations;
  runFileRoots?: Map<string, string | null>;
}, signal?: AbortSignal): Promise<PreparedProviderRequest> {
  signal?.throwIfAborted();
  const addresses = await fileAddresses(input, signal);
  const prepared = buildConversationProviderRequest({ ...input, purpose: 'agent', addresses });
  signal?.throwIfAborted();
  return prepared;
}

/** Agent and summary requests share one conversation prefix and tool codec. */
export function buildConversationProviderRequest(input: ConversationRequestInput & (
  | { purpose: 'agent'; responseConstraint: 'normal' }
  | { purpose: 'contextCompaction'; responseConstraint: 'answerOnly'; summaryInstruction: string;
      compactionFrom?: number; replayConversationFormat?: boolean; backgroundCheckpoints?: ReadonlySet<string> }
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
      throw new LoopFailure('tool_result_missing', `Call ${event.callId} has no terminal result. Cannot send incomplete provider history.`);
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
  const availableTools = surface.tools.filter(tool => tool.availability === 'callable'
    && (tool.origin !== 'extension' || (input.runtime.toolSelection?.plugins !== false
      && tool.pluginUri !== undefined && selectedUris.has(tool.pluginUri)))
    && (hasWorkspaceBindings || !tool.possibleEffects.some(effect =>
      effect === 'workspaceRead' || effect === 'workspaceMutation' || effect === 'process')))
    .flatMap(tool => tool.name === 'session.read' && readScope ? sessionReadTool(tool, readScope) : [tool]);
  const hasPluginDiscovery = availableTools.some(tool => tool.name === 'plugin.search' && tool.origin === 'coreBuiltin');
  const hostedTools: ProviderRequest['hostedTools'] = surface.webSearch.owner === 'providerHosted'
    ? [{ type: 'webSearch', providerToolType: surface.webSearch.providerToolType }]
    : [];
  const controlTools = activeSessionControls(input.runtime, input.events, input.toolStage, input.optionalControlTools, hasWorkspaceBindings, hasPluginDiscovery);
  const runtimeTools = controlTools.some(control => control.name === 'plugin.activate')
    ? availableTools : availableTools.filter(tool => tool.origin !== 'coreBuiltin' || !isPluginSetup(tool.name));
  const productUsage = input.toolGuidance?.flatMap(contribute => contribute({
    runtime: input.runtime, runId: input.runId, events: input.events, tools: runtimeTools, controls: controlTools,
  })) ?? [];
  const toolView = providerToolView(runtimeTools, input.runtime, input.workspaceBindings, input.directoryBindings, input.addresses);
  const toolCodec = createProviderToolCodec(
    applyToolGuidance(toolView,
      input.runtime.toolPromptContributions, surface.tools, productUsage.filter(usage => !usage.contributionId)),
    controlTools,
    input.runtime.providerToolAliases,
    input.workspaceBindings,
    readScope,
    input.runtime.codingTools,
    input.runtime.coreToolInterface === 'shared',
    input.addresses,
  );
  // Replay this request's immutable journal view once for history and receipt composition.
  const journalView = journalModelViews(modelViewEvents);
  const fixedViews = journalView.contributions;
  const journalCodecsByCallId = providerMessageCodecsByCallId(input.events);
  const resourceGuidance = new Map<string, string>();
  for (const usage of productUsage) {
    if (!usage.contributionId || !(runtimeTools.some(tool => tool.name === usage.toolName)
      || controlTools.some(control => control.name === usage.toolName))) continue;
    const previous = resourceGuidance.get(usage.contributionId);
    resourceGuidance.set(usage.contributionId, [...new Set([previous, usage.text].filter(Boolean))].join('\n\n'));
  }
  const readAlias = toolCodec.receiptTools.find(t => t.origin === 'coreBuiltin' && t.canonicalName === 'fs.read')?.wireName;
  const readTool = toolCodec.kernelDefinitions.find(t => t.name === readAlias);
  const history = input.historyEvents ?? input.events;
  const barriers = input.purpose === 'agent' ? setupBarriers(history, input.runId) : undefined;
  const reader = { tool: readTool, handles: toolCodec.workspaceHandleById, tools: toolCodec.receiptTools,
    definitions: toolCodec.kernelDefinitions, setupBarriers: barriers };
  const inputRuntimes = new Map(input.events.flatMap(event => event.type === 'run.started'
    ? [[event.payload.inputMessageId, event.payload.runtimeSnapshot] as const] : []));
  for (const event of input.events) {
    if (event.type !== 'message.committed' || event.payload.role !== 'user') continue;
    const initial = inputRuntimes.get(event.payload.messageId);
    const selected = initial?.selectedPlugins.plugins ?? input.runtime.selectedPlugins.plugins.filter(plugin =>
      event.payload.pluginSelections?.some(selection => selection.uri === plugin.uri));
    // Freeze selected locations with their input even when handoff temporarily
    // exposes only session.read. The active stage still owns callable tools.
    const entries = mountedSkillEntries(selected, initial?.tools ?? input.runtime.tools, readAlias);
    if (!entries.length) continue;
    const contributionId = `message:${event.payload.messageId}`;
    resourceGuidance.set(contributionId, [
      `Selected Skill files (read on demand): ${JSON.stringify(entries)}`,
      resourceGuidance.get(contributionId),
    ].filter(Boolean).join('\n\n'));
  }
  const discovery = skillSurface(input.runtime, runtimeTools, controlTools, input.workspaceBindings);
  const journalMessages = messagesFromJournal(input.events, input.runId, input.workspaceBindings, modelViewEvents, false,
    journalCodecsByCallId, resourceGuidance, journalView, reader, discovery, input.projectReply,
    { from: input.purpose === 'contextCompaction' ? input.compactionFrom : undefined,
      backgroundCheckpoints: input.purpose === 'contextCompaction' ? input.backgroundCheckpoints : undefined,
      // Leave most of the live window for current facts, tools and the next reply.
      olderSummaryBytes: Math.max(0, Math.floor(conversationBudget(input.runtime.provider).pressureAt / 4)) }, input.addresses);
  const controlAliases = new Map(controlTools.map(tool => [tool.name, toolCodec.wireByCanonical.get(tool.name)!]));
  const policy = workspacePermissionInstruction(input.runtime, runtimeTools, controlAliases);
  const primaryId = input.workspaceBindings[0]?.workspaceId;
  const cwd = primaryWorkingDirectory(input.runtime, primaryId);
  const coding = input.runtime.coreToolInterface === 'shared' || input.runtime.codingTools;
  // Older snapshots contain policy text from preparation. Its only live owner is the current stage.
  const activeInstructions = replyInstructions(
    codingPromptInstructions(input.runtime, runtimeTools, toolCodec.wireByCanonical, cwd),
    { runtime: input.runtime, userReply: input.purpose === 'agent' && !input.toolStage?.intermediate,
      child: input.child, outputAudience: input.outputAudience,
      replayConversationFormat: input.purpose === 'contextCompaction' && input.replayConversationFormat, tools: runtimeTools },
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
        'The run lacks a single stable core system prompt.',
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
      && !input.runtime.projectOpinion && controlTools.some(tool => tool.name === 'agent')) {
    const coordinator = projectCoordinatorInstruction(input.runtime.environment,
      runtimeTools.some(tool => tool.origin === 'coreBuiltin' && tool.name === 'fs.read'));
    instructions.push({
      contributionId: 'instruction:' + coordinator.id, contributionKind: 'instructions',
      label: coordinator.id, message: { role: 'system', content: coordinator.text },
    });
  }
  if (barriers?.size) instructions.push({
    contributionId: 'session:plugin-decision',
    contributionKind: 'sessionControls',
    label: 'Plugin setup decision',
    message: { role: 'system', content: [
      'Each listed plugin decision is final for this task and overrides earlier setup instructions.',
      ...Array.from(barriers, ([id, { error, uri }]) => JSON.stringify(id) + (uri ? ' (' + uri + ')' : '') + (error.code === 'plugin_setup_declined'
        ? ' declined by the user.' : ' approved, no success receipt. Preserve the original outcome and error.')),
      'For these registrations do not repeat discovery, retry, seek reauthorization, ask for materials or give manual steps.',
      'Other plugins and independent file and network permissions still follow their own rules.',
      'Only use a known, available and authorized alternative, such as a declared web tool for a public URL. Otherwise stop work on the blocked part.',
      'Do not probe for alternatives via shell or file scans, write a substitute or install dependencies.',
      'Briefly explain the actual blocker and what remains unverified. Use the plugin display name. Omit registration IDs, plugin URIs and local paths unless requested. User-supplied locations remain known. Do not attribute your strategy to the user.',
    ].join(' ') },
  });
  const start = history.findLast(event => event.type === 'run.started' && event.runId === input.runId);
  let reassessAction: ContextMessageContribution | undefined;
  const setupStep = barriers && start?.type === 'run.started' && (start.payload.reassessedRunId || start.payload.continuation)
    && setupRecoveryStep(history, input.runId, input.runtime.kernelCatalogSnapshotRef, barriers);
  if (barriers && start?.type === 'run.started' && (start.payload.reassessedRunId || setupStep)) {
    const notes = ['The user requested a fresh assessment after a Host restart. Continue the original task from the recorded results. The pending operations were cancelled without execution. Recheck current targets and permissions. Do not repeat completed or uncertain actions.'];
    if (setupStep) {
      const search = toolCodec.receiptTools.find(t => t.origin === 'coreBuiltin'
        && t.canonicalName === 'plugin.search' && t.availability === 'callable');
      notes.push('The old plugin offer expired on restart. Its unanswered card was cancelled, not a user refusal or a failed attempt. Ignore pre-restart setup instructions.');
      if (setupStep !== 'search') {
        const setup = toolCodec.receiptTools.find(t => t.origin === 'coreBuiltin'
          && t.canonicalName === setupStep && t.availability === 'callable');
        if (setup) reassessAction = {
          contributionId: 'session:reassess-offer', contributionKind: 'sessionControls', label: 'Fresh plugin offer',
          message: { role: 'user', content: `[Session recovery] Previous unanswered cards expired on restart. No decision was made on them. The current offer is fresh. For the required capability, call setup.tool (${setup.wireName}) now with just the offered registrationId to request one approval card. Wait for the decision. Do not search again, inspect history or substitute shell commands. Continue the original task after automatic activation.` },
        };
      } else if (search) {
        notes.push(
          `Call ${search.wireName} once for the missing capability. Wait for the fresh result.`,
          'For a matching setup offer, call its setup.tool once with only registrationId. The new approval card is the only question. Success activates it automatically.',
        );
        // The user chose reassessment AFTER the cancellation. Surface that
        // action after the old receipt without changing journal history.
        reassessAction = {
          contributionId: 'session:reassess-action', contributionKind: 'sessionControls', label: 'Reassess pending plugin',
          message: { role: 'user', content: `[Session action: /reassess] Continue the original task now. The previous unanswered card expired on restart. If the capability is still missing, call ${search.wireName} now with the previous capability keyword. Use the new offer to request a fresh card. No permission has been granted. Do not ask for a restatement or scan files, shell or session history to recover the offer.` },
        };
      }
      notes.push('Do not replace that capability with shell commands, file scans or scripts. If unavailable, report what remains unverified.');
    }
    instructions.push({
      contributionId: 'session:reassess', contributionKind: 'sessionControls', label: 'Task reassessment',
      message: { role: 'system', content: notes.join(' ') },
    });
  }
  if (input.toolStage?.instruction) instructions.push({
    contributionId: 'session:tool-stage',
    contributionKind: 'sessionControls',
    label: 'Active tool stage',
    message: { role: 'system', content: input.toolStage.instruction },
  });
  // A later Plan can promote a file's parent to a workspace. Its
  // confirmation must not rewrite the initial Provider request.
  const initialDirectories = firstRun?.type === 'run.started' ? firstRun.payload.workspaceBindings : input.directoryBindings;
  const handles = visibleWorkspaceHandles(prefixBindings, input.runtime, cwd ? primaryId : undefined, initialDirectories);
  if (hasWorkspaceBindings && handles.length && (!coding || toolCodec.workspaceToolNames.size)) instructions.push({
    contributionId: 'session:workspace-bindings',
    contributionKind: 'workspaceBindings',
    label: 'Current workspace index',
    message: {
      role: 'system',
      content: `Workspace and resource handles (primary is the default): ${JSON.stringify(handles)}`,
    },
  });
  const selected = [...instructions, ...journalMessages,
    ...(input.purpose === 'agent' ? visualContextMessages(input.events, input.runId, input.historyEvents) : [])];
  if (reassessAction) selected.push(reassessAction);
  if (input.purpose === 'contextCompaction') selected.push({
    contributionId: `context-compaction:${input.providerRequestId}:instructions`,
    contributionKind: 'sessionControls', label: 'Context compaction instructions',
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

export { runInputMessageEvent } from './context/providerMessages.js';
export { messagesFromJournal } from './context/journal.js';
export { buildContextCompositionReceipt, assertContextContributions, cloneModelMessage } from './context/receipts.js';
