import { CORE_CODING_TOOLS, type AgentRecipe, type RunRuntimeSnapshot, type SessionMode } from '@achbit/protocol';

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
