import { RESPONSE_STYLE_OPTIONS, type ResponseStyle, type RunRuntimeSnapshot } from '@achbit/protocol';
import { isExactRecord } from './ports/validation.js';
import type { InstructionContribution } from './skillPlugins.js';
import type { InstructionSurface } from './plugins.js';

export const RESPONSE_STYLE_ID = 'achbit.response-style';

const lines: { [K in keyof ResponseStyle]-?: Record<NonNullable<ResponseStyle[K]>, string> } = {
  tone: {
    professional: 'Use precise language. Distinguish facts, inferences and recommendations.',
    conversational: 'Use everyday language and explain technical terms when needed.',
    direct: 'Start with the answer or decision and skip the preamble.',
  },
  warmth: {
    less: 'Stay courteous and limit greetings and pleasantries.',
    more: 'Acknowledge the user’s concerns in a warm, personal tone.',
  },
  enthusiasm: {
    less: 'Keep the tone measured. Limit exclamations and effusive praise.',
    more: 'Encourage the user and recognize concrete progress without overstating results.',
  },
  emoji: {
    less: 'Use emoji sparingly. Avoid decorative icons in headings and repeated checkmarks in lists or tables.',
    off: 'Omit added emoji and decorative icons unless requested.',
    more: 'Use occasional emoji to convey tone when appropriate. State important statuses in words.',
  },
  visuals: {
    less: 'Prefer text. Add a visual only when it substantially improves understanding.',
    more: 'Favor a diagram or an available interactive preview when it clarifies relationships or changes.',
  },
  structure: {
    less: 'Favor short connected paragraphs and limit unnecessary headings and lists.',
    more: 'Group long answers under short headings. Use lists for parallel items and numbers for steps. Answer simple questions directly.',
  },
  detail: {
    less: 'Keep key evidence and limitations. Omit repetition and redundant examples.',
    more: 'Explain the reasoning behind key judgments and use examples to clarify distinct cases.',
  },
  emphasis: {
    less: 'Bold only key findings, figures or risks. Avoid bold paragraphs and decorative rules.',
    more: 'Use bold for key outcomes and exceptions. Separate long independent sections with a rule when helpful.',
  },
};

const fields = Object.keys(RESPONSE_STYLE_OPTIONS) as (keyof ResponseStyle)[];

export function decodeResponseStyle(value: unknown): ResponseStyle | undefined {
  if (value === undefined) return;
  if (!isExactRecord(value, [], fields)) throw new Error('run_runtime_response_style_invalid');
  for (const field of fields) {
    if (!Object.hasOwn(value, field)) continue;
    const options: readonly string[] = RESPONSE_STYLE_OPTIONS[field];
    const choice = value[field];
    if (typeof choice !== 'string' || !options.includes(choice)) throw new Error('run_runtime_response_style_invalid');
  }
  return value as ResponseStyle;
}

/** Iterate the catalog, not the wire object, to keep the prefix stable across settings writes. */
export function responseStyleInstruction(style: ResponseStyle): InstructionContribution[] {
  const selected: string[] = [];
  for (const field of fields) {
    const choice = style[field];
    const copy: Record<string, string> = lines[field];
    if (choice) selected.push('- ' + copy[choice]);
  }
  return selected.length ? [{ id: RESPONSE_STYLE_ID, text: [
    '<response_style>',
    '- Apply these preferences only to prose for the user. Follow explicit requests first. Preserve quotes, code, commands and errors verbatim.',
    ...selected,
    '</response_style>',
  ].join('\n') }] : [];
}

function canAddressUser(runtime: RunRuntimeSnapshot, child = false) {
  return !child && runtime.mode === 'full' && !runtime.dutyReadOnly && !runtime.projectOpinion
    && (!runtime.projectAssignment || runtime.collaborationRole === 'planner');
}

/** The Host knows the Session, but only admission knows whether this assignment is a coordinator wake-up. */
export function responseStyleForRun(runtime: RunRuntimeSnapshot, child: boolean, requiresPlanner?: boolean,
  continuedAssignment?: RunRuntimeSnapshot) {
  const { instructions } = runtime;
  if (!instructions.some(item => item.id === RESPONSE_STYLE_ID)) return instructions;
  const coordinatorWake = requiresPlanner || continuedAssignment?.instructions.some(item => item.id === RESPONSE_STYLE_ID);
  if (canAddressUser(runtime, child) && (!runtime.projectAssignment || coordinatorWake)) return instructions;
  return instructions.filter(item => item.id !== RESPONSE_STYLE_ID);
}

export function projectResponseStyle(text: string, { runtime, userReply, child, outputAudience }: InstructionSurface) {
  if (!userReply || !canAddressUser(runtime, child)) return;
  // A bus wake-up can become an authorized public answer later in the same assignment.
  if (runtime.collaborationRole === 'planner') {
    return outputAudience === 'user' || outputAudience === 'acceptance' ? text : undefined;
  }
  if (!outputAudience) return text;
}
