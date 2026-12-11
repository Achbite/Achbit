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
  return runtime.mode !== 'minimal' && !runtime.projectOpinion && !runtime.dutyReadOnly && (runtime.projectAssignment === true || runtime.collaborationRole === 'planner');
}

/** The initiating human input, a later accepted human input, or an explicit coordinator
 * publication opens a reply. Freeze the choice when composing the provider request. */
export function coordinatorAudience(runtime: RunRuntimeSnapshot, events: readonly SessionEvent[], runId: string): 'user'|'internal'|'progress'|'acceptance'|undefined {
  if (runtime.mode==='minimal' || runtime.collaborationRole!=='planner' || runtime.projectOpinion) return;
  let delegated = false;
  for (let index=events.length-1; index>=0; index--) {
    const event=events[index]!;
    if (!('runId' in event) || event.runId!==runId) continue;
    if (event.type==='message.committed' && event.payload.role==='assistant') return 'internal';
    if (event.type==='message.committed' && event.payload.role==='user') return delegated ? 'progress' : 'user';
    if (event.type==='agent.control.completed') {
      if (event.payload.operation.action==='projectAssign') delegated=true;
      if (event.payload.operation.action==='projectPublish') {
        const receipt=event.payload.result;
        if (event.payload.operation.kind==='acceptance')
          return receipt.accepted===true && receipt.audience==='user' && typeof receipt.acceptanceSequence==='number' && receipt.acceptanceSequence>0 ? 'acceptance' : 'internal';
        return receipt.audience==='user' ? 'progress' : 'internal';
      }
    }
    if (event.type==='run.started') return runtime.projectAssignment ? 'internal' : delegated ? 'progress' : 'user';
  }
  return 'internal';
}
