import type {
  NewSessionEvent, PlanAuthority, RunRuntimeSnapshot, SessionEvent, SessionProjection,
} from '@achbit/protocol';
import { SESSION_CONTROL_INTERACTION_REQUEST, SESSION_CONTROL_PLAN_PUBLISH } from '@achbit/protocol';
import { canonicalJsonValue, providerWireName } from './providerToolCodec.js';
import { LoopFailure } from './loopFailure.js';
import type { SessionState } from './reducer.js';
import type { PlanPublicationDraft, PlanScopeExtension } from './sessionControls.js';

import type { SessionToolStage } from './plugins.js';

const planReaders = new Set(['fs.read', 'session.read', 'skill.read']);

export function requestedPlanToolStage(runtime: RunRuntimeSnapshot, state: SessionState): SessionToolStage | undefined {
  if (runtime.planMode !== 'manual') return undefined;
  if (state.activePlanRef) return {
    tools: runtime.tools, webSearch: runtime.webSearch,
    instruction: 'The Plan is confirmed. Carry out and verify the approved work. Propose an extension only if the work needs additional scope.',
  };
  return {
    tools: runtime.tools.filter(tool => (tool.origin === 'extension' || planReaders.has(tool.name))
      && tool.possibleEffects.every(effect => effect === 'workspaceRead' || effect === 'localRead')),
    webSearch: { owner: 'unavailable' },
    intermediate: true,
    controls: [SESSION_CONTROL_INTERACTION_REQUEST, SESSION_CONTROL_PLAN_PUBLISH],
    instruction: `Use the available readers to prepare the plan. Submit it with ${providerWireName(runtime, SESSION_CONTROL_PLAN_PUBLISH)} and wait for confirmation. Publishing requests scope; you execute the steps with tools after confirmation. For shell steps, list only project directories the command must write; use writablePaths: [] when there are none.`,
  };
}

/** The confirmation is the result of this Plan call, scoped to its owning run. */
export function confirmedPlanResult(plan: { planId: string; revision: number }) {
  return {
    response: { kind: 'confirm' }, planId: plan.planId, revision: plan.revision,
    nextAction: 'The Plan is confirmed. Continue the task now within its approved scope for this run.',
  };
}

export function cancelledPlanResult(event: Extract<SessionEvent, { type: 'plan.cancelled' }>, events: readonly SessionEvent[]) {
  const { commandId, planId, revision } = event.payload;
  // A policy change closes the proposal in the same command, without cancelling the task.
  const disabled = events.some(fact => fact.type === 'session.permissions.updated'
    && fact.payload.commandId === commandId && fact.payload.patches['agent.permissions.workspaceMutation'] === 'allow');
  if (disabled) return {
    planId, revision, status: 'disabled',
    nextAction: 'Plan mode was turned off. Continue the current task using the available tools under the current permissions.',
  };
  const reviewed = events.findLast(fact => fact.type === 'plan.reviewed' && fact.runId === event.runId
    && fact.payload.planId === planId && fact.payload.revision === revision);
  return {
    response: { kind: 'cancel' },
    ...(reviewed?.type === 'plan.reviewed' ? { review: { decision: reviewed.payload.decision, reason: reviewed.payload.reason } } : {}),
    planId, revision,
  };
}

/** Plan lifecycle is derived from the Session journal, never a second loop or store. */
export function publishPlan(
  state: SessionState,
  runId: string,
  callId: string,
  providerCallId: string,
  input: PlanPublicationDraft | PlanScopeExtension,
  workspaceIds: readonly string[],
  nextId: (kind: string) => string,
): NewSessionEvent {
  const latest = state.plans.findLast((plan) => plan.runId === runId);
  const previous = latest && ['confirmed', 'revisionRequested'].includes(latest.status)
    ? latest : undefined;
  const planId = previous?.planId ?? nextId('plan');
  if (!planId || planId === callId || planId === providerCallId || callId === providerCallId) {
    throw new LoopFailure('plan_identity_invalid', 'Plan, LogicalCall and ProviderCall must have distinct IDs.');
  }
  if (!previous && state.plans.some((plan) => plan.planId === planId)) {
    throw new LoopFailure('plan_id_reused', 'The session generated a duplicate planId.');
  }
  const reject = (code: string, message: string): NewSessionEvent => ({
    type: 'session.control.rejected', sessionId: state.sessionId, runId, callId,
    payload: { providerCallId, toolName: SESSION_CONTROL_PLAN_PUBLISH, input: { ...input }, error: { code, message } },
  });
  let draft: PlanPublicationDraft;
  if ('mode' in input) {
    if (previous?.status !== 'confirmed') return reject('plan_scope_extension_not_active',
      'There is no confirmed Plan to extend in this run. Publish a complete Plan for the proposed work instead.');
    const manifest = structuredClone(previous.mutationManifest);
    const keys = new Set(manifest.map((operation) => JSON.stringify(canonicalJsonValue(operation))));
    for (const operation of input.mutationManifest) {
      const key = JSON.stringify(canonicalJsonValue(operation));
      if (!keys.has(key)) { manifest.push(structuredClone(operation)); keys.add(key); }
    }
    if (manifest.length === previous.mutationManifest.length) return reject('plan_scope_extension_unchanged',
      'No new scope was proposed. Continue within the confirmed scope.');
    draft = {
      title: previous.title, summary: `${previous.summary}\n\n${input.summary}`,
      steps: structuredClone(previous.steps), mutationManifest: manifest,
    };
  } else {
    draft = input;
  }
  const unknownWorkspace = draft.mutationManifest.find((operation) => !workspaceIds.includes(operation.workspaceId));
  if (unknownWorkspace) return reject('plan_workspace_binding_invalid', 'The plan includes a workspace outside this run. Use the current session directory index.');
  if (previous) {
    const definition = (plan: PlanPublicationDraft) => JSON.stringify(canonicalJsonValue({
      title: plan.title, summary: plan.summary, steps: plan.steps, mutationManifest: plan.mutationManifest,
    }));
    if (definition(previous) === definition(draft)) return reject(
      'plan_revision_unchanged',
      'The proposed Plan is unchanged. Continue within the confirmed scope, or explain the result. Publish a revision only for a material scope change.',
    );
  }
  return {
    type: 'plan.published', sessionId: state.sessionId, runId, callId,
    payload: {
      ...structuredClone(draft), planId, revision: (previous?.revision ?? 0) + 1, providerCallId,
    },
  };
}

type ConfirmablePlan = Pick<NonNullable<SessionProjection['pendingPlan']>,
  'planId' | 'revision' | 'runId' | 'callId' | 'mutationManifest'>;

export function confirmationFacts(state: SessionState, plan: ConfirmablePlan,
  commandId: string, source: 'user' | 'agent' | 'parent' | 'sessionWorkdir', nextId: (kind: string) => string,
  inheritedAuthorities?: PlanAuthority[]): NewSessionEvent[] {
  const decisionId = nextId('plan-decision');
  const previous = planToSupersede(state, plan.planId, plan.revision);
  const events: NewSessionEvent[] = [];
  if (previous) events.push({ type: 'plan.superseded', sessionId: state.sessionId, runId: plan.runId,
    payload: { ...previous, supersededByPlanId: plan.planId, supersededByRevision: plan.revision } });
  events.push({ type: 'plan.confirmed', sessionId: state.sessionId, runId: plan.runId, callId: plan.callId,
    payload: { planId: plan.planId, revision: plan.revision, commandId, source, decisionId,
      authorities: source === 'sessionWorkdir' ? [] : source === 'parent' ? structuredClone(inheritedAuthorities ?? [])
        : planAuthoritiesForConfirmation(plan, state.sessionId, decisionId, nextId) } });
  return events;
}

export function planAuthoritiesForConfirmation(
  plan: ConfirmablePlan,
  sessionId: string,
  decisionId: string,
  nextId: (kind: string) => string,
): PlanAuthority[] {
  const workspaceIds = [...new Set(plan.mutationManifest.map((operation) => operation.workspaceId))];
  return workspaceIds.map((workspaceId) => ({
    authorityId: nextId('plan-authority'),
    planId: plan.planId,
    revision: plan.revision,
    decisionId,
    sessionId,
    runId: plan.runId,
    workspaceId,
    coveredOperations: plan.mutationManifest
      .filter((operation) => operation.workspaceId === workspaceId)
      .map((operation) => ({ ...operation })),
  }));
}

export function planToSupersede(
  state: SessionState,
  nextPlanId: string,
  nextRevision: number,
): { planId: string; revision: number } | null {
  if (state.activePlanRef && (
    state.activePlanRef.planId !== nextPlanId
    || state.activePlanRef.revision !== nextRevision
  )) return { ...state.activePlanRef };
  const previousRevision = state.plans
    .filter((candidate) => (
      candidate.planId === nextPlanId
      && candidate.revision < nextRevision
      && (candidate.status === 'confirmed' || candidate.status === 'revisionRequested')
    ))
    .sort((left, right) => right.revision - left.revision)[0];
  return previousRevision
    ? { planId: previousRevision.planId, revision: previousRevision.revision }
    : null;
}
