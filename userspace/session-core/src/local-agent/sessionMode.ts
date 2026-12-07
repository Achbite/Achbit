import { CORE_CODING_TOOLS, type AgentRecipe, type RunRuntimeSnapshot, type SessionMode, type SessionEvent } from '@achbit/protocol';

/** A run-local narrowing of the immutable creation recipe; never a permission preset. */
export function recipeForMode(base: AgentRecipe | undefined, mode: SessionMode): AgentRecipe {
  const recipe = structuredClone(base ?? {});
  if (mode === 'full') return recipe;
  const coding = [...CORE_CODING_TOOLS.keys()];
  return {
    ...recipe,
    tools: { kernel: coding.filter(name => !recipe.tools?.kernel || recipe.tools.kernel.includes(name)),
      controls: [], plugins: false },
    productComponents: [],
    configuration: { context: { id: 'coding' }, controls: { id: 'none' }, compaction: { id: 'none' } },
    runner: { id: 'standard', parameters: { toolExecution: 'parallel' } },
  };
}

/** The active Run owns its collaboration mandate, including across a saved mode change. */
export function usesProjectInbox(runtime: RunRuntimeSnapshot): boolean {
  return runtime.mode !== 'minimal' && !runtime.projectOpinion && (runtime.projectAssignment === true || runtime.collaborationRole === 'planner');
}

/** The initiating human input, a later accepted human input, or an explicit coordinator
 * publication opens a reply. Freeze the choice when composing the provider request. */
export function coordinatorAudience(runtime: RunRuntimeSnapshot, events: readonly SessionEvent[], runId: string): 'user'|'internal'|undefined {
  if (runtime.mode==='minimal' || runtime.collaborationRole!=='planner' || runtime.projectOpinion) return;
  for (let index=events.length-1; index>=0; index--) {
    const event=events[index]!;
    if (!('runId' in event) || event.runId!==runId) continue;
    if (event.type==='message.committed' && event.payload.role==='assistant') return 'internal';
    if (event.type==='message.committed' && event.payload.role==='user') return 'user';
    if (event.type==='agent.control.completed' && event.payload.operation.action==='projectPublish') return 'user';
    if (event.type==='run.started') return runtime.projectAssignment ? 'internal' : 'user';
  }
  return 'internal';
}
