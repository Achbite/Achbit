import {
  type ProviderRequest, type ProviderEvent, type ProviderNativeReplay, type JsonObject,
  SESSION_CONTROL_PLAN_PUBLISH, type ProviderTokenUsage, CONTROL_TURN_ISSUE, type ModelToolOutcome,
  type ProviderOutputBlock, decodeProviderNativeReplay, type ProviderToolCallInput,
  SESSION_CONTROL_AGENT, SESSION_CONTROL_TODO_UPDATE, SESSION_CONTROL_PLUGIN_ACTIVATE,
} from '@achbit/protocol';
import type { ProviderToolCodec } from './providerToolCodec.js';
import type {
  AgentLoopDeps, LoopSnapshot, ProviderTurn, DecodedProviderOutputBlock, ProviderTurnCompletion,
  ProviderDispatchCall, ProviderControlRejection,
} from './loopTypes.js';
import type { SessionCapabilities } from './plugins.js';
import { isPluginSetup, setupInputError, setupRequestError } from './pluginSetup.js';
import { withProviderAttempts } from './providerAttempts.js';
import { trackProviderActivity } from './provider/activity.js';
import { TruncatedCallCollector } from './truncatedOutput.js';
import {
  type NativeAssistantDraftBlock, assistantDraftBlocks, aggregateDraftBlocks,
  completedAssistantDraftBlock, providerMessagePhase,
} from './provider/draft.js';
import { PlanPreviewBuffer } from './planPreview.js';
import { assertProviderEvent, decodeProviderUsage } from './provider/events.js';
import { LoopFailure, ProviderReportedFailure } from './loopFailure.js';
import { hasHostedSearchSteps } from './contextBudget.js';
import { throwIfAborted } from './loopFacts.js';
import { reviewOutputBlock, decodeProviderOutputBlock, controlBatchConflict } from './provider/output.js';
import { installedControls } from './loopCapabilities.js';
import { SessionControlError, type SessionControlCall, agentTurnPolicy } from './sessionControls.js';


const holdsReplayId = (outcome?: ModelToolOutcome) => outcome === 'completed' || outcome === 'indeterminate';

// Compaction can hide a result. Reserve only IDs of calls that completed or
// whose effects remain unknown in the requested run and its source chain.
export function replayCallIds(snapshot: LoopSnapshot, sourceRunId: string) {
  const seenCalls = new Set<string>();
  for (let i = snapshot.events.length - 1; i >= 0; i--) {
    const event = snapshot.events[i]!;
    if ((event.type === 'tool.completed' && holdsReplayId(event.payload.record.outcome)
      || (event.type === 'agent.control.completed' || event.type === 'agent.capacity.settled') && event.payload.result.executed !== false
      || event.type === 'tool.interrupted' || event.type === 'session.plugins.activated'
      || event.type === 'session.plugins.failed' && event.payload.outcome === 'indeterminate') && event.runId === sourceRunId) {
      seenCalls.add(snapshot.state.providerCallFacts[event.callId]!.providerCallId);
    } else if (event.type === 'run.started' && event.runId === sourceRunId) {
      const source = event.payload.continuation?.runId ?? event.payload.reassessedRunId;
      if (!source) break;
      sourceRunId = source;
    }
  }
  return seenCalls;
}

export async function consumeProvider(
  request: ProviderRequest,
  toolCodec: ProviderToolCodec,
  runId: string,
  deps: AgentLoopDeps,
  signal: AbortSignal,
  controls: Pick<NonNullable<SessionCapabilities['controls']>, 'decode'> | undefined,
  continuing = false,
  project = false,
  sourceCallIds?: ReadonlySet<string>,
): Promise<ProviderTurn> {
  return withProviderAttempts(request, deps, signal, (attempt, onCompleted, onEvent) => (
    consumeProviderOutput(attempt, toolCodec, runId, deps, signal, onCompleted, controls, onEvent,
      continuing || (attempt.attempt ?? 1) > 1, project, sourceCallIds)
  ));
}

async function consumeProviderOutput(
  request: ProviderRequest,
  toolCodec: ProviderToolCodec,
  runId: string,
  deps: AgentLoopDeps,
  signal: AbortSignal,
  onCompleted: () => void,
  controls: Pick<NonNullable<SessionCapabilities['controls']>, 'decode'> | undefined,
  onEvent: (event: ProviderEvent) => void,
  replaying: boolean,
  project: boolean,
  sourceCallIds?: ReadonlySet<string>,
): Promise<ProviderTurn> {
  const activity = trackProviderActivity(request, deps);
  const truncatedCalls = new TruncatedCallCollector();
  deps = { ...deps, updateAssistantDraft: activity.updateDraft,
    recordVisibleResponse: request.purpose === 'agent' ? deps.recordVisibleResponse : undefined };
  let deltas = '';
  let reasoningDeltas = '';
  let completeMessage: {
    messageId: string;
    content: string;
    providerReplay?: ProviderNativeReplay;
    reasoningContent?: string;
    reasoningSignature?: string;
  } | undefined;
  const providerCalls: Array<{
    providerCallId: string;
    name: string;
    input: Record<string, unknown>;
  }> = [];
  const aggregateCalls: Array<Extract<ProviderEvent, { type: 'tool.call' }>['data']> = [];
  const hostedWebSearchCalls: JsonObject[] = [];
  const orderedOutputItems: Array<{ outputIndex: number; item: JsonObject }> = [];
  const streamedTextByOutputIndex = new Map<number, string>();
  const completedDraftBlocks: NativeAssistantDraftBlock[] = [];
  const planPreview = new PlanPreviewBuffer(toolCodec.wireByCanonical.get(SESSION_CONTROL_PLAN_PUBLISH));
  let contextUsage: ProviderTokenUsage | undefined;
  let completed = false;
  for await (const event of deps.composition.provider.stream(request, signal)) {
    assertProviderEvent(event, request.requestId);
    if (completed) {
      throw new LoopFailure(
        'provider_event_after_completion',
        'The provider sent another event after completing the response.',
      );
    }
    onEvent(event);
    activity.observe(event);
    truncatedCalls.observe(event);
    switch (event.type) {
      case 'tool.call.delta': {
        if (event.data.outputIndex !== undefined && orderedOutputItems.some((item) => item.outputIndex === event.data.outputIndex)) {
          throw new LoopFailure('provider_output_delta_after_completion', 'Tool arguments continued after completion.');
        }
        const preview = planPreview.append(event.data);
        if (preview) activity.updatePlanPreview(preview);
        break;
      }
      case 'reasoning.delta': {
        if (event.data.kind !== 'summary') reasoningDeltas += event.data.text;
        break;
      }
      case 'text.delta': {
        if (event.data.text.trim()) await deps.recordVisibleResponse?.(runId);
        deltas += event.data.text;
        if (event.data.outputIndex !== undefined) {
          if (orderedOutputItems.some((output) => output.outputIndex === event.data.outputIndex)) {
            throw new LoopFailure(
              'provider_output_delta_after_completion',
              'The provider sent a text delta after completing the output item.',
            );
          }
          streamedTextByOutputIndex.set(
            event.data.outputIndex,
            `${streamedTextByOutputIndex.get(event.data.outputIndex) ?? ''}${event.data.text}`,
          );
          deps.updateAssistantDraft({
            runId,
            turnId: request.requestId,
            blocks: assistantDraftBlocks(
              request,
              completedDraftBlocks,
              streamedTextByOutputIndex,
            ),
          });
        } else if (orderedOutputItems.length === 0) {
          deps.updateAssistantDraft({
            runId,
            turnId: request.requestId,
            blocks: aggregateDraftBlocks(request, deltas),
          });
        }
        break;
      }
      case 'output.item.completed': {
        const previous = orderedOutputItems.at(-1);
        if (previous && event.data.outputIndex <= previous.outputIndex) {
          throw new LoopFailure(
            'provider_output_item_order_invalid',
            'Provider output items are not in increasing output_index order.',
          );
        }
        const output = {
          outputIndex: event.data.outputIndex,
          item: structuredClone(event.data.item),
        };
        orderedOutputItems.push(output);
        const completedDraftBlock = completedAssistantDraftBlock(request, output, toolCodec);
        if (completedDraftBlock) {
          completedDraftBlocks.push(completedDraftBlock);
          if (completedDraftBlock.kind !== 'providerHosted' && completedDraftBlock.content.trim()) await deps.recordVisibleResponse?.(runId);
        }
        streamedTextByOutputIndex.delete(event.data.outputIndex);
        const blocks = assistantDraftBlocks(
          request,
          completedDraftBlocks,
          streamedTextByOutputIndex,
        );
        deps.updateAssistantDraft({ runId, turnId: request.requestId, blocks });
        break;
      }
      case 'assistant.message':
        if (completeMessage) {
          throw new LoopFailure(
            'provider_message_duplicate',
            'The provider returned multiple final messages in one turn.',
          );
        }
        completeMessage = event.data;
        if (event.data.content.trim()) await deps.recordVisibleResponse?.(runId);
        break;
      case 'tool.call':
        aggregateCalls.push(event.data);
        break;
      case 'hosted.web-search.completed':
        hostedWebSearchCalls.push(structuredClone(event.data.item));
        break;
      case 'completed':
        completed = true;
        onCompleted();
        contextUsage = decodeProviderUsage(event.data, hasHostedSearchSteps(hostedWebSearchCalls, orderedOutputItems));
        break;
      case 'failed': {
        const truncated = toolCodec.codingTools && request.purpose === 'agent'
          && truncatedCalls.failure(event.data, toolCodec, deps.nextId);
        throw truncated || new ProviderReportedFailure(event.data.code, event.data.message, event.data.diagnostics);
      }
    }
  }
  throwIfAborted(signal);
  if (!completed) throw new LoopFailure('provider_stream_incomplete', 'The provider stream ended without a completion event.');
  if (
    orderedOutputItems.length > 0
    && (completeMessage !== undefined || aggregateCalls.length > 0 || hostedWebSearchCalls.length > 0)
  ) {
    throw new LoopFailure(
      'provider_output_contract_mixed',
      'The provider mixed ordered output items and an aggregate completion in one turn.',
    );
  }
  if (request.purpose === 'approvalReview' && hostedWebSearchCalls.length) throw new LoopFailure('approval_review_read_scope', 'Approval review cannot use web search.');
  if (completeMessage) {
    if (
      completeMessage.reasoningContent !== undefined
      && !completeMessage.reasoningContent.trim()
    ) {
      throw new LoopFailure(
        'provider_reasoning_content_invalid',
        'The provider returned empty reasoningContent.',
      );
    }
    if (
      completeMessage.reasoningSignature !== undefined
      && !completeMessage.reasoningSignature.trim()
    ) {
      throw new LoopFailure(
        'provider_reasoning_signature_invalid',
        'The provider returned an empty reasoningSignature.',
      );
    }
    if (
      completeMessage.reasoningSignature !== undefined
      && completeMessage.reasoningContent === undefined
    ) {
      throw new LoopFailure(
        'provider_reasoning_signature_without_content',
        'Provider reasoningSignature has no corresponding reasoningContent.',
      );
    }
    if (deltas && completeMessage.content !== deltas) {
      throw new LoopFailure('provider_message_mismatch', 'The final provider message differs from the streamed text.');
    }
    if (
      reasoningDeltas
      && completeMessage.reasoningContent !== reasoningDeltas
    ) {
      throw new LoopFailure(
        'provider_reasoning_message_mismatch',
        'Final reasoningContent differs from streamed reasoning.',
      );
    }
    if (!deltas) {
      deltas = completeMessage.content;
      if (deltas) {
        deps.updateAssistantDraft({
          runId,
          turnId: request.requestId,
          blocks: aggregateDraftBlocks(request, deltas),
        });
      }
    }
  }

  const decodedOutputBlocks = orderedOutputItems.map((output) => (
    reviewOutputBlock(decodeProviderOutputBlock(output, toolCodec), request)
  ));
  const aggregateBlocks = aggregateCalls.map((call, outputIndex) => (
    reviewOutputBlock(decodeProviderOutputBlock({
      outputIndex,
      item: {
        type: 'function_call',
        call_id: call.callId,
        name: call.name,
        arguments: call.arguments ?? JSON.stringify(call.input),
        ...(call.thoughtSignature !== undefined ? { thoughtSignature: call.thoughtSignature } : {}),
      },
    }, toolCodec), request)
  ));
  const logicalCallByProviderCallId = new Map<string, string>();
  const logicalCallIds = new Set<string>();
  const logicalId = (native: string): string => {
    const existing = logicalCallByProviderCallId.get(native);
    if (existing) return existing;
    const id = deps.nextId('call');
    if (!id || id === native || logicalCallIds.has(id)) throw new LoopFailure('logical_call_identity_invalid',
      'Each provider call requires a unique nonempty session LogicalCallId distinct from its native ID.');
    logicalCallIds.add(id);
    logicalCallByProviderCallId.set(native, id);
    return id;
  };
  const controlWires = new Set(toolCodec.controlDefinitions.map(tool => tool.name));
  const decodeControl = (callId: string, name: string, input: JsonObject) => {
    const wire = toolCodec.wireByCanonical.get(name);
    return wire && controlWires.has(wire) ? installedControls(controls).decode(callId, name, input) : null;
  };
  // A conflicting control batch is rejected as a whole, before requesting any effect.
  const inputBlocks = [...decodedOutputBlocks, ...aggregateBlocks].filter((block) => (
    block.kind === 'toolCall' || block.kind === 'toolCallRejected'
  ));
  const conflict = controlBatchConflict(inputBlocks, controlWires, project);
  if (conflict) {
    const sources = conflict.calls.map(block => `${block.name}${block.kind === 'toolCall' && typeof block.input.action === 'string' ? `(action=${block.input.action})` : ''} [${block.providerCallId}]`).join(', ');
    for (const blocks of [decodedOutputBlocks, aggregateBlocks]) {
      for (const [index, block] of blocks.entries()) {
        if (block.kind !== 'toolCall' && block.kind !== 'toolCallRejected') continue;
        const source = conflict.calls.includes(block);
        let error = block.kind === 'toolCallRejected' ? block.error : undefined;
        // Preserve a known field error even when the batch cannot execute. Only the
        // installed control decoder is pure here; never prepare or dispatch Kernel calls.
        if (block.kind === 'toolCall') {
          try { decodeControl(logicalId(block.providerCallId), block.name, block.input); }
          catch (cause) {
            if (!(cause instanceof SessionControlError)) throw cause;
            error = { code: cause.code, message: cause.message, issues: cause.issues };
          }
        }
        const correction = source && !error && conflict.exclusive
          ? ` Send ${block.item.name} as the only tool call in a new response if still needed.` : '';
        const message = `${conflict.reason}. Conflict source: ${sources}. ${source ? 'This call caused the conflict' : 'This call was rejected with the batch'}. No calls in this batch were executed.${correction}`;
        const role = { path: '$', rule: source ? CONTROL_TURN_ISSUE.source : CONTROL_TURN_ISSUE.peer, message };
        // An independently invalid sibling was not rejected *because of* this conflict.
        blocks[index] = { outputIndex: block.outputIndex, item: block.item, kind: 'toolCallRejected',
          providerCallId: block.providerCallId, name: block.name,
          error: error ? (source ? { ...error, issues: [...error.issues, role] } : error)
            : { code: 'session_control_turn_conflict', message, issues: [role] } };
      }
    }
  } else if (inputBlocks.some(block => block.kind === 'toolCall' && isPluginSetup(block.name))) {
    // Setup is an ordinary Kernel tool. Use the same input rejection as
    // other invalid provider calls, preserving its native ID and arguments.
    const { events } = await deps.readSnapshot();
    const earlier: { name: string; registrationId: string }[] = [];
    for (const blocks of [decodedOutputBlocks, aggregateBlocks]) {
      for (const [index, block] of blocks.entries()) {
        if (block.kind !== 'toolCall' || !isPluginSetup(block.name)) continue;
        const { name, input, providerCallId, outputIndex, item } = block;
        if (typeof input.registrationId !== 'string') continue;
        const error = setupRequestError(events, runId, earlier, name, input.registrationId);
        if (!error) earlier.push({ name, registrationId: input.registrationId });
        else blocks[index] = { outputIndex, item, kind: 'toolCallRejected', name, providerCallId,
          error: setupInputError(error, providerCallId) };
      }
    }
  }
  for (const block of aggregateBlocks) {
    if (block.kind === 'toolCall') {
      providerCalls.push({
        providerCallId: block.providerCallId,
        name: block.name,
        input: block.input,
      });
    }
  }
  if (decodedOutputBlocks.length > 0) {
    const outputText = decodedOutputBlocks
      .filter((block): block is Extract<DecodedProviderOutputBlock, { kind: 'message' }> => (
        block.kind === 'message'
      ))
      .map((block) => block.content)
      .join('');
    if (deltas && outputText !== deltas) {
      throw new LoopFailure(
        'provider_output_text_mismatch',
        'Ordered provider message items differ from the streamed text.',
      );
    }
    if (!deltas && outputText) {
      deltas = outputText;
    }
    for (const block of decodedOutputBlocks) {
      if (block.kind === 'toolCall') {
        providerCalls.push({
          providerCallId: block.providerCallId,
          name: block.name,
          input: block.input,
        });
      }
    }
  }

  const orderedReasoningContent = decodedOutputBlocks
    .filter((block): block is Extract<DecodedProviderOutputBlock, { kind: 'reasoning' }> => (
      block.kind === 'reasoning'
    ))
    .map((block) => block.content)
    .join('');
  const reasoningContent = completeMessage?.reasoningContent
    ?? (orderedReasoningContent || reasoningDeltas || undefined);

  const usage = contextUsage
    ? {
        contextUsage: {
          ...contextUsage,
          providerRequestId: request.requestId,
          providerRuntimeRef: request.providerRuntimeRef,
        },
      }
    : {};
  const narrative = decodedOutputBlocks.length === 0 && deltas.trim() ? deltas : undefined;
  const rejectedCalls = [...decodedOutputBlocks, ...aggregateBlocks].filter(
    (block): block is Extract<DecodedProviderOutputBlock, { kind: 'toolCallRejected' }> => (
      block.kind === 'toolCallRejected'
    ),
  );
  const seenCalls = replaying ? replayCallIds(await deps.readSnapshot(), runId) : new Set<string>();
  if (replaying) {
    for (const message of request.messages) {
      if (message.role === 'tool' && holdsReplayId(message.toolOutcome) && message.providerCallId) {
        seenCalls.add(message.providerCallId);
      }
    }
  }
  for (const call of [...providerCalls, ...rejectedCalls]) {
    if (!call.providerCallId || seenCalls.has(call.providerCallId) || sourceCallIds?.has(call.providerCallId)) {
      throw new LoopFailure(
        'provider_tool_call_duplicate',
        'Empty or duplicate provider tool call ID.',
      );
    }
    seenCalls.add(call.providerCallId);
  }
  const seenHostedSearchCalls = new Set(seenCalls);
  for (const item of hostedWebSearchCalls) {
    const callId = typeof item.id === 'string' ? item.id : '';
    if (!callId || seenHostedSearchCalls.has(callId)) {
      throw new LoopFailure(
        'provider_hosted_search_call_duplicate',
        'Empty or duplicate hosted search call ID.',
      );
    }
    seenHostedSearchCalls.add(callId);
  }
  for (const block of decodedOutputBlocks) {
    if (block.kind !== 'providerHosted') continue;
    if (seenHostedSearchCalls.has(block.providerCallId)) {
      throw new LoopFailure(
        'provider_hosted_search_call_duplicate',
        'Empty or duplicate hosted search call ID.',
      );
    }
    seenHostedSearchCalls.add(block.providerCallId);
  }
  const calls = providerCalls.map(call => ({ ...call, callId: logicalId(call.providerCallId) }));
  for (const call of rejectedCalls) logicalId(call.providerCallId);
  const orderedMessageBlocks = decodedOutputBlocks.filter(
    (block): block is Extract<DecodedProviderOutputBlock, { kind: 'message' }> => (
      block.kind === 'message'
    ),
  );
  const hasCalls = calls.length + rejectedCalls.length > 0;
  const lastMessage = orderedMessageBlocks.at(-1);
  const finalOrderedMessage = !hasCalls && lastMessage
    && providerMessagePhase(lastMessage.item) !== 'commentary' ? lastMessage : undefined;
  const declaredFinalMessages = orderedMessageBlocks.filter((block) => (
    providerMessagePhase(block.item) === 'final_answer'
  ));
  if (declaredFinalMessages.some((block) => block !== finalOrderedMessage)) {
    throw new LoopFailure(
      'provider_output_message_phase_conflict',
      'The provider sent messages or left pending calls after its final reply.',
    );
  }
  const isContinuation = request.purpose === 'agent' && !hasCalls
    && orderedMessageBlocks.length > 0
    && orderedMessageBlocks.every((block) => providerMessagePhase(block.item) === 'commentary');
  if (decodedOutputBlocks.length > 0 && !hasCalls && !finalOrderedMessage && !isContinuation) {
    throw new LoopFailure(
      'provider_answer_empty',
      'Ordered provider output items produced no final reply.',
    );
  }
  const orderedNarratives: Array<{ narrativeId: string; content: string }> = [];
  let orderedFinalMessage: { messageId: string; content: string } | undefined;
  const orderedOutputBlocks = decodedOutputBlocks.map((block): ProviderOutputBlock => {
    switch (block.kind) {
      case 'reasoning':
        return {
          outputIndex: block.outputIndex,
          kind: 'reasoning',
          item: structuredClone(block.item),
        };
      case 'message': {
        if (block.outputIndex === finalOrderedMessage?.outputIndex) {
          const messageId = deps.nextId('message');
          orderedFinalMessage = { messageId, content: block.content };
          return {
            outputIndex: block.outputIndex,
            kind: 'finalMessage',
            messageId,
            item: structuredClone(block.item),
          };
        }
        const narrativeId = deps.nextId('narrative');
        orderedNarratives.push({ narrativeId, content: block.content });
        return {
          outputIndex: block.outputIndex,
          kind: 'narrative',
          narrativeId,
          item: structuredClone(block.item),
        };
      }
      case 'toolCall':
      case 'toolCallRejected': {
        const callId = logicalCallByProviderCallId.get(block.providerCallId);
        if (!callId) {
          throw new LoopFailure(
            'provider_turn_call_fact_mismatch',
            'Missing session LogicalCallId for provider output toolCall.',
          );
        }
        const callBlock = {
          outputIndex: block.outputIndex,
          callId,
          providerCallId: block.providerCallId,
          toolName: block.name,
          item: structuredClone(block.item),
        };
        return block.kind === 'toolCallRejected'
          ? { ...callBlock, kind: 'toolCallRejected', error: structuredClone(block.error) }
          : { ...callBlock, kind: 'toolCall' };
      }
      case 'providerHosted':
        return {
          outputIndex: block.outputIndex,
          kind: 'providerHosted',
          activityId: deps.nextId('activity'),
          providerCallId: block.providerCallId,
          providerToolType: 'web_search',
          item: structuredClone(block.item),
        };
    }
  });
  const completion: ProviderTurnCompletion = {
    providerRequestId: request.requestId,
    purpose: request.purpose,
    providerRuntimeRef: request.providerRuntimeRef,
    orderedCallIds: calls.map((call) => call.callId),
    ...(completeMessage?.providerReplay ? { providerReplay: decodeProviderNativeReplay(completeMessage.providerReplay) } : {}),
    ...(aggregateBlocks.length > 0 ? {
      toolCallInputs: aggregateBlocks.map((block): ProviderToolCallInput => {
        if (block.kind !== 'toolCall' && block.kind !== 'toolCallRejected') {
          throw new LoopFailure('provider_tool_call_invalid', 'Invalid aggregate tool call type.');
        }
        return {
          callId: logicalCallByProviderCallId.get(block.providerCallId)!,
          providerCallId: block.providerCallId,
          toolName: block.name,
          arguments: block.item.arguments as string,
          ...(typeof block.item.thoughtSignature === 'string' ? { thoughtSignature: block.item.thoughtSignature } : {}),
          ...(block.kind === 'toolCallRejected' ? { error: structuredClone(block.error) } : {}),
        };
      }),
    } : {}),
    ...(reasoningContent !== undefined
      ? { reasoningContent }
      : {}),
    ...(completeMessage?.reasoningSignature !== undefined
      ? { reasoningSignature: completeMessage.reasoningSignature }
      : {}),
    ...(hostedWebSearchCalls.length > 0
      ? { hostedWebSearchCalls }
      : {}),
    ...(orderedOutputBlocks.length > 0
      ? { orderedOutputBlocks }
      : {}),
  };

  let control: (Exclude<SessionControlCall, { kind: 'pluginActivate' | 'todoUpdate' }> & { providerCallId: string }) | undefined;
  const dispatchCalls: ProviderDispatchCall[] = [];
  const agentBatch = calls.length > 1 && calls.every(call => call.name === SESSION_CONTROL_AGENT || call.name === SESSION_CONTROL_TODO_UPDATE);
  let progress: Extract<ProviderTurn, { kind: 'tools' }>['progress'];
  for (const call of calls) {
    try {
      const decoded = decodeControl(call.callId, call.name, call.input);
      if (decoded?.kind === 'pluginActivate') dispatchCalls.push({ ...call, owner: 'activation', pluginUris: decoded.pluginUris });
      else if (decoded?.kind === 'todoUpdate') progress = { ...decoded, providerCallId: call.providerCallId };
      else if (decoded?.kind === 'agent' && (agentBatch || agentTurnPolicy(call.input) === 'tools')) dispatchCalls.push({ ...call, owner: 'agent', operation: decoded.operation });
      else if (decoded) control = { ...decoded, providerCallId: call.providerCallId };
      else dispatchCalls.push({ ...call, owner: 'kernel' });
    } catch (error) {
      if (!(error instanceof SessionControlError)) throw error;
      const rejection: ProviderControlRejection = {
        callId: call.callId,
        providerCallId: call.providerCallId,
        toolName: call.name,
        input: { ...call.input },
        // This event carries LocalAgentError, not a second input-rejection contract.
        // Name the actual fields in the existing message for a standalone decoder error as well.
        error: { code: error.code, message: [...error.issues.filter(issue => issue.path !== '$').map(issue => issue.path), error.message].join(': ') },
      };
      if (call.name === SESSION_CONTROL_TODO_UPDATE) {
        progress = { kind: 'controlRejected', rejection };
        continue;
      }
      if (call.name === SESSION_CONTROL_PLUGIN_ACTIVATE || call.name === SESSION_CONTROL_AGENT && (agentBatch || agentTurnPolicy(call.input) === 'tools')) {
        dispatchCalls.push({ ...call, owner: 'rejected', error: rejection.error });
        continue;
      }
      return {
        kind: 'controlRejected',
        rejection,
        ...(narrative ? { narrative } : {}),
        ...(orderedNarratives.length > 0 ? { narratives: orderedNarratives } : {}),
        ...usage,
        completion,
      };
    }
  }
  const common = {
    ...usage,
    completion,
    ...(orderedNarratives.length > 0 ? { narratives: orderedNarratives } : {}),
  };
  if (control?.kind === 'artifactPresent' || control?.kind === 'agent' || control?.kind === 'session') {
    return { ...control, providerCallId: control.providerCallId, ...common };
  }
  if (control?.kind === 'interaction') {
    const interactionId = deps.nextId('interaction');
    if (interactionId === control.callId || interactionId === control.providerCallId) {
      throw new LoopFailure(
        'interaction_identity_invalid',
        'InteractionId, LogicalCallId and ProviderCallId must be distinct.',
      );
    }
    return {
      kind: 'interaction',
      interactionId,
      callId: control.callId,
      providerCallId: control.providerCallId,
      request: control.request,
      ...(narrative ? { narrative } : {}),
      ...common,
    };
  }
  if (control?.kind === 'plan') {
    return {
      kind: 'plan',
      callId: control.callId,
      draft: control.draft,
      providerCallId: control.providerCallId,
      ...(narrative ? { narrative } : {}),
      ...common,
    };
  }
  if (dispatchCalls.length > 0 || rejectedCalls.length > 0 || progress) {
    return {
      kind: 'tools',
      calls: dispatchCalls,
      ...(progress ? { progress } : {}),
      ...(narrative ? { narrative } : {}),
      ...common,
    };
  }
  if (isContinuation) return { kind: 'continuation', ...common };
  const answer = orderedFinalMessage ?? (narrative
    ? { content: narrative, messageId: completeMessage?.messageId }
    : undefined);
  if (!answer) {
    throw new LoopFailure(
      'provider_answer_empty',
      'The provider turn ended normally without final reply text.',
    );
  }
  return {
    kind: 'answer',
    content: answer.content,
    ...(answer.messageId ? { messageId: answer.messageId } : {}),
    ...common,
  };
}

export { consumeTextProvider } from './provider/text.js';
