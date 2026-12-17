import {
  type ProviderRequest, type ProviderEvent, type ProviderTokenUsage, type JsonObject,
  decodeProviderNativeReplay,
} from '@achbit/protocol';
import type { AgentLoopDeps, ProviderTurnCompletion } from '../loopTypes.js';
import { withProviderAttempts } from '../providerAttempts.js';
import { trackProviderActivity } from './activity.js';
import { assertProviderEvent, decodeProviderUsage } from './events.js';
import { LoopFailure, ProviderReportedFailure } from '../loopFailure.js';
import { throwIfAborted } from '../loopFacts.js';
import { providerOutputItemText } from './output.js';


export async function consumeTextProvider(request: ProviderRequest, deps: AgentLoopDeps, signal: AbortSignal, retryTransport = true) {
  return withProviderAttempts(request, deps, signal, (attempt, onCompleted, onEvent) => (
    consumeTextAttempt(attempt, deps, signal, onCompleted, onEvent)
  ), retryTransport);
}

async function consumeTextAttempt(
  request: ProviderRequest,
  deps: AgentLoopDeps,
  signal: AbortSignal,
  onCompleted: () => void,
  onEvent: (event: ProviderEvent) => void,
): Promise<{
  summary: string;
  completion: ProviderTurnCompletion;
  contextUsage?: ProviderTokenUsage & {
    providerRequestId: string;
    providerRuntimeRef: string;
  };
}> {
  const activity = trackProviderActivity(request, deps);
  let deltas = '';
  let completeMessage: Extract<ProviderEvent, { type: 'assistant.message' }>['data'] | undefined;
  const orderedOutputItems: Array<{ outputIndex: number; item: JsonObject }> = [];
  let contextUsage: ProviderTokenUsage | undefined;
  let completed = false;
  for await (const event of deps.composition.provider.stream(request, signal)) {
    assertProviderEvent(event, request.requestId);
    if (completed) {
      throw new LoopFailure(
        'provider_event_after_completion',
        'The provider sent another event after completing the text response.',
      );
    }
    onEvent(event);
    activity.observe(event);
    switch (event.type) {
      case 'text.delta':
        deltas += event.data.text;
        break;
      case 'reasoning.delta':
        break;
      case 'output.item.completed':
        if (
          orderedOutputItems.at(-1)?.outputIndex !== undefined
          && event.data.outputIndex <= orderedOutputItems.at(-1)!.outputIndex
        ) {
          throw new LoopFailure(
            'provider_output_item_order_invalid',
            'Text decision output items are not in increasing output_index order.',
          );
        }
        if (event.data.item.type === 'function_call') {
          throw new LoopFailure(
            'context_compaction_tool_call_invalid',
            'A text decision cannot call tools or session controls.',
          );
        }
        if (event.data.item.type === 'web_search_call') {
          throw new LoopFailure(
            'context_compaction_hosted_tool_invalid',
            'A text decision cannot use provider-hosted search.',
          );
        }
        orderedOutputItems.push({
          outputIndex: event.data.outputIndex,
          item: structuredClone(event.data.item),
        });
        break;
      case 'assistant.message':
        if (completeMessage !== undefined) {
          throw new LoopFailure(
            'provider_message_duplicate',
            'A text decision produced multiple final messages.',
          );
        }
        completeMessage = event.data;
        break;
      case 'tool.call':
        throw new LoopFailure(
          'context_compaction_tool_call_invalid',
          'A text decision cannot call tools or session controls.',
        );
      case 'hosted.web-search.completed':
        throw new LoopFailure(
          'context_compaction_hosted_tool_invalid',
          'A text decision cannot use provider-hosted search.',
        );
      case 'completed':
        completed = true;
        onCompleted();
        contextUsage = decodeProviderUsage(event.data, false);
        break;
      case 'failed':
        throw new ProviderReportedFailure(event.data.code, event.data.message, event.data.diagnostics);
    }
  }
  throwIfAborted(signal);
  if (!completed) {
    throw new LoopFailure('provider_stream_incomplete', 'The text decision stream ended without a completion event.');
  }
  if (orderedOutputItems.length > 0 && completeMessage !== undefined) {
    throw new LoopFailure(
      'provider_output_contract_mixed',
      'The text decision mixed ordered output items and aggregate completion.',
    );
  }
  if (completeMessage !== undefined && deltas && completeMessage.content !== deltas) {
    throw new LoopFailure('provider_message_mismatch', 'The final text decision differs from the streamed text.');
  }
  const orderedMessages = orderedOutputItems.flatMap((output) => (
    output.item.type === 'message'
      ? [providerOutputItemText(output.item, 'output_text', true)]
      : []
  ));
  if (orderedMessages.length > 1) {
    throw new LoopFailure(
      'context_compaction_message_count_invalid',
      'A text decision must produce exactly one final message.',
    );
  }
  const orderedSummary = orderedMessages[0];
  if (orderedSummary !== undefined && deltas && orderedSummary !== deltas) {
    throw new LoopFailure(
      'provider_output_text_mismatch',
      'Ordered text decision messages differ from streamed text.',
    );
  }
  const summary = (orderedSummary ?? completeMessage?.content ?? deltas).trim();
  if (!summary) {
    throw new LoopFailure('context_compaction_empty', 'The text decision produced no result.');
  }
  return {
    summary,
    completion: {
      providerRequestId: request.requestId,
      purpose: request.purpose,
      providerRuntimeRef: request.providerRuntimeRef,
      orderedCallIds: [],
      ...(completeMessage?.providerReplay ? { providerReplay: decodeProviderNativeReplay(completeMessage.providerReplay) } : {}),
      ...(completeMessage?.reasoningContent !== undefined
        ? { reasoningContent: completeMessage.reasoningContent }
        : {}),
      ...(completeMessage?.reasoningSignature !== undefined
        ? { reasoningSignature: completeMessage.reasoningSignature }
        : {}),
    },
    ...(contextUsage
      ? {
          contextUsage: {
            ...contextUsage,
            providerRequestId: request.requestId,
            providerRuntimeRef: request.providerRuntimeRef,
          },
        }
      : {}),
  };
}
