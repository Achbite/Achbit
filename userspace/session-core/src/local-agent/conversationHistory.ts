import { isSessionAuthorizationScope } from '@achbit/protocol';
import type { ResourceJournalEvent, RunLifecycleEvent, SessionEvent } from '@achbit/protocol';

export function isInternalOutput(turn: { outputAudience?: string } | undefined): boolean {
  return turn?.outputAudience === 'internal';
}

/** A narrative can precede its settlement. Resolve the audience on the full
 * journal cut before applying the requested page or historical boundary. */
export function publicMessageFilter(origin: readonly SessionEvent[]) {
  const internal = new Map<string, Set<string>>();
  for (const event of origin) {
    if (event.type !== 'provider.turn.settled' || !isInternalOutput(event.payload)) continue;
    const { providerRequestId } = event.payload;
    if (!providerRequestId || !event.runId) throw new Error('provider_turn_identity_missing');
    const requests = internal.get(event.runId) ?? new Set<string>();
    requests.add(providerRequestId);
    internal.set(event.runId, requests);
  }
  return (event: SessionEvent): boolean => {
    if (event.type === 'narrative.committed') return !internal.get(event.runId)?.has(event.payload.providerRequestId);
    if (event.type !== 'message.committed') return false;
    return event.payload.role !== 'assistant' || !internal.get(event.runId!)?.has(event.payload.providerRequestId);
  };
}

/** Older project workers recorded their dispatch as a user message. The Host-owned
 * run snapshot and input reference identify it without interpreting anyone's text. */
export function activeSessionEvents(events: readonly SessionEvent[], originEvents: readonly SessionEvent[] = events): SessionEvent[] {
  const active = activeConversationEvents(events);
  const projectInputs = new Set(originEvents.flatMap(event => event.type === 'run.started'
    && event.payload.runtimeSnapshot.projectAssignment ? [event.payload.inputMessageId] : []));
  if (!projectInputs.size) return active;
  return active.map(event => event.type === 'message.committed' && event.payload.role === 'user'
    && projectInputs.has(event.payload.messageId)
    ? { ...event, payload: { ...event.payload, role: 'system' } } : event);
}

/** Journal facts remain intact. A revision excludes only the replaced conversation
 * range; session settings, directory membership and file grants retain their current values. */
export function activeConversationEvents<Event extends SessionEvent | RunLifecycleEvent | ResourceJournalEvent>(events: readonly Event[]): Event[] {
  const revisions = events.filter((event): event is Extract<Event, { type: 'conversation.revised' }> => event.type === 'conversation.revised');
  for (const event of revisions) {
    const { fromSequence, throughSequence } = event.payload;
    if (!Number.isSafeInteger(fromSequence) || fromSequence < 2
      || !Number.isSafeInteger(throughSequence) || throughSequence < fromSequence
      || throughSequence !== event.sequence - 1) throw new Error('conversation_revision_range_invalid');
  }
  const sessionGrants = events.filter((event): event is Extract<Event, { type: 'approval.resolved' }> =>
    event.type === 'approval.resolved' && event.payload.decision === 'allow' && (event.payload.authorizationScope !== undefined && isSessionAuthorizationScope(event.payload.authorizationScope)));
  const approvals = new Map(sessionGrants.map((event) => [event.payload.approvalId, event]));
  const authorities = new Map(sessionGrants.map((event) => [event.payload.authorityId, event.runId]));
  return events.filter((event) => {
    if (event.type === 'conversation.revised') return false;
    if (event.type === 'session.created' || event.type === 'session.permissions.updated'
      || event.type === 'session.collaboration.updated' || event.type === 'session.mode.updated' || event.type === 'session.model-settings.updated' || event.type === 'session.subagent-settings.updated' || event.type === 'session.workspaces.updated' || event.type === 'session.directory-index.attached'
      || event.type === 'session.directory-index.detached') return true;
    if (event.type === 'approval.requested' || event.type === 'approval.resolved') {
      const approval = approvals.get(event.payload.approvalId);
      if (approval?.runId === event.runId && approval.callId === event.callId) return true;
    }
    if (event.type === 'approval.revoked' && authorities.get(event.payload.authorityId) === event.runId) return true;
    return !revisions.some(({ payload }) => event.sequence >= payload.fromSequence && event.sequence <= payload.throughSequence);
  });
}
