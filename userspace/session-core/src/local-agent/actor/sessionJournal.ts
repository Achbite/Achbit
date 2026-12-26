import { isObservationMail } from '../observationDelivery.js';
import type {
  NewSessionEvent, SessionEvent, SessionProjection, AssistantDraftProjection, CommandJournalPort,
  ConversationCommand, CommandReply,
} from '@achbit/protocol';
import { type LoopSnapshot, loopSnapshot } from '../loop.js';
import { RunTiming } from '../runTiming.js';
import { admitSessionEvents } from '../admission.js';
import { matchesEventBatch, matchesCommandWrite, CommandConfirmationFailure, canonicalJson, resumedRun } from './receipts.js';
import { reduceSession } from '../reducer.js';


function closesAssistantDraft(
  events: readonly (NewSessionEvent | SessionEvent)[],
  runId: string,
): boolean {
  return events.some((event) => (
    'runId' in event
    && event.runId === runId
    && (
      event.type === 'narrative.committed'
      || event.type === 'provider.turn.settled'
      || event.type === 'interaction.requested'
      || event.type === 'plan.published'
      || event.type === 'tool.requested'
      || event.type === 'run.finishing'
      || event.type === 'run.settled'
      || event.type === 'message.committed' && event.payload.role === 'assistant'
    )
  ));
}

/** A single writer serializes admission, publication and ambiguous-write
 * recovery. Reads share that published revision but never trigger a mutation. */
export class SessionJournal {
  #writes = Promise.resolve();
  #snapshot?: LoopSnapshot;
  #initialEvents?: readonly SessionEvent[];
  #initialSnapshot?: Promise<LoopSnapshot>;
  #publishedPermissions?: NonNullable<SessionProjection['effectivePermissions']>;
  draft: AssistantDraftProjection | null = null;

  constructor(
    private readonly sessionId: string,
    private readonly journal: CommandJournalPort,
    private readonly timing: RunTiming,
    initialEvents: readonly SessionEvent[] | undefined,
    opening: LoopSnapshot | undefined,
    private readonly hooks: {
      observe(event: SessionEvent): Promise<void>;
      recoveryFailed(error: Error): void;
      unconfirmedCancel(command: Extract<ConversationCommand, { type: 'run.cancel' }>, revision: number): void;
    },
  ) {
    this.#initialEvents = initialEvents;
    this.#snapshot = opening;
    if (opening) timing.restore(Object.values(opening.state.runTimings));
  }

  get current(): LoopSnapshot | undefined {
    return this.#snapshot;
  }

  publishPermissions(settings: NonNullable<SessionProjection['effectivePermissions']>): void {
    this.#publishedPermissions = settings;
    if (this.#snapshot) this.#snapshot = { ...this.#snapshot, state: { ...this.#snapshot.state, publishedPermissions: settings } };
  }

  readCommand(commandId: string) {
    return this.journal.readCommand(this.sessionId, commandId);
  }

  async appendLifecycleEvents(events: readonly NewSessionEvent[]): Promise<void> {
    await this.withWrite(async () => this.appendEvents(events, await this.loadSnapshot()));
  }

  async appendEvents(events: readonly NewSessionEvent[], current: LoopSnapshot, beforeWrite?: () => void): Promise<void> {
    if (!events.length) return;
    events = this.timing.decorate(events);
    admitSessionEvents(current, events);
    beforeWrite?.();
    let writeReturned = false;
    try {
      const committed = events.length === 1
        ? [await this.journal.append(events[0]!)]
        : await this.journal.appendBatch(events);
      writeReturned = true;
      this.publishEvents(committed);
      for (const event of committed) await this.hooks.observe(event);
    } catch (error) {
      const recovered = await this.recoverFailedWrite(error);
      // A lost handoff must not strand the child or a newly resumed review.
      // Never swallow a publication/observer failure after the write returned.
      if (!writeReturned && events.some(event => event.type.startsWith('agent.task.')
        || (event.type === 'agent.message.received' && isObservationMail(event.payload))
        || (event.type === 'plan.review.requested' && event.runId === resumedRun(current, recovered)))
        && matchesEventBatch(current, recovered, events)) return;
      throw error;
    }
  }

  async commitCommand(
    command: ConversationCommand,
    events: readonly NewSessionEvent[],
    reply: Omit<CommandReply, 'revision'>,
  ): Promise<CommandReply> {
    return await this.withWrite(() => this.commitCommandWithinWrite(command, events, reply));
  }

  async commitCommandWithinWrite(
    command: ConversationCommand,
    events: readonly NewSessionEvent[],
    reply: Omit<CommandReply, 'revision'>,
  ): Promise<CommandReply> {
    const current = await this.loadSnapshot();
    events = this.timing.decorate(events);
    admitSessionEvents(current, events, { input: command, reply });
    let committed;
    try {
      committed = await this.journal.commitCommand(command, events, reply);
    } catch (error) {
      const recovered = await this.recoverFailedWrite(error);
      // Only the original mailbox turn can finish admission. A later replay
      // must not start another Loop, abort a newer run or resume a stale wait.
      if (reply.status !== 'accepted' || !matchesCommandWrite(current, recovered, command, events)) throw error;
      const lookup = () => this.journal.readCommand(this.sessionId, command.commandId);
      let stored;
      try {
        stored = await lookup();
      } catch (readError) {
        // One bounded retry of the read only. The mutation is never resent.
        try { stored = await lookup(); }
        catch (retryError) {
          if (command.type === 'run.cancel') {
            this.hooks.unconfirmedCancel(structuredClone(command), recovered.state.revision);
          }
          const runId = command.type === 'run.cancel' ? undefined : resumedRun(current, recovered);
          throw new CommandConfirmationFailure([error, readError, retryError],
            runId ? { runId, waitingReason: current.state.run?.waitingReason } : undefined);
        }
      }
      if (!stored || canonicalJson(stored.command) !== canonicalJson(command)
        || canonicalJson(stored.reply) !== canonicalJson({ ...reply, revision: recovered.state.revision })) throw error;
      return stored.reply;
    }
    try {
      this.publishEvents(committed.events);
      for (const event of committed.events) await this.hooks.observe(event);
      return committed.reply;
    } catch (error) {
      await this.recoverFailedWrite(error);
      throw error;
    }
  }

  async withWrite<T>(operation: () => Promise<T>): Promise<T> {
    const result = this.#writes.then(operation, operation);
    this.#writes = result.then(() => undefined, () => undefined);
    return await result;
  }

  private publishEvents(added: readonly SessionEvent[]): void {
    const current = this.#snapshot!;
    if (added.some((event, index) => event.sessionId !== this.sessionId
      || event.sequence !== current.state.revision + index + 1)) throw new Error('journal_publication_sequence_invalid');
    this.#snapshot = !added.length ? current : added.some(event => event.type === 'conversation.revised')
      ? loopSnapshot(this.sessionId, [...current.journalEvents, ...added])
      : { journalEvents: [...current.journalEvents, ...added], events: [...current.events, ...added],
        state: added.reduce(reduceSession, current.state) };
    this.#snapshot = { ...this.#snapshot, state: { ...this.#snapshot.state, publishedPermissions: this.#publishedPermissions } };
    this.retireCommittedDraft(added);
  }

  private retireCommittedDraft(events: readonly SessionEvent[]): void {
    if (this.draft && closesAssistantDraft(events, this.draft.runId)) this.draft = null;
  }

  async loadSnapshot(recoverAfter?: number): Promise<LoopSnapshot> {
    if (this.#snapshot) return this.#snapshot;
    this.#initialSnapshot ??= (async () => {
      const events: SessionEvent[] = [...this.#initialEvents ?? []];
      if (!this.#initialEvents) for await (const event of this.journal.read(this.sessionId)) events.push(event);
      this.#initialEvents = undefined;
      const snapshot = loopSnapshot(this.sessionId, events);
      this.timing.restore(Object.values(snapshot.state.runTimings));
      snapshot.state.publishedPermissions = this.#publishedPermissions;
      if (recoverAfter !== undefined && this.draft) {
        this.retireCommittedDraft(events.filter(event => event.sequence > recoverAfter));
      }
      return this.#snapshot = snapshot;
    })();
    return this.#initialSnapshot;
  }

  /** A failed transport can hide a successful durable commit. Recover at the
   * failed write boundary, before admitting another command, never on reads. */
  private async recoverFailedWrite(original: unknown): Promise<LoopSnapshot> {
    const revision = this.#snapshot?.state.revision ?? 0;
    this.#snapshot = undefined;
    this.#initialEvents = undefined;
    this.#initialSnapshot = undefined;
    try {
      const recovered = await this.loadSnapshot(revision);
      for (const event of recovered.journalEvents) if (event.sequence > revision) await this.hooks.observe(event);
      return recovered;
    } catch (error) {
      const failure = new AggregateError([original, error], 'session_commit_recovery_failed');
      this.hooks.recoveryFailed(failure);
      throw failure;
    }
  }
}
