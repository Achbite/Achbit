import {
  type LoopSnapshot, type LoopCommand, runAgentLoop, uncompletedProviderComposition,
  pendingToolRequests, providerTurnTerminalEvent,
} from './loop.js';
import {
  type SessionMode, type SessionEvent, type ConversationCommand, type CommandJournalPort,
  type CommandReply, type WorkspaceBindingDisplay, decodeAgentCapabilities, type JsonObject,
  type SessionProjection, type NewSessionEvent, type AgentTaskResult, COMMAND_REPLY_VERSION,
  providerRuntimeForPurpose, type RunSettlement,
} from '@achbit/protocol';
import type { AgentComposition, SessionCapabilities } from './plugins.js';
import type { SessionObservationSink, SessionObservationInput } from './observation.js';
import type { AgentSessionRuntime } from './agentManager.js';
import { approvalNeedsAgentReview } from './approvalReview.js';
import { RunTiming } from './runTiming.js';
import { SessionJournal } from './actor/sessionJournal.js';
import { SessionCapabilityManager, createSessionCapabilities } from './sessionCapabilities.js';
import { SessionWakeups } from './actor/wakeups.js';
import type { ActiveRun, AgentAssignmentStart, DecisionPort, RunInputPort } from './actor/commandPorts.js';
import { ManagedProcesses } from './managedProcesses.js';
import { LiveReasoning } from './reasoningRead.js';
import { LiveToolOutput } from './liveToolOutput.js';
import { isTerminal, canonicalJson, acceptedReply, asError, CommandConfirmationFailure } from './actor/receipts.js';
import { interruptedActivation, linkedReaderUris, legacySkillEntries, preparedToolView } from './pluginActivation.js';
import { handleRunInput, handleMessageEdit, handleProviderContinuation } from './actor/runInput.js';
import { LoopFailure, errorFact } from './loopFailure.js';
import { reviewInputs } from './reviewInputs.js';
import { type CapacityReservation, capacityTicket } from './agentCapacity.js';
import { usesProjectInbox, recipeForMode } from './sessionMode.js';
import { DEFAULT_AGENT_CONFIGURATION } from './agentConfiguration.js';
import { projectSession, projectTranscriptRun } from './reducer.js';
import { inputReferenceMessages, appendResourceBindings, directoryBindingEvents } from './workspaceBindings.js';
import { type ControlWait, pendingWakeups, pendingControlWait, inputAfter, projectTicket, hasIndependentWake } from './sessionWake.js';
import { handleHostRebind, viewPluginSelections } from './actor/hostBinding.js';
import { handlePermissions, handleInteraction, handleApproval, handlePlan } from './actor/decisions.js';
import {
  handleRevoke, handleModelSettings, handleSubagentSettings, handleWorkspaceBindings,
  handleDirectoryIndexAttach, handleDirectoryIndexDetach, handleMessageFeedback,
} from './actor/settings.js';
import { createProcessActivity } from './processActivity.js';
import { skillScopeInputs } from './skillDiscovery.js';
import { capturedPresentation } from './codingPrompt.js';
import { failureSnapshotEvent } from './failureSnapshot.js';
import { activeProcessWait, PROCESS_WAIT_REVIEW_MS } from './processWait.js';
import { finalizeRun } from './actor/finalization.js';



// Internal ownership transfer from the SessionService opening this Actor. External
// event readers keep the ordinary replay and independent request records.
export const recoveredOpening = Symbol('already recovered opening');
export interface SessionActivity {
  active: boolean;
  keepAwake: boolean;
  executing?: boolean;
}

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

export class SessionActor {
  readonly #timing: RunTiming;
  readonly #observation?: SessionObservationSink;
  readonly #journal: SessionJournal;
  #composition: AgentComposition;
  #mode: SessionMode;
  readonly #createComposition?: SessionActorOptions['createComposition'];
  readonly #compositionCleanupErrors: unknown[] = [];
  readonly #capabilities: SessionCapabilityManager;
  readonly #profileId?: string;
  readonly #agents?: AgentSessionRuntime;
  readonly #wakeups: SessionWakeups;
  readonly #nextId: (kind: string) => string;
  #mailbox = Promise.resolve();
  #active?: ActiveRun;
  #unconfirmedCancel?: { command: Extract<ConversationCommand, { type: 'run.cancel' }>; revision: number };
  #pendingRuntimeWork = 0;
  #customCapabilities = false;
  readonly #onLoopFinished?: () => void;
  #disposed = false;
  #disposeTask?: Promise<void>;
  #processes?: ManagedProcesses;
  #loopFailure?: Error;
  readonly #unsubscribePermissions: () => void;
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
    this.#composition = composition;
    this.#mode = options.mode ?? 'full';
    this.#createComposition = options.createComposition;
    this.#capabilities = new SessionCapabilityManager(composition.capabilities);
    this.#profileId = options.profileId;
    this.#agents = options.agents;
    this.#nextId = options.nextId ?? defaultIdFactory(sessionId);
    this.#journal = new SessionJournal(sessionId, journal, this.#timing, options.initialEvents, options[recoveredOpening], {
      observe: event => this.observe(event),
      recoveryFailed: error => { this.#loopFailure = error; },
      unconfirmedCancel: (command, revision) => { this.#unconfirmedCancel = { command, revision }; },
    });
    const actor = this;
    this.#wakeups = new SessionWakeups(sessionId, this.#journal, this.#nextId, {
      get disposed() { return actor.#disposed; },
      get loopFailure() { return actor.#loopFailure; },
      onFailure: error => { this.#loopFailure = error; },
      notifyActivityChanged: () => this.notifyActivityChanged(),
    });
    this.#unsubscribePermissions = journal.subscribePermissions(sessionId, settings => {
      this.#journal.publishPermissions(settings);
      this.#wakeups.notify();
    });
  }

  async recover(signal?: AbortSignal): Promise<void> {
    await this.enqueue(async () => {
      signal?.throwIfAborted();
      const snapshot = await this.#journal.loadSnapshot();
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
        await this.#journal.appendLifecycleEvents([interruptedActivation(this.sessionId, activation)]);
      }
      const restored = await this.restoreRunRuntime(snapshot, run.runId);
      signal?.throwIfAborted();
      this.#wakeups.restoreWakeTimers(snapshot);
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
      try {
        return await this.handleCommand(command, assignment);
      } catch (error) {
        // The answer cleared the durable wait but did not authorize execution.
        // Join the outgoing Loop outside the journal writer, then settle once.
        if (error instanceof CommandConfirmationFailure && error.interruptedResume) {
          const { runId, waitingReason } = error.interruptedResume;
          if (this.#active?.runId === runId) {
            // A live approval gate subscribes to journal changes. It can still
            // require a second decision queued behind this command.
            if (waitingReason === 'approval') throw error;
            await this.#active.task;
          }
          const { state } = await this.#journal.loadSnapshot();
          if (!this.#active && state.run?.runId === runId && state.run.status === 'running') {
            return this.commandPort().failAdmission(runId, error);
          }
        }
        throw error;
      }
    });
  }

  async submitProject(command: Extract<ConversationCommand, { type: 'message.submit' }>, runId: string, dutyReadOnly: boolean, requiresPlanner = false, projectOpinion = false, projectWorkspaceBindings?: readonly WorkspaceBindingDisplay[], classicWorker = false): Promise<CommandReply> {
    return this.enqueue(async () => {
      this.assertOperational();
      const stored = await this.#journal.readCommand(command.commandId);
      if (stored) {
        if (canonicalJson(stored.command) !== canonicalJson(command)) throw new Error('project_command_id_conflict');
        return stored.reply;
      }
      const { state, events } = await this.#journal.loadSnapshot();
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
      return handleRunInput(this.commandPort(), command, { projectRunId: runId, requiresPlanner, dutyReadOnly, projectOpinion, projectWorkspaceBindings, classicWorker });
    });
  }

  /** Root human inputs for an independently prepared family-capacity review, never injected into the child conversation. */
  async capacityEvidence(runId: string) {
    const snapshot = await this.#journal.loadSnapshot();
    if (snapshot.state.agentContext || snapshot.state.run?.runId !== runId || isTerminal(snapshot.state.run.status)) throw new LoopFailure('capacity_review_owner_changed', 'The original root run is not active.');
    return reviewInputs(snapshot, runId).map(({messageId,content}) => ({messageId,content}));
  }

  async capacityReservation(runId: string, taskId: string): Promise<CapacityReservation | undefined> {
    const { events } = await this.#journal.loadSnapshot();
    const reservation = events.find(e => e.type === 'agent.task.created' && e.runId === runId && e.payload.taskId === taskId);
    if (reservation?.type === 'agent.task.created' && events.some(e => e.type === 'agent.control.completed'
      && e.runId === runId && e.callId === reservation.callId && capacityTicket(e.payload.result))) return reservation;
  }

  async agentRunAccess(runId: string) {
    const runtime = (await this.#journal.loadSnapshot()).state.runRuntimeSnapshots[runId];
    if (!runtime) throw new Error('run_runtime_snapshot_missing');
    return { capabilities: decodeAgentCapabilities(runtime.agentCapabilities),
      project: usesProjectInbox(runtime),
      planner: runtime.collaborationRole === 'planner', projectAssignment: runtime.projectAssignment === true };
  }

  async agentCapabilities(runId: string) {
    return (await this.agentRunAccess(runId)).capabilities;
  }

  /** Freeze inherited context rules from the caller's actual run, not later global defaults. */
  async contextConfiguration(runId: string): Promise<import('@achbit/protocol').AgentConfiguration> {
    const snapshot = await this.#journal.loadSnapshot();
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
    return this.#journal.withWrite(async () => {
      this.assertOperational();
      const snapshot = await this.#journal.loadSnapshot();
      const lease = this.#capabilities.acquire();
      try {
        if (!lease.implementation.compaction) throw new LoopFailure('compaction_unavailable', 'This session has no context compaction component.');
      } finally { await lease.release(); }
      const compactionId = this.#nextId('compaction');
      await this.#journal.appendEvents([{ type: 'context.compaction.scheduled', sessionId: this.sessionId,
        payload: { compactionId, requestedBySessionId, ...(focus ? { focus } : {}) } }], snapshot);
      return { compactionId, status: 'scheduled',
        boundary: snapshot.state.run && !isTerminal(snapshot.state.run.status) ? 'nextModelBoundary' : 'nextRun' };
    });
  }

  async snapshot(): Promise<SessionProjection> {
    // Recovery can replace the cached revision while a reader awaits initialization.
    while (!this.#journal.current) await this.#journal.loadSnapshot();
    const projection = projectSession(this.#journal.current.state, this.#journal.draft);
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
    const { state } = await this.#journal.loadSnapshot();
    return projectTranscriptRun(state, this.#journal.draft);
  }

  async humanApprovalRoutes(runId: string) {
    return humanApprovalRoutes(await this.#journal.loadSnapshot(), runId);
  }

  async resolveAgentReferences(referenceIds: readonly string[]) {
    const requested = new Set(referenceIds);
    const matches = new Map<string, import('@achbit/protocol').FilesystemReference>();
    for (const event of inputReferenceMessages((await this.#journal.loadSnapshot()).events)) {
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
    const state = (await this.#journal.loadSnapshot()).state;
    return structuredClone({ sessionId: state.sessionId, recipe: state.recipe, workspaceBindings: state.creationWorkspaceBindings,
      subagentSettings: state.run ? state.runRuntimeSnapshots[state.run.runId]?.subagentSettings : undefined, agentContext: state.agentContext,
      agentTasks: state.agentTasks, agentChildren: state.agentChildren, run: state.run,
      permissions: state.publishedPermissions ?? { ...(state.run ? state.runRuntimeSnapshots[state.run.runId]?.permissions : {}), ...state.permissionOverrides },
      environment: state.run ? state.runRuntimeSnapshots[state.run.runId]?.environment : undefined });
  }

  /** Called only after the service's last external Actor lease has been released. */
  async retireIfIdle(includeOrdinary: boolean): Promise<boolean> {
    const state = (await this.#journal.loadSnapshot()).state;
    if (state.run && !isTerminal(state.run.status) || state.agentContext && includeOrdinary && !state.run) return false;
    if (!state.agentContext && (!includeOrdinary || this.#active || this.#pendingRuntimeWork
      || this.#customCapabilities || this.#loopFailure || this.#wakeups.pending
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
    await this.#journal.withWrite(async () => this.#journal.appendEvents(events, await this.#journal.loadSnapshot(), beforeWrite));
  }

  waitForInput(runId: string, signal?: AbortSignal, timeoutSeconds?: number,
    done?: (snapshot: LoopSnapshot) => boolean, acceptedWait?: ControlWait,
    projectInput?: (events: readonly SessionEvent[]) => Promise<boolean>): Promise<JsonObject> {
    return this.#wakeups.waitForInput(runId, signal, timeoutSeconds, done, acceptedWait, projectInput);
  }

  async waitForRunResult(runId: string): Promise<AgentTaskResult> {
    for (;;) {
      const snapshot = await this.#journal.loadSnapshot();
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
      await this.#wakeups.waitForChange(snapshot.state.revision);
    }
  }


  async hasActiveWork(): Promise<boolean> {
    return (await this.activity()).active;
  }

  async activity(includeExecution = false): Promise<SessionActivity> {
    // A pending decision owns the Host. A timer can additionally keep it
    // awake. Neither needs to occupy a model or a worker while waiting.
    const report = (active: boolean, executing: boolean, timed = false): SessionActivity => ({
      active, keepAwake: executing || timed, ...(includeExecution ? { executing } : {}),
    });
    if (this.#pendingRuntimeWork) return report(true, true);
    if (this.#loopFailure) return report(false, false);
    const snapshot = await this.#journal.loadSnapshot();
    const run = snapshot.state.run;
    // A failed release remains recoverable in the journal, not background work.
    // Only a real Loop or an in-flight runtime operation can still hold that Host.
    if (!run || isTerminal(run.status) || run.status === 'releaseFailed') {
      return report(this.#active !== undefined, false);
    }
    const executing = this.#active?.runId === run.runId;
    const waits = this.#wakeups.waitsFor(run.runId);
    const attempts = new Map<string, (typeof snapshot.state.providerAttempts)[string]>();
    for (const attempt of Object.values(snapshot.state.providerAttempts)) {
      if (attempt.runId === run.runId && attempt.attempt > (attempts.get(attempt.providerRequestId)?.attempt ?? 0)) {
        attempts.set(attempt.providerRequestId, attempt);
      }
    }
    const latest = [...attempts.values()];
    const providerStarted = latest.some(attempt => attempt.phase === 'started');
    // A retry timer keeps the machine awake but occupies no provider slot.
    const retryWaiting = executing && latest.some(attempt => attempt.phase === 'retryWaiting');
    const busy = executing && (providerStarted || run.status === 'releasing'
      || run.status === 'running' && !waits.length && !retryWaiting);
    const timed = retryWaiting || pendingWakeups(snapshot.events, run.runId).size > 0 || waits.some(wait => wait.timed);
    return report(true, busy, timed);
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
    this.#wakeups.clearTimers();
    if (!cancelActiveRun) {
      this.#wakeups.notify();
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
        const snapshot = await this.#journal.loadSnapshot();
        if (snapshot.state.run && !isTerminal(snapshot.state.run.status)) {
          await this.handleCancel({ schemaVersion: 'achbit.command.v3', type: 'run.cancel',
            sessionId: this.sessionId, runId: snapshot.state.run.runId, commandId: this.#nextId('update-cancel') });
        }
      } catch (error) {
        errors.push(error);
      }
    }
    this.#disposed = true;
    this.#wakeups.clearTimers();
    this.#wakeups.notify();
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
      const { state } = await this.#journal.loadSnapshot();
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
      return this.recordRejection(command, 'session_mode_invalid', 'Session mode must be minimal or full.');
    }
    if (!this.#createComposition) return this.recordRejection(command, 'session_mode_unavailable', 'This session does not support mode switching.');
    const snapshot = await this.#journal.loadSnapshot();
    if (snapshot.state.agentContext) return this.recordRejection(command, 'agent_session_requires_managed_task', 'The owning task manages subagent settings.');
    return this.#journal.commitCommand(command, snapshot.state.mode === command.mode ? [] : [{
      type: 'session.mode.updated', sessionId: this.sessionId, payload: { commandId: command.commandId, mode: command.mode },
    }], acceptedReply(command));
  }

  private async handleCommand(command: ConversationCommand, assignment?: AgentAssignmentStart): Promise<CommandReply> {
    if (this.#disposed || this.#disposeTask) throw new Error('session_actor_disposed');
    if (command.sessionId !== this.sessionId) {
      return this.reject(command, 'session_identity_mismatch', 'The command belongs to another session.');
    }
    const stored = await this.#journal.readCommand(command.commandId);
    if (stored) {
      if (canonicalJson(stored.command) !== canonicalJson(command)) {
        return {
          schemaVersion: COMMAND_REPLY_VERSION,
          commandId: command.commandId,
          sessionId: this.sessionId,
          status: 'rejected',
          revision: stored.reply.revision,
          error: { code: 'command_id_conflict', message: 'This commandId was used with different content.' },
        };
      }
      if (command.type === 'run.cancel' && stored.reply.status === 'accepted') {
        await this.finishInterruptedCancellation(command, stored.reply);
      }
      return { ...stored.reply, status: 'replayed' };
    }

    switch (command.type) {
      case 'session.collaboration.set': {
        const { state } = await this.#journal.loadSnapshot();
        if (state.agentContext) return this.recordRejection(command, 'agent_session_requires_managed_task', 'The owning task manages subagent settings.');
        const events: NewSessionEvent[] = [];
        if (command.role === 'planner' && state.mode === 'minimal') {
          if (!this.#createComposition) return this.recordRejection(command, 'session_mode_unavailable', 'This session does not support mode switching.');
          events.push({ type: 'session.mode.updated', sessionId: this.sessionId,
            payload: { commandId: command.commandId, mode: 'full' } });
        }
        if (state.collaborationRole !== command.role) events.push({ type: 'session.collaboration.updated',
          sessionId: this.sessionId, payload: { commandId: command.commandId, role: command.role } });
        return this.#journal.commitCommand(command, events, acceptedReply(command));
      }
      case 'session.mode.set':
        return await this.handleMode(command);
      case 'run.host.rebind':
        return await handleHostRebind(this.commandPort(), command);
      case 'session.permissions.set':
        return await handlePermissions(this.commandPort(), command);
      case 'approval.revoke':
        return await handleRevoke(this.commandPort(), command);
      case 'session.model-settings.set':
        return await handleModelSettings(this.commandPort(), command);
      case 'session.subagent-settings.set':
        return await handleSubagentSettings(this.commandPort(), command);
      case 'session.workspaces.set':
        return await handleWorkspaceBindings(this.commandPort(), command);
      case 'session.directory-index.attach':
        return await handleDirectoryIndexAttach(this.commandPort(), command);
      case 'session.directory-index.detach':
        return await handleDirectoryIndexDetach(this.commandPort(), command);
      case 'message.submit':
        return handleRunInput(this.commandPort(), command, { assignment });
      case 'message.edit':
        return await handleMessageEdit(this.commandPort(), command);
      case 'context.focus':
        return handleRunInput(this.commandPort(), command);
      case 'message.feedback.set':
        return await handleMessageFeedback(this.commandPort(), command);
      case 'tool.cancel':
        return await this.handleToolCancel(command);
      case 'provider.continue':
        return handleProviderContinuation(this.commandPort(), command);
      case 'run.cancel':
        return await this.handleCancel(command);
      case 'interaction.respond':
        return await handleInteraction(this.commandPort(), command);
      case 'approval.respond':
        return await handleApproval(this.commandPort(), command);
      case 'plan.respond':
        return await handlePlan(this.commandPort(), command);
    }
  }

  // Read the live owner at each decision point, including after waits. Only
  // the mailbox can admit commands, and the actor owns the serialized writer.
  private commandPort(): DecisionPort & RunInputPort {
    const owner = this;
    return {
      sessionId: this.sessionId,
      profileId: this.#profileId,
      agentsEnabled: Boolean(this.#agents),
      get active() { return owner.#active; },
      loadSnapshot: () => this.#journal.loadSnapshot(),
      recordRejection: (command, code, message) => this.recordRejection(command, code, message),
      commitCommand: (command, events, reply) => this.#journal.commitCommand(command, events, reply),
      commitCommandWithinWrite: (command, events, reply) => this.#journal.commitCommandWithinWrite(command, events, reply),
      nextId: this.#nextId,
      startLoop: command => this.startLoop(command),
      runLoop: command => this.runLoop(command),
      withWrite: operation => this.#journal.withWrite(operation),
      planAdmission: input => this.#composition.kernel.planAdmission(input),
      appendEvents: (events, current) => this.#journal.appendEvents(events, current),
      configureMode: mode => this.configureMode(mode),
      prepareRun: (...args) => this.prepareRun(...args),
      releaseRun: input => this.#composition.runPreparation.release(input),
      failAdmission: async (runId, error) => {
        this.#loopFailure = await this.containLoopFailure(runId, error);
        throw this.#loopFailure ?? error;
      },
    };
  }

  private async handleToolCancel(command: Extract<ConversationCommand, {type: 'tool.cancel'}>): Promise<CommandReply> {
    const snapshot = await this.#journal.loadSnapshot();
    const request = snapshot.events.findLast(event => event.type === 'tool.requested'
      && event.runId === command.runId && event.callId === command.callId);
    if (snapshot.state.run?.runId !== command.runId || isTerminal(snapshot.state.run.status)
      || request?.type !== 'tool.requested') return this.recordRejection(command, 'tool_not_active', 'The command belongs to another run.');
    const job = Object.values(snapshot.state.processes).find(job => job.callId === command.callId && job.runId === command.runId);
    // This control path never waits for a Provider response or aborts the Run.
    if (job) {
      await this.#composition.kernel.readProcesses({sessionId: this.sessionId, runId: command.runId, cancelJobId: job.jobId});
      await this.ensureProcesses(command.runId);
      await this.#processes?.sync();
    } else {
      await this.#composition.kernel.cancel(command.callId, request.payload.attemptId);
    }
    return this.#journal.commitCommand(command, [], acceptedReply(command));
  }

  private async finishInterruptedCancellation(
    command: Extract<ConversationCommand, { type: 'run.cancel' }>,
    receipt: CommandReply,
  ): Promise<void> {
    const pending = this.#unconfirmedCancel;
    if (pending) {
      if (canonicalJson(command) !== canonicalJson(pending.command) || receipt.revision !== pending.revision) return;
    } else {
      // A cold stop loses its temporary actor when receipt confirmation fails.
      // Only the exact, unchanged journal cut can prove the stop is still due.
      if (this.#active) return;
      const { state } = await this.#journal.loadSnapshot();
      if (state.revision !== receipt.revision || state.run?.runId !== command.runId
        || (state.run.status !== 'running' && state.run.status !== 'waiting')) return;
    }
    if (canonicalJson(receipt) !== canonicalJson({ ...acceptedReply(command), revision: receipt.revision })) return;
    this.#unconfirmedCancel = undefined;
    await this.stopCurrentRun(command.runId);
  }

  private async handleCancel(
    command: Extract<ConversationCommand, { type: 'run.cancel' }>,
  ): Promise<CommandReply> {
    const snapshot = await this.#journal.loadSnapshot();
    if (!snapshot.state.run || snapshot.state.run.runId !== command.runId) {
      return await this.recordRejection(command, 'run_not_current', 'Cancellation targets a different run.');
    }
    if (isTerminal(snapshot.state.run.status)) {
      return await this.recordRejection(command, 'run_already_settled', 'The run has ended.');
    }
    const plan = snapshot.state.pendingPlan;
    const reply = await this.#journal.commitCommand(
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
    this.#unconfirmedCancel = undefined;
    await this.stopCurrentRun(command.runId);
    return reply;
  }

  private async stopCurrentRun(runId: string): Promise<void> {
    const snapshot = await this.#journal.loadSnapshot();
    if (snapshot.state.run?.runId !== runId || isTerminal(snapshot.state.run.status)) return;
    if (this.#active?.runId === runId) {
      this.#active.controller.abort('user_cancelled');
      await this.#active.task;
    } else if (snapshot.state.run.status === 'releasing' || snapshot.state.run.status === 'releaseFailed') {
      const settlement = snapshot.state.pendingRunSettlements[runId];
      if (!settlement) throw new Error('run_finishing_settlement_missing');
      await this.withRuntimeActivity(() => this.finalizeRunRuntime(snapshot, runId, settlement));
    } else {
      await this.runLoop({ type: 'cancel', runId });
    }
  }

  private startLoop(command: LoopCommand): void {
    if (this.#active) throw new Error('session_run_already_active');
    this.#journal.draft = null;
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
        this.#wakeups.notify();
      });
    this.#active = active;
    this.notifyActivityChanged();
  }

  private async runLoop(
    command: LoopCommand,
    signal = new AbortController().signal,
  ): Promise<void> {
    await this.#journal.withWrite(async () => {
      const current = await this.#journal.loadSnapshot();
      const timing = this.#timing.started(command.runId);
      if (timing) await this.#journal.appendEvents([timing], current);
    });
    const snapshot = await this.#journal.loadSnapshot();
    const view = snapshot.state.runToolViews[command.runId] ?? snapshot.state.runRuntimeSnapshots[command.runId];
    const runtime = snapshot.state.runRuntimeSnapshots[command.runId];
    const inbox = command.type !== 'cancel' && runtime && usesProjectInbox(runtime) && this.#agents?.mailbox
      ? this.#agents.mailbox(command.runId, runtime.collaborationRole === 'planner', payload => this.#journal.withWrite(async () => {
        const current = await this.#journal.loadSnapshot();
        if (current.events.some(event => event.type === 'agent.message.received' && event.payload.deliveryId === payload.deliveryId)) return;
        if (current.state.run?.runId !== command.runId || isTerminal(current.state.run.status)) throw new Error('project_recipient_run_finished');
        await this.#journal.appendEvents([{ type: 'agent.message.received', sessionId: this.sessionId, runId: command.runId, payload }], current);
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
        sessionOperation: async (runId, operation, signal) => {
          if (operation.action === 'wait' && operation.timeoutSeconds === undefined
              && runtime?.collaborationRole === 'planner' && inbox?.blockingQuestion) {
            const { state, events } = await this.#journal.loadSnapshot();
            const hasOtherWake = state.interactions.some(i => i.runId === runId && i.status === 'pending')
              || hasIndependentWake(state, events, runId);
            const question = !hasOtherWake && await inbox.blockingQuestion();
            if (question) throw new LoopFailure('project_reply_needed',
              'A member cannot continue until you answer. Use projectSend with type answer and replyTo '+question+
              ', or request the necessary user decision. The Host will deliver the report after the member submits.');
          }
          return this.#wakeups.sessionOperation(runId, operation, signal);
        },
        waitForInput: async (runId, wait, signal) => {
          // Recreate missing child result leases before subscribing to the ordinary
          // inbox. A journal terminal wakes it like any other input, even after reload.
          this.#agents?.reattach(runId, (await this.#journal.loadSnapshot()).state.agentTasks);
          if (!hasProcessActivity) return this.waitForInput(runId, signal, undefined, undefined, wait);
          await this.ensureProcesses(runId);
          await this.#processes?.sync();
          const current = await this.#journal.loadSnapshot();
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
        waitForChange: (revision, signal, permissions) => this.#wakeups.waitForChange(revision, signal, permissions),
        readSnapshot: () => this.#journal.withWrite(() => this.#journal.loadSnapshot()),
        commit: (events) => this.#journal.withWrite(async () => {
          const current = await this.#journal.loadSnapshot();
          const batch = typeof events === 'function' ? events(current) : Array.isArray(events) ? events : [events];
          await this.#journal.appendEvents(batch, current);
          return await this.#journal.loadSnapshot();
        }),
        takeQueuedInputs: async (runId) => {
          signal.throwIfAborted();
          await inbox?.drain();
          // A newly admitted job must publish completion while tool preparation waits.
          await this.ensureProcesses(runId);
          const captured = await this.#journal.withWrite(async () => {
            signal.throwIfAborted();
            const current = await this.#journal.loadSnapshot();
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
          const publish = (prepared: Awaited<ReturnType<typeof prepare>>, ids: string[]) => this.#journal.withWrite(async () => {
            const current = await this.#journal.loadSnapshot();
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
            if (events.length) await this.#journal.appendEvents(events, current);
            return { snapshot: await this.#journal.loadSnapshot() };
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
          this.#journal.draft = draft ? structuredClone(draft) : null;
          if (draft) this.publishObservation({ kind: 'draft', sessionId: this.sessionId, draft });
        },
        recordVisibleResponse: async runId => {
          await this.#journal.withWrite(async () => {
            const current = await this.#journal.loadSnapshot();
            const event = this.#timing.response(runId, 'text');
            if (event) await this.#journal.appendEvents([event], current);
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
      const current = await this.#journal.loadSnapshot();
      const settlement = current.state.pendingRunSettlements[command.runId];
      if (!settlement) throw new Error('run_finishing_settlement_missing');
      if (settlement.outcome === 'failed' || settlement.outcome === 'indeterminate') {
        await this.#journal.withWrite(async () => { const state = await this.#journal.loadSnapshot();
          await this.#journal.appendEvents([failureSnapshotEvent(state, command.runId, settlement.error)], state);
        });
      }
      await this.finalizeRunRuntime(await this.#journal.loadSnapshot(), command.runId, settlement);
    }
  }

  private async containLoopFailure(runId: string, error: unknown): Promise<Error | undefined> {
    let failure = asError(error);
    let snapshot: LoopSnapshot;
    try {
      snapshot = await this.#journal.loadSnapshot();
    } catch (snapshotError) {
      return new AggregateError(
        [failure, asError(snapshotError)],
        failure.message,
      );
    }
    try {
      if (snapshot.state.run?.runId !== runId || isTerminal(snapshot.state.run.status)) return;
      const fact = errorFact(failure);
      if (!snapshot.state.failureSnapshots[runId]) await this.#journal.withWrite(async () => {
        const current = await this.#journal.loadSnapshot();
        await this.#journal.appendEvents([failureSnapshotEvent(current, runId, fact)], current);
      });
      snapshot = await this.#journal.loadSnapshot();
      await this.finishFaultedRun(snapshot, runId, fact);
      // releaseFailed has a durable retry owner. Do not poison the Actor.
      return;
    } catch (journalError) { failure = new AggregateError([failure, asError(journalError)], failure.message); }
    // If the journal itself rejects finishing, contain owned resources without
    // inventing a release receipt. The original fault remains recoverable.
    snapshot = await this.#journal.loadSnapshot().catch(() => snapshot);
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
    const replyTo = waiting && projectTicket(waiting.payload.operation, waiting.payload.result);
    if (!this.#agents?.parkRecovered || waiting?.type !== 'agent.control.completed' || !replyTo
      || uncompletedProviderComposition(snapshot, runId) || pendingToolRequests(events, runId).length
      || state.pendingApprovals.length || state.pendingPlan || state.pendingPluginActivation
      || state.interactions.some(item => item.runId === runId && item.status === 'pending')
      || Object.values(state.processes).some(job => job.runId === runId && job.status === 'active')
      || state.agentTasks.some(task => task.parentRunId === runId && task.status === 'running')
      || pendingWakeups(events, runId).size) return false;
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
    await this.finishFaultedRun(await this.#journal.loadSnapshot(), runId,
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
    await this.#journal.appendLifecycleEvents([
      ...(pending ? [providerTurnTerminalEvent(this.sessionId, runId, pending,
        providerRuntimeForPurpose(before.state.runRuntimeSnapshots[runId]!, pending.purpose).providerRuntimeRef, outcome)] : []), {
      type: 'run.finishing',
      sessionId: this.sessionId,
      runId,
      payload: outcome,
    }]);
    const snapshot = await this.#journal.loadSnapshot();
    const settlement = snapshot.state.pendingRunSettlements[runId];
    if (!settlement) throw new Error('run_finishing_settlement_missing');
    await this.finalizeRunRuntime(snapshot, runId, settlement);
  }

  private async waitForProcesses(runId: string, signal: AbortSignal, jobIds?: string[], timeoutSeconds?: number,
    controlWait?: ControlWait): Promise<void> {
    await this.ensureProcesses(runId);
    await this.#processes?.sync();
    let current = await this.#journal.loadSnapshot();
    const targets = jobIds ?? Object.values(current.state.processes).filter(job => job.runId === runId && job.status === 'active').map(job => job.jobId);
    const active = (snapshot: LoopSnapshot) => targets.some(id => snapshot.state.processes[id]?.status === 'active');
    const previous = activeProcessWait(current.events, runId);
    const record = async (payload: import('@achbit/protocol').ProcessWaitState) => this.#journal.withWrite(async () => {
      const snapshot = await this.#journal.loadSnapshot();
      if (snapshot.state.run?.runId !== runId || isTerminal(snapshot.state.run.status)) return;
      await this.#journal.appendEvents([{type: 'process.wait.changed', sessionId: this.sessionId, runId, payload}], snapshot);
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
    await this.#journal.withWrite(async () => {
      current = await this.#journal.loadSnapshot();
      if (current.state.run?.runId !== runId || isTerminal(current.state.run.status) || signal.aborted) return;
      if (activeProcessWait(current.events, runId)?.waitId !== wait.waitId) return;
      const review = result.timedOut === true && active(current) && !hasResult(current)
        && !inputAfter(current.events, runId, boundary);
      const phase = !active(current) ? 'released' : review ? 'review' : 'resumed';
      await this.#journal.appendEvents([{type: 'process.wait.changed', sessionId: this.sessionId, runId,
        payload: {...wait, phase, reviewed: wait.reviewed || review}}], current);
    });
  }

  private async ensureProcesses(runId: string): Promise<void> {
    const snapshot = await this.#journal.loadSnapshot();
    if (!this.#processes && Object.values(snapshot.state.processes).some(job => job.runId === runId)) {
      this.#processes = new ManagedProcesses(this.sessionId, runId, this.#composition.kernel,
        jobs => this.#journal.withWrite(async () => {
          const current = await this.#journal.loadSnapshot();
          const updates = jobs.filter(job => (current.state.processes[job.jobId]?.revision ?? 0) < job.revision);
          if (updates.length) await this.#journal.appendEvents(updates.map(job => ({type: 'process.updated' as const,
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
    return finalizeRun({
      sessionId: this.sessionId,
      kernel: this.#composition.kernel,
      closeProcesses: this.#processes ? () => this.closeProcesses() : undefined,
      cancelAgents: () => this.#agents?.cancel(runId, this) ?? Promise.resolve(),
      releaseRun: input => this.#composition.runPreparation.release(input),
      appendLifecycleEvents: events => this.#journal.appendLifecycleEvents(events),
      loadSnapshot: () => this.#journal.loadSnapshot(),
    }, snapshot, runId, settlement);
  }


  private publishObservation(input: SessionObservationInput): void {
    try { this.#observation?.accept(input); }
    catch (error) { try { this.#observation?.failed(this.sessionId, error); } catch { /* Observer failures never own business state. */ } }
  }

  private async observe(event: SessionEvent): Promise<void> {
    this.publishObservation({ kind: 'event', sessionId: this.sessionId, event });
    if (event.type.startsWith('wake.') || event.type === 'run.finishing' || event.type === 'run.settled') {
      this.#wakeups.restoreWakeTimers(await this.#journal.loadSnapshot());
    }
    this.#wakeups.notify();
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
    return await this.#journal.commitCommand(command, [], {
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

function errorCode(message: string): string {
  const [candidate] = message.split(':', 1);
  return candidate && /^[a-z][a-z0-9_.-]{0,127}$/u.test(candidate)
    ? candidate
    : 'run_runtime_recovery_failed';
}

function defaultIdFactory(sessionId: string): (kind: string) => string {
  let next = 0;
  return (kind) => {
    next += 1;
    return `${sessionId}:${kind}:${Date.now().toString(36)}:${next.toString(36)}`;
  };
}
