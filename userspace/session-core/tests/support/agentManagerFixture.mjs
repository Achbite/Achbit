import { AgentManager } from '../../dist/local-agent/agentManager.js';
import { waitForAbort } from '../local-agent-fixtures.mjs';


export class TestAgentManager extends AgentManager {
  constructor(host, lookup) {
    super(host, {
      async withActor(id, operation) {
        const actor = await lookup(id);
        return operation({ ...actor, agentSnapshot: () => actor.snapshot(),
          async agentRunAccess(runId) {
            return { capabilities: await actor.agentCapabilities(runId), project: false, planner: false };
          },
          async contextConfiguration() {
            return (await actor.snapshot()).recipe?.configuration ?? {
              context: { id: 'journal', parameters: { maxTokens: 100_000 } },
              compaction: { id: 'summary', parameters: { enabled: false, thresholdTokens: 500_000 } },
              controls: { id: 'standard' },
            };
          },
          async submit(command, assignment) {
            const reply = await actor.submit(command);
            if (reply.status !== 'rejected' && command.type === 'message.submit' && assignment) {
              await assignment.beforeRunStart((await actor.snapshot()).run.runId);
            }
            return reply;
          },
          async waitForInput(_runId, signal) { await waitForAbort(signal); signal.throwIfAborted(); },
        });
      },
      async read(id) {
        const value = await (await lookup(id)).snapshot();
        return { ...value, agentTasks: value.agentTasks ?? [], agentChildren: value.agentChildren ?? [] };
      },
    });
  }
}

export const ALL_AGENT_CAPS = { messaging: true, continuation: true, delegation: true };
export const NO_AGENT_CAPS = { messaging: false, continuation: false, delegation: false };
export const AGENT_SETTINGS = { enabled: true, profileId: '', reasoningEffort: '', maxConcurrent: 4,
  maxCallsPerRun: 16, maxMembersPerSession: 4, allowMemberAnalysis: true, allowFullConfiguration: false, presets: '[]' };
