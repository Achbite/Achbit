import type { SessionEvent } from '@achbit/protocol';
import type { LoopSnapshot } from './loopTypes.js';

/** Run starts in a managed Session are assignments. Human interaction answers
 * are separate messages, even when they follow in the very same run. */
export function reviewInputs(snapshot: LoopSnapshot, runId: string, planRunId?: string) {
  const starts: Extract<SessionEvent, { type: 'run.started' }>[] = [];
  const messages: Extract<SessionEvent, { type: 'message.committed' }>[] = [];
  for (const event of snapshot.events) {
    if (event.type === 'run.started') starts.push(event);
    if (event.type === 'message.committed' && event.payload.role === 'user') messages.push(event);
  }
  const current = starts.findIndex(event => event.runId === runId);
  const selected = starts.filter((event, index) => event.runId === runId || event.runId === planRunId || index === current - 1);
  const inputs = new Set(selected.map(event => event.payload.inputMessageId));
  // A continuation or reassessment reuses the original input. Keep its user
  // corrections even when more than one run has resumed that same request.
  const runs = new Set([runId]);
  for (const start of starts) if (inputs.has(start.payload.inputMessageId)) runs.add(start.runId);
  return messages.flatMap(({ sequence, runId, payload: { messageId, content, filesystemReferences } }) => {
    const assignment = inputs.has(messageId);
    if (!assignment && (runId === undefined || !runs.has(runId))) return [];
    const message = { messageId, content, ...(snapshot.state.agentContext && assignment ? { source: 'delegatedTask' as const } : {}) };
    return [{ sequence, message, filesystemReferences }];
  });
}
