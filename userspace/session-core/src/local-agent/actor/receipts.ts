import type { LoopSnapshot } from '../loop.js';
import { type ConversationCommand, type NewSessionEvent, type CommandReply, COMMAND_REPLY_VERSION } from '@achbit/protocol';
import { canonicalJsonValue } from '../providerToolCodec.js';


export class CommandConfirmationFailure extends AggregateError {
  constructor(errors: unknown[], readonly interruptedResume?: { runId: string; waitingReason?: string }) {
    super(errors, 'session_command_confirmation_failed');
  }
}

export function resumedRun(before: LoopSnapshot, after: LoopSnapshot): string | undefined {
  const waiting = before.state.run;
  const resumed = after.state.run;
  return waiting?.status === 'waiting' && resumed?.status === 'running'
    && waiting.runId === resumed.runId ? waiting.runId : undefined;
}

export function matchesCommandWrite(before: LoopSnapshot, after: LoopSnapshot, command: ConversationCommand,
  events: readonly NewSessionEvent[]): boolean {
  // Only a Loop handoff needs to continue after an ambiguous commit. Settings
  // and other standalone writes publish the recovered state but keep the error.
  switch (command.type) {
    case 'session.permissions.set': {
      const { run, pendingPlan, runRuntimeSnapshots } = before.state;
      const needsReview = run?.status === 'waiting' && run.waitingReason === 'plan'
        && pendingPlan?.runId === run.runId && pendingPlan.review?.status !== 'reviewing'
        && runRuntimeSnapshots[run.runId]?.planMode !== 'manual'
        && command.patches['agent.permissions.workspaceMutation'] === 'review';
      if (!needsReview && !resumedRun(before, after)) return false;
      break;
    }
    case 'message.submit':
    case 'message.edit':
    case 'context.focus':
    case 'run.reassess':
    case 'provider.continue':
    case 'interaction.respond':
    case 'approval.respond':
    case 'plan.respond':
    case 'run.cancel':
      break;
    default:
      return false;
  }
  const revision = before.state.revision;
  if (after.state.revision !== revision + events.length) return false;
  // A normal cancellation can commit a receipt without adding any events.
  if (!events.length) return command.type === 'run.cancel' && before.state.run?.runId === command.runId
    && after.state.run?.runId === command.runId && !isTerminal(after.state.run.status);
  return matchesEventBatch(before, after, events);
}

export function matchesEventBatch(before: LoopSnapshot, after: LoopSnapshot, events: readonly NewSessionEvent[]): boolean {
  const revision = before.state.revision;
  if (!events.length || after.state.revision !== revision + events.length) return false;
  // Include the prepared runtime and its owner. Ignore only journal-assigned
  // metadata. Event payloads (including tool schemas) may have fractional numbers.
  const recorded = after.journalEvents.slice(revision).map(
    ({ schemaVersion, eventId, sequence, occurredAt, ...event }) => event,
  );
  return JSON.stringify(canonicalJsonValue(recorded)) === JSON.stringify(canonicalJsonValue(events));
}

export function asError(error: unknown): Error {
  return error instanceof Error ? error : new Error(String(error));
}

export function acceptedReply(command: ConversationCommand): Omit<CommandReply, 'revision'> {
  return {
    schemaVersion: COMMAND_REPLY_VERSION,
    commandId: command.commandId,
    sessionId: command.sessionId,
    status: 'accepted',
  };
}

export function canonicalJson(value: unknown): string {
  return JSON.stringify(sortJsonValue(value));
}

function sortJsonValue(value: unknown): unknown {
  if (typeof value === 'number') {
    if (!Number.isSafeInteger(value)) throw new TypeError('command_requires_safe_integer_numbers');
    return Object.is(value, -0) ? 0 : value;
  }
  if (Array.isArray(value)) return value.map(sortJsonValue);
  if (value && typeof value === 'object') {
    const source = value as Record<string, unknown>;
    return Object.fromEntries(
      Object.keys(source)
        .sort()
        .filter((key) => source[key] !== undefined)
        .map((key) => [key, sortJsonValue(source[key])]),
    );
  }
  return value;
}

export function isTerminal(status: string): boolean {
  return ['completed', 'failed', 'cancelled', 'indeterminate'].includes(status);
}
