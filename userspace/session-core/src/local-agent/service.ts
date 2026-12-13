import { ownOverview } from './transcriptOverview.js';
import { deserialize, serialize } from 'node:v8';
import type { SessionObservationSink } from './observation.js';
import { decodeAgentRecipe, decodeAgentSettings } from '@achbit/protocol';
import { agentPresets } from './agentConfiguration.js';
import { capacityInputId, type CapacityReservation } from './agentCapacity.js';
import { reduceAgentLifecycle } from './agentLifecycle.js';
import { AgentManager, type AgentManagementSnapshot } from './agentManager.js';
import { admitSessionEvents } from './admission.js';
import { loopSnapshot } from './loop.js';
import type {
  AgentHostPort,
  SessionCreationInput,
  CommandJournalPort,
  CommandReply,
  ContextCompositionProjection,
  ConversationCommand,
  ConversationPort,
  ConversationReadResult,
  ConversationSessionStatus,
  SessionProjection,
  SessionResourceProjection,
  RunLifecycleCursor,
  RunLifecycleRead,
  PendingAgentDecision,
  WorkspaceBindingDisplay,
} from '@achbit/protocol';
import { SessionActor, humanApprovalRoutes, recoveredOpening } from './actor.js';
import type { AgentComposition, SessionCapabilities } from './plugins.js';
import { decodeConversationReadQuery, readConversation, readSessionEvents } from './conversationRead.js';
import { combineTokenUsage, projectSession, projectSessionHistory, projectResourceTool, projectTranscriptTurn, transcriptPageAt, type TranscriptTurn, type ArchivedReadingFacts, providerUsageFromEvents, recoverSession } from './reducer.js';
import { projectSessionResources } from './resourceProjection.js';
import { activeConversationEvents } from './conversationHistory.js';
import { requiresReadingProjection, selectReadingWindow } from './readingWindow.js';
import { emptyRunLifecycle, reduceRunLifecycle, type RunLifecycleState } from './runLifecycle.js';
import { SessionConfigurationRegistry, type ProductEnvironmentInstructions } from './sessionConfiguration.js';
import type { InstructionContribution } from './skillPlugins.js';
import { AgentLoopRegistry } from './loopRegistry.js';
import { LoopFailure } from './loopFailure.js';
import { recipeForMode } from './sessionMode.js';
import type { SessionMode } from '@achbit/protocol';

function isMissingSession(error: unknown): boolean {
  // HTTP Journal errors carry a code separate from their localized message.
  return (error instanceof LoopFailure ? error.code : error instanceof Error ? error.message.split(':', 1)[0] : null)
    === 'session_not_found';
}

export interface SessionCompositionFactory {
  create(input: {
    sessionId: string;
    workspaceBindings: readonly WorkspaceBindingDisplay[];
    promptContributions: readonly InstructionContribution[];
    environmentInstructions?: ProductEnvironmentInstructions;
    codingTools: boolean;
  }): Promise<{
    composition: AgentComposition;
  }>;
}

/** Complete Host-facing surface; a service implementation is selected only at startup. */
export interface SessionServicePort extends ConversationPort {
  /** Optional: replacement services must explicitly opt in before a Host advertises this view. */
  readonly readingWindowVersion?: 1;
  createSession: SessionService['createSession'];
  submitProject?: SessionService['submitProject'];
  recoverProjectRun?: SessionService['recoverProjectRun'];
  deleteSession: SessionService['deleteSession'];
  snapshot: SessionService['snapshot'];
  desktopSnapshot?: SessionService['desktopSnapshot'];
  statuses: SessionService['statuses'];
  activity: SessionService['activity'];
  contextComposition: SessionService['contextComposition'];
  read: SessionService['read'];
  dispose(cancelActiveRuns?: boolean): Promise<void>;
}

export type SessionServiceFactory = (input: {
  journal: CommandJournalPort;
  compositions: SessionCompositionFactory;
  agentHost?: AgentHostPort;
  configurations?: SessionConfigurationRegistry;
  loops?: AgentLoopRegistry;
  observation?: SessionObservationSink;
}) => Promise<SessionServicePort>;

export const createSessionService: SessionServiceFactory = async ({ journal, compositions, agentHost, configurations, loops, observation }) => (
  new SessionService(journal, compositions, agentHost, configurations, loops, observation)
);

export class SessionDeletionError extends AggregateError {
  readonly details: { deletedSessionIds: string[]; remainingSessionIds: string[] };
  constructor(error: unknown, deletedSessionIds: readonly string[], remainingSessionIds: readonly string[]) {
    super([error], `session_delete_partial:${error instanceof Error ? error.message : String(error)}`);
    this.details = { deletedSessionIds: [...deletedSessionIds], remainingSessionIds: [...remainingSessionIds] };
  }
}

type StatusState = { revision: number; lifecycle: RunLifecycleState };

// Retain only public projections for switching between two recently viewed sessions.
const historyLimit = 2;
const historyIdleMs = 30_000;

export class SessionService implements ConversationPort {
  readonly readingWindowVersion = 1;
  readonly #actors = new Map<string, Promise<SessionActor>>();
  readonly #coldStops = new Map<string, Promise<void>>();
  readonly #openingActors = new Set<string>();
  readonly #actorUsers = new Map<string, number>();
  readonly #retirements = new Map<string, Promise<void>>();
  readonly #idleTimers = new Map<string, ReturnType<typeof setTimeout>>();
  readonly #statusStates = new Map<string, StatusState>();
  readonly #historyReads = new Map<string, { version: string | undefined; result: Promise<Buffer> }>();
  readonly #historyViews = new Map<string, { version: string; data: Buffer; dependent: boolean; timer: NodeJS.Timeout }>();
  // Retain the current split turn and its most recent neighbor for cross-page reads.
  #transcriptTurns: Array<{ sessionId: string; tip: string; start: number; end: number; revision: number; data: Buffer }> = [];
  readonly #resourceReads = new Map<string, Promise<SessionResourceProjection>>();
  readonly #deletingSessionIds = new Set<string>();
  readonly #submissions = new Map<string, Set<Promise<CommandReply>>>();
  readonly #lifetime = new AbortController();
  #disposeTask?: Promise<void>;
  readonly #agents?: AgentManager;

  constructor(
    readonly journal: CommandJournalPort,
    readonly compositions: SessionCompositionFactory,
    readonly agentHost?: AgentHostPort,
    readonly configurations = new SessionConfigurationRegistry(),
    readonly loops = new AgentLoopRegistry(),
    readonly observation?: SessionObservationSink,
  ) {
    if (agentHost) this.#agents = new AgentManager(agentHost, {
      withActor: (id, operation, purpose) => purpose === 'stop'
        ? this.withStopActor(id, operation) : this.withActor(id, operation),
      read: id => this.agentManagement(id),
      readCapacityStart: reservation => this.readCapacityStart(reservation),
    }, configurations, loops);
  }

  async createSession(input: SessionCreationInput): Promise<SessionProjection> {
    this.assertOpen();
    // Children inherit the assigning run, never a default changed by an unrelated conversation.
    if (input.agentContext && !input.subagentSettings) throw new Error('agent_settings_missing');
    const selected = input.subagentSettings ?? await this.agentHost?.settings();
    if (selected !== undefined) {
      const settings = decodeAgentSettings(selected);
      agentPresets(settings);
      input = { ...input, subagentSettings: settings };
    }
    if (input.recipe) {
      const recipe = decodeAgentRecipe(input.recipe);
      if (input.profileId && recipe.profileId && input.profileId !== recipe.profileId) throw new Error('agent_recipe_model_conflict');
      this.configurations.productInstructions(recipe);
      if (recipe.configuration) this.configurations.resolve(recipe.configuration, {}, true);
      if (recipe.runner) this.loops.validate(recipe.runner);
      if (input.agentContext?.configuration && recipe.configuration
        && JSON.stringify(input.agentContext.configuration) !== JSON.stringify(recipe.configuration)) throw new Error('session_configuration_owner_conflict');
      input = { ...input, recipe, profileId: input.profileId ?? recipe.profileId };
    }
    admitSessionEvents(loopSnapshot(input.sessionId, []), [{
      type: 'session.created', sessionId: input.sessionId,
      payload: { displayTitle: input.displayTitle, workspaceBindings: input.workspaceBindings,
        ...(input.subagentSettings ? { subagentSettings: input.subagentSettings } : {}),
        ...(input.recipe ? { recipe: input.recipe } : {}),
        ...(input.agentContext ? { agentContext: input.agentContext } : {}),
        ...(input.profileId ? { profileId: input.profileId } : {}) },
    }]);
    if (input.branch && input.agentContext) throw new Error('branch_invalid');
    await this.journal.createSession({
      sessionId: input.sessionId,
      ...(input.branch ? {branch: input.branch} : {}),
      displayTitle: input.displayTitle,
      ...(input.subagentSettings ? { subagentSettings: input.subagentSettings } : {}),
      ...(input.recipe ? { recipe: input.recipe } : {}),
      workspaceBindings: input.workspaceBindings.map((binding) => ({ ...binding })),
      ...(input.agentContext ? { agentContext: structuredClone(input.agentContext) } : {}),
      ...(input.profileId ? { profileId: input.profileId } : {}),
    });
    try {
      return await this.withActor(input.sessionId, actor => actor.snapshot(), false);
    } catch (error) {
      try {
        await this.deleteSession(input.sessionId, { unstartedOnly: true });
      } catch (cleanupError) {
        throw new AggregateError([error, cleanupError],
          `session_creation_rollback_failed:${error instanceof Error ? error.message : String(error)}; cleanup=${cleanupError instanceof Error ? cleanupError.message : String(cleanupError)}`);
      }
      throw error;
    }
  }

  async deleteSession(sessionId: string, options?: { unstartedOnly?: boolean; trackCleanup?: boolean; inactivePreview?: string }): Promise<{ deletedSessionIds: string[] }> {
    this.assertOpen();
    if (options?.inactivePreview !== undefined && (!options.trackCleanup || options.unstartedOnly || !options.inactivePreview)) {
      throw new Error('session_delete_options_invalid');
    }
    if (this.#deletingSessionIds.has(sessionId)) throw new Error('session_delete_in_progress');
    const claimed = new Set<string>([sessionId]);
    this.#deletingSessionIds.add(sessionId);
    const releaseOwners: (() => void)[] = [];
    const blockedOwners = new Set<string>();
    const deletedSessionIds: string[] = [];
    const deletionOrder: string[] = [];
    const readStored = async (id: string, required: boolean): Promise<SessionProjection | undefined> => {
      let events;
      try { events = await readSessionEvents(this.journal, id); }
      catch (error) {
        if (!required && isMissingSession(error)) return;
        throw error;
      }
      return projectSession(recoverSession(id, events));
    };
    try {
      const prepare = async () => {
        if (options?.trackCleanup) {
          if (!this.journal.prepareFamilyDeletion) throw new Error('session_delete_cleanup_unsupported');
          return this.journal.prepareFamilyDeletion(sessionId, deletionOrder, options.inactivePreview);
        }
        await this.journal.assertSessionsDeletable(deletionOrder);
        return [];
      };
      if (options?.unstartedOnly) {
        await Promise.allSettled(this.#submissions.get(sessionId) ?? []);
        const events = await readSessionEvents(this.journal, sessionId);
        if (events.some(event => event.type === 'run.started'
          || event.type.startsWith('agent.task.') || event.type === 'agent.closed')) {
          throw new Error('session_rollback_already_started');
        }
        deletionOrder.push(sessionId);
        if ((await prepare()).length) throw new Error('session_rollback_already_started');
      } else {
        const visited = new Set<string>();
        const visit = async (id: string, parentId?: string, expectedOwner?: string): Promise<void> => {
          if (visited.has(id)) return;
          const projection = await readStored(id, !parentId);
          // A failed creation can leave a task fact without ever creating a child Session.
          if (!projection) return;
          const ownerId = projection.agentContext?.ownerSessionId ?? id;
          if (parentId && (projection.agentContext?.parentSessionId !== parentId || ownerId !== expectedOwner)) return;
          if (!blockedOwners.has(ownerId) && this.#agents) {
            releaseOwners.push(await this.#agents.blockOwner(ownerId));
            blockedOwners.add(ownerId);
            // Admission may have committed another child while we waited for the owner.
            return visit(id, parentId, expectedOwner);
          }
          visited.add(id);
          if (!claimed.has(id)) {
            if (this.#deletingSessionIds.has(id)) throw new Error('session_delete_in_progress');
            this.#deletingSessionIds.add(id);
            claimed.add(id);
          }
          // An explicit retry can keep its command pending until cleanup finishes. Refuse it
          // now rather than waiting for that retry and then deleting underneath its caller.
          if (this.#submissions.has(id)) await this.assertDeletableRun(projection);
          const children = new Set((projection.agentChildren ?? []).map(child => child.agentSessionId));
          for (const childId of children) await visit(childId, id, ownerId);
          deletionOrder.push(id);
        };
        await visit(sessionId);
        for (;;) {
          await Promise.allSettled(deletionOrder.flatMap(id => [...(this.#submissions.get(id) ?? [])]));
          for (const id of deletionOrder) await this.assertDeletableRun((await readStored(id, true))!);
          const extra = await prepare();
          if (!extra.length) break;
          if (!extra.some(id => !visited.has(id))) throw new Error('session_delete_check_invalid');
          // The requested root is always removed last, including when it owns another independent tree.
          deletionOrder.pop();
          for (const id of extra) await visit(id);
          deletionOrder.push(sessionId);
        }
      }
      for (const id of deletionOrder) {
        const actorPromise = this.#actors.get(id);
        if (actorPromise) {
          let actor: SessionActor | undefined;
          try { actor = await actorPromise; }
          catch (error) {
            if (this.#actors.get(id) === actorPromise) this.#actors.delete(id);
            if (isActorOpenRollbackFailure(error)) throw error;
          }
          if (actor) {
            await actor.dispose();
            if (this.#actors.get(id) === actorPromise) this.#actors.delete(id);
          }
        }
        this.assertOpen();
        await this.journal.deleteSession(id);
        this.#statusStates.delete(id);
        this.dropHistory(id);
        this.forgetTranscriptTurns(id);
        deletedSessionIds.push(id);
      }
      return { deletedSessionIds };
    } catch (error) {
      if (!deletedSessionIds.length) throw error;
      const remainingSessionIds = deletionOrder.filter(id => !deletedSessionIds.includes(id));
      throw new SessionDeletionError(error, deletedSessionIds, remainingSessionIds);
    } finally {
      for (const release of releaseOwners.reverse()) release();
      for (const id of claimed) this.#deletingSessionIds.delete(id);
    }
  }

  private async assertDeletableRun({ sessionId, run }: SessionProjection): Promise<void> {
    if (!run || !['running', 'waiting', 'releasing', 'releaseFailed'].includes(run.status)) return;
    // Opening an Actor would recover the archived run. Inspect only work already owned by this service.
    if (!this.#openingActors.has(sessionId) && !this.#coldStops.has(sessionId)) {
      const actor = await this.#actors.get(sessionId);
      if (!actor || !await actor.hasActiveWork()) return;
    }
    throw new Error(`session_delete_active_run:${sessionId}`);
  }

  async recoverProjectRun(sessionId: string, runId: string): Promise<void> {
    const state = await this.agentManagement(sessionId);
    if (state.run?.runId !== runId || !['running', 'waiting', 'releasing', 'releaseFailed'].includes(state.run.status)) return;
    // The ordinary actor recovery gate owns decisions about replaying an interrupted provider or tool.
    await this.withActor(sessionId, async () => undefined);
  }

  async submitProject(command: Extract<ConversationCommand, { type: 'message.submit' }>, runId: string, dutyReadOnly: boolean, requiresPlanner = false, projectOpinion = false, workspaceBindings?: readonly WorkspaceBindingDisplay[]): Promise<CommandReply> {
    return this.withActor(command.sessionId, actor => this.submitWhileOpen(command.sessionId,
      () => actor.submitProject(command, runId, dutyReadOnly, requiresPlanner, projectOpinion, workspaceBindings)));
  }

  private async submitWhileOpen(sessionId: string, submit: () => Promise<CommandReply>): Promise<CommandReply> {
    if (this.#deletingSessionIds.has(sessionId)) throw new Error('session_delete_in_progress');
    const pending = submit();
    let submissions = this.#submissions.get(sessionId);
    if (!submissions) {
      submissions = new Set();
      this.#submissions.set(sessionId, submissions);
    }
    submissions.add(pending);
    try { return await pending; }
    finally {
      submissions.delete(pending);
      if (!submissions.size) this.#submissions.delete(sessionId);
    }
  }

  async submit(command: ConversationCommand): Promise<CommandReply> {
    if (this.#deletingSessionIds.has(command.sessionId)) throw new Error('session_delete_in_progress');
    const submit = async (actor: SessionActor) => {
      this.assertOpen();
      const projection = await actor.agentSnapshot();
      if (projection.agentContext && ['message.submit', 'message.edit', 'context.focus', 'session.model-settings.set', 'session.subagent-settings.set', 'session.mode.set', 'session.collaboration.set', 'run.host.rebind', 'provider.continue'].includes(command.type)) {
        throw new Error('agent_session_requires_managed_task');
      }
      return this.submitWhileOpen(command.sessionId, () => actor.submit(command));
    };
    return command.type === 'run.cancel'
      ? this.withStopActor(command.sessionId, submit)
      : this.withActor(command.sessionId, submit);
  }

  /** Same-process operator API; control calls and conversation commands cannot install code. */
  async replaceCapabilities(sessionId: string, implementation: SessionCapabilities): Promise<void> {
    await this.withActor(sessionId, actor => actor.replaceCapabilities(implementation));
  }

  async resourceSnapshot(sessionId: string, recordIds: readonly string[] = []): Promise<SessionResourceProjection> {
    const key = JSON.stringify([sessionId, recordIds]);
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

  async snapshot(sessionId: string): Promise<SessionProjection> {
    const { projection } = await this.ownSnapshot(sessionId);
    return this.completeSnapshot(sessionId, projection);
  }

  async desktopSnapshot(sessionId: string) {
    const own = await this.ownSnapshot(sessionId);
    const projection = await this.completeSnapshot(sessionId, own.projection);
    if (!own.reading) return projection;
    const deferredShells = [];
    for (const activity of projection.activities) {
      const sequence = own.reading.shellCompletions.get(activity.activityId);
      const shell = activity.tool?.shell;
      if (!sequence || !shell?.result || activity.status !== 'completed') continue;
      const { stdout, stderr, ...summary } = shell.result;
      deferredShells.push({ activityId: activity.activityId, sequence, summary });
      // ownSnapshot returns an independent view. The canonical cache retains both streams.
      delete shell.result;
      if (shell.host) {
        delete shell.host.stdout;
        delete shell.host.stderr;
      }
    }
    return { kind: 'desktop.history.v1' as const, projection, measurement: own.reading.measurement, deferredShells };
  }

  private async completeSnapshot(sessionId: string, projection: SessionProjection): Promise<SessionProjection> {
    const ownerSessionId = projection.agentContext?.ownerSessionId ?? sessionId;
    const seen = new Set<string>([sessionId]);
    const activeChildren = new Map<string, AgentManagementSnapshot & RunLifecycleState>();
    const pendingAgentDecisions = await this.agentDecisionRoutes(projection, activeChildren);
    let totalTokenUsage = projection.tokenUsage;
    const visit = async (parent: { sessionId: string; agentChildren?: AgentManagementSnapshot['agentChildren'];
      agentTasks?: AgentManagementSnapshot['agentTasks'] }): Promise<void> => {
      for (const member of parent.agentChildren ?? []) {
        if (seen.has(member.agentSessionId)) continue;
        seen.add(member.agentSessionId);
        let child: AgentManagementSnapshot & RunLifecycleState;
        try { child = activeChildren.get(member.agentSessionId) ?? await this.agentManagement(member.agentSessionId); }
        catch (error) {
          // A task reservation precedes child creation; failed creation can leave no Session.
          const started = parent.agentTasks?.some(task => task.agentSessionId === member.agentSessionId && task.childRunId);
          if (!started && isMissingSession(error)) continue;
          throw error;
        }
        if (child.agentContext?.parentSessionId !== parent.sessionId
          || child.agentContext.ownerSessionId !== ownerSessionId) throw new Error('agent_lineage_mismatch');
        // Each own aggregate already accounts for each Provider request exactly once.
        // Follow creation identities, never tasks or recursively aggregated snapshots.
        const read = await this.journal.readProviderUsage(child.sessionId);
        if (read.sessionId !== child.sessionId) throw new Error('session_event_identity_mismatch');
        totalTokenUsage = combineTokenUsage(totalTokenUsage, providerUsageFromEvents(read));
        await visit(child);
      }
    };
    await visit(projection);
    return { ...projection, totalTokenUsage, ...(pendingAgentDecisions.length ? { pendingAgentDecisions } : {}) };
  }

  private async ownSnapshot(sessionId: string): Promise<{ projection: SessionProjection; reading?: ArchivedReadingFacts }> {
    if (this.#retirements.has(sessionId)) await this.#retirements.get(sessionId);
    const live = this.#actors.get(sessionId);
    if (live) return { projection: await this.withActor(sessionId, actor => actor.snapshot()) };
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
        const projection = projectSessionHistory(sessionId, events, reading);
        // Each reader decodes its own view. The cache can retain the very same private bytes.
        const data = serialize({ projection, reading });
        // A commit during replay must never bind an older projection to a newer
        // version. Ignore a read that another version or disposal superseded.
        if (version !== undefined && await this.journal.historyVersion?.() === version
          && this.#historyReads.get(sessionId)?.result === result && !this.#lifetime.signal.aborted) {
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

  private async agentDecisionRoutes(parent: Pick<SessionProjection, 'sessionId' | 'agentContext' | 'agentTasks'>,
    activeChildren?: Map<string, AgentManagementSnapshot & RunLifecycleState>): Promise<PendingAgentDecision[]> {
    const decisions: PendingAgentDecision[] = [];
    const ownerSessionId = parent.agentContext?.ownerSessionId ?? parent.sessionId;
    const seen = new Set<string>([parent.sessionId]);
    const visit = async (owner: { sessionId: string; agentTasks?: AgentManagementSnapshot['agentTasks'] }) => {
      for (const task of owner.agentTasks ?? []) {
        if (task.status !== 'running' || !task.childRunId || seen.has(task.agentSessionId)) continue;
        seen.add(task.agentSessionId);
        const child = await this.agentManagement(task.agentSessionId);
        activeChildren?.set(child.sessionId, child);
        if (child.agentContext?.ownerSessionId !== ownerSessionId) throw new Error('agent_lineage_mismatch');
        // A continuation can be assigned by an ancestor other than the creating parent.
        // The current task/run owns its decision route; the creation tree still owns archival.
        if (child.run?.runId !== task.childRunId) continue;
        const plan = child.run.status === 'waiting' && child.pendingPlan?.runId === task.childRunId ? child.pendingPlan : null;
        let approvals: NonNullable<PendingAgentDecision['approval']>[] = [];
        if (child.pendingApproval?.runId === task.childRunId) {
          // A run-level wait can predate a replacement approval for the same call. Route
          // only an actionable request, without opening a child Actor merely to read it.
          const actor = this.#actors.get(child.sessionId);
          approvals = actor ? await (await actor).humanApprovalRoutes(task.childRunId)
            : humanApprovalRoutes(loopSnapshot(child.sessionId, await readSessionEvents(this.journal, child.sessionId)), task.childRunId);
        }
        const interactionIds = child.pendingInteractions.filter(item => item.runId === task.childRunId).map(item => item.interactionId);
        const identity = { agentSessionId: child.sessionId, displayName: task.displayName, runId: task.childRunId };
        const [first, ...others] = approvals;
        if (plan || first || interactionIds.length) decisions.push({ ...identity, interactionIds,
          ...(plan ? { plan: { planId: plan.planId, revision: plan.revision } } : {}),
          ...(first ? { approval: first } : {}) });
        // Deferring one request at the root does not hide a different pending call in the same run.
        for (const approval of others) decisions.push({ ...identity, interactionIds: [], approval });
        await visit(child);
      }
    };
    await visit(parent);
    return decisions;
  }

  async activity(): Promise<{ active: boolean; keepAwake: boolean }> {
    if (this.#openingActors.size || this.#coldStops.size) return { active: true, keepAwake: true };
    // Observe existing objects only; an idle read must never reopen a retiring child.
    const activity = await Promise.all([...this.#actors.values()].map(async pending =>
      (await pending).activity()));
    return { active: activity.some(value => value.active), keepAwake: activity.some(value => value.keepAwake) };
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
    return reads.map((read, i) => this.applyLifecycle(ids[i], previous[i], read));
  }

  private async readRunLifecycle(sessionId: string): Promise<StatusState> {
    return (await this.lifecycleStates([sessionId]))[0];
  }

  private applyLifecycle(sessionId: string, previous: StatusState | undefined, read: RunLifecycleRead): StatusState {
    // Return the requesting caller's snapshot even if a later concurrent read is already cached.
    let lifecycle = previous?.lifecycle ?? emptyRunLifecycle();
    if (read.sessionId !== sessionId) throw new Error('session_event_identity_mismatch');
    for (const event of activeConversationEvents(read.events)) {
      if (event.sessionId !== sessionId) throw new Error('session_event_identity_mismatch');
      lifecycle = reduceRunLifecycle(lifecycle, event);
    }
    const state = { revision: read.revision, lifecycle };
    if (state.revision === 0) throw new Error('session_not_found');
    if (state.revision >= (this.#statusStates.get(sessionId)?.revision ?? 0)) {
      this.#statusStates.set(sessionId, state);
    }
    return state;
  }

  async contextComposition(sessionId: string, providerRequestId: string): Promise<ContextCompositionProjection> {
    const state = recoverSession(sessionId, await readSessionEvents(this.journal, sessionId));
    const receipt = state.contextCompositions.find((item) => item.providerRequestId === providerRequestId);
    if (!receipt) throw new Error('context_composition_not_found');
    return structuredClone(receipt);
  }

  async read(input: unknown): Promise<ConversationReadResult> {
    const query = decodeConversationReadQuery(input);
    if (query.view === 'overview') {
      const root = await ownOverview(this.journal, query.sessionId, true);
      const parent = await this.agentRelations(query.sessionId);
      const owner = parent.agentContext?.ownerSessionId ?? query.sessionId;
      const seen = new Set([query.sessionId]);
      const childDeliverables: typeof root.deliverables = [];
      let totalTokenUsage = root.totalTokenUsage;
      const visit = async (parent: Omit<AgentManagementSnapshot, 'run'>, show: boolean) => {
        for (const member of parent.agentChildren ?? []) {
          const id = member.agentSessionId;
          if (seen.has(id)) continue;
          seen.add(id);
          const started = !!parent.agentTasks?.some(task => task.agentSessionId === id && task.childRunId);
          let child: Omit<AgentManagementSnapshot, 'run'>;
          try { child = await this.agentRelations(id); }
          catch (error) { if (!started && isMissingSession(error)) continue; throw error; }
          if (child.agentContext?.ownerSessionId !== owner || child.agentContext?.parentSessionId !== parent.sessionId) throw new Error('agent_lineage_mismatch');
          const summary = await ownOverview(this.journal, id, false);
          totalTokenUsage = combineTokenUsage(totalTokenUsage, summary.totalTokenUsage);
          if (show && started) childDeliverables.push(...summary.surfaced);
          await visit(child, show && started);
        }
      };
      await visit(parent, true);
      const { surfaced: _surfaced, ...own } = root;
      return { sessionId: root.sessionId, revision: root.revision, view: 'overview', items: [], nextBefore: null,
        overview: { ...own, totalTokenUsage, childDeliverables, memberIds: [...seen].slice(1) } };
    }
    if (query.view === 'transcript') {
      const saved = this.#transcriptTurns.find(t => {
        const anchor = query.around ?? t.revision;
        return t.sessionId === query.sessionId && anchor >= t.start && anchor <= t.end;
      });
      // One journal read checks its transaction's tip and supplies new facts on a change.
      const facts = await this.journal.readTranscriptFacts(query.sessionId, query.around, saved?.tip);
      let turn: TranscriptTurn;
      if (facts) turn = projectTranscriptTurn(query.sessionId, facts);
      else if (saved) turn = deserialize(saved.data) as TranscriptTurn;
      else throw new Error('conversation_transcript_cut_missing');
      const transcript = transcriptPageAt(turn, query.around);
      if (facts && !this.#lifetime.signal.aborted) {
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
      if (transcript.current) {
        const actor = this.#actors.get(query.sessionId);
        if (actor) {
          const running = await actor;
          const live = await running.transcriptRun();
          // Draft deltas can advance at the same journal cut. A later commit belongs to the next page read.
          if (live.revision === transcript.revision) {
            transcript.current = live;
            running.readToolOutput(transcript.content.activities);
          }
        }
        const decisions = await this.agentDecisionRoutes(transcript.current);
        if (decisions.length) transcript.current.pendingAgentDecisions = decisions;
      }
      return { sessionId: query.sessionId, revision: transcript.revision, view: 'transcript', items: [], nextBefore: transcript.previous, transcript };
    }
    if (query.view === 'readingWindow') {
      // Family identities survive edits. This cheap read can only REFUSE to serve rows:
      // it never publishes history, grants access or substitutes for snapshot validation.
      const family = await this.journal.readAgentLifecycle(query.sessionId);
      if (family.sessionId !== query.sessionId || family.events.some(e => e.sessionId !== query.sessionId)) throw new Error('session_event_identity_mismatch');
      const first = family.events[0];
      if (first?.type !== 'session.created' || first.sequence !== 1) throw new Error('session_creation_event_missing');
      if (family.revision !== query.throughSequence) throw new Error('conversation_read_revision_changed');
      if (first.payload.agentContext || family.events.some(e => e.type === 'agent.task.created')) {
        return requiresReadingProjection(query.sessionId, family.revision);
      }
      const projection = await this.snapshot(query.sessionId);
      if (projection.revision !== query.throughSequence || (await this.readRunLifecycle(query.sessionId)).revision !== projection.revision) {
        throw new Error('conversation_read_revision_changed');
      }
      return selectReadingWindow(projection, query);
    }
    if (query.throughSequence === undefined && query.view === 'reasoning' && query.providerRequestId && this.#actors.has(query.sessionId)) {
      const actor = await this.#actors.get(query.sessionId)!;
      const projection = await actor.snapshot();
      if (projection.assistantDraft?.turnId === query.providerRequestId) {
        return { sessionId: query.sessionId, revision: projection.revision, view: 'reasoning',
          items: [actor.liveReasoning.read(query.providerRequestId)], nextBefore: null };
      }
    }
    return await readConversation(this.journal, query);
  }

  dispose(cancelActiveRuns = false): Promise<void> {
    if (this.#disposeTask) return this.#disposeTask;
    this.#lifetime.abort(new Error('session_service_disposed'));
    for (const timer of this.#idleTimers.values()) clearTimeout(timer);
    this.#idleTimers.clear();
    this.#historyReads.clear();
    if (this.#transcriptTurns.length) {
      this.#transcriptTurns = [];
      this.reportReadingCacheUsage();
    }
    for (const id of this.#historyViews.keys()) this.dropHistory(id);
    this.#disposeTask = this.disposeActors(cancelActiveRuns);
    return this.#disposeTask;
  }

  private async disposeActors(cancelActiveRuns: boolean): Promise<void> {
    await Promise.all(this.#coldStops.values());
    let agentError: unknown;
    if (!cancelActiveRuns) try { await this.#agents?.dispose(); } catch (error) { agentError = error; }
    const actorPromises = [...this.#actors.values()];
    if (cancelActiveRuns) {
      // Parents cancel and collect their children while the child Actors are still live.
      // The final pass below drains every Actor and retains all disposal failures.
      await Promise.allSettled(actorPromises.map(async pending => {
        const actor = await pending;
        if (!(await actor.agentSnapshot()).agentContext) await actor.dispose(true);
      }));
    }
    const results = await Promise.allSettled(actorPromises.map(async pending => {
      let actor: SessionActor;
      try {
        actor = await pending;
      } catch (error) {
        if (error !== this.#lifetime.signal.reason) throw error;
        return;
      }
      await actor.dispose(cancelActiveRuns);
    }));
    if (cancelActiveRuns) try { await this.#agents?.dispose(); } catch (error) { agentError = error; }
    this.#actors.clear();
    this.#statusStates.clear();
    const errors = results.flatMap((result) => (
      result.status === 'rejected' ? [result.reason] : []
    ));
    if (agentError) errors.unshift(agentError);
    if (errors.length > 0) throw new AggregateError(errors, 'session_service_dispose_failed');
  }

  /** Inspect only the original child after an interrupted reservation. Never open an Actor or submit another input here. */
  private async readCapacityStart(reservation: CapacityReservation): Promise<string | null> {
    const { agentSessionId, taskId, createsAgent } = reservation.payload;
    let events;
    try { events = await readSessionEvents(this.journal, agentSessionId); }
    catch (error) { if (createsAgent && isMissingSession(error)) return null; throw error; }
    const first = events[0];
    const context = first?.type === 'session.created' && first.payload.agentContext;
    if (!context || createsAgent && (context.parentSessionId !== reservation.sessionId
      || context.parentRunId !== reservation.runId || context.parentCallId !== reservation.callId)) throw new Error('agent_lineage_mismatch');
    const commandId = capacityInputId(taskId);
    const input = events.find(e => e.type === 'input.accepted' && e.payload.commandId === commandId);
    const starts = events.filter(e => e.type === 'run.started');
    if (input?.type === 'input.accepted') {
      const start = starts.find(e => e.payload.inputMessageId === input.payload.messageId);
      if (start) return start.runId;
      throw new Error('agent_child_run_missing');
    }
    if (events.some(e => e.type === 'input.queued' && e.payload.commandId === commandId) || createsAgent && starts.length) {
      throw new Error('agent_task_start_identity_mismatch');
    }
    return null; // No accepted input with this reservation's identity in the complete child journal.
  }

  /** Journal-only management reads do not activate Providers, tools or Actors. */
  private async agentRelations(sessionId: string): Promise<Omit<AgentManagementSnapshot, 'run'>> {
    const read = await this.journal.readAgentLifecycle(sessionId);
    if (read.sessionId !== sessionId || read.events.some(event => event.sessionId !== sessionId)) {
      throw new Error('session_event_identity_mismatch');
    }
    if (read.events[0]?.type !== 'session.created') throw new Error('session_creation_event_missing');
    let relations = { agentTasks: [], agentChildren: [] } as import('./agentLifecycle.js').AgentLifecycleState;
    for (const event of read.events) if (event.type !== 'session.created') relations = reduceAgentLifecycle(relations, event);
    return { sessionId, agentContext: read.events[0].payload.agentContext, ...relations };
  }

  private async agentManagement(sessionId: string): Promise<AgentManagementSnapshot & RunLifecycleState> {
    const relations = await this.agentRelations(sessionId);
    const { lifecycle } = await this.readRunLifecycle(sessionId);
    return { ...relations, ...lifecycle };
  }

  /** A stop that opens a cold archive owns cleanup only; a concurrent ordinary command can recover after it finishes. */
  private async withStopActor<T>(sessionId: string, operation: (actor: SessionActor) => Promise<T>): Promise<T> {
    while (this.#retirements.has(sessionId) || this.#coldStops.has(sessionId)) {
      await (this.#retirements.get(sessionId) ?? this.#coldStops.get(sessionId));
    }
    if (this.#deletingSessionIds.has(sessionId)) throw new Error('session_delete_in_progress');
    if (this.#actors.has(sessionId)) return this.withActor(sessionId, operation);
    this.assertOpen();
    const stopping = this.openActor(sessionId, false).then(async actor => {
      let result: T;
      try { result = await operation(actor); }
      catch (failure) {
        try { await actor.dispose(); }
        catch (cleanup) { throw new AggregateError([failure, cleanup], 'session_actor_operation_cleanup_failed'); }
        throw failure;
      }
      await actor.dispose();
      return result;
    });
    const drained = stopping.then(() => {}, () => {}).finally(() => {
      this.#coldStops.delete(sessionId);
      this.notifyActivityChanged(sessionId);
    });
    this.#coldStops.set(sessionId, drained);
    this.notifyActivityChanged(sessionId);
    return stopping;
  }

  /** Physical references only; durable ownership remains in the Session journal. */
  private async withActor<T>(sessionId: string, operation: (actor: SessionActor) => Promise<T>, retire = true): Promise<T> {
    while (this.#retirements.has(sessionId) || this.#coldStops.has(sessionId)) {
      await (this.#retirements.get(sessionId) ?? this.#coldStops.get(sessionId));
    }
    this.#actorUsers.set(sessionId, (this.#actorUsers.get(sessionId) ?? 0) + 1);
    let failure: unknown;
    try {
      const actor = await (this.#actors.get(sessionId) ?? this.actor(sessionId));
      return await operation(actor);
    } catch (error) { failure = error; throw error; }
    finally {
      const users = this.#actorUsers.get(sessionId)! - 1;
      if (users) this.#actorUsers.set(sessionId, users);
      else {
        this.#actorUsers.delete(sessionId);
        const pending = this.#actors.get(sessionId);
        if (pending && retire) {
          try { await this.retireActorIfIdle(sessionId, pending, false); }
          catch (error) {
            if (failure) throw new AggregateError([failure, error], 'session_actor_operation_cleanup_failed');
            throw error;
          }
        }
        this.scheduleIdleRetirement(sessionId);
      }
    }
  }

  private scheduleIdleRetirement(sessionId: string): void {
    if (this.#lifetime.signal.aborted || !this.#actors.has(sessionId) || this.#idleTimers.has(sessionId)) return;
    const timer = setTimeout(() => {
      this.#idleTimers.delete(sessionId);
      const pending = this.#actors.get(sessionId);
      if (!pending || this.#actorUsers.has(sessionId) || this.#retirements.has(sessionId)
        || this.#deletingSessionIds.has(sessionId) || this.#lifetime.signal.aborted) return;
      void this.retireActorIfIdle(sessionId, pending, true).catch(error => this.observation?.failed(sessionId, error));
    }, 2_000);
    timer.unref?.();
    this.#idleTimers.set(sessionId, timer);
  }

  private retireActorIfIdle(sessionId: string, pending: Promise<SessionActor>, includeOrdinary: boolean): Promise<void> {
    const retirement = pending.then(async actor => {
      if (await actor.retireIfIdle(includeOrdinary) && this.#actors.get(sessionId) === pending) this.#actors.delete(sessionId);
    }).finally(() => {
      if (this.#retirements.get(sessionId) === retirement) this.#retirements.delete(sessionId);
    });
    this.#retirements.set(sessionId, retirement);
    return retirement;
  }

  private async actor(sessionId: string): Promise<SessionActor> {
    this.assertOpen();
    let actor = this.#actors.get(sessionId);
    if (!actor) {
      if (this.#deletingSessionIds.has(sessionId)) throw new Error('session_delete_in_progress');
      this.#openingActors.add(sessionId);
      this.notifyActivityChanged(sessionId);
      actor = this.openActor(sessionId).finally(() => {
        this.#openingActors.delete(sessionId);
        this.notifyActivityChanged(sessionId);
      });
      this.#actors.set(sessionId, actor);
      void actor.catch(() => {
        if (this.#actors.get(sessionId) === actor) this.#actors.delete(sessionId);
      });
    }
    return await actor;
  }

  private notifyActivityChanged(sessionId: string): void {
    try { this.observation?.activityChanged?.(sessionId); }
    catch (error) { try { this.observation?.failed(sessionId, error); } catch { /* Observers do not own execution. */ } }
  }

  private async openActor(sessionId: string, recover = true): Promise<SessionActor> {
    this.assertOpen();
    const events = await readSessionEvents(this.journal, sessionId, 'execution');
    this.assertOpen();
    const first = events[0];
    if (!first) throw new Error('session_not_found');
    if (first.type !== 'session.created') throw new Error('session_creation_event_missing');
    const profileId = first.payload.profileId;
    const opening = loopSnapshot(sessionId, events);
    const state = opening.state;
    const mode = state.run && !['completed', 'failed', 'cancelled', 'indeterminate'].includes(state.run.status)
      ? state.runRuntimeSnapshots[state.run.runId]?.mode ?? 'full' : state.mode;
    const createComposition = async (mode: SessionMode): Promise<AgentComposition> => {
      const recipe = recipeForMode(first.payload.recipe, mode);
      const configuration = recipe.configuration ?? first.payload.agentContext?.configuration;
      // Explicit prose selection is independent of installed Host features and executable plugins.
      const promptRecipe = this.configurations.promptRecipe(recipe, Boolean(first.payload.agentContext));
      const installed = await this.compositions.create({
        sessionId,
        workspaceBindings: first.payload.workspaceBindings.map((binding) => ({ ...binding })),
        promptContributions: this.configurations.productInstructions(promptRecipe),
        environmentInstructions: this.configurations.productEnvironmentInstructions(promptRecipe),
        codingTools: configuration?.context.id === 'coding',
      });
      try {
        installed.composition.instructionProjectors = this.configurations.instructionProjectors(promptRecipe);
        const productToolGuidance = this.configurations.productToolGuidance(recipe);
        if (productToolGuidance.length) {
          installed.composition.toolGuidance = [...(installed.composition.toolGuidance ?? []), ...productToolGuidance];
        }
        if (configuration) {
          if (installed.composition.capabilities) throw new Error('session_configuration_owner_conflict');
          installed.composition.capabilities = await this.configurations.create(configuration);
        }
        if (recipe.runner) {
          if (installed.composition.runner) throw new Error('session_loop_owner_conflict');
          installed.composition.runner = this.loops.create(recipe.runner);
        }
      } catch (error) {
        const cleanup = await Promise.allSettled([installed.composition.capabilities?.dispose(),
          installed.composition.runner?.dispose?.(), installed.composition.dispose()]);
        const failures = cleanup.flatMap(result => result.status === 'rejected' ? [result.reason] : []);
        if (failures.length) throw new AggregateError([error, ...failures], 'session_configuration_initialization_failed');
        throw error;
      }
      return installed.composition;
    };
    const composition = await createComposition(mode);
    const actor = new SessionActor(sessionId, this.journal, composition, {
      [recoveredOpening]: opening, mode, createComposition,
      onLoopFinished: () => this.scheduleIdleRetirement(sessionId),
      ...(this.observation ? { observation: {
        accept: input => this.observation!.accept({ ...input, parentSessionId: first.payload.agentContext?.parentSessionId ?? null }),
        failed: (id, error) => this.observation!.failed(id, error),
        activityChanged: id => this.observation!.activityChanged?.(id),
      } satisfies SessionObservationSink } : {}),
      ...(this.#agents ? { agents: this.#agents.forSession(sessionId) } : {}),
      ...(profileId ? { profileId } : {}),
    });
    try {
      this.assertOpen();
      if (recover) await actor.recover(this.#lifetime.signal);
      this.assertOpen();
      return actor;
    } catch (error) {
      try {
        await actor.dispose();
      } catch (disposeError) {
        throw new AggregateError(
          [error, disposeError],
          'session_actor_open_rollback_failed',
        );
      }
      throw error;
    }
  }

  private assertOpen(): void {
    this.#lifetime.signal.throwIfAborted();
  }
}

function isActorOpenRollbackFailure(error: unknown): boolean {
  return error instanceof AggregateError && error.message === 'session_actor_open_rollback_failed';
}
