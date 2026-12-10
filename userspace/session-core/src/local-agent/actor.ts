import { RunTiming } from './runTiming.js';
import { actionableProjectMessage, matchesProjectReply } from './projectMailbox.js';
import { skillScopeInputs } from './skillDiscovery.js';
import { recipeForMode, usesProjectInbox } from './sessionMode.js';
import { capturedPresentation } from './codingPrompt.js';
import type { SessionMode, WorkspaceBindingDisplay } from '@achbit/protocol';
import { providerNeedsContinuation, type ProviderContinuation } from '@achbit/protocol';
import { sameModelContext } from './modelContext.js';
import type { SessionObservationInput, SessionObservationSink } from './observation.js';
import { decodeAgentCapabilities, decodeAgentSettings, isLlmReasoningEffort } from '@achbit/protocol';
import { agentPresets, DEFAULT_AGENT_CONFIGURATION } from './agentConfiguration.js';
import type { SessionOperation, JsonObject } from '@achbit/protocol';
import { inputAfter, pendingControlWait, pendingWakeups, type ControlWait } from './sessionWake.js';
import { activeProcessWait, PROCESS_WAIT_REVIEW_MS } from './processWait.js';
import { ManagedProcesses } from './managedProcesses.js';
import { createProcessActivity } from './processActivity.js';
import { validatePermissionPatches, providerRuntimeForPurpose } from '@achbit/protocol';
import { confirmationFacts } from './planStage.js';
import { approvalNeedsAgentReview } from './approvalReview.js';
import { admitSessionEvents } from './admission.js';
import { failureSnapshotEvent } from './failureSnapshot.js';
import { errorFact, LoopFailure } from './loopFailure.js';
import { LiveReasoning } from './reasoningRead.js';
import { LiveToolOutput } from './liveToolOutput.js';
import type { AgentSessionRuntime } from './agentManager.js';
import { continuingPluginSelection, interruptedActivation, legacySkillEntries, linkedReaderUris, preparedToolView } from './pluginActivation.js';
import { savedSessionEnvironment } from './sessionEnvironment.js';
import { capacityTicket, terminalCapacityEvents, type CapacityReservation } from './agentCapacity.js';
import { reviewInputs } from './reviewInputs.js';
import { appendResourceBindings, directoryBindingEvents, inputReferenceMessages, validLogicalPath } from './workspaceBindings.js';
import type {
  AssistantDraftProjection,
  AgentTaskResult,
  CommandJournalPort,
  CommandReply,
  ConversationCommand,
  InteractionProjection,
  NewSessionEvent,
  PreparedPluginSelection,
  RunSettlement,
  SessionEvent,
  SessionProjection,
} from '@achbit/protocol';
import {
  COMMAND_REPLY_VERSION,
  SESSION_EVENT_VERSION,
} from '@achbit/protocol';
import type { AgentComposition, SessionCapabilities } from './plugins.js';
import { SessionCapabilityManager, createSessionCapabilities } from './sessionCapabilities.js';
import {
  loopSnapshot,
  runAgentLoop,
  terminalToolEvents,
  uncompletedProviderComposition,
  pendingToolRequests,
  providerTurnTerminalEvent,
  type LoopCommand,
  type LoopSnapshot,
} from './loop.js';
import { projectSession, projectTranscriptRun, reduceSession } from './reducer.js';

// Internal ownership transfer from the SessionService opening this Actor. External
// event readers keep the ordinary replay and independent request records.
export const recoveredOpening = Symbol('already recovered opening');
export interface SessionActorOptions {
  [recoveredOpening]?: LoopSnapshot;
  mode?: SessionMode;
  createComposition?(mode: SessionMode): Promise<AgentComposition>;
  observation?: SessionObservationSink;
  onLoopFinished?(): void;
  agents?: AgentSessionRuntime;
  profileId?: string;
  initialEvents?: readonly SessionEvent[];
  nextId?(kind: string): string;
}

interface ActiveRun {
  runId: string;
  controller: AbortController;
  task: Promise<void>;
}

const MAX_FILESYSTEM_REFERENCE_COUNT = 8;

/** Only route actionable identities, never copy the child's operations or transcript. */
export function humanApprovalRoutes(snapshot: LoopSnapshot, runId: string): { approvalId: string; callId: string }[] {
  const routes: { approvalId: string; callId: string }[] = [];
  const { run, pendingApprovals } = snapshot.state;
  if (!run || run.runId !== runId || !['running', 'waiting'].includes(run.status)) return routes;
  for (const approval of pendingApprovals) {
    if (approval.runId !== runId) continue;
    if (approval.preview.approvalReviewer === 'agent' && (approval.preview.review?.decision !== 'ask'
      || approvalNeedsAgentReview(snapshot.events, approval))) continue;
    routes.push({ approvalId: approval.approvalId, callId: approval.callId });
  }
  return routes;
}

interface AgentAssignmentStart {
  taskId: string;
  beforeRunStart(runId: string): Promise<void>;
}

export class SessionActor {
  readonly #timing: RunTiming;
  readonly #observation?: SessionObservationSink;
  readonly #journal: CommandJournalPort;
  #composition: AgentComposition;
  #mode: SessionMode;
  readonly #createComposition?: SessionActorOptions['createComposition'];
  readonly #compositionCleanupErrors: unknown[] = [];
  readonly #capabilities: SessionCapabilityManager;
  readonly #profileId?: string;
  readonly #agents?: AgentSessionRuntime;
  readonly #changes = new Set<() => void>();
  readonly #nextId: (kind: string) => string;
  #mailbox = Promise.resolve();
  #writes = Promise.resolve();
  #active?: ActiveRun;
  #pendingRuntimeWork = 0;
  #customCapabilities = false;
  readonly #onLoopFinished?: () => void;
  readonly #inputWaits = new Set<{ runId: string; timed: boolean }>();
  #disposed = false;
  readonly #wakeTimers = new Map<string, ReturnType<typeof setTimeout>>();
  #disposeTask?: Promise<void>;
  #processes?: ManagedProcesses;
  #loopFailure?: Error;
  #snapshot?: LoopSnapshot;
  #initialEvents?: readonly SessionEvent[];
  #initialSnapshot?: Promise<LoopSnapshot>;
  #publishedPermissions?: NonNullable<SessionProjection['effectivePermissions']>;
  readonly #unsubscribePermissions: () => void;
  #assistantDraft: AssistantDraftProjection | null = null;
  readonly liveReasoning = new LiveReasoning();
  readonly #liveToolOutput = new LiveToolOutput();

  constructor(
    readonly sessionId: string,
    journal: CommandJournalPort,
    composition: AgentComposition,
    options: SessionActorOptions = {},
  ) {
    this.#timing = new RunTiming(sessionId);
    this.#observation = options.observation;
    this.#onLoopFinished = options.onLoopFinished;
    this.#journal = journal;
    this.#composition = composition;
    this.#mode = options.mode ?? 'full';
    this.#createComposition = options.createComposition;
    this.#capabilities = new SessionCapabilityManager(composition.capabilities);
    this.#profileId = options.profileId;
    this.#agents = options.agents;
    this.#nextId = options.nextId ?? defaultIdFactory(sessionId);
    this.#initialEvents = options.initialEvents;
    this.#snapshot = options[recoveredOpening];
    if (this.#snapshot) this.#timing.restore(Object.values(this.#snapshot.state.runTimings));
    this.#unsubscribePermissions = journal.subscribePermissions(sessionId, settings => {
      this.#publishedPermissions = settings;
      if (this.#snapshot) this.#snapshot = { ...this.#snapshot, state: { ...this.#snapshot.state, publishedPermissions: settings } };
      for (const wake of this.#changes) wake();
    });
  }

  async recover(signal?: AbortSignal): Promise<void> {
    await this.enqueue(async () => {
      signal?.throwIfAborted();
      const snapshot = await this.loadSnapshot();
      signal?.throwIfAborted();
      const run = snapshot.state.run;
      if (!run) return;
      if (isTerminal(run.status)) return;
      if (run.status === 'releasing' || run.status === 'releaseFailed') {
        const settlement = snapshot.state.pendingRunSettlements[run.runId];
        if (!settlement) throw new Error('run_finishing_settlement_missing');
        await this.withRuntimeActivity(() => this.finalizeRunRuntime(snapshot, run.runId, settlement));
        return;
      }
      // Older Hosts could leave a recorded fault without a finishing event. A
      // durable fault is not permission to restore the executor and replay work.
      const interrupted = snapshot.state.failureSnapshots[run.runId];
      if (interrupted) {
        await this.withRuntimeActivity(() => this.finishFaultedRun(snapshot, run.runId, interrupted.error));
        return;
      }
      const activation = snapshot.state.pendingPluginActivation;
      if (activation?.phase === 'preparing') {
        // No ordinary call is still in flight at this boundary. Reconcile and release;
        // do not restore/recreate an executor to find out whether preparation ran.
        this.startLoop({ type: 'recover', runId: run.runId });
        return;
      }
      if (activation && run.status === 'waiting') {
        // A human gate can outlive the process without immediately starting the Loop.
        await this.appendLifecycleEvents([interruptedActivation(this.sessionId, activation)]);
      }
      const restored = await this.restoreRunRuntime(snapshot, run.runId);
      signal?.throwIfAborted();
      this.restoreWakeTimers(snapshot);
      // An inherited policy can replace a gate without changing the child's earlier
      // waiting status. Recover the orphaned reviewer, not ordinary human waits.
      if (restored && (run.status === 'running' || (run.status === 'waiting' && run.waitingReason === 'approval'
        && snapshot.state.pendingApprovals.some(item => item.runId === run.runId && approvalNeedsAgentReview(snapshot.events, item))))) {
        this.startLoop({ type: 'recover', runId: run.runId });
      }
    });
  }

  async submit(command: ConversationCommand, assignment?: AgentAssignmentStart): Promise<CommandReply> {
    return await this.enqueue(async () => {
      this.assertOperational();
      return await this.handleCommand(command, assignment);
    });
  }

  async submitProject(command: Extract<ConversationCommand, { type: 'message.submit' }>, runId: string, dutyReadOnly: boolean, requiresPlanner = false, projectOpinion = false, projectWorkspaceBindings?: readonly WorkspaceBindingDisplay[]): Promise<CommandReply> {
    return this.enqueue(async () => {
      this.assertOperational();
      const stored = await this.#journal.readCommand(this.sessionId, command.commandId);
      if (stored) {
        if (canonicalJson(stored.command) !== canonicalJson(command)) throw new Error('project_command_id_conflict');
        return stored.reply;
      }
      const { state, events } = await this.loadSnapshot();
      if (projectOpinion && (!dutyReadOnly || events.some(event =>
          event.type === 'message.committed' || event.type === 'run.started'))) {
        return this.recordRejection(command, 'project_opinion_session_not_fresh', 'Independent review requires a fresh read-only Session.');
      }
      // A dispatch can race the user switching to minimal after native.next. Retain
      // the claim for retry without writing a terminal receipt for this command ID.
      if (state.mode === 'minimal') throw new Error('project_session_minimal');
      if (requiresPlanner && state.collaborationRole !== 'planner') {
        return this.recordRejection(command, 'project_planner_mandate_changed', 'The resumed planning session no longer has its planner mandate.');
      }
      return this.handleRunInput(command, command.text, null, undefined, undefined, undefined, runId, dutyReadOnly, projectOpinion, projectWorkspaceBindings);
    });
  }

  /** Root human inputs for an independently prepared family-capacity review, never injected into the child conversation. */
  async capacityEvidence(runId: string) {
    const snapshot = await this.loadSnapshot();
    if (snapshot.state.agentContext || snapshot.state.run?.runId !== runId || isTerminal(snapshot.state.run.status)) throw new LoopFailure('capacity_review_owner_changed', 'The original root run is not active.');
    return reviewInputs(snapshot, runId).map(({messageId,content}) => ({messageId,content}));
  }

  async capacityReservation(runId: string, taskId: string): Promise<CapacityReservation | undefined> {
    const { events } = await this.loadSnapshot();
    const reservation = events.find(e => e.type === 'agent.task.created' && e.runId === runId && e.payload.taskId === taskId);
    if (reservation?.type === 'agent.task.created' && events.some(e => e.type === 'agent.control.completed'
      && e.runId === runId && e.callId === reservation.callId && capacityTicket(e.payload.result))) return reservation;
  }

  async agentRunAccess(runId: string) {
    const runtime = (await this.loadSnapshot()).state.runRuntimeSnapshots[runId];
    if (!runtime) throw new Error('run_runtime_snapshot_missing');
    return { capabilities: decodeAgentCapabilities(runtime.agentCapabilities),
      project: usesProjectInbox(runtime) && !runtime.dutyReadOnly,
      planner: runtime.collaborationRole === 'planner', projectAssignment: runtime.projectAssignment === true };
  }

  async agentCapabilities(runId: string) {
    return (await this.agentRunAccess(runId)).capabilities;
  }

  /** Freeze inherited context rules from the caller's actual run, not later global defaults. */
  async contextConfiguration(runId: string): Promise<import('@achbit/protocol').AgentConfiguration> {
    const snapshot = await this.loadSnapshot();
    const runtime = snapshot.state.runRuntimeSnapshots[runId];
    if (!runtime) throw new Error('run_runtime_snapshot_missing');
    const configuration = recipeForMode(snapshot.state.recipe, runtime.mode ?? 'full').configuration ?? structuredClone(DEFAULT_AGENT_CONFIGURATION);
    const lease = this.#capabilities.acquire();
    try {
      if (configuration.context.id === 'journal') configuration.context.parameters = {
        ...configuration.context.parameters, maxTokens: lease.implementation.context.windowTokens(runtime),
      };
      if (configuration.compaction.id === 'summary' && lease.implementation.compaction) configuration.compaction.parameters = {
        ...configuration.compaction.parameters, ...lease.implementation.compaction.settings(runtime),
      };
      return configuration;
    } finally { await lease.release(); }
  }

  async requestContextCompaction(requestedBySessionId: string, focus?: string): Promise<JsonObject> {
    return this.withWrite(async () => {
      this.assertOperational();
      const snapshot = await this.loadSnapshot();
      const lease = this.#capabilities.acquire();
      try {
        if (!lease.implementation.compaction) throw new LoopFailure('compaction_unavailable', 'This session has no context compaction component.');
      } finally { await lease.release(); }
      const compactionId = this.#nextId('compaction');
      await this.appendEvents([{ type: 'context.compaction.scheduled', sessionId: this.sessionId,
        payload: { compactionId, requestedBySessionId, ...(focus ? { focus } : {}) } }], snapshot);
      return { compactionId, status: 'scheduled',
        boundary: snapshot.state.run && !isTerminal(snapshot.state.run.status) ? 'nextModelBoundary' : 'nextRun' };
    });
  }

  async snapshot(): Promise<SessionProjection> {
    // Recovery can replace the cached revision while a reader awaits initialization.
    while (!this.#snapshot) await this.loadSnapshot();
    const projection = projectSession(this.#snapshot.state, this.#assistantDraft);
    this.readToolOutput(projection.activities);
    return projection;
  }

  readToolOutput(activities: SessionProjection['activities']) {
    for (const activity of activities) {
      if (activity.status === 'active' && activity.callId) {
        const output = this.#liveToolOutput.get(activity.callId);
        if (output) activity.liveOutput = output;
      }
    }
  }

  async transcriptRun() {
    const { state } = await this.loadSnapshot();
    return projectTranscriptRun(state, this.#assistantDraft);
  }

  async humanApprovalRoutes(runId: string) {
    return humanApprovalRoutes(await this.loadSnapshot(), runId);
  }

  async resolveAgentReferences(referenceIds: readonly string[]) {
    const requested = new Set(referenceIds);
    const matches = new Map<string, import('@achbit/protocol').FilesystemReference>();
    for (const event of inputReferenceMessages((await this.loadSnapshot()).events)) {
      for (const ref of event.payload.filesystemReferences ?? []) {
        if (!requested.has(ref.referenceId)) continue;
        const previous = matches.get(ref.referenceId);
        if (previous && (previous.workspaceId !== ref.workspaceId || previous.logicalPath !== ref.logicalPath || previous.kind !== ref.kind)) {
          throw new LoopFailure('agent_reference_ambiguous', 'An attachment referenceId identifies different objects in this conversation.');
        }
        matches.set(ref.referenceId, ref);
      }
    }
    return referenceIds.map(id => {
      const ref = matches.get(id);
      if (!ref) throw new LoopFailure('agent_reference_unknown', `The attachment referenceId ${id} is unavailable in this conversation.`);
      return { ...ref };
    });
  }

  /** Coordination reads never construct transcript, activity or file-change projections. */
  async agentSnapshot(): Promise<Pick<SessionProjection, 'sessionId' | 'recipe' | 'subagentSettings' | 'agentContext' | 'agentTasks' | 'agentChildren' | 'run' | 'workspaceBindings'> & { environment?: import('@achbit/protocol').JsonObject; permissions: import('@achbit/protocol').UserSettings }> {
    const state = (await this.loadSnapshot()).state;
    return structuredClone({ sessionId: state.sessionId, recipe: state.recipe, workspaceBindings: state.creationWorkspaceBindings,
      subagentSettings: state.run ? state.runRuntimeSnapshots[state.run.runId]?.subagentSettings : undefined, agentContext: state.agentContext,
      agentTasks: state.agentTasks, agentChildren: state.agentChildren, run: state.run,
      permissions: state.publishedPermissions ?? { ...(state.run ? state.runRuntimeSnapshots[state.run.runId]?.permissions : {}), ...state.permissionOverrides },
      environment: state.run ? state.runRuntimeSnapshots[state.run.runId]?.environment : undefined });
  }

  /** Called only after the service's last external Actor lease has been released. */
  async retireIfIdle(includeOrdinary: boolean): Promise<boolean> {
    const state = (await this.loadSnapshot()).state;
    if (state.run && !isTerminal(state.run.status) || state.agentContext && includeOrdinary && !state.run) return false;
    if (!state.agentContext && (!includeOrdinary || this.#active || this.#pendingRuntimeWork
      || this.#customCapabilities || this.#loopFailure || this.#wakeTimers.size || this.#inputWaits.size
      || Object.values(state.processes).some(job => job.status === 'active'))) return false;
    // run.settled can wake a result consumer just before the Loop's finally completes.
    await this.#active?.task;
    await this.dispose();
    return true;
  }

  hasLoopFailure(): boolean {
    return this.#loopFailure !== undefined;
  }

  /** Trusted Session coordination writes; the same journal admission/reducer owns these facts. */
  async recordAgentEvents(events: readonly NewSessionEvent[], beforeWrite?: () => void): Promise<void> {
    await this.withWrite(async () => this.appendEvents(events, await this.loadSnapshot(), beforeWrite));
  }

  async waitForInput(runId: string, signal?: AbortSignal, timeoutSeconds?: number,
    done?: (snapshot: LoopSnapshot) => boolean, acceptedWait?: ControlWait, replyTo?: string): Promise<JsonObject> {
    const initial = await this.loadSnapshot();
    const composition = initial.events.findLast(event => event.type === 'context.composed'
      && event.runId === runId && event.payload.purpose === 'agent');
    const boundary = acceptedWait?.afterSequence ?? (composition?.type === 'context.composed'
      ? composition.payload.modelView?.throughSequence ?? composition.sequence : initial.state.revision);
    const deadline = acceptedWait?.deadline ?? (timeoutSeconds === undefined ? Infinity : Date.now() + timeoutSeconds * 1000);
    const waiting = { runId, timed: Number.isFinite(deadline) };
    this.#inputWaits.add(waiting);
    this.notifyActivityChanged();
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
          const { snapshot, now } = await this.withWrite(async () => {
            const now = Date.now();
            return { snapshot: await this.triggerDueWakeups(runId, now), now };
          });
          if (this.#disposed) throw new Error('session_actor_disposed');
          if (this.#loopFailure) throw this.#loopFailure;
          if (snapshot.state.run?.runId !== runId || isTerminal(snapshot.state.run.status)) return {};
          // A request can observe queued facts during tool-view preparation without
          // consuming their input. The journal watermark is not a consumption cursor.
          const hasInput = replyTo ? snapshot.events.some(event => {
            if (event.type !== 'agent.message.received' || event.runId !== runId) return false;
            // Compose new business input once, even while this operation's dependency is pending.
            if (event.sequence > boundary && actionableProjectMessage(event.payload.messageType, event.payload.senderAwaitingReply)) return true;
            // A task may have several results. Only a new one can satisfy a fresh task-level wait.
            return matchesProjectReply(event.payload, replyTo, event.sequence > boundary);
          }) : inputAfter(snapshot.events, runId, boundary);
          if (snapshot.state.queuedInputs.some(input => input.runId === runId && input.status === 'queued')
            || hasInput || done?.(snapshot)) return {};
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
      this.notifyActivityChanged();
    }
  }

  private async sessionOperation(runId: string, operation: SessionOperation, signal: AbortSignal): Promise<JsonObject> {
    if (operation.action === 'describe') return { operations: [
      { action: 'schedule', arguments: { afterSeconds: 'positive number', text: 'review or follow-up task' }, description: 'Schedule one follow-up in this task. Earlier messages do not cancel it. Task completion cancels remaining schedules.' },
      { action: 'cancelSchedule', arguments: { scheduleId: 'schedule reference' } },
      { action: 'wait', arguments: { timeoutSeconds: 'optional positive number' }, description: 'Pause until a message, child result, scheduled follow-up or user input arrives. Optional timeout only bounds this wait.' },
    ] };
    // The Loop commits this known response before subscribing to future input.
    if (operation.action === 'wait') return {};
    return this.withWrite(async () => {
      signal.throwIfAborted();
      const snapshot = await this.loadSnapshot();
      if (snapshot.state.run?.runId !== runId || snapshot.state.run.status !== 'running') throw new Error('session_run_not_active');
      if (operation.action === 'schedule') {
        const scheduleId = this.#nextId('schedule');
        await this.appendEvents([{ type: 'wake.scheduled', sessionId: this.sessionId, runId,
          payload: { scheduleId, dueAt: Date.now() + Math.ceil(operation.afterSeconds * 1000), text: operation.text } }], snapshot);
        return { scheduleId };
      }
      if (!pendingWakeups(snapshot.events, runId).has(operation.scheduleId)) throw new Error('schedule_not_pending');
      await this.appendEvents([{ type: 'wake.cancelled', sessionId: this.sessionId, runId, payload: { scheduleId: operation.scheduleId } }], snapshot);
      return { scheduleId: operation.scheduleId, cancelled: true };
    });
  }

  private restoreWakeTimers(snapshot: LoopSnapshot): void {
    const runId = snapshot.state.run?.runId;
    const pending = runId ? pendingWakeups(snapshot.events, runId) : new Map();
    for (const [id, timer] of this.#wakeTimers) if (!pending.has(id) || this.#disposed) {
      clearTimeout(timer); this.#wakeTimers.delete(id);
    }
    if (this.#disposed || !runId) return;
    for (const [id, event] of pending) {
      if (this.#wakeTimers.has(id)) continue;
      this.#wakeTimers.set(id, setTimeout(() => {
        this.#wakeTimers.delete(id);
        void this.withWrite(async () => {
          const current = await this.triggerDueWakeups(runId, Date.now());
          this.restoreWakeTimers(current);
        }).catch(error => { this.#loopFailure = error; this.notifyActivityChanged(); for (const wake of this.#changes) wake(); });
      }, Math.max(0, event.payload.dueAt - Date.now())));
    }
  }

  /** Called under the Actor write lease by both timers and input waits. */
  private async triggerDueWakeups(runId: string, now: number): Promise<LoopSnapshot> {
    const snapshot = await this.loadSnapshot();
    if (this.#disposed || snapshot.state.run?.runId !== runId || isTerminal(snapshot.state.run.status)) return snapshot;
    const due: NewSessionEvent[] = [...pendingWakeups(snapshot.events, runId).values()]
      .filter(event => event.payload.dueAt <= now)
      .map(event => ({ type: 'wake.triggered', sessionId: this.sessionId, runId,
        payload: { scheduleId: event.payload.scheduleId, text: event.payload.text } }));
    if (!due.length) return snapshot;
    await this.appendEvents(due, snapshot);
    return this.loadSnapshot();
  }

  async waitForRunResult(runId: string): Promise<AgentTaskResult> {
    for (;;) {
      const snapshot = await this.loadSnapshot();
      const settled = snapshot.events.find(event => event.type === 'run.settled' && event.runId === runId);
      if (settled?.type === 'run.settled') {
        if (settled.payload.outcome !== 'completed') return structuredClone(settled.payload);
        const finalMessageId = settled.payload.finalMessageId;
        const message = snapshot.state.messages.find(item => item.messageId === finalMessageId);
        if (!message) throw new Error('agent_final_message_missing');
        return { ...settled.payload, content: message.content };
      }
      this.assertOperational();
      if (snapshot.state.run?.status === 'releaseFailed') throw new Error(`agent_child_release_failed:${snapshot.state.terminalError?.message ?? runId}`);
      if (this.#disposed) throw new Error('agent_child_disposed_before_settlement');
      await this.waitForChange(snapshot.state.revision);
    }
  }

  private async waitForChange(revision: number, signal?: AbortSignal, permissions?: NonNullable<SessionProjection['effectivePermissions']>): Promise<void> {
    signal?.throwIfAborted();
    let wake!: () => void;
    const changed = new Promise<void>(resolve => { wake = resolve; });
    this.#changes.add(wake);
    signal?.addEventListener('abort', wake, { once: true });
    try {
      // Subscribe before the read so a settlement between the two cannot be missed.
      const current = await this.loadSnapshot();
      if (current.state.revision !== revision || permissions && current.state.publishedPermissions !== permissions
        || this.#loopFailure || this.#disposed) return;
      await changed;
      signal?.throwIfAborted();
    } finally { this.#changes.delete(wake); signal?.removeEventListener('abort', wake); }
  }

  async hasActiveWork(): Promise<boolean> {
    return (await this.activity()).active;
  }

  async activity(): Promise<{ active: boolean; keepAwake: boolean }> {
    if (this.#pendingRuntimeWork) return { active: true, keepAwake: true };
    if (this.#loopFailure) return { active: false, keepAwake: false };
    const snapshot = await this.loadSnapshot();
    const run = snapshot.state.run;
    // A failed release remains recoverable in the journal, not background work.
    // Only a real Loop or an in-flight runtime operation can still hold that Host.
    if (!run || isTerminal(run.status) || run.status === 'releaseFailed') {
      return { active: this.#active !== undefined, keepAwake: false };
    }
    const executing = this.#active?.runId === run.runId;
    const waits = [...this.#inputWaits].filter(wait => wait.runId === run.runId);
    const attempts = new Map<string, (typeof snapshot.state.providerAttempts)[string]>();
    for (const attempt of Object.values(snapshot.state.providerAttempts)) {
      if (attempt.runId === run.runId && attempt.attempt > (attempts.get(attempt.providerRequestId)?.attempt ?? 0)) {
        attempts.set(attempt.providerRequestId, attempt);
      }
    }
    const providerBusy = executing && [...attempts.values()].some(attempt =>
      attempt.phase === 'started' || attempt.phase === 'retryWaiting');
    return { active: true, keepAwake: pendingWakeups(snapshot.events, run.runId).size > 0
      || waits.some(wait => wait.timed)
      || Boolean(executing && (providerBusy || run.status === 'releasing' || run.status === 'running' && !waits.length)) };
  }

  private async withRuntimeActivity<T>(operation: () => Promise<T>): Promise<T> {
    this.#pendingRuntimeWork++;
    this.notifyActivityChanged();
    try { return await operation(); }
    finally { this.#pendingRuntimeWork--; this.notifyActivityChanged(); }
  }

  private prepareRun(...args: Parameters<AgentComposition['runPreparation']['prepare']>): ReturnType<AgentComposition['runPreparation']['prepare']> {
    return this.withRuntimeActivity(() => this.#composition.runPreparation.prepare(...args));
  }

  private notifyActivityChanged(): void {
    try { this.#observation?.activityChanged?.(this.sessionId); }
    catch (error) { try { this.#observation?.failed(this.sessionId, error); } catch { /* Observers do not own execution. */ } }
  }

  dispose(cancelActiveRun = false): Promise<void> {
    if (this.#disposeTask) return this.#disposeTask;
    // A confirmed update must deliver cancellation before observers see disposal.
    this.#disposed = !cancelActiveRun;
    for (const timer of this.#wakeTimers.values()) clearTimeout(timer);
    this.#wakeTimers.clear();
    if (!cancelActiveRun) {
      for (const wake of this.#changes) wake();
      this.#active?.controller.abort('session_service_stopped');
    }
    this.#disposeTask = this.disposeResources(cancelActiveRun);
    return this.#disposeTask;
  }

  private async disposeResources(cancelActiveRun: boolean): Promise<void> {
    // Commands already admitted to the mailbox may still be preparing a run.
    // Drain them, then also stop any Loop they started before releasing ports.
    await this.#mailbox;
    const errors: unknown[] = [...this.#compositionCleanupErrors];
    if (cancelActiveRun) {
      try {
        const snapshot = await this.loadSnapshot();
        if (snapshot.state.run && !isTerminal(snapshot.state.run.status)) {
          await this.handleCancel({ schemaVersion: 'achbit.command.v3', type: 'run.cancel',
            sessionId: this.sessionId, runId: snapshot.state.run.runId, commandId: this.#nextId('update-cancel') });
        }
      } catch (error) {
        errors.push(error);
      }
    }
    this.#disposed = true;
    for (const timer of this.#wakeTimers.values()) clearTimeout(timer);
    this.#wakeTimers.clear();
    for (const wake of this.#changes) wake();
    this.#active?.controller.abort('session_service_stopped');
    try {
      await this.#active?.task;
    } catch (error) {
      errors.push(error);
    }
    try {
      await this.closeProcesses();
    } catch (error) {
      errors.push(error);
    }
    try {
      await this.#composition.runner?.dispose?.();
    } catch (error) {
      errors.push(error);
    }
    try {
      await this.#capabilities.dispose();
    } catch (error) {
      errors.push(error);
    }
    try {
      await this.#composition.dispose();
    } catch (error) {
      errors.push(error);
    }
    this.#unsubscribePermissions();
    if (errors.length > 0) throw new AggregateError(errors, 'session_actor_dispose_failed');
  }

  /** Trusted idle-Session entry; an admitted run keeps its Loop policy until settlement. */
  async replaceCapabilities(implementation: SessionCapabilities): Promise<void> {
    await this.enqueue(async () => {
      if (this.#disposed || this.#disposeTask) throw new Error('session_actor_disposed');
      this.assertOperational();
      const { state } = await this.loadSnapshot();
      if (this.#active || state.run && !isTerminal(state.run.status)) {
        throw new Error('session_capabilities_run_active');
      }
      await this.#capabilities.replace(implementation);
      this.#customCapabilities = true;
    });
  }

  /** Replace implementations only after the previous run and its cleanup have finished. */
  private async configureMode(mode: SessionMode): Promise<void> {
    if (mode === this.#mode) return;
    if (!this.#createComposition) throw new Error('session_mode_unavailable');
    const next = await this.#createComposition(mode);
    const previous = this.#composition;
    this.#composition = next;
    this.#mode = mode;
    const results = await Promise.allSettled([
      this.#capabilities.replace(next.capabilities ?? createSessionCapabilities()),
      previous.runner?.dispose?.(), previous.dispose(),
    ]);
    const errors = results.flatMap(result => result.status === 'rejected' ? [result.reason] : []);
    if (errors.length) {
      this.#compositionCleanupErrors.push(...errors);
      this.#loopFailure = new AggregateError(errors, 'session_mode_cleanup_failed');
      throw this.#loopFailure;
    }
  }

  private async handleMode(command: Extract<ConversationCommand, { type: 'session.mode.set' }>): Promise<CommandReply> {
    if (command.mode !== 'minimal' && command.mode !== 'full') {
      return this.recordRejection(command, 'session_mode_invalid', '会话模式必须为 minimal 或 full。');
    }
    if (!this.#createComposition) return this.recordRejection(command, 'session_mode_unavailable', '当前 Session 实现不支持模式切换。');
    const snapshot = await this.loadSnapshot();
    if (snapshot.state.agentContext) return this.recordRejection(command, 'agent_session_requires_managed_task', '子代理配置由所属任务管理。');
    return this.commitCommand(command, snapshot.state.mode === command.mode ? [] : [{
      type: 'session.mode.updated', sessionId: this.sessionId, payload: { commandId: command.commandId, mode: command.mode },
    }], acceptedReply(command));
  }

  private async handleCommand(command: ConversationCommand, assignment?: AgentAssignmentStart): Promise<CommandReply> {
    if (this.#disposed || this.#disposeTask) throw new Error('session_actor_disposed');
    if (command.sessionId !== this.sessionId) {
      return this.reject(command, 'session_identity_mismatch', '命令不属于当前会话。');
    }
    const stored = await this.#journal.readCommand(this.sessionId, command.commandId);
    if (stored) {
      if (canonicalJson(stored.command) !== canonicalJson(command)) {
        return {
          schemaVersion: COMMAND_REPLY_VERSION,
          commandId: command.commandId,
          sessionId: this.sessionId,
          status: 'rejected',
          revision: stored.reply.revision,
          error: { code: 'command_id_conflict', message: '同一 commandId 已用于不同内容。' },
        };
      }
      return { ...stored.reply, status: 'replayed' };
    }

    switch (command.type) {
      case 'session.collaboration.set': {
        const { state } = await this.loadSnapshot();
        if (state.agentContext) return this.recordRejection(command, 'agent_session_requires_managed_task', '子代理配置由所属任务管理。');
        const events: NewSessionEvent[] = [];
        if (command.role === 'planner' && state.mode === 'minimal') {
          if (!this.#createComposition) return this.recordRejection(command, 'session_mode_unavailable', '当前 Session 实现不支持模式切换。');
          events.push({ type: 'session.mode.updated', sessionId: this.sessionId,
            payload: { commandId: command.commandId, mode: 'full' } });
        }
        if (state.collaborationRole !== command.role) events.push({ type: 'session.collaboration.updated',
          sessionId: this.sessionId, payload: { commandId: command.commandId, role: command.role } });
        return this.commitCommand(command, events, acceptedReply(command));
      }
      case 'session.mode.set':
        return await this.handleMode(command);
      case 'run.host.rebind':
        return await this.handleHostRebind(command);
      case 'session.permissions.set':
        return await this.handlePermissions(command);
      case 'approval.revoke':
        return await this.handleRevoke(command);
      case 'session.model-settings.set':
        return await this.handleModelSettings(command);
      case 'session.subagent-settings.set':
        return await this.handleSubagentSettings(command);
      case 'session.workspaces.set':
        return await this.handleWorkspaceBindings(command);
      case 'session.directory-index.attach':
        return await this.handleDirectoryIndexAttach(command);
      case 'session.directory-index.detach':
        return await this.handleDirectoryIndexDetach(command);
      case 'message.submit':
        return await this.handleMessage(command, assignment);
      case 'message.edit':
        return await this.handleMessageEdit(command);
      case 'context.focus':
        return await this.handleFocus(command);
      case 'message.feedback.set':
        return await this.handleMessageFeedback(command);
      case 'tool.cancel':
        return await this.handleToolCancel(command);
      case 'provider.continue':
        return this.handleProviderContinuation(command);
      case 'run.cancel':
        return await this.handleCancel(command);
      case 'interaction.respond':
        return await this.handleInteraction(command);
      case 'approval.respond':
        return await this.handleApproval(command);
      case 'plan.respond':
        return await this.handlePlan(command);
    }
  }

  private async handleHostRebind(command: Extract<ConversationCommand, { type: 'run.host.rebind' }>): Promise<CommandReply> {
    const snapshot = await this.loadSnapshot();
    const run = snapshot.state.run;
    if (this.#active || run?.runId !== command.runId || run.status !== 'waiting') {
      return this.recordRejection(command, 'host_rebind_not_waiting', '仅可为已暂停等待用户的任务重新选择窗口。');
    }
    const same = (a: typeof run.hostBinding, b: typeof run.hostBinding) => a?.hostInstanceId === b?.hostInstanceId && a?.windowLabel === b?.windowLabel;
    if (!run.hostBinding || !same(run.hostBinding, command.expectedHostBinding)) {
      return this.recordRejection(command, 'host_rebind_target_changed', '任务绑定已变化，请查看当前状态后再选择窗口。');
    }
    if (same(run.hostBinding, command.hostBinding)) {
      return this.recordRejection(command, 'host_rebind_unchanged', '任务已经使用当前窗口。');
    }
    const runtime = snapshot.state.runRuntimeSnapshots[command.runId];
    let prepared;
    try {
      prepared = await this.prepareRun({
        sessionId: this.sessionId, runId: command.runId, profileId: runtime.provider.profileId,
        environment: runtime.environment,
        ...(runtime.provider.reasoningEffortOverride ? { reasoningEffortOverride: runtime.provider.reasoningEffortOverride } : {}),
        pluginSelections: viewPluginSelections(snapshot, command.runId, snapshot.state.runToolViews[command.runId] ?? runtime),
        ...legacySkillEntries(snapshot.state.runToolViews[command.runId] ?? runtime),
        refreshPlugins: true,
        workspaceBindingIds: run.workspaceBindings.map(binding => binding.workspaceId),
        previousProviderToolAliases: (snapshot.state.runToolViews[command.runId] ?? runtime).providerToolAliases,
        existingPresentation: capturedPresentation(runtime),
        rebindHost: { commandId: command.commandId, expectedBinding: command.expectedHostBinding, hostBinding: command.hostBinding },
      });
    } catch (error) {
      const failure = errorFact(asError(error));
      return this.recordRejection(command, failure.code, failure.message);
    }
    const preparedBinding = prepared.runtimeSnapshot.environment.hostBinding as typeof command.hostBinding | undefined;
    if (!same(preparedBinding, command.hostBinding)) {
      return this.recordRejection(command, 'host_rebind_preparation_mismatch', '准备的工具目录未绑定到所选窗口。');
    }
    return this.commitCommand(command, [{ type: 'run.host.rebound', sessionId: this.sessionId, runId: command.runId,
      payload: { commandId: command.commandId, previousBinding: command.expectedHostBinding, hostBinding: command.hostBinding,
        toolView: preparedToolView(prepared.runtimeSnapshot) },
    }], acceptedReply(command));
  }

  private async handlePermissions(command: Extract<ConversationCommand, { type: 'session.permissions.set' }>): Promise<CommandReply> {
    try { validatePermissionPatches(command.patches); }
    catch { return this.recordRejection(command, 'permission_settings_invalid', '权限设置无效。'); }
    const snapshot = await this.loadSnapshot();
    const events: NewSessionEvent[] = [{ type: 'session.permissions.updated', sessionId: this.sessionId,
      payload: { commandId: command.commandId, patches: command.patches } }];
    // A change to execution/access policy invalidates outstanding reusable grants, visibly.
    if (Object.keys(command.patches).some(key => ['agent.permissions.shell', 'agent.permissions.shellAccess', 'agent.permissions.commandRules', 'agent.permissions.commandDenylist', 'agent.permissions.networkRead', 'agent.permissions.external'].includes(key))) {
      events.push(...snapshot.state.shellAuthorizations.map(grant => ({ type: 'approval.revoked' as const,
        sessionId: this.sessionId, runId: grant.runId, payload: { commandId: command.commandId, authorityId: grant.authorityId } })));
    }
    const manualRun = snapshot.state.run && snapshot.state.runRuntimeSnapshots[snapshot.state.run.runId]?.planMode === 'manual';
    const mode = manualRun ? undefined : command.patches['agent.permissions.workspaceMutation'];
    if (mode === 'allow') {
      const pending = snapshot.state.pendingPlan;
      if (pending) events.push({ type: 'plan.cancelled', sessionId: this.sessionId, runId: pending.runId, callId: pending.callId,
        payload: { planId: pending.planId, revision: pending.revision, commandId: command.commandId } });
      const active = snapshot.state.activePlanRef;
      const plan = active && snapshot.state.plans.find(item => item.planId === active.planId && item.revision === active.revision);
      if (plan && snapshot.state.run?.runId === plan.runId && !isTerminal(snapshot.state.run.status)) events.push({
        type: 'plan.invalidated', sessionId: this.sessionId, runId: plan.runId,
        payload: { planId: plan.planId, revision: plan.revision, sourceFactRef: command.commandId, reason: 'Plan 已关闭。' } });
    }
    const reply = await this.commitCommand(command, events, acceptedReply(command));
    let reviewStarted = false;
    if (mode === 'review' && snapshot.state.pendingPlan && snapshot.state.pendingPlan.review?.status !== 'reviewing') {
      const plan = snapshot.state.pendingPlan;
      const admission = await this.#composition.kernel.planAdmission({ sessionId: this.sessionId, runId: plan.runId, mutationManifest: plan.mutationManifest });
      if (admission.source === 'review') {
        await this.withWrite(async () => {
          const current = await this.loadSnapshot();
          if (current.state.pendingPlan?.planId !== plan.planId || current.state.pendingPlan.revision !== plan.revision) return;
          await this.appendEvents([{ type: 'plan.review.requested', sessionId: this.sessionId, runId: plan.runId, callId: plan.callId,
            payload: { planId: plan.planId, revision: plan.revision, providerRequestId: this.#nextId('provider-request') } }], current);
          reviewStarted = true;
        });
      }
    }
    const resumePlan = Boolean(snapshot.state.pendingPlan && (mode === 'allow' || reviewStarted));
    if (resumePlan && snapshot.state.run?.status === 'waiting' && this.#active && snapshot.state.pendingPlan?.review?.status !== 'reviewing') await this.#active.task;
    if (!this.#active && snapshot.state.run?.status === 'waiting'
      && (snapshot.state.run.waitingReason === 'approval' || resumePlan)) {
      this.startLoop({ type: 'resume', runId: snapshot.state.run.runId });
    }
    return reply;
  }

  private async handleRevoke(command: Extract<ConversationCommand, { type: 'approval.revoke' }>): Promise<CommandReply> {
    const snapshot = await this.loadSnapshot();
    if (!snapshot.state.shellAuthorizations.some(grant => grant.runId === command.runId && grant.authorityId === command.authorityId)) {
      return this.recordRejection(command, 'approval_grant_missing', '该授权已经结束或撤销。');
    }
    return this.commitCommand(command, [{ type: 'approval.revoked', sessionId: this.sessionId, runId: command.runId,
      payload: { commandId: command.commandId, authorityId: command.authorityId } }], acceptedReply(command));
  }

  private async handleModelSettings(
    command: Extract<ConversationCommand, { type: 'session.model-settings.set' }>,
  ): Promise<CommandReply> {
    if (!command.settings || !validProfileId(command.settings.profileId)
      || !validReasoningOverride(command.settings.reasoningEffortOverride)) {
      return await this.recordRejection(command, 'session_model_settings_invalid', '对话模型设置无效。');
    }
    return await this.commitCommand(command, [{
      type: 'session.model-settings.updated', sessionId: this.sessionId,
      payload: { commandId: command.commandId, settings: { ...command.settings } },
    }], acceptedReply(command));
  }

  private async handleSubagentSettings(
    command: Extract<ConversationCommand, { type: 'session.subagent-settings.set' }>,
  ): Promise<CommandReply> {
    let settings;
    try {
      settings = decodeAgentSettings(command.settings);
      agentPresets(settings);
    } catch (error) {
      return this.recordRejection(command, 'agent_settings_invalid', error instanceof Error ? error.message : String(error));
    }
    return this.commitCommand(command, [{ type: 'session.subagent-settings.updated', sessionId: this.sessionId,
      payload: { commandId: command.commandId, settings } }], acceptedReply(command));
  }

  private async handleWorkspaceBindings(
    command: Extract<ConversationCommand, { type: 'session.workspaces.set' }>,
  ): Promise<CommandReply> {
    if (!Array.isArray(command.workspaceBindings) || !command.workspaceBindings.every(validWorkspaceBinding)
      || new Set(command.workspaceBindings.map(binding => binding.workspaceId)).size !== command.workspaceBindings.length) {
      return this.recordRejection(command, 'session_workspace_bindings_invalid', '工作区目录无效。');
    }
    const snapshot = await this.loadSnapshot();
    if (JSON.stringify(command.workspaceBindings) === JSON.stringify(snapshot.state.creationWorkspaceBindings)) {
      return this.commitCommand(command, [], acceptedReply(command));
    }
    const workspaceBindings = [...new Map([...command.workspaceBindings, ...snapshot.state.sessionDirectoryIndexes]
      .map(binding => [binding.workspaceId, { ...binding }])).values()];
    const events: NewSessionEvent[] = [{ type: 'session.workspaces.updated', sessionId: this.sessionId,
      payload: { commandId: command.commandId, baseBindings: structuredClone(command.workspaceBindings), workspaceBindings } }];
    const active = snapshot.state.activePlanRef;
    const plan = active && snapshot.state.plans.find(candidate => candidate.planId === active.planId && candidate.revision === active.revision);
    if (plan && snapshot.state.run && ['running', 'waiting'].includes(snapshot.state.run.status)
      && plan.runId === snapshot.state.run.runId
      && plan.mutationManifest.some(operation => !workspaceBindings.some(binding => binding.workspaceId === operation.workspaceId))) {
      events.push({ type: 'plan.invalidated', sessionId: this.sessionId, runId: plan.runId,
        payload: { planId: plan.planId, revision: plan.revision, reason: '工作区目录已移除。', sourceFactRef: command.commandId } });
    }
    return this.commitCommand(command, events, acceptedReply(command));
  }

  private async handleDirectoryIndexAttach(
    command: Extract<ConversationCommand, { type: 'session.directory-index.attach' }>,
  ): Promise<CommandReply> {
    if (!validWorkspaceBinding(command.workspaceBinding)) {
      return await this.recordRejection(
        command,
        'session_directory_index_invalid',
        '目录索引的 workspace identity 无效。',
      );
    }
    const snapshot = await this.loadSnapshot();
    if (snapshot.state.workspaceBindings.some((binding) => (
      binding.workspaceId === command.workspaceBinding.workspaceId
    ))) {
      return await this.recordRejection(
        command,
        'session_directory_index_duplicate',
        '该目录已经属于当前 Session 的有效目录集合。',
      );
    }
    const reply = await this.commitCommand(
      command,
      [{
        type: 'session.directory-index.attached',
        sessionId: this.sessionId,
        payload: {
          commandId: command.commandId,
          workspaceBinding: { ...command.workspaceBinding },
        },
      }],
      acceptedReply(command),
    );
    return reply;
  }

  private async handleDirectoryIndexDetach(
    command: Extract<ConversationCommand, { type: 'session.directory-index.detach' }>,
  ): Promise<CommandReply> {
    if (!validSessionIdentity(command.workspaceId)) {
      return await this.recordRejection(
        command,
        'session_directory_index_invalid',
        '目录索引的 workspaceId 无效。',
      );
    }
    const snapshot = await this.loadSnapshot();
    if (!snapshot.state.sessionDirectoryIndexes.some((binding) => (
      binding.workspaceId === command.workspaceId
    ))) {
      return await this.recordRejection(
        command,
        'session_directory_index_not_attached',
        '该目录不是当前 Session 可移除的对话目录索引。',
      );
    }
    const events: NewSessionEvent[] = [{
        type: 'session.directory-index.detached',
        sessionId: this.sessionId,
        payload: { commandId: command.commandId, workspaceId: command.workspaceId },
      }];
    const activePlan = snapshot.state.activePlanRef
      ? snapshot.state.plans.find((candidate) => (
          candidate.planId === snapshot.state.activePlanRef?.planId
          && candidate.revision === snapshot.state.activePlanRef.revision
        ))
      : undefined;
    if (activePlan?.mutationManifest.some((operation) => (
      operation.workspaceId === command.workspaceId
    ))) {
      events.push({
        type: 'plan.invalidated',
        sessionId: this.sessionId,
        runId: activePlan.runId,
        payload: {
          planId: activePlan.planId,
          revision: activePlan.revision,
          reason: `Plan 引用的 workspace binding 已从 Session 移除：${command.workspaceId}`,
          sourceFactRef: command.commandId,
        },
      });
    }
    const reply = await this.commitCommand(
      command,
      events,
      acceptedReply(command),
    );
    return reply;
  }

  private async handleProviderContinuation(
    command: Extract<ConversationCommand, { type: 'provider.continue' }>,
  ): Promise<CommandReply> {
    const { state, events } = await this.loadSnapshot();
    const alreadyAccepted = events.some(event => event.type === 'run.started' && event.payload.continuation?.runId === command.runId);
    if (alreadyAccepted) return this.commitCommand(command, [], acceptedReply(command));
    const run = state.run;
    const failure = state.failureSnapshots[command.runId];
    const started = events.find(event => event.type === 'run.started' && event.runId === command.runId);
    const turn = failure?.providerRequestId ? state.providerTurns[failure.providerRequestId] : undefined;
    if (run?.runId !== command.runId || run.status !== 'failed' || !failure || failure.pendingCallIds.length
      || !providerNeedsContinuation(failure.error) || !turn || turn.purpose === 'approvalReview' || turn.outcome !== 'failed'
      || started?.type !== 'run.started') {
      return this.recordRejection(command, 'provider_continuation_unavailable', '这次模型请求没有可继续的失败回执。');
    }
    const runtime = state.runRuntimeSnapshots[command.runId]!;
    const messageId = started.payload.inputMessageId;
    const original = state.messages.find(message => message.messageId === messageId
      && (message.role === 'user' || message.role === 'system' && (runtime.projectAssignment || started.payload.continuation)));
    if (!original) throw new Error('run_input_message_missing');
    const continuation = { runId: command.runId, providerRequestId: turn.providerRequestId,
      retryAt: failure.error.diagnostics?.providerError?.retryAt ?? 0 };
    return this.handleRunInput({ ...command, type: 'message.submit', runId: undefined, text: original.content,
      profileId: runtime.provider.profileId, reasoningEffortOverride: runtime.provider.reasoningEffortOverride ?? null,
      ...(runtime.planMode ? { planMode: runtime.planMode } : {}),
      ...(run.hostBinding ? { hostBinding: run.hostBinding } : {}),
    }, original.content, null, undefined, undefined, { command, messageId, continuation });
  }

  private async handleMessage(
    command: Extract<ConversationCommand, { type: 'message.submit' }>,
    assignment?: AgentAssignmentStart,
  ): Promise<CommandReply> {
    return await this.handleRunInput(command, command.text, null, undefined, assignment);
  }

  private async handleFocus(
    command: Extract<ConversationCommand, { type: 'context.focus' }>,
  ): Promise<CommandReply> {
    return await this.handleRunInput(command, command.task, command.task);
  }

  private async handleMessageEdit(command: Extract<ConversationCommand, { type: 'message.edit' }>): Promise<CommandReply> {
    const snapshot = await this.loadSnapshot();
    if (snapshot.state.run && !isTerminal(snapshot.state.run.status)) {
      return await this.recordRejection(command, 'message_edit_run_active', '请等待当前任务结束后再编辑重跑。');
    }
    if (command.expectedRevision !== snapshot.state.revision) {
      return await this.recordRejection(command, 'message_edit_stale', '会话内容已变化，请重新选择要编辑的消息。');
    }
    const original = snapshot.state.messages.find((message) => message.messageId === command.messageId);
    const accepted = snapshot.events.find((event) => event.type === 'input.accepted'
      && event.payload.messageId === command.messageId);
    const started = snapshot.events.find((event) => event.type === 'run.started'
      && event.payload.inputMessageId === command.messageId);
    if (!original || original.role !== 'user' || original.replyToInteraction || !accepted || !started) {
      return await this.recordRejection(command, 'message_edit_target_invalid', '只能编辑已结束任务的起始用户消息。');
    }
    const revised: Extract<NewSessionEvent, { type: 'conversation.revised' }> = {
      type: 'conversation.revised', sessionId: this.sessionId,
      payload: { commandId: command.commandId, messageId: command.messageId,
        fromSequence: accepted.sequence, throughSequence: snapshot.state.revision },
    };
    return await this.handleRunInput({
      schemaVersion: command.schemaVersion, type: 'message.submit', commandId: command.commandId,
      sessionId: this.sessionId, text: command.text,
      ...(started.type === 'run.started' && started.payload.runtimeSnapshot.planMode ? { planMode: started.payload.runtimeSnapshot.planMode } : {}),
      filesystemReferences: original.filesystemReferences,
      pluginSelections: original.pluginSelections,
      ...(original.guidanceReferences ? { guidanceReferences: original.guidanceReferences } : {}),
      ...(command.hostBinding ? { hostBinding: command.hostBinding } : {}),
    }, command.text, null, { command, revised });
  }

  private async handleRunInput(
    command: Extract<ConversationCommand, { type: 'message.submit' | 'context.focus' }>,
    submittedText: string,
    focusTask: string | null,
    edit?: { command: Extract<ConversationCommand, { type: 'message.edit' }>; revised: Extract<NewSessionEvent, { type: 'conversation.revised' }> },
    assignment?: AgentAssignmentStart,
    continuation?: { command: Extract<ConversationCommand, { type: 'provider.continue' }>; messageId: string; continuation: ProviderContinuation },
    projectRunId?: string,
    dutyReadOnly = false,
    projectOpinion = false,
    projectWorkspaceBindings?: readonly WorkspaceBindingDisplay[],
  ): Promise<CommandReply> {
    const journalCommand = continuation?.command ?? edit?.command ?? command;
    const manualPlan = command.type === 'message.submit' && command.planMode === 'manual';
    if (manualPlan && !submittedText.trim()) {
      return await this.recordRejection(journalCommand, 'plan_task_empty', '/plan 后请说明需要制定计划的工作。');
    }
    if (!continuation && !submittedText.trim() && (command.type === 'context.focus' || !command.filesystemReferences?.length)) {
      if (command.type === 'context.focus') {
        return await this.recordRejection(
          command,
          'context_focus_task_empty',
          '/focus 后请说明接下来要关注什么。',
        );
      }
      return await this.recordRejection(journalCommand, 'message_empty', '用户消息不能为空。');
    }
    if (command.profileId !== undefined && !validProfileId(command.profileId)) {
      return await this.recordRejection(command, 'llm_profile_invalid', '模型 Profile 标识无效。');
    }
    if (command.reasoningEffortOverride !== undefined && !validReasoningOverride(command.reasoningEffortOverride)) {
      return await this.recordRejection(command, 'session_model_settings_invalid', '推理强度无效。');
    }
    const filesystemReferenceError = validateFilesystemReferences(command.filesystemReferences);
    if (filesystemReferenceError) {
      return await this.recordRejection(
        command,
        'message_filesystem_reference_invalid',
        filesystemReferenceError,
      );
    }
    const queued = await this.withWrite(async () => {
      const current = await this.loadSnapshot();
      const run = current.state.run;
      if (command.type === 'message.submit' && command.runId !== undefined
        && (!run || run.runId !== command.runId || !['running', 'waiting'].includes(run.status))) {
        return await this.commitCommandWithinWrite(command, [], {
          ...acceptedReply(command), status: 'rejected',
          error: { code: 'queued_input_run_unavailable', message: '该消息所属的运行已结束或不再接收输入；消息未进入其他运行。' },
        });
      }
      if (!run || !['running', 'waiting'].includes(run.status)) return null;
      if (projectRunId) throw new Error('project_member_busy');
      if (assignment) return this.commitCommandWithinWrite(command, [], {
        ...acceptedReply(command), status: 'rejected', error: {code:'agent_busy', message:'Agent is already running a different assignment.'},
      });
      if (manualPlan) {
        return await this.commitCommandWithinWrite(command, [], {
          ...acceptedReply(command), status: 'rejected',
          error: { code: 'plan_run_active', message: '本轮仍在进行；如需先制定计划，请在本轮结束后使用 /plan。' },
        });
      }
      if (command.type === 'context.focus') {
        return await this.commitCommandWithinWrite(command, [], {
          ...acceptedReply(command), status: 'rejected',
          error: { code: 'context_focus_run_active', message: '本轮仍在进行；普通消息可以排队。如需压缩上下文，请在本轮结束后使用 /focus。' },
        });
      }
      const runtime = current.state.runRuntimeSnapshots[run.runId];
      if (!runtime) throw new Error('run_runtime_snapshot_missing');
      let incompatible: string | undefined;
      if (
        command.profileId !== undefined && command.profileId !== runtime.provider.profileId
        || command.reasoningEffortOverride !== undefined
          && command.reasoningEffortOverride !== (runtime.provider.reasoningEffortOverride ?? null)
      ) {
        incompatible = '当前运行的模型设置已固定，排队消息不能替换本轮模型或推理设置。';
      }
      if (incompatible) {
        return await this.commitCommandWithinWrite(command, [], {
          ...acceptedReply(command), status: 'rejected',
          error: { code: 'queued_input_runtime_change', message: incompatible },
        });
      }
      return await this.commitCommandWithinWrite(command, [{
        type: 'input.queued', sessionId: this.sessionId, runId: run.runId,
        payload: {
          commandId: command.commandId, messageId: this.#nextId('message'), text: submittedText,
          ...(command.guidanceReferences?.length ? {guidanceReferences:structuredClone(command.guidanceReferences)} : {}),
          ...(command.filesystemReferences?.length ? { filesystemReferences: command.filesystemReferences.map((reference) => ({ ...reference })) } : {}),
          ...(command.pluginSelections?.length ? { pluginSelections: command.pluginSelections.map((selection) => ({ ...selection })) } : {}),
        },
      }], acceptedReply(command));
    });
    if (queued) return queued;
    // A final turn may already be releasing its runtime; wait for that owned task
    // before admitting the next run, without blocking other Sessions.
    if (this.#active) await this.#active.task;
    const current = await this.loadSnapshot();
    const before = edit ? loopSnapshot(this.sessionId, [...current.journalEvents, {
      ...edit.revised, schemaVersion: SESSION_EVENT_VERSION, eventId: `preflight:${command.commandId}`,
      sequence: current.state.revision + 1, occurredAt: '1970-01-01T00:00:00.000Z',
    }]) : current;
    if (before.state.run && !isTerminal(before.state.run.status)) {
      return await this.recordRejection(command, 'run_release_pending', '当前运行尚未完成资源释放。');
    }
    const recipe = recipeForMode(before.state.recipe, before.state.mode);
    const controls = recipe.tools?.controls;
    if (manualPlan && ((controls && !controls.includes('plan.publish'))
      || (recipe.configuration ?? before.state.agentContext?.configuration)?.controls.id === 'none')) {
      return await this.recordRejection(journalCommand, 'plan_tool_unavailable', '当前 Agent 的工具范围不包含提交计划。');
    }
    await this.configureMode(before.state.mode);
    const messageId = continuation?.messageId ?? this.#nextId('message');
    const runId = projectRunId ?? this.#nextId('run');
    const profileId = command.profileId ?? before.state.modelSettings?.profileId ?? this.#profileId;
    const reasoningEffortOverride = command.reasoningEffortOverride !== undefined
      ? command.reasoningEffortOverride
      : before.state.modelSettings && profileId === before.state.modelSettings.profileId
        ? before.state.modelSettings.reasoningEffortOverride : null;
    // A delegated resource is a readable address, not a new working directory.
    const directoryReferences = assignment || projectRunId ? [] : command.filesystemReferences?.filter(reference => reference.kind === 'directory') ?? [];
    const runWorkspaceBindings = appendResourceBindings(projectWorkspaceBindings ?? before.state.workspaceBindings, directoryReferences);
    const previousRun = before.state.run?.runId;
    const previousView = previousRun ? before.state.runToolViews[previousRun] ?? before.state.runRuntimeSnapshots[previousRun] : undefined;
    const pluginRun = before.events.findLast(event => event.type === 'run.started'
      && event.payload.runtimeSnapshot.toolSelection?.plugins !== false);
    const pluginView = pluginRun?.type === 'run.started'
      ? before.state.runToolViews[pluginRun.runId] ?? pluginRun.payload.runtimeSnapshot : undefined;
    const readerSelections = recipe.tools?.plugins === false ? [] : [...new Set([
      ...(pluginView?.selectedPlugins.plugins.map(plugin => plugin.uri) ?? []), ...linkedReaderUris(submittedText, recipe),
    ])];
    const prepared = await this.prepareRun({
      sessionId: this.sessionId,
      runId,
      workspaceBindingIds: runWorkspaceBindings.map(binding => binding.workspaceId),
      projectInstructionBindingIds: (projectWorkspaceBindings ?? before.state.creationWorkspaceBindings).map(binding => binding.workspaceId),
      ...skillScopeInputs(before.events, before.state.creationWorkspaceBindings),
      previousProviderToolAliases: previousView?.providerToolAliases,
      ...legacySkillEntries(pluginView),
      ...(readerSelections.length ? {
        inheritedPluginSelections: readerSelections.flatMap(uri => {
          const selection = { selectionId: this.#nextId('plugin-selection'), uri, label: uri.slice(0, 160) };
          const previous = pluginView?.selectedPlugins.plugins.find(plugin => plugin.uri === uri);
          return previous ? continuingPluginSelection(previous, selection) : [selection];
        }),
      } : {}),
      environment: savedSessionEnvironment(before.events),
      ...(command.hostBinding ? { hostBinding: { ...command.hostBinding } } : {}),
      ...(profileId ? { profileId } : {}),
      ...(reasoningEffortOverride ? { reasoningEffortOverride } : {}),
      ...(command.pluginSelections?.length
        ? { pluginSelections: command.pluginSelections.map((selection) => ({ ...selection })) }
        : {}),
    });
    if (prepared.runtimeSnapshot.mode !== undefined && prepared.runtimeSnapshot.mode !== before.state.mode) {
      await this.#composition.runPreparation.release({ sessionId: this.sessionId, runId,
        kernelCatalogSnapshotRef: prepared.runtimeSnapshot.kernelCatalogSnapshotRef });
      return this.recordRejection(journalCommand, 'session_mode_preparation_mismatch', '运行模式与已保存的会话选择不一致。');
    }
    // Older continuations did not copy project restrictions. Recover them from
    // the Host-recorded owner of the same input when resuming across versions.
    const earlierProjectAssignment = continuation && before.events.find(event => event.type === 'run.started'
      && event.payload.inputMessageId === messageId && event.payload.runtimeSnapshot?.projectAssignment);
    const continuedAssignment = earlierProjectAssignment?.type === 'run.started' ? earlierProjectAssignment.payload.runtimeSnapshot : undefined;
    const runtimeSnapshot = { ...prepared.runtimeSnapshot, mode: before.state.mode,
      collaborationRole: before.state.mode === 'minimal' ? 'standard' as const : before.state.collaborationRole,
      ...(projectRunId || continuedAssignment ? { projectAssignment: true as const } : {}),
      ...(dutyReadOnly || continuedAssignment?.dutyReadOnly ? { dutyReadOnly: true as const } : {}),
      ...(projectOpinion || continuedAssignment?.projectOpinion ? { projectOpinion: true as const } : {}),
      ...(manualPlan ? { planMode: 'manual' as const } : {}),
      ...(!this.#agents && prepared.runtimeSnapshot.agentToolsEnabled ? { agentToolsEnabled: false } : {}),
    };
    const previousProvider = previousRun ? before.state.runRuntimeSnapshots[previousRun]?.provider : undefined;
    const contextStart = previousProvider && !sameModelContext(previousProvider, runtimeSnapshot.provider)
      ? { historyThroughSequence: before.state.revision, previousProfileId: previousProvider.profileId } : undefined;
    if (continuation && contextStart) {
      await this.#composition.runPreparation.release({ sessionId: this.sessionId, runId,
        kernelCatalogSnapshotRef: runtimeSnapshot.kernelCatalogSnapshotRef });
      return this.recordRejection(journalCommand, 'provider_continuation_model_changed', '模型连接已变更，请选择当前模型后继续对话。');
    }
    if ((contextStart || before.state.contextHandoff?.status === 'reading')
      && !runtimeSnapshot.tools.some(tool => tool.name === 'session.read' && tool.availability === 'callable')) {
      await this.#composition.runPreparation.release({ sessionId: this.sessionId, runId,
        kernelCatalogSnapshotRef: runtimeSnapshot.kernelCatalogSnapshotRef });
      return this.recordRejection(journalCommand, 'model_handoff_reader_unavailable', '当前 Agent 的工具范围不支持读取会话历史，不能接手。');
    }
    const inputEvents: NewSessionEvent[] = [
      ...(edit ? [edit.revised] : []),
      {
        type: 'session.model-settings.updated',
        sessionId: this.sessionId,
        payload: { commandId: command.commandId, settings: { profileId: runtimeSnapshot.provider.profileId,
          reasoningEffortOverride: before.state.agentContext ? runtimeSnapshot.provider.reasoningEffort ?? null : reasoningEffortOverride } },
      },
      {
        type: 'input.accepted',
        sessionId: this.sessionId,
        payload: {
          commandId: command.commandId,
          messageId,
          text: submittedText,
          ...(command.guidanceReferences?.length ? {guidanceReferences:structuredClone(command.guidanceReferences)} : {}),
          ...(command.pluginSelections?.length
            ? { pluginSelections: command.pluginSelections.map((selection) => ({ ...selection })) }
            : {}),
        },
      },
      {
        type: 'message.committed',
        sessionId: this.sessionId,
        payload: {
          messageId,
          role: projectRunId ? 'system' : 'user',
          ...(assignment ? { assignmentTaskId: assignment.taskId } : {}),
          content: submittedText,
          ...(command.guidanceReferences?.length ? {guidanceReferences:structuredClone(command.guidanceReferences)} : {}),
          ...(command.filesystemReferences?.length
            ? {
                filesystemReferences: command.filesystemReferences.map((reference) => ({
                  ...reference,
                })),
              }
            : {}),
          ...(command.pluginSelections?.length
            ? { pluginSelections: command.pluginSelections.map((selection) => ({ ...selection })) }
            : {}),
        },
      },
      ...directoryBindingEvents(this.sessionId, command.commandId, before.state.workspaceBindings, directoryReferences),
    ];
    const events: NewSessionEvent[] = [
      ...(continuation ? [] : inputEvents),
      {
        type: 'run.started',
        sessionId: this.sessionId,
        runId,
        payload: {
          inputMessageId: messageId,
          workspaceBindings: runWorkspaceBindings,
          runtimeSnapshot,
          ...(contextStart ? { contextStart } : {}),
          ...(continuation ? { continuation: continuation.continuation } : {}),
        },
      },
    ];
    if (focusTask !== null && !contextStart && before.state.contextHandoff?.status !== 'reading') {
      events.push({
        type: 'context.compaction.requested',
        sessionId: this.sessionId,
        runId,
        payload: {
          compactionId: this.#nextId('compaction'),
          providerRequestId: this.#nextId('provider-request'),
          trigger: 'userFocus',
          coveredThroughSequence: before.state.revision,
          focus: focusTask,
          commandId: command.commandId,
        },
      });
    }
    let reply: CommandReply;
    try {
      reply = await this.commitCommand(
        journalCommand,
        events,
        acceptedReply(command),
      );
    } catch (error) {
      try {
        await this.#composition.runPreparation.release({
          sessionId: this.sessionId,
          runId,
          kernelCatalogSnapshotRef: runtimeSnapshot.kernelCatalogSnapshotRef,
        });
      } catch (releaseError) {
        throw new AggregateError([error, releaseError], 'run_admission_release_failed');
      }
      throw error;
    }
    await assignment?.beforeRunStart(runId);
    this.startLoop({ type: 'start', runId });
    return reply;
  }

  private async handleMessageFeedback(
    command: Extract<ConversationCommand, { type: 'message.feedback.set' }>,
  ): Promise<CommandReply> {
    if (!validSessionIdentity(command.messageId)) {
      return await this.recordRejection(
        command,
        'message_feedback_target_invalid',
        '反馈目标消息标识无效。',
      );
    }
    const snapshot = await this.loadSnapshot();
    const message = snapshot.state.messages.find((candidate) => (
      candidate.messageId === command.messageId
    ));
    if (!message || message.role !== 'assistant') {
      return await this.recordRejection(
        command,
        'message_feedback_target_missing',
        '反馈只能关联当前 Session 中已有的 Assistant 消息。',
      );
    }
    const reply = await this.commitCommand(
      command,
      [{
        type: 'message.feedback.updated',
        sessionId: this.sessionId,
        payload: {
          commandId: command.commandId,
          messageId: command.messageId,
          feedback: command.feedback,
        },
      }],
      acceptedReply(command),
    );
    return reply;
  }

  private async handleInteraction(
    command: Extract<ConversationCommand, { type: 'interaction.respond' }>,
  ): Promise<CommandReply> {
    let resume = false;
    const reply = await this.withWrite(async () => {
      const snapshot = await this.loadSnapshot();
      const interaction = snapshot.state.interactions.find(item => item.interactionId === command.interactionId
        && item.runId === command.runId && item.status === 'pending');
      const run = snapshot.state.run;
      const continuing = interaction?.mode === 'continue';
      if (!interaction || run?.runId !== command.runId || !['running', 'waiting'].includes(run.status)
        || !continuing && (run.status !== 'waiting' || run.waitingReason !== 'userInput')) {
        return this.commitCommandWithinWrite(command, [], { ...acceptedReply(command), status: 'rejected',
          error: { code: 'interaction_not_pending', message: '该交互请求已经关闭或不属于当前运行。' } });
      }
      const response = command.response.trim();
      if (!validInteractionResponse(interaction, response)) {
        return this.commitCommandWithinWrite(command, [], { ...acceptedReply(command), status: 'rejected',
          error: { code: 'interaction_response_invalid', message: '响应不符合当前交互请求。' } });
      }
      const messageId = this.#nextId('message');
      const events: NewSessionEvent[] = [continuing ? {
        type: 'input.queued', sessionId: this.sessionId, runId: command.runId,
        payload: { commandId: command.commandId, messageId, text: response, interactionId: interaction.interactionId },
      } : {
        type: 'input.accepted', sessionId: this.sessionId,
        payload: { commandId: command.commandId, messageId, text: response },
      }, {
        type: 'interaction.resolved', sessionId: this.sessionId, runId: command.runId,
        payload: { interactionId: interaction.interactionId, commandId: command.commandId, response },
      }];
      if (!continuing) events.push({ type: 'message.committed', sessionId: this.sessionId, runId: command.runId,
        payload: { messageId, role: 'user', content: response } });
      // A reply never answers an outstanding Plan/permission or another blocking question.
      resume = run.status === 'waiting' && run.waitingReason === 'userInput'
        && !snapshot.state.interactions.some(item => item !== interaction && item.runId === run.runId
          && item.status === 'pending' && item.mode !== 'continue');
      return this.commitCommandWithinWrite(command, events, acceptedReply(command));
    });
    if (resume) {
      // The waiting fact may be visible just before the owned Loop task returns.
      // Join that task; never start a second Loop beside it.
      if (this.#active) await this.#active.task;
      this.startLoop({ type: 'resume', runId: command.runId });
    }
    return reply;
  }

  private async handleApproval(
    command: Extract<ConversationCommand, { type: 'approval.respond' }>,
  ): Promise<CommandReply> {
    const snapshot = await this.loadSnapshot();
    const approval = snapshot.state.pendingApprovals.find(item => item.approvalId === command.approvalId);
    if (
      !approval
      || approval.approvalId !== command.approvalId
      || approval.callId !== command.callId
      || approval.runId !== command.runId
      || snapshot.state.run?.runId !== command.runId
      || !['running', 'waiting'].includes(snapshot.state.run.status)
    ) {
      return await this.recordRejection(
        command,
        'approval_not_pending',
        '该 effect 裁决已经关闭或不属于当前运行。',
      );
    }
    if (command.authorizationScope && (command.decision !== 'allow' || !(approval.preview.authorizationScopes ?? [approval.preview.authorizationScope]).includes(command.authorizationScope))) {
      return await this.recordRejection(command, 'approval_scope_invalid', '当前操作未提供该授权范围。');
    }
    const reply = await this.commitCommand(
      command,
      [{
        type: 'approval.resolved',
        sessionId: this.sessionId,
        runId: command.runId,
        callId: command.callId,
        payload: {
          approvalId: command.approvalId,
          commandId: command.commandId,
          decision: command.decision,
          source: 'user',
          authorityId: this.#nextId('authority'),
          ...(command.authorizationScope ? { authorizationScope: command.authorizationScope } : {}),
        },
      }],
      acceptedReply(command),
    );
    if (!this.#active) this.startLoop({ type: 'resume', runId: command.runId });
    return reply;
  }

  private async handlePlan(
    command: Extract<ConversationCommand, { type: 'plan.respond' }>,
  ): Promise<CommandReply> {
    const snapshot = await this.loadSnapshot();
    const plan = snapshot.state.pendingPlan;
    const mode = snapshot.state.publishedPermissions?.['agent.permissions.workspaceMutation']
      ?? snapshot.state.permissionOverrides['agent.permissions.workspaceMutation']
      ?? snapshot.state.runRuntimeSnapshots[command.runId]?.permissions['agent.permissions.workspaceMutation'];
    const manualTakeover = mode === 'plan' && plan?.review?.status === 'reviewing'
      && snapshot.state.run?.status === 'running' && this.#active?.runId === command.runId;
    if (
      !plan
      || plan.planId !== command.planId
      || plan.revision !== command.revision
      || plan.runId !== command.runId
      || snapshot.state.run?.runId !== command.runId
      || !manualTakeover && (snapshot.state.run.status !== 'waiting' || snapshot.state.run.waitingReason !== 'plan')
    ) {
      return await this.recordRejection(
        command,
        'plan_not_pending',
        '该 Plan 已关闭、已变化或不属于当前运行。',
      );
    }
    if (command.response.kind === 'confirm' && plan.workspaceRequests?.some(request =>
      !snapshot.state.workspaceBindings.some(binding => binding.workspaceId === request.workspaceId))) {
      return this.recordRejection(command, 'plan_workspace_binding_required', '请先确认将所列目录加入工作区。');
    }
    if (command.response.kind === 'requestRevision' && !command.response.text.trim()) {
      return await this.recordRejection(
        command,
        'plan_response_invalid',
        'Plan 修订说明不能为空。',
      );
    }

    const events: NewSessionEvent[] = [];
    if (command.response.kind === 'confirm') {
      events.push(...confirmationFacts(snapshot.state, plan, command.commandId, 'user', this.#nextId));
    } else if (command.response.kind === 'requestRevision') {
      const messageId = this.#nextId('message');
      events.push({
        type: 'input.accepted',
        sessionId: this.sessionId,
        payload: { commandId: command.commandId, messageId, text: command.response.text },
      });
      events.push({
        type: 'plan.revision.requested',
        sessionId: this.sessionId,
        runId: command.runId,
        callId: plan.callId,
        payload: {
          planId: plan.planId,
          revision: plan.revision,
          commandId: command.commandId,
          text: command.response.text,
        },
      });
      events.push({
        type: 'message.committed',
        sessionId: this.sessionId,
        runId: command.runId,
        payload: { messageId, role: 'user', content: command.response.text },
      });
    } else {
      events.push({
        type: 'plan.cancelled',
        sessionId: this.sessionId,
        runId: command.runId,
        callId: plan.callId,
        payload: {
          planId: plan.planId,
          revision: plan.revision,
          commandId: command.commandId,
        },
      });
    }
    const reply = await this.commitCommand(command, events, acceptedReply(command));
    if (command.response.kind === 'cancel') {
      if (this.#active?.runId === command.runId) {
        this.#active.controller.abort('user_cancelled_plan');
        await this.#active.task;
      } else {
        await this.runLoop({ type: 'cancel', runId: command.runId });
      }
    } else if (!manualTakeover) {
      if (this.#active) await this.#active.task;
      this.startLoop({ type: 'resume', runId: command.runId });
    }
    return reply;
  }

  private async handleToolCancel(command: Extract<ConversationCommand, {type: 'tool.cancel'}>): Promise<CommandReply> {
    const snapshot = await this.loadSnapshot();
    const request = snapshot.events.findLast(event => event.type === 'tool.requested'
      && event.runId === command.runId && event.callId === command.callId);
    if (snapshot.state.run?.runId !== command.runId || isTerminal(snapshot.state.run.status)
      || request?.type !== 'tool.requested') return this.recordRejection(command, 'tool_not_active', '该命令不属于当前运行。');
    const job = Object.values(snapshot.state.processes).find(job => job.callId === command.callId && job.runId === command.runId);
    // This control path never waits for a Provider response or aborts the Run.
    if (job) {
      await this.#composition.kernel.readProcesses({sessionId: this.sessionId, runId: command.runId, cancelJobId: job.jobId});
      await this.ensureProcesses(command.runId);
      await this.#processes?.sync();
    } else {
      await this.#composition.kernel.cancel(command.callId, request.payload.attemptId);
    }
    return this.commitCommand(command, [], acceptedReply(command));
  }

  private async handleCancel(
    command: Extract<ConversationCommand, { type: 'run.cancel' }>,
  ): Promise<CommandReply> {
    const snapshot = await this.loadSnapshot();
    if (!snapshot.state.run || snapshot.state.run.runId !== command.runId) {
      return await this.recordRejection(command, 'run_not_current', '取消目标不是当前运行。');
    }
    if (isTerminal(snapshot.state.run.status)) {
      return await this.recordRejection(command, 'run_already_settled', '运行已经结束。');
    }
    const plan = snapshot.state.pendingPlan;
    const reply = await this.commitCommand(
      command,
      plan
        ? [{
            type: 'plan.cancelled',
            sessionId: this.sessionId,
            runId: command.runId,
            callId: plan.callId,
            payload: {
              planId: plan.planId,
              revision: plan.revision,
              commandId: command.commandId,
            },
          }]
        : [],
      acceptedReply(command),
    );
    if (this.#active?.runId === command.runId) {
      this.#active.controller.abort('user_cancelled');
      await this.#active.task;
    } else if (snapshot.state.run.status === 'releasing' || snapshot.state.run.status === 'releaseFailed') {
      const settlement = snapshot.state.pendingRunSettlements[command.runId];
      if (!settlement) throw new Error('run_finishing_settlement_missing');
      await this.withRuntimeActivity(() => this.finalizeRunRuntime(snapshot, command.runId, settlement));
    } else {
      await this.runLoop({ type: 'cancel', runId: command.runId });
    }
    return reply;
  }

  private startLoop(command: LoopCommand): void {
    if (this.#active) throw new Error('session_run_already_active');
    this.#assistantDraft = null;
    const controller = new AbortController();
    const active: ActiveRun = { runId: command.runId, controller, task: Promise.resolve() };
    active.task = this.runLoop(command, controller.signal)
      .then(() => undefined)
      .catch(async (error: unknown) => {
        this.#loopFailure = await this.containLoopFailure(command.runId, error);
      })
      .finally(() => {
        controller.abort();
        if (this.#active === active) this.#active = undefined;
        this.#onLoopFinished?.();
        this.notifyActivityChanged();
        for (const wake of this.#changes) wake();
      });
    this.#active = active;
    this.notifyActivityChanged();
  }

  private async runLoop(
    command: LoopCommand,
    signal = new AbortController().signal,
  ): Promise<void> {
    await this.withWrite(async () => {
      const current = await this.loadSnapshot();
      const timing = this.#timing.started(command.runId);
      if (timing) await this.appendEvents([timing], current);
    });
    const snapshot = await this.loadSnapshot();
    const view = snapshot.state.runToolViews[command.runId] ?? snapshot.state.runRuntimeSnapshots[command.runId];
    const runtime = snapshot.state.runRuntimeSnapshots[command.runId];
    const inbox = command.type !== 'cancel' && runtime && usesProjectInbox(runtime) && this.#agents?.mailbox
      ? this.#agents.mailbox(command.runId, runtime.collaborationRole === 'planner', payload => this.withWrite(async () => {
        const current = await this.loadSnapshot();
        if (current.events.some(event => event.type === 'agent.message.received' && event.payload.deliveryId === payload.deliveryId)) return;
        if (current.state.run?.runId !== command.runId || isTerminal(current.state.run.status)) throw new Error('project_recipient_run_finished');
        await this.appendEvents([{ type: 'agent.message.received', sessionId: this.sessionId, runId: command.runId, payload }], current);
      }), signal) : undefined;
    void inbox?.listen();
    const hasProcessActivity = view?.tools.some(tool => tool.origin === 'coreBuiltin' && tool.name === 'process' && tool.availability === 'callable')
      || Object.values(snapshot.state.processes).some(job => job.runId === command.runId);
    if (hasProcessActivity) await this.ensureProcesses(command.runId);
    const runner = this.#composition.runner ?? { run: runAgentLoop };
    const result = await runner.run(
      snapshot,
      command,
      {
        composition: this.#composition,
        capabilities: this.#capabilities,
        ...(this.#agents ? { agents: this.#agents } : {}),
        sessionOperation: (runId, operation, signal) => this.sessionOperation(runId, operation, signal),
        waitForInput: async (runId, wait, signal) => {
          // Recreate missing child result leases before subscribing to the ordinary
          // inbox. A journal terminal wakes it like any other input, even after reload.
          this.#agents?.reattach(runId, (await this.loadSnapshot()).state.agentTasks);
          if (!hasProcessActivity) return this.waitForInput(runId, signal, undefined, undefined, wait);
          await this.ensureProcesses(runId);
          await this.#processes?.sync();
          const current = await this.loadSnapshot();
          if (Object.values(current.state.processes).some(job => job.runId === runId && job.status === 'active')) {
            await this.waitForProcesses(runId, signal, undefined, undefined, wait);
            return {};
          }
          return this.waitForInput(runId, signal, undefined, undefined, wait);
        },
        ...(hasProcessActivity ? {
          activity: createProcessActivity(command.runId,
            async () => { await this.ensureProcesses(command.runId); await this.#processes?.sync(); },
            (signal, jobIds, timeoutSeconds) => this.waitForProcesses(command.runId, signal, jobIds, timeoutSeconds)),
        } : {}),
        waitForChange: (revision, signal, permissions) => this.waitForChange(revision, signal, permissions),
        readSnapshot: () => this.withWrite(() => this.loadSnapshot()),
        commit: (events) => this.withWrite(async () => {
          const current = await this.loadSnapshot();
          const batch = typeof events === 'function' ? events(current) : Array.isArray(events) ? events : [events];
          await this.appendEvents(batch, current);
          return await this.loadSnapshot();
        }),
        takeQueuedInputs: async (runId) => {
          signal.throwIfAborted();
          await inbox?.drain();
          // A newly admitted job must publish completion while tool preparation waits.
          await this.ensureProcesses(runId);
          const captured = await this.withWrite(async () => {
            signal.throwIfAborted();
            const current = await this.loadSnapshot();
            const queued = current.state.queuedInputs.filter((input) => input.runId === runId);
            const runtime = current.state.runRuntimeSnapshots[runId];
            if (!runtime) throw new Error('run_runtime_snapshot_missing');
            const activeView = current.state.runToolViews[runId] ?? runtime;
            const initialSelections = viewPluginSelections(current, runId, activeView);
            const explicit = queued.flatMap(input => input.pluginSelections);
            // A previously selected project can disappear when the user changes directories,
            // even while another new selection is required by a queued input.
            const optional = initialSelections.filter(s => explicit.length && (s.previousMcpRegistration !== undefined
              || (s.uri.endsWith('@project') || s.uri.endsWith('@user')) && !explicit.some(e => e.uri === s.uri)));
            const selections = [...new Map([...initialSelections.filter(s => !optional.includes(s)), ...explicit]
              .map((selection) => [selection.uri, selection])).values()];
            const recipe = recipeForMode(current.state.recipe, current.state.mode);
            const linked = [...new Set(queued.flatMap(input => linkedReaderUris(input.text, recipe)))];
            const directories = queued.flatMap(input => input.filesystemReferences.filter(ref => ref.kind === 'directory'));
            const bindingIds = (bindings: typeof current.state.workspaceBindings) => appendResourceBindings(bindings, directories).map(b => b.workspaceId);
            if (current.state.run?.runId !== runId) throw new Error('run_runtime_preparation_stale');
            return { queued, runtime, activeView, selections, optional, linked, bindingIds, initialIds: bindingIds(current.state.run.workspaceBindings),
              discovery: skillScopeInputs(current.events, current.state.creationWorkspaceBindings) };
          });
          const { runtime, activeView, selections, linked } = captured;
          signal.throwIfAborted();
          // Preparation owns run resources. Drain admitted I/O before cancellation
          // releases the run; never hold the Actor write queue while it is pending.
          const prepare = (workspaceBindingIds: string[]) => activeView.skillReferences !== undefined || selections.length || activeView.selectedPlugins.plugins.length
            || activeView.tools.some(tool => tool.name === 'plugin.search' && tool.availability === 'callable')
            ? this.prepareRun({
              sessionId: this.sessionId, runId, profileId: runtime.provider.profileId,
              environment: runtime.environment,
              ...(runtime.provider.reasoningEffortOverride ? { reasoningEffortOverride: runtime.provider.reasoningEffortOverride } : {}),
              workspaceBindingIds,
              ...captured.discovery,
              pluginSelections: selections,
              ...legacySkillEntries(activeView),
              inheritedPluginSelections: [...captured.optional, ...linked.map(uri => ({
                selectionId: this.#nextId('plugin-selection'), uri, label: uri.slice(0, 160),
              }))],
              previousProviderToolAliases: activeView.providerToolAliases,
              existingPresentation: capturedPresentation(runtime),
              refreshPlugins: !captured.queued.some(input => input.pluginSelections.length),
            }) : undefined;
          const publish = (prepared: Awaited<ReturnType<typeof prepare>>, ids: string[]) => this.withWrite(async () => {
            const current = await this.loadSnapshot();
            signal.throwIfAborted();
            const currentView = current.state.runToolViews[runId] ?? current.state.runRuntimeSnapshots[runId];
            if (current.state.run?.runId !== runId || isTerminal(current.state.run.status)
              || currentView?.kernelCatalogSnapshotRef !== activeView.kernelCatalogSnapshotRef) {
              throw new Error('run_runtime_preparation_stale');
            }
            if (prepared) {
              const now = captured.bindingIds(current.state.run.workspaceBindings);
              if (now.length !== ids.length || now.some((id, i) => id !== ids[i])) return { retryWith: now };
            }
            // Inputs arriving during preparation belong to a later request boundary.
            const capturedIds = new Set(captured.queued.map(input => input.commandId));
            const queued = current.state.queuedInputs.filter(input => input.runId === runId && capturedIds.has(input.commandId));
            if (queued.length !== captured.queued.length) throw new Error('run_runtime_preparation_stale');
            const events: NewSessionEvent[] = [];
            if (prepared) {
              if (prepared.runtimeSnapshot.kernelCatalogSnapshotRef !== activeView.kernelCatalogSnapshotRef) events.push({
                type: 'run.tools.prepared', sessionId: this.sessionId, runId, payload: { toolView: preparedToolView(prepared.runtimeSnapshot) } });
            }
            events.push(...queued.flatMap<NewSessionEvent>((input) => [{
              type: 'input.accepted', sessionId: this.sessionId,
              payload: { commandId: input.commandId, messageId: input.messageId, text: input.text,
                ...(input.guidanceReferences?.length ? {guidanceReferences:structuredClone(input.guidanceReferences)} : {}),
                ...(input.pluginSelections.length ? { pluginSelections: input.pluginSelections } : {}) },
            }, {
              type: 'message.committed', sessionId: this.sessionId, runId,
              payload: { messageId: input.messageId, role: 'user', content: input.text,
                ...(input.guidanceReferences?.length ? {guidanceReferences:structuredClone(input.guidanceReferences)} : {}),
                ...(input.filesystemReferences.length ? { filesystemReferences: input.filesystemReferences } : {}),
                ...(input.pluginSelections.length ? { pluginSelections: input.pluginSelections } : {}) },
            }]));
            let bindings = current.state.workspaceBindings;
            for (const input of queued) {
              const directories = input.filesystemReferences.filter(reference => reference.kind === 'directory');
              events.push(...directoryBindingEvents(this.sessionId, input.commandId, bindings, directories));
              bindings = appendResourceBindings(bindings, directories);
            }
            if (events.length) await this.appendEvents(events, current);
            return { snapshot: await this.loadSnapshot() };
          });
          let ids = captured.initialIds;
          while (true) {
            signal.throwIfAborted();
            const result = await publish(await prepare(ids), ids);
            if (result.snapshot) return result.snapshot;
            ids = result.retryWith;
          }
        },
        updateAssistantDraft: (draft) => {
          if (draft && draft.runId !== command.runId) {
            throw new Error('assistant_draft_run_identity_mismatch');
          }
          this.#assistantDraft = draft ? structuredClone(draft) : null;
          if (draft) this.publishObservation({ kind: 'draft', sessionId: this.sessionId, draft });
        },
        recordVisibleResponse: async runId => {
          await this.withWrite(async () => {
            const current = await this.loadSnapshot();
            const event = this.#timing.response(runId, 'text');
            if (event) await this.appendEvents([event], current);
          });
        },
        resetReasoning: () => this.liveReasoning.reset(),
        updateReasoning: (requestId, runId, text, kind) => this.liveReasoning.append(requestId, runId, text, kind),
        updateToolProgress: (callId, progress) => {
          this.#liveToolOutput.update(callId, progress);
          this.publishObservation({ kind: 'toolProgress', sessionId: this.sessionId, runId: command.runId, callId, progress });
        },
        nextId: this.#nextId,
      },
      signal,
    );
    if (result.status === 'finishing') {
      const current = await this.loadSnapshot();
      const settlement = current.state.pendingRunSettlements[command.runId];
      if (!settlement) throw new Error('run_finishing_settlement_missing');
      if (settlement.outcome === 'failed' || settlement.outcome === 'indeterminate') {
        await this.withWrite(async () => { const state = await this.loadSnapshot();
          await this.appendEvents([failureSnapshotEvent(state, command.runId, settlement.error)], state);
        });
      }
      await this.finalizeRunRuntime(await this.loadSnapshot(), command.runId, settlement);
    }
  }

  private async containLoopFailure(runId: string, error: unknown): Promise<Error | undefined> {
    let failure = asError(error);
    let snapshot: LoopSnapshot;
    try {
      snapshot = await this.loadSnapshot();
    } catch (snapshotError) {
      return new AggregateError(
        [failure, asError(snapshotError)],
        failure.message,
      );
    }
    try {
      if (snapshot.state.run?.runId !== runId || isTerminal(snapshot.state.run.status)) return;
      const fact = errorFact(failure);
      if (!snapshot.state.failureSnapshots[runId]) await this.withWrite(async () => {
        const current = await this.loadSnapshot();
        await this.appendEvents([failureSnapshotEvent(current, runId, fact)], current);
      });
      snapshot = await this.loadSnapshot();
      await this.finishFaultedRun(snapshot, runId, fact);
      // releaseFailed has a durable retry owner. Do not poison the Actor.
      return;
    } catch (journalError) { failure = new AggregateError([failure, asError(journalError)], failure.message); }
    // If the journal itself rejects finishing, contain owned resources without
    // inventing a release receipt. The original fault remains recoverable.
    snapshot = await this.loadSnapshot().catch(() => snapshot);
    if (snapshot.state.pendingRunSettlements[runId]) return failure;
    const runtime = snapshot.state.runRuntimeSnapshots[runId];
    const cleanup = await Promise.allSettled([
      this.closeProcesses(),
      this.#agents?.cancel(runId, this) ?? Promise.resolve(),
      runtime && !snapshot.state.runRuntimeReleases[runId] ? this.#composition.runPreparation.release({
        sessionId: this.sessionId, runId, kernelCatalogSnapshotRef: runtime.kernelCatalogSnapshotRef,
      }) : Promise.resolve(),
    ]);
    const errors = cleanup.flatMap(result => result.status === 'rejected' ? [asError(result.reason)] : []);
    if (errors.length) failure = new AggregateError([failure, ...errors], failure.message);
    return failure;
  }

  private async restoreRunRuntime(snapshot: LoopSnapshot, runId: string): Promise<boolean> {
    const runtime = snapshot.state.runRuntimeSnapshots[runId];
    if (!runtime) throw new Error('run_runtime_snapshot_missing');
    decodeAgentCapabilities(runtime.agentCapabilities);
    const active = snapshot.state.runToolViews[runId];
    // The original provider binding can outlive retirement of its first tool catalog.
    // Check that identity first, then locate the journal's active catalog without preparing a new one.
    const views = active ? [runtime, active] : [runtime];
    try {
      for (const view of views) {
        const { runtimeSnapshot: restored } = await this.prepareRun({
          sessionId: this.sessionId, runId, profileId: runtime.provider.profileId, environment: runtime.environment,
          restoreEnvironment: true, ...(view !== runtime ? { restoreToolViewRef: view.kernelCatalogSnapshotRef } : {}),
          existingPresentation: capturedPresentation(runtime), previousProviderToolAliases: view.providerToolAliases,
          ...(runtime.provider.reasoningEffortOverride ? { reasoningEffortOverride: runtime.provider.reasoningEffortOverride } : {}),
          pluginSelections: viewPluginSelections(snapshot, runId, view, true),
        });
        if (restored.provider.providerRuntimeRef !== runtime.provider.providerRuntimeRef
          || providerRuntimeForPurpose(restored, 'approvalReview').providerRuntimeRef !== providerRuntimeForPurpose(runtime, 'approvalReview').providerRuntimeRef
          || restored.kernelCatalogSnapshotRef !== view.kernelCatalogSnapshotRef
          || restored.extensionGenerationRef !== view.extensionGenerationRef
          || canonicalJson(restored.selectedPlugins) !== canonicalJson(view.selectedPlugins)) {
          throw new Error('run_runtime_recovery_identity_mismatch');
        }
      }
      return true;
    } catch (error) {
      if (error instanceof LoopFailure && error.code === 'provider_runtime_unavailable'
        && await this.parkLostProjectWait(snapshot, runId)) return false;
      // A restore does not create a binding to roll back. The original run owns final release.
      await this.settleRecoveryFailure(runId, error);
      return false;
    }
  }

  private async parkLostProjectWait(snapshot: LoopSnapshot, runId: string): Promise<boolean> {
    const { state, events } = snapshot;
    const waiting = pendingControlWait(events, runId);
    if (!this.#agents?.parkRecovered || waiting?.type !== 'agent.control.completed'
      || waiting.payload.operation.action !== 'projectWait' || typeof waiting.payload.operation.replyTo !== 'string'
      || uncompletedProviderComposition(snapshot, runId) || pendingToolRequests(events, runId).length
      || state.pendingApprovals.length || state.pendingPlan || state.pendingPluginActivation
      || state.interactions.some(item => item.runId === runId && item.status === 'pending')
      || Object.values(state.processes).some(job => job.runId === runId && job.status === 'active')
      || state.agentTasks.some(task => task.parentRunId === runId && task.status === 'running')
      || pendingWakeups(events, runId).size) return false;
    const replyTo = waiting.payload.operation.replyTo;
    const receipt = await this.#agents.parkRecovered(runId, replyTo, 'Resume the outstanding evidence request ' + replyTo);
    if (!receipt.parked) return false;
    if (typeof receipt.attemptId !== 'string') throw new Error('invalid_parked_attempt_identity');
    const command = { schemaVersion: 'achbit.command.v3' as const, type: 'run.cancel' as const,
      sessionId: this.sessionId, runId, commandId: 'recover-wait-' + receipt.attemptId };
    await this.handleCancel(command);
    return true;
  }

  private async settleRecoveryFailure(runId: string, error: unknown): Promise<void> {
    const message = error instanceof Error ? error.message : String(error);
    await this.finishFaultedRun(await this.loadSnapshot(), runId,
      error instanceof LoopFailure ? errorFact(error) : { code: errorCode(message), message });
  }

  private async finishFaultedRun(before: LoopSnapshot, runId: string, error: ReturnType<typeof errorFact>): Promise<void> {
    const original = before.state.pendingRunSettlements[runId];
    if (original) {
      await this.finalizeRunRuntime(before, runId, original);
      return;
    }
    const pending = uncompletedProviderComposition(before, runId);
    const outcome: Extract<RunSettlement, { outcome: 'failed' | 'indeterminate' }> = {
      outcome: pending ? 'indeterminate' : 'failed', error,
    };
    await this.appendLifecycleEvents([
      ...(pending ? [providerTurnTerminalEvent(this.sessionId, runId, pending,
        providerRuntimeForPurpose(before.state.runRuntimeSnapshots[runId]!, pending.purpose).providerRuntimeRef, outcome)] : []), {
      type: 'run.finishing',
      sessionId: this.sessionId,
      runId,
      payload: outcome,
    }]);
    const snapshot = await this.loadSnapshot();
    const settlement = snapshot.state.pendingRunSettlements[runId];
    if (!settlement) throw new Error('run_finishing_settlement_missing');
    await this.finalizeRunRuntime(snapshot, runId, settlement);
  }

  private async waitForProcesses(runId: string, signal: AbortSignal, jobIds?: string[], timeoutSeconds?: number,
    controlWait?: ControlWait): Promise<void> {
    await this.ensureProcesses(runId);
    await this.#processes?.sync();
    let current = await this.loadSnapshot();
    const targets = jobIds ?? Object.values(current.state.processes).filter(job => job.runId === runId && job.status === 'active').map(job => job.jobId);
    const active = (snapshot: LoopSnapshot) => targets.some(id => snapshot.state.processes[id]?.status === 'active');
    const previous = activeProcessWait(current.events, runId);
    const record = async (payload: import('@achbit/protocol').ProcessWaitState) => this.withWrite(async () => {
      const snapshot = await this.loadSnapshot();
      if (snapshot.state.run?.runId !== runId || isTerminal(snapshot.state.run.status)) return;
      await this.appendEvents([{type: 'process.wait.changed', sessionId: this.sessionId, runId, payload}], snapshot);
    });
    if (!active(current)) {
      if (previous) await record({...previous, phase: 'released'});
      return;
    }
    const composition = current.events.findLast(event => event.type === 'context.composed' && event.runId === runId && event.payload.purpose === 'agent');
    const boundary = controlWait?.afterSequence ?? (composition?.type === 'context.composed'
      ? composition.payload.modelView?.throughSequence ?? composition.sequence : current.state.revision);
    // Automatic collection must deliver a result that arrived during the last
    // model request before waiting for the other jobs. Read/subscribe races
    // remain covered by waitForInput's revision check below.
    if (jobIds === undefined && !controlWait && current.events.some(event => event.type === 'process.updated'
      && event.runId === runId && event.sequence > boundary && event.payload.job.status !== 'active')) return;
    // After recovery, an already delivered wake still belongs to the next model turn.
    if (previous && previous.afterSequence === boundary && previous.phase !== 'waiting') return;

    const startedAt = previous?.phase === 'waiting' ? previous.startedAt : Date.now();
    const explicitDeadline = controlWait?.deadline ?? (timeoutSeconds === undefined ? undefined : startedAt + timeoutSeconds * 1000);
    const wait = {waitId: previous?.waitId ?? this.#nextId('process-wait'), phase: 'waiting' as const,
      jobIds: targets, startedAt, reviewAt: explicitDeadline ?? startedAt + PROCESS_WAIT_REVIEW_MS,
      reviewed: previous?.reviewed ?? false, afterSequence: boundary};
    await record(wait);
    const revisions = new Map(targets.map(id => [id, current.state.processes[id]?.revision]));
    const hasResult = (snapshot: LoopSnapshot) => targets.some(id => snapshot.state.processes[id]?.status !== 'active'
      && snapshot.state.processes[id]?.revision !== revisions.get(id));
    // Automatic run-completion collection is event-only, not a timed model
    // review. Explicit process.wait keeps its one-review/deadline contract.
    const deadline = explicitDeadline ?? (jobIds === undefined || wait.reviewed ? undefined : wait.reviewAt);
    const result = await this.waitForInput(runId, signal, undefined, snapshot => !active(snapshot) || hasResult(snapshot),
      {afterSequence: boundary, ...(deadline === undefined ? {} : {deadline})});
    signal.throwIfAborted();
    await this.#processes?.sync();
    await this.withWrite(async () => {
      current = await this.loadSnapshot();
      if (current.state.run?.runId !== runId || isTerminal(current.state.run.status) || signal.aborted) return;
      if (activeProcessWait(current.events, runId)?.waitId !== wait.waitId) return;
      const review = result.timedOut === true && active(current) && !hasResult(current)
        && !inputAfter(current.events, runId, boundary);
      const phase = !active(current) ? 'released' : review ? 'review' : 'resumed';
      await this.appendEvents([{type: 'process.wait.changed', sessionId: this.sessionId, runId,
        payload: {...wait, phase, reviewed: wait.reviewed || review}}], current);
    });
  }

  private async ensureProcesses(runId: string): Promise<void> {
    const snapshot = await this.loadSnapshot();
    if (!this.#processes && Object.values(snapshot.state.processes).some(job => job.runId === runId)) {
      this.#processes = new ManagedProcesses(this.sessionId, runId, this.#composition.kernel,
        jobs => this.withWrite(async () => {
          const current = await this.loadSnapshot();
          const updates = jobs.filter(job => (current.state.processes[job.jobId]?.revision ?? 0) < job.revision);
          if (updates.length) await this.appendEvents(updates.map(job => ({type: 'process.updated' as const,
            sessionId: this.sessionId, runId: runId, callId: job.callId, payload: {job}})), current);
        }), error => {
          const processes = this.#processes;
          const settleWaitingRun = () => {
            if (this.#disposed || this.#loopFailure || this.#processes !== processes) return;
            if (this.#active) this.#active.controller.abort(error);
            else this.startLoop({ type: 'fail', runId, error });
          };
          const active = this.#active;
          if (active) {
            active.controller.abort(error);
            // The loop may already be returning a waiting result. Once it has
            // stopped, settle any still-owned feed through the same loop.
            void active.task.then(settleWaitingRun);
          } else settleWaitingRun();
        });
    }
  }

  private async closeProcesses(): Promise<void> {
    const processes = this.#processes;
    this.#processes = undefined;
    await processes?.close();
  }

  private async finalizeRunRuntime(
    snapshot: LoopSnapshot,
    runId: string,
    settlement: RunSettlement,
  ): Promise<boolean> {
    const runtime = snapshot.state.runRuntimeSnapshots[runId];
    if (!runtime) throw new Error('run_runtime_snapshot_missing');
    if (snapshot.state.runRuntimeReleases[runId]) {
      const tools = await terminalToolEvents(snapshot, runId, this.#composition.kernel, settlement);
      await this.appendLifecycleEvents([...tools, ...terminalCapacityEvents(snapshot.events, runId, settlement), {
        type: 'run.settled',
        sessionId: this.sessionId,
        runId,
        payload: structuredClone(settlement),
      }]);
      return true;
    }
    let released;
    try {
      // The feed must durably capture its final snapshots BEFORE Kernel release discards
      // the job registry. A failed read is a retriable release failure, not a settled run.
      if (this.#processes) await this.closeProcesses();
      else {
        const owned = Object.values(snapshot.state.processes).filter(job => job.runId === runId && job.status === 'active');
        if (owned.length) {
          const revisions = Object.fromEntries(owned.map(job => [job.jobId, job.revision]));
          const jobs = await this.#composition.kernel.readProcesses({ sessionId: this.sessionId, runId, revisions, cancel: true });
          const changed = jobs.filter(job => owned.some(old => old.jobId === job.jobId && old.callId === job.callId
            && old.attemptId === job.attemptId && job.revision > old.revision) && job.status !== 'active');
          if (changed.length) await this.appendLifecycleEvents(changed.map(job => ({ type:'process.updated', sessionId:this.sessionId,
            runId, callId:job.callId, payload:{job} })));
        }
      }
      snapshot = await this.loadSnapshot();
      if (Object.values(snapshot.state.processes).some(job => job.runId === runId && job.status === 'active')) {
        throw new Error('managed_process_cleanup_unconfirmed');
      }
      const cleanup = await Promise.allSettled([
        this.#agents?.cancel(runId, this) ?? Promise.resolve(),
        this.#composition.runPreparation.release({ sessionId: this.sessionId, runId,
          kernelCatalogSnapshotRef: runtime.kernelCatalogSnapshotRef }),
      ]);
      const errors = cleanup.flatMap(result => result.status === 'rejected' ? [result.reason] : []);
      if (errors.length) throw new AggregateError(errors, 'run_runtime_cleanup_failed');
      const ownRelease = cleanup[1]!;
      if (ownRelease.status !== 'fulfilled') throw new Error('run_runtime_release_missing');
      released = ownRelease.value;
    } catch (error) {
      await this.appendLifecycleEvents([{
        type: 'run.runtime.release_failed',
        sessionId: this.sessionId,
        runId,
        payload: {
          runRuntimeSnapshotRef: runtime.runRuntimeSnapshotRef,
          extensionGenerationRef: runtime.extensionGenerationRef,
          kernelCatalogSnapshotRef: runtime.kernelCatalogSnapshotRef,
          providerRuntimeRef: runtime.provider.providerRuntimeRef,
          error: errorFact(error),
        },
      }]);
      return false;
    }
    // Persist the small release receipt before gathering/writing tool results.
    // A later journal failure must not erase the physical cleanup acknowledgement.
    await this.appendLifecycleEvents([
      {
        type: 'run.runtime.released',
        sessionId: this.sessionId,
        runId,
        payload: {
          runRuntimeSnapshotRef: runtime.runRuntimeSnapshotRef,
          extensionGenerationRef: runtime.extensionGenerationRef,
          kernelCatalogSnapshotRef: released.kernelCatalogSnapshotRef,
          providerRuntimeRef: runtime.provider.providerRuntimeRef,
          pluginInstanceRefs: (snapshot.state.runToolViews[runId] ?? runtime).selectedPlugins.plugins.map((plugin) => (
            plugin.pluginInstanceRef
          )),
          alreadyReleased: released.alreadyReleased,
          ...(released.recoveredAfterRestart ? { recoveredAfterRestart: true as const } : {}),
        },
      },
    ]);
    const releasedSnapshot = await this.loadSnapshot();
    const tools = await terminalToolEvents(
      releasedSnapshot, runId, this.#composition.kernel, settlement,
    );
    await this.appendLifecycleEvents([
      ...tools, ...terminalCapacityEvents(releasedSnapshot.events, runId, settlement),
      {
        type: 'run.settled',
        sessionId: this.sessionId,
        runId,
        payload: structuredClone(settlement),
      },
    ]);
    return true;
  }

  private async appendLifecycleEvents(events: readonly NewSessionEvent[]): Promise<void> {
    await this.withWrite(async () => this.appendEvents(events, await this.loadSnapshot()));
  }

  private async appendEvents(events: readonly NewSessionEvent[], current: LoopSnapshot, beforeWrite?: () => void): Promise<void> {
    if (!events.length) return;
    events = this.#timing.decorate(events);
    admitSessionEvents(current, events);
    beforeWrite?.();
    try {
      const committed = events.length === 1
        ? [await this.#journal.append(events[0]!)]
        : await this.#journal.appendBatch(events);
      this.publishEvents(committed);
      for (const event of committed) await this.observe(event);
    } catch (error) {
      await this.recoverFailedWrite(error);
      throw error;
    }
  }

  private async commitCommand(
    command: ConversationCommand,
    events: readonly NewSessionEvent[],
    reply: Omit<CommandReply, 'revision'>,
  ): Promise<CommandReply> {
    return await this.withWrite(() => this.commitCommandWithinWrite(command, events, reply));
  }

  private async commitCommandWithinWrite(
    command: ConversationCommand,
    events: readonly NewSessionEvent[],
    reply: Omit<CommandReply, 'revision'>,
  ): Promise<CommandReply> {
    const current = await this.loadSnapshot();
    events = this.#timing.decorate(events);
    admitSessionEvents(current, events, { input: command, reply });
    try {
      const committed = await this.#journal.commitCommand(command, events, reply);
      this.publishEvents(committed.events);
      for (const event of committed.events) await this.observe(event);
      return committed.reply;
    } catch (error) {
      await this.recoverFailedWrite(error);
      throw error;
    }
  }

  private async withWrite<T>(operation: () => Promise<T>): Promise<T> {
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
    if (this.#assistantDraft && closesAssistantDraft(events, this.#assistantDraft.runId)) this.#assistantDraft = null;
  }

  private async loadSnapshot(recoverAfter?: number): Promise<LoopSnapshot> {
    if (this.#snapshot) return this.#snapshot;
    this.#initialSnapshot ??= (async () => {
      const events: SessionEvent[] = [...this.#initialEvents ?? []];
      if (!this.#initialEvents) for await (const event of this.#journal.read(this.sessionId)) events.push(event);
      this.#initialEvents = undefined;
      const snapshot = loopSnapshot(this.sessionId, events);
      this.#timing.restore(Object.values(snapshot.state.runTimings));
      snapshot.state.publishedPermissions = this.#publishedPermissions;
      if (recoverAfter !== undefined && this.#assistantDraft) {
        this.retireCommittedDraft(events.filter(event => event.sequence > recoverAfter));
      }
      return this.#snapshot = snapshot;
    })();
    return this.#initialSnapshot;
  }

  /** A failed transport can hide a successful durable commit. Recover at the
   * failed write boundary, before admitting another command, never on reads. */
  private async recoverFailedWrite(original: unknown): Promise<void> {
    const revision = this.#snapshot?.state.revision ?? 0;
    this.#snapshot = undefined;
    this.#initialEvents = undefined;
    this.#initialSnapshot = undefined;
    try {
      const recovered = await this.loadSnapshot(revision);
      for (const event of recovered.journalEvents) if (event.sequence > revision) await this.observe(event);
    } catch (error) {
      this.#loopFailure = new AggregateError([original, error], 'session_commit_recovery_failed');
      throw this.#loopFailure;
    }
  }

  private publishObservation(input: SessionObservationInput): void {
    try { this.#observation?.accept(input); }
    catch (error) { try { this.#observation?.failed(this.sessionId, error); } catch { /* Observer failures never own business state. */ } }
  }

  private async observe(event: SessionEvent): Promise<void> {
    this.publishObservation({ kind: 'event', sessionId: this.sessionId, event });
    if (event.type.startsWith('wake.') || event.type === 'run.finishing' || event.type === 'run.settled') {
      this.restoreWakeTimers(await this.loadSnapshot());
    }
    for (const wake of this.#changes) wake();
    if (event.type === 'tool.completed' || event.type === 'tool.interrupted' || event.type === 'tool.input-rejected' || event.type === 'tool.not-executed') {
      this.#liveToolOutput.delete(event.callId);
    }
    if (event.type === 'run.settled') this.#liveToolOutput.clear();
  }

  private async recordRejection(
    command: ConversationCommand,
    code: string,
    message: string,
  ): Promise<CommandReply> {
    return await this.commitCommand(command, [], {
      schemaVersion: COMMAND_REPLY_VERSION,
      commandId: command.commandId,
      sessionId: command.sessionId,
      status: 'rejected',
      error: { code, message },
    });
  }

  private reject(command: ConversationCommand, code: string, message: string): CommandReply {
    return {
      schemaVersion: COMMAND_REPLY_VERSION,
      commandId: command.commandId,
      sessionId: command.sessionId,
      status: 'rejected',
      revision: 0,
      error: { code, message },
    };
  }

  private async enqueue<T>(operation: () => Promise<T>): Promise<T> {
    const result = this.#mailbox.then(operation, operation);
    this.#mailbox = result.then(() => undefined, () => undefined);
    return await result;
  }

  private assertOperational(): void {
    if (this.#loopFailure) {
      throw new Error(`session_loop_failed:${this.#loopFailure.message}`, {
        cause: this.#loopFailure,
      });
    }
  }
}

function asError(error: unknown): Error {
  return error instanceof Error ? error : new Error(String(error));
}

function validInteractionResponse(interaction: InteractionProjection, response: string): boolean {
  if (!response) return false;
  return interaction.allowFreeform || Boolean(interaction.options?.some((option) => (
    option.id === response || option.label === response
  )));
}

function acceptedReply(command: ConversationCommand): Omit<CommandReply, 'revision'> {
  return {
    schemaVersion: COMMAND_REPLY_VERSION,
    commandId: command.commandId,
    sessionId: command.sessionId,
    status: 'accepted',
  };
}

function validWorkspaceBinding(value: unknown): value is {
  workspaceId: string;
  displayName: string;
} {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return false;
  const binding = value as Record<string, unknown>;
  return Object.keys(binding).every((key) => ['workspaceId', 'displayName'].includes(key))
    && typeof binding.workspaceId === 'string'
    && validSessionIdentity(binding.workspaceId)
    && typeof binding.displayName === 'string'
    && Boolean(binding.displayName.trim())
    && binding.displayName.length <= 160
    && !/[\u0000-\u001f\u007f]/u.test(binding.displayName);
}

function canonicalJson(value: unknown): string {
  return JSON.stringify(sortJsonValue(value));
}

function errorCode(message: string): string {
  const [candidate] = message.split(':', 1);
  return candidate && /^[a-z][a-z0-9_.-]{0,127}$/u.test(candidate)
    ? candidate
    : 'run_runtime_recovery_failed';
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

function isTerminal(status: string): boolean {
  return ['completed', 'failed', 'cancelled', 'indeterminate'].includes(status);
}

function viewPluginSelections(
  snapshot: LoopSnapshot,
  runId: string,
  view: Pick<LoopSnapshot['state']['runRuntimeSnapshots'][string], 'selectedPlugins'>,
  restoreBoundView = false,
): PreparedPluginSelection[] {
  const started = snapshot.events.find((event): event is Extract<
    SessionEvent,
    { type: 'run.started' }
  > => event.type === 'run.started' && event.runId === runId);
  if (!started) throw new Error('run_started_event_missing');
  const input = snapshot.events.find((event): event is Extract<
    SessionEvent,
    { type: 'input.accepted' }
  > => (
    event.type === 'input.accepted'
    && event.payload.messageId === started.payload.inputMessageId
  ));
  return view.selectedPlugins.plugins.flatMap((plugin, index) => {
    const selection = input?.payload.pluginSelections?.find(item => item.uri === plugin.uri)
      ?? { selectionId: `plugin-selection:${runId}:${index}`, uri: plugin.uri, label: plugin.uri.slice(0, 160) };
    return restoreBoundView ? [selection] : continuingPluginSelection(plugin, selection);
  });
}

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

function validProfileId(value: string): boolean {
  return validSessionIdentity(value) && value.length <= 128;
}

function validSessionIdentity(value: string): boolean {
  return typeof value === 'string' && value.length > 0
    && value.trim() === value
    && !/[\u0000-\u001f\u007f]/u.test(value);
}

function validReasoningOverride(value: unknown): boolean {
  return value === null || isLlmReasoningEffort(value);
}

function validateFilesystemReferences(
  references: Extract<ConversationCommand, { type: 'message.submit' }>['filesystemReferences'],
): string | null {
  if (references === undefined) return null;
  if (!Array.isArray(references) || references.length > MAX_FILESYSTEM_REFERENCE_COUNT) {
    return `单次消息最多附加 ${MAX_FILESYSTEM_REFERENCE_COUNT} 个文件系统引用。`;
  }
  const referenceIds = new Set<string>();
  const targets = new Set<string>();
  for (const reference of references) {
    if (
      !reference
      || typeof reference !== 'object'
      || typeof reference.referenceId !== 'string'
      || !validSessionIdentity(reference.referenceId)
      || referenceIds.has(reference.referenceId)
      || !validWorkspaceBinding({
        workspaceId: reference.workspaceId,
        displayName: reference.displayName,
      })
      || typeof reference.logicalPath !== 'string'
      || !validLogicalPath(reference.logicalPath)
      || targets.has(`${reference.workspaceId}\0${reference.logicalPath}`)
    ) {
      return '文件系统引用的 identity、workspace 或逻辑路径无效或重复。';
    }
    if (reference.kind === 'file') {
      if (
        reference.logicalPath === '.'
        || typeof reference.mediaType !== 'string'
        || !reference.mediaType.trim()
        || reference.mediaType.length > 128
        || !Number.isSafeInteger(reference.byteLength)
        || reference.byteLength < 0
      ) return '文件引用的 kind、mediaType 或 byteLength 无效。';
    } else if (reference.kind === 'directory') {
      if (
        reference.logicalPath !== '.'
        || Object.hasOwn(reference, 'mediaType')
        || Object.hasOwn(reference, 'byteLength')
      ) return '目录引用必须指向 workspace 根且不能携带文件元数据。';
    } else {
      return '文件系统引用 kind 无效。';
    }
    referenceIds.add(reference.referenceId);
    targets.add(`${reference.workspaceId}\0${reference.logicalPath}`);
  }
  return null;
}

function defaultIdFactory(sessionId: string): (kind: string) => string {
  let next = 0;
  return (kind) => {
    next += 1;
    return `${sessionId}:${kind}:${Date.now().toString(36)}:${next.toString(36)}`;
  };
}
