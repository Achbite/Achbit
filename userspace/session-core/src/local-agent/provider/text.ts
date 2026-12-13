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
        'Provider 在 completed 之后继续发送文本事件。',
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
            '文本决策请求 output item 没有按原生 output_index 递增返回。',
          );
        }
        if (event.data.item.type === 'function_call') {
          throw new LoopFailure(
            'context_compaction_tool_call_invalid',
            '文本决策请求请求不能调用工具或 Session control。',
          );
        }
        if (event.data.item.type === 'web_search_call') {
          throw new LoopFailure(
            'context_compaction_hosted_tool_invalid',
            '文本决策请求请求不能调用 Provider hosted search。',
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
            '文本决策请求返回了多个最终消息。',
          );
        }
        completeMessage = event.data;
        break;
      case 'tool.call':
        throw new LoopFailure(
          'context_compaction_tool_call_invalid',
          '文本决策请求请求不能调用工具或 Session control。',
        );
      case 'hosted.web-search.completed':
        throw new LoopFailure(
          'context_compaction_hosted_tool_invalid',
          '文本决策请求请求不能调用 Provider hosted search。',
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
    throw new LoopFailure('provider_stream_incomplete', '文本决策请求 Provider 流未产生完成事件。');
  }
  if (orderedOutputItems.length > 0 && completeMessage !== undefined) {
    throw new LoopFailure(
      'provider_output_contract_mixed',
      '文本决策请求同一 turn 混用了有序 output item 与聚合完成事件。',
    );
  }
  if (completeMessage !== undefined && deltas && completeMessage.content !== deltas) {
    throw new LoopFailure('provider_message_mismatch', '文本决策请求最终消息与流式文本不一致。');
  }
  const orderedMessages = orderedOutputItems.flatMap((output) => (
    output.item.type === 'message'
      ? [providerOutputItemText(output.item, 'output_text', true)]
      : []
  ));
  if (orderedMessages.length > 1) {
    throw new LoopFailure(
      'context_compaction_message_count_invalid',
      '文本决策请求必须只产生一个最终消息。',
    );
  }
  const orderedSummary = orderedMessages[0];
  if (orderedSummary !== undefined && deltas && orderedSummary !== deltas) {
    throw new LoopFailure(
      'provider_output_text_mismatch',
      '文本决策请求有序 message item 与流式文本不一致。',
    );
  }
  const summary = (orderedSummary ?? completeMessage?.content ?? deltas).trim();
  if (!summary) {
    throw new LoopFailure('context_compaction_empty', '文本决策请求没有产生结果。');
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
