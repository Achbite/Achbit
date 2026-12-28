import type { DecodedProviderOutputBlock } from '../loopTypes.js';
import {
  SESSION_CONTROL_AGENT, SESSION_CONTROL_PLUGIN_ACTIVATE, SESSION_CONTROL_TODO_UPDATE,
  type ProviderRequest, type JsonObject,
} from '@achbit/protocol';
import { soloControls, agentTurnPolicy } from '../sessionControls.js';
import { LoopFailure } from '../loopFailure.js';
import { APPROVAL_HISTORY_VIEWS } from '../approvalReview.js';
import { type ProviderToolCodec, decodeProviderToolInput, InvalidToolField } from '../providerToolCodec.js';
import { isRecord } from '../loopFacts.js';
import { sessionReadAllowed } from '../sessionReading.js';


type CallBlock = Extract<DecodedProviderOutputBlock, { kind: 'toolCall' | 'toolCallRejected' }>;

export function controlBatchConflict(blocks: readonly CallBlock[], controlWires: ReadonlySet<string>, project: boolean):
  { calls: CallBlock[]; reason: string; exclusive?: true } | undefined {
  if (blocks.length < 2) return;
  // Only this request's declared controls impose batch rules. An unknown wire name retains its own input error.
  const controls = blocks.filter(block => typeof block.item.name === 'string' && controlWires.has(block.item.name));
  const dependencies = controls.filter(block => block.name === SESSION_CONTROL_AGENT && block.kind === 'toolCall' && block.input.action === 'projectWait');
  if (!project && dependencies.length) return { calls: dependencies, reason: 'Submit an exclusive control on its own', exclusive: true };
  if (dependencies.length > 1) return { calls: dependencies, reason: 'Choose one project reply to wait for in this turn' };
  const exclusive = controls.filter(block => soloControls.has(block.name) || block.name === SESSION_CONTROL_AGENT
    && (block.kind !== 'toolCall' || agentTurnPolicy(block.input) === 'exclusive'));
  if (exclusive.length) return { calls: exclusive, reason: 'Submit an exclusive control on its own', exclusive: true };

  const activations = controls.filter(block => block.name === SESSION_CONTROL_PLUGIN_ACTIVATE);
  if (activations.length && controls.length > 1) return { calls: activations,
    reason: `Send ${activations[0]!.item.name} once with all needed URIs, separate from other Session controls; only ordinary tools declared for this request may accompany it` };

  if (controls.length !== blocks.length || controls.some(block => block.name !== SESSION_CONTROL_AGENT && block.name !== SESSION_CONTROL_TODO_UPDATE)) {
    const agentOnly = controls.filter(block => block.name === SESSION_CONTROL_AGENT && block.kind === 'toolCall' && agentTurnPolicy(block.input) === 'agents');
    if (agentOnly.length) return { calls: agentOnly, reason: 'Submit this agent operation and ordinary tools in separate batches' };
  }
  const todos = controls.filter(block => block.name === SESSION_CONTROL_TODO_UPDATE);
  if (todos.length > 1) return { calls: todos, reason: 'Merge progress updates into one todo.update per provider turn' };
}

/** Enforce the independent review's read scope before creating any executable call fact. */
export function reviewOutputBlock(block: DecodedProviderOutputBlock, request: ProviderRequest): DecodedProviderOutputBlock {
  if (request.purpose !== 'approvalReview') return block;
  if (block.kind === 'providerHosted') throw new LoopFailure('approval_review_read_scope', 'Approval review cannot use web search.');
  if (block.kind !== 'toolCall') return block;
  const { view = 'summary' } = block.input;
  const allowed = block.name === 'session.read'
    ? block.input.sessionId === request.sessionId && typeof view === 'string' && APPROVAL_HISTORY_VIEWS.includes(view)
    : block.name === 'fs.read' && request.workspaceBindings.some(binding => binding.workspaceId === block.input.workspaceId);
  if (allowed) return block;
  return { ...block, kind: 'toolCallRejected', error: { code: 'approval_review_read_scope',
    message: 'Approval may read only this session\'s task history or relevant material from bound workspaces. It cannot access other sessions, change state or expand permissions.',
    issues: [{ path: '$', rule: 'approval_read_scope', message: 'Use session.read for this session (summary/messages/tools/plans) or fs.read in a bound workspace.' }] } };
}

export function decodeProviderOutputBlock(
  output: { outputIndex: number; item: JsonObject },
  toolCodec: ProviderToolCodec,
): DecodedProviderOutputBlock {
  const item = structuredClone(output.item);
  switch (item.type) {
    case 'reasoning':
      return {
        outputIndex: output.outputIndex,
        kind: 'reasoning',
        content: providerOutputItemText(item, 'reasoning_text', false),
        item,
      };
    case 'message': {
      if (item.role !== 'assistant') {
        throw new LoopFailure(
          'provider_output_message_invalid',
          'Provider output message must have the assistant role.',
        );
      }
      return {
        outputIndex: output.outputIndex,
        kind: 'message',
        content: providerOutputItemText(item, 'output_text', true),
        item,
      };
    }
    case 'function_call': {
      const providerCallId = typeof item.call_id === 'string' ? item.call_id : '';
      const wireName = typeof item.name === 'string' ? item.name : '';
      const canonicalName = toolCodec.canonicalByWire.get(wireName);
      if (!providerCallId || !wireName || typeof item.arguments !== 'string') {
        throw new LoopFailure(
          'provider_tool_call_invalid',
          'Invalid final state for function_call.',
        );
      }
      if (!canonicalName) {
        const message = `Tool ${wireName} is not available in this request. Use the tools declared for this request.`;
        return {
          outputIndex: output.outputIndex,
          kind: 'toolCallRejected',
          providerCallId,
          name: wireName,
          item,
          error: {
            code: 'provider_tool_alias_unknown',
            message,
            issues: [{ path: '$.name', rule: 'declared_tool', message }],
          },
        };
      }
      let input: unknown;
      const rejectInput = (message: string): DecodedProviderOutputBlock => ({
        outputIndex: output.outputIndex,
        kind: 'toolCallRejected',
        providerCallId,
        name: canonicalName,
        item,
        error: {
          code: 'provider_tool_call_arguments_invalid',
          message,
          issues: [{ path: '$', rule: 'json_object', message, expected: 'JSON object' }],
        },
      });
      try {
        input = JSON.parse(item.arguments);
      } catch {
        return rejectInput('Provider function_call arguments are not valid JSON.');
      }
      if (!isRecord(input)) {
        return rejectInput('Provider function_call arguments must be a JSON object.');
      }
      if (canonicalName === 'session.read' && toolCodec.sessionReadScope && !sessionReadAllowed(toolCodec.sessionReadScope, input)) {
        const message = 'The requested session and view are outside this tool declaration.';
        return { outputIndex: output.outputIndex, kind: 'toolCallRejected', providerCallId, name: canonicalName, item,
          error: { code: 'session_read_scope', message, issues: [{ path: '$', rule: 'session_read_scope', message }] } };
      }
      let decodedInput: JsonObject;
      try {
        decodedInput = decodeProviderToolInput(toolCodec, canonicalName, input);
      } catch (error) {
        if (!(error instanceof LoopFailure)) throw error;
        return {
          outputIndex: output.outputIndex,
          kind: 'toolCallRejected',
          providerCallId,
          name: canonicalName,
          item,
          error: {
            code: error.code,
            message: error.message,
            issues: [error instanceof InvalidToolField
              ? { path: error.field === undefined ? '$' : /^[a-zA-Z_][a-zA-Z_0-9]*$/u.test(error.field) ? `$.${error.field}` : `$[${JSON.stringify(error.field)}]`,
                rule: error.rule, message: error.message }
              : { path: '$.workspace', rule: 'workspace_binding', message: error.message }],
          },
        };
      }
      return {
        outputIndex: output.outputIndex,
        kind: 'toolCall',
        providerCallId,
        name: canonicalName,
        input: decodedInput,
        item,
      };
    }
    case 'web_search_call': {
      const providerCallId = typeof item.id === 'string' ? item.id : '';
      if (
        !providerCallId
        || item.status !== 'completed' && item.status !== 'failed'
        || item.action !== undefined && !isRecord(item.action)
      ) {
        throw new LoopFailure(
          'provider_hosted_search_item_invalid',
          'Invalid hosted search final state.',
        );
      }
      return {
        outputIndex: output.outputIndex,
        kind: 'providerHosted',
        providerCallId,
        item,
      };
    }
    default:
      throw new LoopFailure(
        'provider_output_item_type_unsupported',
        `Unsupported provider output item type: ${String(item.type)}`,
      );
  }
}

export function providerOutputItemText(
  item: JsonObject,
  partType: 'output_text' | 'reasoning_text',
  required: boolean,
): string {
  const parts = item.content;
  if (!Array.isArray(parts)) {
    if (!required && parts === undefined) return '';
    throw new LoopFailure(
      'provider_output_item_content_invalid',
      'Provider output item content must be an array.',
    );
  }
  let text = '';
  for (const part of parts) {
    if (!isRecord(part) || part.type !== partType) continue;
    if (typeof part.text !== 'string') {
      throw new LoopFailure(
        'provider_output_item_content_invalid',
        'Missing text in provider output item text part.',
      );
    }
    text += part.text;
  }
  if (required && !text.trim()) {
    throw new LoopFailure(
      'provider_output_item_content_invalid',
      'Provider output message has no displayable text.',
    );
  }
  return text;
}
