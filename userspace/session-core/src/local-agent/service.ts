import { type ApprovalStateProbe, detachedApproval } from './approvalRecovery.js';
import { LoopFailure } from './loopFailure.js';
import {
  type WorkspaceBindingDisplay, type ConversationPort, type CommandJournalPort, type AgentHostPort,
  type CommandReply, type SessionCreationInput, type SessionProjection, decodeAgentSettings,
  decodeAgentRecipe, type ConversationCommand, type SessionResourceProjection,
  type PendingAgentDecision, type ConversationSessionStatus, type ContextCompositionProjection,
  type ConversationReadResult, type SessionMode,
} from '@achbit/protocol';
import type { InstructionContribution } from './skillPlugins.js';
import { type ProductEnvironmentInstructions, SessionConfigurationRegistry } from './sessionConfiguration.js';
import type { AgentComposition, SessionCapabilities } from './plugins.js';
import { AgentLoopRegistry } from './loopRegistry.js';
import type { SessionObservationSink } from './observation.js';
import { SessionActor, humanApprovalRoutes, recoveredOpening, type SessionActivity } from './actor.js';
import { ArchiveReader } from './service/archiveReader.js';
import { AgentManager, type AgentManagementSnapshot } from './agentManager.js';
import { agentPresets } from './agentConfiguration.js';
import { admitSessionEvents } from './admission.js';
import { loopSnapshot } from './loop.js';
import { readSessionEvents, decodeConversationReadQuery, readConversation } from './conversationRead.js';
import {
  projectSession, recoverSession, combineTokenUsage, providerUsageFromEvents,
  type ArchivedReadingFacts,
} from './reducer.js';
import type { RunLifecycleState } from './runLifecycle.js';
import { ownOverview } from './transcriptOverview.js';
import { requiresReadingProjection, selectReadingWindow } from './readingWindow.js';
import { type CapacityReservation, capacityInputId } from './agentCapacity.js';
import { reduceAgentLifecycle } from './agentLifecycle.js';
import { recipeForMode } from './sessionMode.js';


function isMissingSession(error: unknown): boolean {
  // HTTP Journal errors carry a code separate from their localized message.
  return (error instanceof LoopFailure ? error.code : error instanceof Error ? error.message.split(':', 1)[0] : null)
    === 'session_not_found';
}

export interface SessionCompositionFactory {
  approvalState?: ApprovalStateProbe;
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

export class SessionService implements ConversationPort {
  readonly readingWindowVersion = 1;
  readonly #actors = new Map<string, Promise<SessionActor>>();
  readonly #coldStops = new Map<string, Promise<void>>();
  readonly #openingActors = new Set<string>();
  readonly #actorUsers = new Map<string, number>();
  readonly #retirements = new Map<string, Promise<void>>();
  readonly #idleTimers = new Map<string, ReturnType<typeof setTimeout>>();
  readonly #archive: ArchiveReader;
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
    this.#archive = new ArchiveReader(journal, this.#lifetime.signal, observation, compositions.approvalState);
    if (agentHost) this.#agents = new AgentManager(agentHost, {
      withActor: (id, operation, purpose) => purpose === 'stop'
        ? this.withStopActor(id, operation) : this.withActor(id, operation),
      read: id => this.agentManagement(id),
      readTaskStart: (reservation, capacity) => this.readTaskStart(reservation, capacity),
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
    // Recovery of untracked archives still checks whole-journal replay before removal.
    const replay = async (id: string) => projectSession(recoverSession(id, await readSessionEvents(this.journal, id)));
    const readRelations = async (id: string, required: boolean) => {
      try {
        return options?.trackCleanup ? await this.agentRelations(id) : await replay(id);
      } catch (error) {
        if (!required && isMissingSession(error)) return;
        throw error;
      }
    };
    const checkRuns = async (ids: readonly string[]) => {
      if (options?.trackCleanup) {
        for (const status of await this.#archive.statuses(ids)) await this.assertDeletableRun(status);
      } else {
        for (const id of ids) await this.assertDeletableRun(await replay(id));
      }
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
          const projection = await readRelations(id, !parentId);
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
          if (this.#submissions.has(id)) await checkRuns([id]);
          const children = new Set((projection.agentChildren ?? []).map(child => child.agentSessionId));
          for (const childId of children) await visit(childId, id, ownerId);
          deletionOrder.push(id);
        };
        await visit(sessionId);
        for (;;) {
          await Promise.allSettled(deletionOrder.flatMap(id => [...(this.#submissions.get(id) ?? [])]));
          await checkRuns(deletionOrder);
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
        await this.deleteArchive(id);
        this.#archive.invalidate(id);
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

  private async deleteArchive(sessionId: string): Promise<void> {
    try {
      await this.journal.deleteSession(sessionId);
    } catch (error) {
      // The archive existed at preflight. A lost DELETE response only counts
      // as progress if the journal now explicitly reports that archive missing.
      // A cursor beyond the tip avoids transferring the run history.
      try {
        await this.journal.readRunLifecycle(sessionId, Number.MAX_SAFE_INTEGER);
      } catch (readError) {
        if (isMissingSession(readError)) return;
        throw new AggregateError([error, readError], 'session_delete_confirmation_failed');
      }
      throw error;
    }
  }

  private async assertDeletableRun({ sessionId, run }: ConversationSessionStatus): Promise<void> {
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

  async submitProject(command: Extract<ConversationCommand, { type: 'message.submit' }>, runId: string, dutyReadOnly: boolean, requiresPlanner = false, projectOpinion = false, workspaceBindings?: readonly WorkspaceBindingDisplay[], classicWorker = false): Promise<CommandReply> {
    return this.withActor(command.sessionId, actor => this.submitWhileOpen(command.sessionId,
      () => actor.submitProject(command, runId, dutyReadOnly, requiresPlanner, projectOpinion, workspaceBindings, classicWorker)));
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
      if (projection.agentContext && ['message.submit', 'message.edit', 'context.focus', 'session.model-settings.set', 'session.subagent-settings.set', 'session.mode.set', 'session.collaboration.set', 'run.host.rebind', 'provider.continue', 'run.reassess'].includes(command.type)) {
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
    return this.#archive.resourceSnapshot(sessionId, recordIds);
  }

  async snapshot(sessionId: string, options?: { waitForChildStart?: boolean }): Promise<SessionProjection> {
    const { projection } = await this.ownSnapshot(sessionId, options?.waitForChildStart === true);
    return this.completeSnapshot(sessionId, projection);
  }

  async desktopSnapshot(sessionId: string) {
    const own = await this.ownSnapshot(sessionId, true);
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

  private async ownSnapshot(sessionId: string, waitForChildStart: boolean): Promise<{ projection: SessionProjection; reading?: ArchivedReadingFacts }> {
    // Host initialization itself reads the unstarted child while binding its workdir.
    const pending = waitForChildStart && this.#agents?.pendingChildStart(sessionId);
    if (pending) await pending;
    if (this.#retirements.has(sessionId)) await this.#retirements.get(sessionId);
    const live = this.#actors.get(sessionId);
    if (live) return { projection: await this.withActor(sessionId, actor => actor.snapshot()) };
    return this.#archive.snapshot(sessionId);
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
          if (actor) approvals = await (await actor).humanApprovalRoutes(task.childRunId);
          else {
            const snapshot = loopSnapshot(child.sessionId, await readSessionEvents(this.journal, child.sessionId));
            if (!await detachedApproval(snapshot.state, snapshot.events, this.#archive.approvalState)) {
              approvals = humanApprovalRoutes(snapshot, task.childRunId);
            }
          }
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

  async activity(includeExecution = false): Promise<SessionActivity> {
    if (this.#openingActors.size || this.#coldStops.size) {
      return { active: true, keepAwake: true, ...(includeExecution ? { executing: true } : {}) };
    }
    // Observe existing objects only; an idle read must never reopen a retiring child.
    const activity = await Promise.all([...this.#actors.values()].map(async pending =>
      (await pending).activity(includeExecution)));
    return {
      active: activity.some(value => value.active),
      keepAwake: activity.some(value => value.keepAwake),
      ...(includeExecution ? { executing: activity.some(value => value.executing ?? value.active) } : {}),
    };
  }

  async statuses(sessionIds: readonly string[]): Promise<ConversationSessionStatus[]> {
    return this.#archive.statuses(sessionIds);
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
      const transcript = await this.#archive.transcriptPage(query);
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
      if (projection.revision !== query.throughSequence || (await this.#archive.readRunLifecycle(query.sessionId)).revision !== projection.revision) {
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
    this.#archive.disposeHistory();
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
    this.#archive.clearStatuses();
    const errors = results.flatMap((result) => (
      result.status === 'rejected' ? [result.reason] : []
    ));
    if (agentError) errors.unshift(agentError);
    if (errors.length > 0) throw new AggregateError(errors, 'session_service_dispose_failed');
  }

  /** Inspect only the original child after an interrupted reservation. Never open an Actor or submit another input here. */
  private async readTaskStart(reservation: CapacityReservation, capacity: boolean): Promise<string | null> {
    const { agentSessionId, taskId, createsAgent } = reservation.payload;
    let events;
    try { events = await readSessionEvents(this.journal, agentSessionId); }
    catch (error) { if (createsAgent && isMissingSession(error)) return null; throw error; }
    const first = events[0];
    const context = first?.type === 'session.created' && first.payload.agentContext;
    if (!context || createsAgent && (context.parentSessionId !== reservation.sessionId
      || context.parentRunId !== reservation.runId || context.parentCallId !== reservation.callId)) throw new Error('agent_lineage_mismatch');
    const starts = events.filter(e => e.type === 'run.started');
    if (!capacity) {
      // A continuation can share its Session with many earlier assignments. Only the
      // committed assignment and its own input message identify this run.
      if (!createsAgent && context.ownerSessionId !== reservation.sessionId) throw new Error('agent_lineage_mismatch');
      const messages = events.flatMap(e => e.type === 'message.committed' && e.payload.role === 'user' ? [e.payload] : []);
      const inputs = messages.filter(m => m.assignmentTaskId === taskId);
      if (inputs.length) {
        const { messageId } = inputs[0];
        const matches = starts.filter(e => e.payload.inputMessageId === messageId);
        if (inputs.length !== 1 || messages.filter(m => m.messageId === messageId).length !== 1 || matches.length !== 1) {
          throw new Error('agent_task_start_identity_mismatch');
        }
        return matches[0].runId;
      }
      // Older runs explicitly assigned to other tasks do not prove this one started.
      // A run or input without an assignment identity cannot be ruled out.
      const known = new Set(messages.filter(m => m.assignmentTaskId).map(m => m.messageId));
      if (createsAgent && starts.length || starts.some(e => !known.has(e.payload.inputMessageId))
        || events.some(e => e.type === 'input.accepted' && !known.has(e.payload.messageId))) {
        throw new Error('agent_task_start_identity_mismatch');
      }
      return null;
    }
    const commandId = capacityInputId(taskId);
    const input = events.find(e => e.type === 'input.accepted' && e.payload.commandId === commandId);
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
    const { lifecycle } = await this.#archive.readRunLifecycle(sessionId);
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
        const productToolGuidance = this.configurations.productToolGuidance(recipe, promptRecipe);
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
      [recoveredOpening]: opening, mode, createComposition, approvalState: this.compositions.approvalState,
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
