import type { PreparedToolDescriptor, RunRuntimeSnapshot } from '@achbit/protocol';
import { codingToolInstruction, codingToolNames } from './codingTools.js';
import { USER_SYSTEM_PROMPT_ID } from './coreInstructions.js';
import { environmentInstruction, responseLanguageInstruction } from './sessionEnvironment.js';

/** An in-flight run is not reconfigured using the next-run defaults. */
export function capturedPresentation({ coreToolInterface, codingTools, instructions }: RunRuntimeSnapshot) {
  return { coreToolInterface, codingTools, instructions };
}

/** One ordered composition path: shared sections plus capability-owned insertions. */
export function codingPromptInstructions(runtime: RunRuntimeSnapshot, tools: readonly PreparedToolDescriptor[],
  aliases: ReadonlyMap<string, string>, cwd?: string): RunRuntimeSnapshot['instructions'] {
  const shared = runtime.coreToolInterface === 'shared';
  const expanded = !shared && !runtime.codingTools;
  const section = (name: string, text: string) => ({ id: `achbit.coding.${name}`, text: `<${name}>\n${text}\n</${name}>` });
  // Core sentences are selected once by the shared factory at run preparation, not replaced here.
  const instructions = runtime.instructions.filter(item => item.id === 'achbit.coding-agent');
  // Extra declarations carry their own usage. Activating one must not rewrite the core prefix.
  const guide = codingToolInstruction(shared ? tools.filter(tool => tool.origin === 'coreBuiltin' && codingToolNames.has(tool.name)) : tools, aliases, expanded);
  if (guide) instructions.push(guide);
  const docs = runtime.instructions.find(item => item.id === 'achbit.product-docs');
  if (docs) instructions.push(docs);
  const owned = new Set(['achbit.coding-agent', 'achbit.reply-format', 'achbit.coding-tools',
    'achbit.session-environment', 'achbit.project-instructions', 'achbit.product-docs', 'achbit.workspace-autonomy', USER_SYSTEM_PROMPT_ID]);
  if (expanded || shared) instructions.push(...runtime.instructions.filter(item => item.id === 'achbit.reply-format'));
  // Preserve each selected component's identity; coding context may also opt into individual components.
  instructions.push(...runtime.instructions.filter(item => !owned.has(item.id)).sort((a, b) => a.id.localeCompare(b.id, 'en')));
  if ((expanded || shared) && runtime.instructions.some(item => item.id === 'achbit.session-environment')) {
    instructions.push(environmentInstruction(runtime.environment, tools.filter(tool => tool.availability === 'callable').map(tool => tool.name)));
  } else if (runtime.environment.responseLanguage || runtime.environment.configuration) {
    // Default/shared and minimal recipes need the recorded language, not the optional environment block.
    instructions.push({ id: 'achbit.response-language', text: responseLanguageInstruction(runtime.environment) });
  }
  // Append the user's preference after built-in guidance and before path-scoped project rules.
  const addendum = runtime.instructions.find(item => item.id === USER_SYSTEM_PROMPT_ID);
  if (addendum) instructions.push(addendum);
  const project = runtime.instructions.find(item => item.id === 'achbit.project-instructions');
  if (project) instructions.push(section('project_context', project.text));
  // Skill locations and extension guidance stay with their originating messages/results and declarations.
  // A project discussion has a default location even when the stage has no file tools.
  if (cwd) instructions.push(section('cwd', runtime.environment.os === 'windows' ? cwd.replace(/\\/gu, '/') : cwd));
  return instructions;
}
