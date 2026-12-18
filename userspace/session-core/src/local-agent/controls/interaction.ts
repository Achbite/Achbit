import type { JsonObject, ModelInteractionRequest, InteractionOption } from '@achbit/protocol';
import { assertExactKeys, SessionControlError, requiredText, isRecord, requiredIdentifier } from './validation.js';


export const INTERACTION_SCHEMA: JsonObject = {
  type: 'object',
  additionalProperties: false,
  required: ['kind', 'prompt', 'allowFreeform'],
  properties: {
    mode: { type: 'string', enum: ['wait', 'continue'], description: 'continue asks a question without pausing independent work. Unanswered questions still prevent final run completion. Confirmations must wait. Omit for wait.' },
    kind: { type: 'string', enum: ['question', 'confirmation'] },
    prompt: { type: 'string', minLength: 1, description: 'Markdown prose. Use actual paragraph breaks, not literal backslash-n text.' },
    options: {
      type: 'array',
      maxItems: 8,
      description: 'Clickable choices. Supply these whenever offering alternatives; do not encode choices only as numbered prose in prompt. Omit for a freeform-only question.',
      items: {
        type: 'object',
        additionalProperties: false,
        required: ['id', 'label'],
        properties: {
          id: { type: 'string', minLength: 1 },
          label: { type: 'string', minLength: 1 },
          description: { type: 'string', minLength: 1 },
        },
      },
    },
    allowFreeform: { type: 'boolean' },
  },
};

export function decodeInteraction(value: Record<string, unknown>): ModelInteractionRequest {
  assertExactKeys(value, ['kind', 'prompt', 'options', 'allowFreeform', 'mode'], ['options', 'mode']);
  if (value.mode !== undefined && value.mode !== 'wait' && value.mode !== 'continue'
    || value.mode === 'continue' && value.kind !== 'question') {
    throw new SessionControlError('session_control_interaction_mode_invalid', 'Only clarification questions allow independent work to continue. Confirmations must wait.');
  }
  if (value.kind !== 'question' && value.kind !== 'confirmation') {
    throw new SessionControlError(
      'session_control_interaction_kind_invalid',
      'interaction.request kind must be question or confirmation.',
    );
  }
  if (typeof value.allowFreeform !== 'boolean') {
    throw new SessionControlError(
      'session_control_interaction_freeform_invalid',
      'interaction.request must specify allowFreeform.',
    );
  }
  const request: ModelInteractionRequest = {
    ...(value.mode ? { mode: value.mode } : {}),
    kind: value.kind,
    prompt: requiredText(value.prompt, 'prompt'),
    allowFreeform: value.allowFreeform,
    ...(value.options === undefined ? {} : { options: decodeInteractionOptions(value.options) }),
  };
  if (!request.allowFreeform && (request.options?.length ?? 0) === 0) {
    throw new SessionControlError(
      'session_control_interaction_unanswerable',
      'Provide options when interaction.request disallows freeform input.',
    );
  }
  return request;
}

function decodeInteractionOptions(value: unknown): InteractionOption[] {
  if (!Array.isArray(value) || value.length > 8) {
    throw new SessionControlError(
      'session_control_interaction_options_invalid',
      'interaction.request options must be an array of up to eight items.',
    );
  }
  const seen = new Set<string>();
  return value.map((candidate) => {
    if (!isRecord(candidate)) {
      throw new SessionControlError(
        'session_control_interaction_option_invalid',
        'Interaction options must be objects.',
      );
    }
    assertExactKeys(candidate, ['id', 'label', 'description'], ['description']);
    const id = requiredIdentifier(candidate.id, 'id');
    if (seen.has(id)) {
      throw new SessionControlError(
        'session_control_interaction_option_duplicate',
        'Interaction option IDs must be unique.',
      );
    }
    seen.add(id);
    return {
      id,
      label: requiredText(candidate.label, 'label'),
      ...(candidate.description === undefined
        ? {}
        : { description: requiredText(candidate.description, 'description') }),
    };
  });
}
