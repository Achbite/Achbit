import {
  type SessionEvent, type PlanProjection, type SessionProjection, type PendingPlanProjection,
  SESSION_CONTROL_PLAN_PUBLISH,
} from '@achbit/protocol';
import {
  type SessionState, settleActivity, interactionActivityId, planActivityId, writableRecord,
  recordProviderCallFact,
} from './state.js';


function projectPlan(
  event: Extract<SessionEvent, { type: 'plan.published' }>,
): PlanProjection & { status: 'published' } {
  return {
    planId: event.payload.planId,
    revision: event.payload.revision,
    runId: event.runId,
    callId: event.callId,
    title: event.payload.title,
    summary: event.payload.summary,
    steps: event.payload.steps.map((step) => ({
      ...step,
      ...(step.verification ? { verification: [...step.verification] } : {}),
    })),
    mutationManifest: event.payload.mutationManifest.map((operation) => ({ ...operation })),
    ...(event.payload.workspaceRequests?.length ? { workspaceRequests: structuredClone(event.payload.workspaceRequests) } : {}),
    status: 'published',
    sequence: event.sequence,
    createdAt: event.occurredAt,
    updatedAt: event.occurredAt,
  };
}

export function pendingInteraction(state: SessionState): SessionProjection['pendingInteraction'] {
  const pending = state.interactions.filter(item => item.runId === state.run?.runId && item.status === 'pending');
  return pending.find(item => item.mode !== 'continue') ?? pending[0] ?? null;
}

export function closeInteractions(state: SessionState, runId: string): void {
  state.interactions = state.interactions.map(item => item.runId === runId && item.status === 'pending'
    ? { ...item, status: 'closed' } : item);
  for (const item of state.interactions) {
    if (item.runId === runId && item.status === 'closed') settleActivity(state, interactionActivityId(item.interactionId), 'cancelled');
  }
}

export function cloneInteraction(
  interaction: SessionProjection['pendingInteraction'],
): SessionProjection['pendingInteraction'] {
  if (!interaction) return null;
  return {
    ...interaction,
    ...(interaction.options
      ? { options: interaction.options.map((option) => ({ ...option })) }
      : {}),
  };
}

export function clonePlanProjection<T extends PlanProjection | PendingPlanProjection>(plan: T): T;
export function clonePlanProjection(plan: null): null;
export function clonePlanProjection(
  plan: PlanProjection | PendingPlanProjection | null,
): PlanProjection | PendingPlanProjection | null {
  if (plan === null) return null;
  return {
    ...plan,
    steps: plan.steps.map((step) => ({
      ...step,
      ...(step.verification ? { verification: [...step.verification] } : {}),
    })),
    mutationManifest: plan.mutationManifest.map((operation) => ({ ...operation })),
    ...(plan.workspaceRequests ? { workspaceRequests: structuredClone(plan.workspaceRequests) } : {}),
    ...(plan.review ? { review: structuredClone(plan.review) } : {}),
  };
}

function findPlanIndex(state: SessionState, planId: string, revision: number): number {
  return state.plans.findIndex((plan) => plan.planId === planId && plan.revision === revision);
}

export function planFor(state: SessionState, planId: string, revision: number): PlanProjection {
  const plan = state.plans[findPlanIndex(state, planId, revision)];
  if (!plan) throw new Error('plan_revision_missing');
  return plan;
}

export function updatePlan(
  state: SessionState,
  planId: string,
  revision: number,
  update: (plan: PlanProjection) => PlanProjection,
): void {
  const index = findPlanIndex(state, planId, revision);
  if (index < 0) throw new Error('plan_revision_missing');
  state.plans = [...state.plans];
  state.plans[index] = update(planFor(state, planId, revision));
  if (state.plans[index].status === 'published' && samePlanRef(state.pendingPlan, { planId, revision })) {
    state.pendingPlan = { ...clonePlanProjection(state.plans[index]), status: 'published', responseMode: 'confirmReviseOrCancel' };
  }
}

export function invalidatePlan(state: SessionState, ref: Pick<PlanProjection, 'planId' | 'revision'>, event: SessionEvent): void {
  updatePlan(state, ref.planId, ref.revision, plan => ({
    ...plan, status: 'invalidated', sequence: event.sequence, updatedAt: event.occurredAt,
  }));
  if (samePlanRef(state.activePlanRef, ref)) state.activePlanRef = null;
  if (samePlanRef(state.pendingPlan, ref)) state.pendingPlan = null;
  settleActivity(state, planActivityId(ref.planId, ref.revision), 'failed');
}

function assertPendingPlan(
  state: SessionState,
  event: Extract<SessionEvent, { type: 'plan.revision.requested' | 'plan.cancelled' }>,
): void {
  if (
    !state.pendingPlan
    || state.pendingPlan.planId !== event.payload.planId
    || state.pendingPlan.revision !== event.payload.revision
    || state.pendingPlan.runId !== event.runId
    || state.pendingPlan.callId !== event.callId
  ) throw new Error('plan_request_missing');
}

function samePlanRef(
  reference: { planId: string; revision: number } | null,
  candidate: { planId: string; revision: number },
): boolean {
  return Boolean(
    reference
    && reference.planId === candidate.planId
    && reference.revision === candidate.revision
  );
}

export function applyPlanPublished(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'plan.published' }>,
): void {
  next.plans = [...next.plans];
  writableRecord(next, 'activities');
  if (findPlanIndex(next, event.payload.planId, event.payload.revision) >= 0) {
    throw new Error('plan_revision_duplicate');
  }
  const plan = projectPlan(event);
  recordProviderCallFact(
    next,
    event.callId,
    event.runId,
    event.payload.providerCallId,
    SESSION_CONTROL_PLAN_PUBLISH,
    event.sequence,
  );
  next.plans.push(plan);
  next.pendingPlan = { ...clonePlanProjection(plan), responseMode: 'confirmReviseOrCancel' };
  next.activities[planActivityId(event.payload.planId, event.payload.revision)] = {
    activityId: planActivityId(event.payload.planId, event.payload.revision),
    kind: 'plan',
    status: 'waiting',
    label: event.payload.title,
    runId: event.runId,
    callId: event.callId,
    sequence: event.sequence,
  };
}

export function applyPlanConfirmed(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'plan.confirmed' }>,
): void {
  if (
    !next.pendingPlan
    || next.pendingPlan.planId !== event.payload.planId
    || next.pendingPlan.revision !== event.payload.revision
    || next.pendingPlan.runId !== event.runId
    || next.pendingPlan.callId !== event.callId
  ) throw new Error('plan_request_missing');
  updatePlan(next, event.payload.planId, event.payload.revision, (plan) => ({
    ...plan,
    status: 'confirmed',
    confirmationSource: event.payload.source ?? 'user',
    decisionId: event.payload.decisionId,
    sequence: event.sequence,
    updatedAt: event.occurredAt,
  }));
  next.pendingPlan = null;
  next.activePlanRef = {
    planId: event.payload.planId,
    revision: event.payload.revision,
  };
  settleActivity(
    next,
    planActivityId(event.payload.planId, event.payload.revision),
    'completed',
  );
}

export function applyPlanRevisionRequested(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'plan.revision.requested' }>,
): void {
  assertPendingPlan(next, event);
  updatePlan(next, event.payload.planId, event.payload.revision, (plan) => ({
    ...plan,
    status: 'revisionRequested',
    sequence: event.sequence,
    updatedAt: event.occurredAt,
  }));
  next.pendingPlan = null;
  if (samePlanRef(next.activePlanRef, event.payload)) next.activePlanRef = null;
  settleActivity(
    next,
    planActivityId(event.payload.planId, event.payload.revision),
    'completed',
  );
}

export function applyPlanCancelled(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'plan.cancelled' }>,
): void {
  assertPendingPlan(next, event);
  updatePlan(next, event.payload.planId, event.payload.revision, (plan) => ({
    ...plan,
    status: 'cancelled',
    sequence: event.sequence,
    updatedAt: event.occurredAt,
  }));
  next.pendingPlan = null;
  if (samePlanRef(next.activePlanRef, event.payload)) next.activePlanRef = null;
  settleActivity(
    next,
    planActivityId(event.payload.planId, event.payload.revision),
    'cancelled',
  );
}

export function applyPlanSuperseded(
  next: SessionState,
  event: Extract<SessionEvent, { type: 'plan.superseded' }>,
): void {
  if (!['confirmed', 'revisionRequested'].includes(
    planFor(next, event.payload.planId, event.payload.revision).status,
  )) throw new Error('plan_supersede_state_invalid');
  updatePlan(next, event.payload.planId, event.payload.revision, (plan) => ({
    ...plan,
    status: 'superseded',
    sequence: event.sequence,
    updatedAt: event.occurredAt,
  }));
  if (samePlanRef(next.activePlanRef, event.payload)) next.activePlanRef = null;
}
