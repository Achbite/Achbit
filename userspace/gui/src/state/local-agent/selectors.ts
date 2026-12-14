import {
  type UserSettings,
  type AgentSettings,
  type CommandReply,
  type ConversationSessionStatus,
  type LlmProviderProfile,
  type SessionProjection,
  decodeAgentSettings,
} from '@achbit/protocol';
import type { ReadStatus, LocalAgentState } from './types';

export const reading: ReadStatus = { phase: 'loading' };
export const ready: ReadStatus = { phase: 'ready' };

/** The workbench reveals the selected Session when its visible regions have their facts. */
export function conversationOpening(state: LocalAgentState): ReadStatus {
  const id = state.sessionId;
  if (!id) return ready;
  if (state.projection?.sessionId === id && state.profileRead.phase === 'ready') return ready;
  if (state.profileRead.phase === 'error') return state.profileRead;
  const error = state.errorSource === 'initialization' || state.errorSource === 'projection' ? state.error : null;
  return error ? { phase: 'error', message: error } : reading;
}

export function subagentDefaults(settings: UserSettings): AgentSettings {
  const prefix = 'agent.subagents.';
  return decodeAgentSettings(Object.fromEntries(Object.entries(settings)
    .filter(([key]) => key.startsWith(prefix)).map(([key, value]) => [key.slice(prefix.length), value])));
}

export function projectModelSettings(projection: Pick<SessionProjection, 'modelSettings'> | null): Partial<LocalAgentState> {
  return projection?.modelSettings ? {
    selectedProfileId: projection.modelSettings.profileId,
    reasoningEffortOverride: projection.modelSettings.reasoningEffortOverride,
  } : {};
}

export function commandRejectionMessage(reply: CommandReply): string {
  return `${reply.error?.code ?? 'conversation_command_rejected'}:${reply.error?.message ?? ''}`;
}

export function requiredSession(state: LocalAgentState): string {
  if (!state.sessionId) throw new Error('conversation_session_missing');
  return state.sessionId;
}

export function initialProfileId(
  profiles: readonly LlmProviderProfile[],
  preferred: string | undefined,
): string | null {
  return preferred ?? profiles.find((profile) => profile.enabled)?.id ?? null;
}

export function isLiveRun(run: ConversationSessionStatus['run'] | undefined) {
  return run?.status === 'running' || run?.status === 'waiting' || run?.status === 'releasing';
}
export function idleForEcho({ sessionId, projection, sessionStatuses }: LocalAgentState) {
  if (!sessionId) return true;
  if (projection?.sessionId !== sessionId || isLiveRun(projection.run)) return false;
  const observed = sessionStatuses[sessionId];
  return !observed || observed.revision < projection.revision || !isLiveRun(observed.run);
}
export function hasLiveContent(projection: SessionProjection) {
  return Boolean(projection.assistantDraft) || isLiveRun(projection.run);
}
export function shouldApplyProjection(
  current: SessionProjection | null,
  incoming: SessionProjection,
): boolean {
  if (current === incoming) return false;
  if (!current || incoming.revision > current.revision) return true;
  if (incoming.revision < current.revision) return false;
  // Reads are serialized. The producer owns all live fields, including inherited
  // permissions that can change without a fact in this Session's own journal.
  // Equality only avoids an unnecessary render; it must not whitelist updates.
  return JSON.stringify(current) !== JSON.stringify(incoming);
}

export function nextId(kind: string): string {
  const random = globalThis.crypto?.randomUUID?.()
    ?? `${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}`;
  return `${kind}:${random}`;
}

export function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}
