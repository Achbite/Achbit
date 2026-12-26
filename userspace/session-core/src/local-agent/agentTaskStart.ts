import type { SessionEvent } from '@achbit/protocol';
import { LoopFailure } from './loopFailure.js';

export type AgentTaskReservation = Extract<SessionEvent, { type: 'agent.task.created' }>;
export interface AgentDispatch {
  reservation: AgentTaskReservation;
  ownerSessionId: string;
  assignedRuns: ReadonlySet<string>;
  capacity: boolean;
}

export class AgentTaskStartUnknown extends LoopFailure {
  constructor(readonly taskId: string, cause: unknown, code = 'agent_task_start_indeterminate') {
    const detail = cause instanceof Error ? cause.message : String(cause);
    super(code, `Cannot verify child startup for ${taskId}: ${detail}. The assignment was not repeated.`);
    this.cause = cause;
  }
}

export const capacityInputId = (taskId: string) => `agent-input:${taskId}`;

/** Only the original child journal can establish that an interrupted dispatch ran.
 * A retained member's creation parent may differ from the coordinator assigning it. */
export function childRunForDispatch(events: readonly SessionEvent[], dispatch: AgentDispatch): string | null {
  const { reservation, capacity, ownerSessionId } = dispatch;
  const { taskId, createsAgent } = reservation.payload;
  const first = events[0];
  const context = first?.type === 'session.created' && first.payload.agentContext;
  if (!context || context.ownerSessionId !== ownerSessionId) throw new Error('agent_lineage_mismatch');
  if (createsAgent && (context.parentSessionId !== reservation.sessionId
    || context.parentRunId !== reservation.runId || context.parentCallId !== reservation.callId)) {
    throw new Error('agent_lineage_mismatch');
  }

  const starts = events.filter(e => e.type === 'run.started');
  const inputs = events.flatMap(e => e.type === 'message.committed' && e.payload.role === 'user'
    ? [{ messageId: e.payload.messageId, taskId: e.payload.assignmentTaskId, sequence: e.sequence }] : []);
  const assignments = inputs.filter(input => input.taskId === taskId);
  if (assignments.length > 1) throw new Error('agent_task_start_identity_mismatch');
  const assignment = assignments[0];
  let messageId: string | undefined = assignment?.messageId;
  if (capacity) {
    // Deferred approvals also carry the deterministic command ID, including older records.
    const commandId = capacityInputId(taskId);
    const accepted = events.find(e => e.type === 'input.accepted' && e.payload.commandId === commandId);
    const acceptedId = accepted?.type === 'input.accepted' ? accepted.payload.messageId : undefined;
    if (messageId && messageId !== acceptedId || events.some(e => e.type === 'input.queued' && e.payload.commandId === commandId)
      || inputs.some(input => input.messageId === acceptedId && input.taskId && input.taskId !== taskId)) {
      throw new Error('agent_task_start_identity_mismatch');
    }
    messageId = acceptedId;
  }
  if (!messageId) {
    // A complete archive containing only *other* tasks is evidence of no start.
    // An unlabelled or partial ordinary input cannot establish that fact.
    const labelled = new Set(inputs.flatMap(input => input.taskId ? [input.messageId] : []));
    const unidentified = inputs.some(input => !input.taskId) || starts.some(e => !labelled.has(e.payload.inputMessageId))
      || events.some(e => e.type === 'input.queued' || e.type === 'input.accepted' && !labelled.has(e.payload.messageId));
    if ((createsAgent && (starts.length || inputs.length)) || (!capacity && unidentified)) {
      throw new Error('agent_task_start_identity_mismatch');
    }
    return null;
  }
  const matches = starts.filter(e => e.payload.inputMessageId === messageId);
  const start = matches[0];
  if (!start) throw new Error('agent_child_run_missing');
  if (matches.length !== 1 || dispatch.assignedRuns.has(start.runId)
    || inputs.filter(input => input.messageId === messageId).length > 1
    || (assignment && start.sequence <= assignment.sequence)) {
    throw new Error('agent_task_start_identity_mismatch');
  }
  return start.runId;
}
