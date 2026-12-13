import type { ToolActivityProjection, ToolExecutionRecord } from '@achbit/protocol';

/** Disclosure of a completed cross-session read, not a list of search candidates.
 * Persist no additional text, titles, files or model-produced attribution. */
export function historyReference(record: ToolExecutionRecord): ToolActivityProjection['historyReference'] {
  if (record.toolName !== 'session.read' || record.outcome !== 'completed'
    || record.preparedEffect.origin !== 'coreBuiltin'
    || record.input.view === 'search' || record.input.view === 'resources') return;
  const sessionId = record.input.sessionId;
  if (typeof sessionId !== 'string' || !sessionId || sessionId === record.sessionId) return;
  const output = record.output;
  if (!output || typeof output !== 'object' || !('sessionId' in output) || output.sessionId !== sessionId) return;
  const anchor = record.input.messageId ?? ('inputMessageId' in output ? output.inputMessageId : undefined);
  return typeof anchor === 'string' && anchor ? { sessionId, messageId: anchor } : { sessionId };
}
