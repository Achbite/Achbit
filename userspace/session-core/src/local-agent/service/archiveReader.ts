import { type ApprovalStateProbe, detachedApproval, projectDetachedApproval } from '../approvalRecovery.js';
import { type RunLifecycleState, emptyRunLifecycle, reduceRunLifecycle } from '../runLifecycle.js';
import type {
  SessionResourceProjection, CommandJournalPort, SessionProjection, ConversationSessionStatus,
  RunLifecycleCursor, RunLifecycleRead,
} from '@achbit/protocol';
import type { SessionObservationSink } from '../observation.js';
import { projectSessionResources } from '../resourceProjection.js';
import {
  projectResourceTool, type ArchivedReadingFacts, projectSessionHistory, type TranscriptTurn,
  projectTranscriptTurn, transcriptPageAt,
} from '../reducer.js';
import { deserialize, serialize } from 'node:v8';
import { readSessionEvents } from '../conversationRead.js';
import { activeConversationEvents } from '../conversationHistory.js';


type StatusState = { revision: number; lifecycle: RunLifecycleState };

// Retain only public projections for switching between two recently viewed sessions.
const historyLimit = 2;
const historyIdleMs = 30_000;

/** Owns all reusable reads of persisted history. Live snapshots and family
 * aggregation stay with the service so they always see the current actors. */
export class ArchiveReader {
  readonly #statusStates = new Map<string, StatusState>();
  readonly #historyReads = new Map<string, { version: string | undefined; result: Promise<Buffer> }>();
  readonly #historyViews = new Map<string, { version: string; data: Buffer; dependent: boolean; timer: NodeJS.Timeout }>();
  // Retain the current split turn and its most recent neighbor for cross-page reads.
  #transcriptTurns: Array<{ sessionId: string; tip: string; start: number; end: number; revision: number; data: Buffer }> = [];
  readonly #resourceReads = new Map<string, Promise<SessionResourceProjection>>();
  // Requests begun before a removal can still answer their original callers,
  // but cannot populate a cache or serve a second request after ID reuse.
  #archiveGeneration = 0;

  readonly approvalState?: ApprovalStateProbe;

  constructor(
    private readonly journal: CommandJournalPort,
    private readonly lifetime: AbortSignal,
    private readonly observation?: SessionObservationSink,
    approvalState?: ApprovalStateProbe,
  ) {
    // A transient Host failure must not hide the original request or freeze a stale decision in the cache.
    // Command admission always uses the unwrapped probe.
    if (approvalState) this.approvalState = async request => {
      try { return await approvalState(request); }
      catch (error) {
        this.invalidate(request.sessionId);
        try { this.observation?.failed(request.sessionId, error); } catch { /* Keep history readable. */ }
        return 'blocked';
      }
    };
  }

  invalidate(id: string): void {
    this.#archiveGeneration++;
    this.#statusStates.delete(id);
    this.#historyReads.delete(id);
    this.dropHistory(id);
    this.forgetTranscriptTurns(id);
  }

  disposeHistory(): void {
    this.#historyReads.clear();
    if (this.#transcriptTurns.length) {
      this.#transcriptTurns = [];
      this.reportReadingCacheUsage();
    }
    for (const id of this.#historyViews.keys()) this.dropHistory(id);
  }

  clearStatuses(): void {
    this.#statusStates.clear();
  }

  async resourceSnapshot(sessionId: string, recordIds: readonly string[] = []): Promise<SessionResourceProjection> {
    const key = JSON.stringify([this.#archiveGeneration, sessionId, recordIds]);
    let pending = this.#resourceReads.get(key);
    if (!pending) {
      pending = (async () => {
        const read = await this.journal.readResources(sessionId, recordIds);
        if (read.sessionId !== sessionId) throw new Error('session_event_identity_mismatch');
        return projectSessionResources(read, recordIds, projectResourceTool);
      })();
      this.#resourceReads.set(key, pending);
    }
    // Share overlapping previews only; later reads must see fresh facts/errors.
    try { return structuredClone(await pending); }
    finally { if (this.#resourceReads.get(key) === pending) this.#resourceReads.delete(key); }
  }

  async snapshot(sessionId: string): Promise<{ projection: SessionProjection; reading?: ArchivedReadingFacts }> {
    const version = await this.journal.historyVersion?.();
    const cached = this.#historyViews.get(sessionId);
    if (cached && cached.version === version) {
      this.#historyViews.delete(sessionId);
      this.#historyViews.set(sessionId, cached);
      cached.timer.refresh();
      return deserialize(cached.data);
    }
    if (cached) this.dropHistory(sessionId);

    let pending = this.#historyReads.get(sessionId);
    if (!pending || pending.version !== version) {
      const result = readSessionEvents(this.journal, sessionId, true).then(async events => {
        const reading: ArchivedReadingFacts = { measurement: null, shellCompletions: new Map() };
        let detached;
        const projection = projectSessionHistory(sessionId, events, reading, state => {
          detached = detachedApproval(state, events, this.approvalState);
        });
        if (detached) projectDetachedApproval(projection.run, await detached);
        // Each reader decodes its own view. The cache can retain the very same private bytes.
        const data = serialize({ projection, reading });
        // A commit during replay must never bind an older projection to a newer
        // version. Ignore a read that another version or disposal superseded.
        if (version !== undefined && await this.journal.historyVersion?.() === version
          && this.#historyReads.get(sessionId)?.result === result && !this.lifetime.aborted) {
          this.rememberHistory(sessionId, version, data, !!projection.agentContext);
        }
        return data;
      });
      pending = { version, result };
      this.#historyReads.set(sessionId, pending);
    }
    try {
      return deserialize(await pending.result);
    } finally {
      if (this.#historyReads.get(sessionId) === pending) this.#historyReads.delete(sessionId);
    }
  }

  private rememberHistory(id: string, version: string, data: Buffer, dependent: boolean): void {
    this.dropHistory(id);
    if (this.#historyViews.size >= historyLimit) {
      // A child read in the output rail may replace another child, but must preserve retained roots.
      const oldestFirst = [...this.#historyViews];
      const victim = oldestFirst.find(([, entry]) => entry.dependent) ?? (dependent ? undefined : oldestFirst[0]);
      if (!victim) return;
      this.dropHistory(victim[0]);
    }
    const timer = setTimeout(() => this.dropHistory(id), historyIdleMs);
    timer.unref();
    this.#historyViews.set(id, { version, data, dependent, timer });
    this.reportReadingCacheUsage();
  }

  private dropHistory(id: string): void {
    const cached = this.#historyViews.get(id);
    if (cached) {
      clearTimeout(cached.timer);
      this.#historyViews.delete(id);
      this.reportReadingCacheUsage();
    }
  }

  private forgetTranscriptTurns(sessionId: string, keepTip?: string): void {
    const retained = this.#transcriptTurns.filter(turn => turn.sessionId !== sessionId || turn.tip === keepTip);
    if (retained.length === this.#transcriptTurns.length) return;
    this.#transcriptTurns = retained;
    this.reportReadingCacheUsage();
  }

  private reportReadingCacheUsage(): void {
    if (!this.observation?.readingCacheChanged) return;
    let snapshotBytes = 0;
    for (const { data } of this.#historyViews.values()) snapshotBytes += data.byteLength;
    const transcriptBytes = this.#transcriptTurns.reduce((sum, turn) => sum + turn.data.byteLength, 0);
    try {
      this.observation.readingCacheChanged({
        snapshotEntries: this.#historyViews.size, snapshotBytes,
        transcriptTurns: this.#transcriptTurns.length, transcriptBytes, totalBytes: snapshotBytes + transcriptBytes,
      });
    } catch { /* A runtime log cannot change the result of a reading request. */ }
  }

  async transcriptPage(query: { sessionId: string; around?: number }) {
    const generation = this.#archiveGeneration;
    const saved = this.#transcriptTurns.find(t => {
      const anchor = query.around ?? t.revision;
      return t.sessionId === query.sessionId && anchor >= t.start && anchor <= t.end;
    });
    // One journal read checks its transaction's tip and supplies new facts on a change.
    const facts = await this.journal.readTranscriptFacts(query.sessionId, query.around, saved?.tip);
    let turn: TranscriptTurn;
    if (facts) {
      let detached;
      turn = projectTranscriptTurn(query.sessionId, facts, state => {
        detached = detachedApproval(state, facts.events, this.approvalState);
      });
      if (turn.current && detached) projectDetachedApproval(turn.current.run, await detached);
    } else if (saved) turn = deserialize(saved.data) as TranscriptTurn;
    else throw new Error('conversation_transcript_cut_missing');
    const transcript = transcriptPageAt(turn, query.around);
    if (facts && generation === this.#archiveGeneration && !this.lifetime.aborted) {
      this.forgetTranscriptTurns(facts.sessionId, facts.tip);
      if (transcript.start !== facts.start || transcript.end !== facts.end) {
        const neighbor = this.#transcriptTurns.find(t => t.sessionId !== facts.sessionId || t.start !== facts.start);
        const entry = { sessionId: facts.sessionId, tip: facts.tip, start: facts.start, end: facts.end,
          revision: facts.revision, data: serialize(turn) };
        this.#transcriptTurns = neighbor ? [entry, neighbor] : [entry];
        this.reportReadingCacheUsage();
      }
    } else if (saved && this.#transcriptTurns.includes(saved)) {
      this.#transcriptTurns = [saved, ...this.#transcriptTurns.filter(t => t !== saved)];
    }
    return transcript;
  }

  async statuses(sessionIds: readonly string[]): Promise<ConversationSessionStatus[]> {
    const statuses: ConversationSessionStatus[] = [];
    for (let start = 0; start < sessionIds.length; start += 256) {
      const ids = sessionIds.slice(start, start + 256);
      const states = await this.lifecycleStates(ids);
      states.forEach(({ revision, lifecycle }, i) => statuses.push({
        sessionId: ids[i], revision, run: lifecycle.run ? { ...lifecycle.run } : null,
      }));
    }
    return statuses;
  }

  private async fetchLifecycles(cursors: RunLifecycleCursor[]): Promise<RunLifecycleRead[]> {
    const batch = await this.journal.readRunLifecycles?.(cursors);
    if (batch !== undefined) {
      if (!Array.isArray(batch) || batch.length !== cursors.length
        || batch.some((read, i) => !read || read.sessionId !== cursors[i].sessionId)) throw new Error('session_event_identity_mismatch');
      return batch;
    }
    const reads: RunLifecycleRead[] = [];
    for (let start = 0; start < cursors.length; start += 16) {
      reads.push(...await Promise.all(cursors.slice(start, start + 16).map(({ sessionId, after }) =>
        this.journal.readRunLifecycle(sessionId, after))));
    }
    return reads;
  }

  private async lifecycleStates(ids: readonly string[]): Promise<StatusState[]> {
    const generation = this.#archiveGeneration;
    const previous = ids.map(id => this.#statusStates.get(id));
    const reads = await this.fetchLifecycles(ids.map((sessionId, i) => ({ sessionId, after: previous[i]?.revision ?? 0 })));
    const edited: number[] = [];
    for (let i = 0; i < reads.length; i++) {
      if (previous[i] && reads[i].events.some(event => event.type === 'conversation.revised')) edited.push(i);
    }
    if (edited.length) {
      const restored = await this.fetchLifecycles(edited.map(i => ({ sessionId: ids[i], after: 0 })));
      edited.forEach((i, k) => { reads[i] = restored[k]; previous[i] = undefined; });
    }
    return reads.map((read, i) => this.applyLifecycle(ids[i], previous[i], read, generation));
  }

  async readRunLifecycle(sessionId: string): Promise<StatusState> {
    return (await this.lifecycleStates([sessionId]))[0];
  }

  private applyLifecycle(sessionId: string, previous: StatusState | undefined, read: RunLifecycleRead, generation: number): StatusState {
    // Return the requesting caller's snapshot even if a later concurrent read is already cached.
    let lifecycle = previous?.lifecycle ?? emptyRunLifecycle();
    if (read.sessionId !== sessionId) throw new Error('session_event_identity_mismatch');
    for (const event of activeConversationEvents(read.events)) {
      if (event.sessionId !== sessionId) throw new Error('session_event_identity_mismatch');
      lifecycle = reduceRunLifecycle(lifecycle, event);
    }
    const state = { revision: read.revision, lifecycle };
    if (state.revision === 0) throw new Error('session_not_found');
    if (generation === this.#archiveGeneration && !this.lifetime.aborted
      && state.revision >= (this.#statusStates.get(sessionId)?.revision ?? 0)) {
      this.#statusStates.set(sessionId, state);
    }
    return state;
  }
}
