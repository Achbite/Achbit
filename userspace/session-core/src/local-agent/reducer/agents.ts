import { type SessionState, writableRecord, assertRunningRun, recordProviderCallFact } from './state.js';
import { type SessionEvent, SESSION_CONTROL_AGENT, SESSION_CONTROL_SESSION } from '@achbit/protocol';


export function recordAgentActivity(activities: SessionState['activities'], tasks: SessionState['agentTasks'],
  event: Extract<SessionEvent, { type: 'agent.task.created' | 'agent.task.completed' }>,
  phase: 'started' | 'completed'): void {
  const task = tasks.find(task => task.taskId === event.payload.taskId)!;
  const activityId = `agent:${task.taskId}:${phase}`;
  activities[activityId] = {
    activityId, kind: 'agent', label: task.displayName, runId: event.runId,
    sequence: event.sequence, status: phase === 'started' ? 'completed' : task.result!.outcome,
    agent: { taskId: task.taskId, agentSessionId: task.agentSessionId, phase },
  };
}

export function recordAgentMessageActivity(state: SessionState,
  event: Extract<SessionEvent, { type: 'agent.message.received' }>): void {
  const child = state.agentChildren.find(child => child.agentSessionId === event.payload.sourceSessionId);
  if (!child) return; // Parent and peer messages are not child status notifications in this Session.
  const activityId = `agent:message:${event.sequence}`;
  writableRecord(state, 'activities')[activityId] = {
    activityId, kind: 'agent', label: child.displayName, runId: event.runId,
    sequence: event.sequence, status: 'completed',
    agent: { agentSessionId: child.agentSessionId, phase: 'updated' },
  };
}

export function applyAgentControlCompleted(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'agent.control.completed' | 'session.control.completed' }>,
): void {
  assertRunningRun(next, event.runId, 'agent_control_run_not_active');
  recordProviderCallFact(next, event.callId, event.runId, event.payload.providerCallId,
    event.type === 'agent.control.completed' ? SESSION_CONTROL_AGENT : SESSION_CONTROL_SESSION, event.sequence);
  if (event.type === 'agent.control.completed') {
    const { operation, result } = event.payload;
    if (operation.action === 'send' && result.delivered === true && result.agentId === operation.agentId) {
      const child = next.agentChildren.find(item => item.agentSessionId === result.agentId);
      if (child) {
        const activityId = `agent:sent:${event.sequence}`;
        writableRecord(next, 'activities')[activityId] = {
          activityId, kind: 'agent', label: child.displayName, status: 'completed',
          runId: event.runId, sequence: event.sequence, callId: event.callId,
          agent: { agentSessionId: child.agentSessionId, phase: 'updated' },
        };
      }
    }
  }
}
