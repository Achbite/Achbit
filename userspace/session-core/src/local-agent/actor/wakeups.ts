import { SessionJournal } from './sessionJournal.js';
import type { LoopSnapshot } from '../loop.js';
import { type ControlWait, inputAfter, pendingWakeups } from '../sessionWake.js';
import type { SessionEvent, JsonObject, SessionOperation, NewSessionEvent, SessionProjection } from '@achbit/protocol';
import { isTerminal } from './receipts.js';


/** Subscriptions are installed before snapshot reads. Timers and user input
 * share the journal writer so a due notification cannot be delivered twice. */
export class SessionWakeups {
  readonly #changes = new Set<() => void>();
  readonly #inputWaits = new Set<{ runId: string; timed: boolean }>();
  readonly #wakeTimers = new Map<string, ReturnType<typeof setTimeout>>();

  constructor(
    private readonly sessionId: string,
    private readonly journal: SessionJournal,
    private readonly nextId: (kind: string) => string,
    private readonly owner: {
      readonly disposed: boolean;
      readonly loopFailure?: Error;
      onFailure(error: Error): void;
      notifyActivityChanged(): void;
    },
  ) {}

  get pending(): boolean {
    return this.#wakeTimers.size > 0 || this.#inputWaits.size > 0;
  }

  waitsFor(runId: string) {
    return [...this.#inputWaits].filter(wait => wait.runId === runId);
  }

  clearTimers(): void {
    for (const timer of this.#wakeTimers.values()) clearTimeout(timer);
    this.#wakeTimers.clear();
  }

  notify(): void {
    for (const wake of this.#changes) wake();
  }

  async waitForInput(runId: string, signal?: AbortSignal, timeoutSeconds?: number,
    done?: (snapshot: LoopSnapshot) => boolean, acceptedWait?: ControlWait,
    projectInput?: (events: readonly SessionEvent[]) => Promise<boolean>): Promise<JsonObject> {
    const initial = await this.journal.loadSnapshot();
    const composition = initial.events.findLast(event => event.type === 'context.composed'
      && event.runId === runId && event.payload.purpose === 'agent');
    const boundary = acceptedWait?.afterSequence ?? (composition?.type === 'context.composed'
      ? composition.payload.modelView?.throughSequence ?? composition.sequence : initial.state.revision);
    const deadline = acceptedWait?.deadline ?? (timeoutSeconds === undefined ? Infinity : Date.now() + timeoutSeconds * 1000);
    const waiting = { runId, timed: Number.isFinite(deadline) };
    this.#inputWaits.add(waiting);
    this.owner.notifyActivityChanged();
    try {
      for (;;) {
        signal?.throwIfAborted();
        // Subscribe before reading the published snapshot to avoid losing an arriving input.
        let wake!: () => void;
        const changed = new Promise<void>(resolve => { wake = resolve; });
        this.#changes.add(wake);
        signal?.addEventListener('abort', wake, { once: true });
        let timer: ReturnType<typeof setTimeout> | undefined;
        try {
          // A restored or delayed timer may not have run yet. Publish already-due
          // inputs before deciding this wait expired, using the same clock boundary.
          const { snapshot, now } = await this.journal.withWrite(async () => {
            const now = Date.now();
            return { snapshot: await this.triggerDueWakeups(runId, now), now };
          });
          if (this.owner.disposed) throw new Error('session_actor_disposed');
          if (this.owner.loopFailure) throw this.owner.loopFailure;
          if (snapshot.state.run?.runId !== runId || isTerminal(snapshot.state.run.status)) return {};
          // A request can observe queued facts during tool-view preparation without
          // consuming their input. The journal watermark is not a consumption cursor.
          if (snapshot.state.queuedInputs.some(input => input.runId === runId && input.status === 'queued')
            || (projectInput ? await projectInput(snapshot.events) : inputAfter(snapshot.events, runId, boundary))
            || done?.(snapshot)) return {};
          if (now >= deadline) return { timedOut: true };
          if (Number.isFinite(deadline)) timer = setTimeout(wake, Math.min(2_147_483_647, Math.max(0, deadline - Date.now())));
          await changed;
        } finally {
          if (timer !== undefined) clearTimeout(timer);
          this.#changes.delete(wake);
          signal?.removeEventListener('abort', wake);
        }
      }
    } finally {
      this.#inputWaits.delete(waiting);
      this.owner.notifyActivityChanged();
    }
  }

  async sessionOperation(runId: string, operation: SessionOperation, signal: AbortSignal): Promise<JsonObject> {
    if (operation.action === 'describe') return { operations: [
      { action: 'schedule', arguments: { afterSeconds: 'positive number', text: 'review or follow-up task' }, description: 'Schedule one follow-up in this task. Earlier messages do not cancel it. Task completion cancels remaining schedules.' },
      { action: 'cancelSchedule', arguments: { scheduleId: 'schedule reference' } },
      { action: 'wait', arguments: { timeoutSeconds: 'optional positive number' }, description: 'Pause until a message, child result, scheduled follow-up or user input arrives. Optional timeout only bounds this wait.' },
    ] };
    // The Loop commits this known response before subscribing to future input.
    if (operation.action === 'wait') return {};
    return this.journal.withWrite(async () => {
      signal.throwIfAborted();
      const snapshot = await this.journal.loadSnapshot();
      if (snapshot.state.run?.runId !== runId || snapshot.state.run.status !== 'running') throw new Error('session_run_not_active');
      if (operation.action === 'schedule') {
        const scheduleId = this.nextId('schedule');
        await this.journal.appendEvents([{ type: 'wake.scheduled', sessionId: this.sessionId, runId,
          payload: { scheduleId, dueAt: Date.now() + Math.ceil(operation.afterSeconds * 1000), text: operation.text } }], snapshot);
        return { scheduleId };
      }
      if (!pendingWakeups(snapshot.events, runId).has(operation.scheduleId)) throw new Error('schedule_not_pending');
      await this.journal.appendEvents([{ type: 'wake.cancelled', sessionId: this.sessionId, runId, payload: { scheduleId: operation.scheduleId } }], snapshot);
      return { scheduleId: operation.scheduleId, cancelled: true };
    });
  }

  restoreWakeTimers(snapshot: LoopSnapshot): void {
    const runId = snapshot.state.run?.runId;
    const pending = runId ? pendingWakeups(snapshot.events, runId) : new Map();
    for (const [id, timer] of this.#wakeTimers) if (!pending.has(id) || this.owner.disposed) {
      clearTimeout(timer); this.#wakeTimers.delete(id);
    }
    if (this.owner.disposed || !runId) return;
    for (const [id, event] of pending) {
      if (this.#wakeTimers.has(id)) continue;
      this.#wakeTimers.set(id, setTimeout(() => {
        this.#wakeTimers.delete(id);
        void this.journal.withWrite(async () => {
          const current = await this.triggerDueWakeups(runId, Date.now());
          this.restoreWakeTimers(current);
        }).catch(error => { this.owner.onFailure(error); this.owner.notifyActivityChanged(); this.notify(); });
      }, Math.max(0, event.payload.dueAt - Date.now())));
    }
  }

  /** Called under the Actor write lease by both timers and input waits. */
  private async triggerDueWakeups(runId: string, now: number): Promise<LoopSnapshot> {
    const snapshot = await this.journal.loadSnapshot();
    if (this.owner.disposed || snapshot.state.run?.runId !== runId || isTerminal(snapshot.state.run.status)) return snapshot;
    const due: NewSessionEvent[] = [...pendingWakeups(snapshot.events, runId).values()]
      .filter(event => event.payload.dueAt <= now)
      .map(event => ({ type: 'wake.triggered', sessionId: this.sessionId, runId,
        payload: { scheduleId: event.payload.scheduleId, text: event.payload.text } }));
    if (!due.length) return snapshot;
    await this.journal.appendEvents(due, snapshot);
    return this.journal.loadSnapshot();
  }

  async waitForChange(revision: number, signal?: AbortSignal, permissions?: NonNullable<SessionProjection['effectivePermissions']>): Promise<void> {
    signal?.throwIfAborted();
    let wake!: () => void;
    const changed = new Promise<void>(resolve => { wake = resolve; });
    this.#changes.add(wake);
    signal?.addEventListener('abort', wake, { once: true });
    try {
      // Subscribe before the read so a settlement between the two cannot be missed.
      const current = await this.journal.loadSnapshot();
      if (current.state.revision !== revision || permissions && current.state.publishedPermissions !== permissions
        || this.owner.loopFailure || this.owner.disposed) return;
      await changed;
      signal?.throwIfAborted();
    } finally { this.#changes.delete(wake); signal?.removeEventListener('abort', wake); }
  }
}
