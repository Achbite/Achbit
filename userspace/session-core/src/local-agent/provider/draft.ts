import type { AssistantDraftBlockProjection, JsonObject, ProviderRequest } from '@achbit/protocol';
import { LoopFailure } from '../loopFailure.js';
import { providerTextStreamId } from '../streamIdentity.js';
import type { ProviderToolCodec } from '../providerToolCodec.js';
import { decodeProviderOutputBlock } from './output.js';
import { isRecord } from '../loopFacts.js';


export type NativeAssistantDraftBlock = AssistantDraftBlockProjection & { outputIndex: number };

/** The native phase has the same meaning while streaming and after settlement. */
export function providerMessagePhase(item: JsonObject): 'commentary' | 'final_answer' | undefined {
  const phase = item.phase;
  if (phase === undefined || phase === null) return undefined;
  if (typeof phase !== 'string') {
    throw new LoopFailure('provider_output_message_phase_invalid', 'Provider output message phase is not a string.');
  }
  if (phase !== 'commentary' && phase !== 'final_answer') {
    throw new LoopFailure(
      'provider_output_message_phase_unsupported',
      `Unsupported provider output message phase: ${phase}`,
    );
  }
  return phase;
}

export function aggregateDraftBlocks(
  request: ProviderRequest,
  content: string,
): AssistantDraftBlockProjection[] {
  return content ? [{
    kind: 'message',
    content,
    streamId: providerTextStreamId(request.sessionId, request.runId, request.requestId),
  }] : [];
}

export function completedAssistantDraftBlock(
  request: ProviderRequest,
  output: { outputIndex: number; item: JsonObject },
  toolCodec: ProviderToolCodec,
): NativeAssistantDraftBlock | null {
  // Draft presentation must not admit tool inputs or interrupt their native stream.
  if (output.item.type === 'function_call' || output.item.type === 'reasoning') return null;
  const block = decodeProviderOutputBlock(output, toolCodec);
  switch (block.kind) {
    case 'reasoning':
    case 'toolCall':
    case 'toolCallRejected':
      return null;
    case 'message': {
      const phase = providerMessagePhase(block.item);
      const kind = phase === 'commentary'
        ? 'narrative'
        : phase === 'final_answer'
          ? 'finalMessage'
          : 'message';
      return {
        outputIndex: block.outputIndex,
        kind,
        content: block.content,
        streamId: providerTextStreamId(
          request.sessionId, request.runId, request.requestId, block.outputIndex,
        ),
      };
    }
    case 'providerHosted': {
      const status = block.item.status;
      const action = block.item.action;
      if (
        status !== 'completed'
        && status !== 'failed'
        || action !== undefined && !isRecord(action)
      ) {
        throw new LoopFailure(
          'provider_hosted_search_item_invalid',
          'Invalid hosted search final state.',
        );
      }
      return {
        outputIndex: block.outputIndex,
        kind: 'providerHosted',
        providerCallId: block.providerCallId,
        providerToolType: 'web_search',
        status,
        ...(action === undefined ? {} : { action: structuredClone(action) }),
      };
    }
  }
}

export function assistantDraftBlocks(
  request: ProviderRequest,
  completedBlocks: readonly NativeAssistantDraftBlock[],
  streamedTextByOutputIndex: ReadonlyMap<number, string>,
): NativeAssistantDraftBlock[] {
  const blocks = [...completedBlocks];
  for (const [outputIndex, content] of streamedTextByOutputIndex) {
    if (content) blocks.push({
      outputIndex, kind: 'message', content,
      streamId: providerTextStreamId(request.sessionId, request.runId, request.requestId, outputIndex),
    });
  }
  return blocks.sort((left, right) => left.outputIndex - right.outputIndex);
}
