import {
  isShellAuthorizationScope,
  type ProjectionMessage,
  type SessionProjection,
  SESSION_PROJECTION_VERSION,
} from '@achbit/protocol';
import { isWorkspaceBindings, isSessionDisplay } from './catalog';
import {
  isProjectionMessage,
  isPluginSelection,
  isFilesystemReference,
  isNarrative,
  isAssistantDraft,
} from './messages';
import {
  isInteraction,
  isApproval,
  isPlanProjection,
  isPendingPlan,
  isPlanReference,
  planReferenceKey,
  isTodoList,
} from './decisions';
import { isContextUsage, isContextComposition } from './context';
import { isTokenUsage, isTokenUsageHistory } from './tokenUsage';
import {
  isPendingAgentDecision,
  isAgentContext,
  isAgentRecipe,
  isAgentTask,
  isAgentChild,
  isRun,
  isCollaborationRole,
  isSessionMode,
  isAgentSettings,
  isModelSettings,
  isProviderAttempt,
  isRunTiming,
  isFailureSnapshot,
  isPermissionSettings,
} from './run';
import { isActivity, isArtifact, isDeliverable, isLocalAgentError } from './activities';
import {
  isNullable,
  isArrayOf,
  isExactRecord,
  isIdentifier,
  isNonEmptyText,
  isStreamId,
  isNaturalNumber,
  isPositiveNaturalNumber,
  isRecord,
  isStringChoice,
} from './shape';

export function decodeProjection(value: unknown, expectedSessionId?: string): SessionProjection {
  if (
    !isExactRecord(value, [
      'schemaVersion',
      'sessionId',
      'revision',
      'display',
      'modelSettings', 'permissionOverrides', 'effectivePermissions', 'shellAuthorizations',
      'workspaceBindings',
      'sessionDirectoryIndexes',
      'timeline',
      'messages',
      'queuedInputs',
      'narratives',
      'assistantDraft',
      'interactions',
      'pendingInteraction',
      'pendingApproval',
      'plans',
      'activePlanRef',
      'pendingPlan',
      'todoList',
      'contextUsage',
      'contextCompositions',
      'tokenUsage',
      'totalTokenUsage',
      'tokenUsageHistory',
      'run',
      'activities',
      'artifacts',
      'deliverables',
      'terminalError',
    ], ['mode', 'collaborationRole', 'contextHandoff', 'fileChangeRounds', 'providerAttempts', 'runTimings', 'failureSnapshot', 'recipe', 'agentContext', 'agentTasks', 'agentChildren', 'pendingAgentDecisions', 'pendingApprovals', 'subagentSettings'])
    || (value.collaborationRole !== undefined && !isCollaborationRole(value.collaborationRole))
    || (value.mode !== undefined && !isSessionMode(value.mode))
    || (value.contextHandoff !== undefined && !(isExactRecord(value.contextHandoff,
      ['runId', 'historyThroughSequence', 'previousProfileId', 'profileId', 'status'])
      && isIdentifier(value.contextHandoff.runId) && isPositiveNaturalNumber(value.contextHandoff.historyThroughSequence)
      && isIdentifier(value.contextHandoff.previousProfileId) && isIdentifier(value.contextHandoff.profileId)
      && isStringChoice(value.contextHandoff.status, ['reading', 'ready'])))
    || (value.subagentSettings !== undefined && !isAgentSettings(value.subagentSettings))
    || (value.recipe !== undefined && !isAgentRecipe(value.recipe))
    || (value.agentContext !== undefined && !isAgentContext(value.agentContext))
    || (value.agentTasks !== undefined && !isArrayOf(value.agentTasks, isAgentTask))
    || (value.agentChildren !== undefined && !isArrayOf(value.agentChildren, isAgentChild))
    || (value.pendingAgentDecisions !== undefined && !isArrayOf(value.pendingAgentDecisions, isPendingAgentDecision))
    || (value.providerAttempts !== undefined && !isArrayOf(value.providerAttempts, isProviderAttempt))
    || (value.runTimings !== undefined && !isArrayOf(value.runTimings, isRunTiming))
    || (value.failureSnapshot !== undefined && !isFailureSnapshot(value.failureSnapshot))
    || (value.fileChangeRounds !== undefined && !isArrayOf(value.fileChangeRounds, (round) => isRecord(round) && isIdentifier(round.runId) && isArrayOf(round.recordIds, isIdentifier)))
    || value.schemaVersion !== SESSION_PROJECTION_VERSION
    || !isIdentifier(value.sessionId)
    || !isNaturalNumber(value.revision)
    || !isSessionDisplay(value.display)
    || !isPermissionSettings(value.permissionOverrides)
    || !isNullable(value.effectivePermissions, isPermissionSettings)
    || !isArrayOf(value.shellAuthorizations, item => isExactRecord(item, ['authorityId', 'runId', 'scope', 'summary', 'context'])
      && isIdentifier(item.authorityId) && isIdentifier(item.runId) && isShellAuthorizationScope(item.scope)
      && isNonEmptyText(item.summary) && isRecord(item.context))
    || !isNullable(value.modelSettings, isModelSettings)
    || !isWorkspaceBindings(value.workspaceBindings)
    || !isWorkspaceBindings(value.sessionDirectoryIndexes)
    || !isArrayOf(value.timeline, isTimelineItem)
    || !isArrayOf(value.messages, isProjectionMessage)
    || !isArrayOf(value.queuedInputs, isQueuedInput)
    || !isArrayOf(value.narratives, isNarrative)
    || !isNullable(value.assistantDraft, isAssistantDraft)
    || !isArrayOf(value.interactions, isInteraction)
    || !isNullable(value.pendingInteraction, isInteraction)
    || !isNullable(value.pendingApproval, isApproval)
    || (value.pendingApprovals !== undefined && !isArrayOf(value.pendingApprovals, isApproval))
    || !isArrayOf(value.plans, isPlanProjection)
    || !isNullable(value.activePlanRef, isPlanReference)
    || !isNullable(value.pendingPlan, isPendingPlan)
    || !isNullable(value.todoList, isTodoList)
    || !isNullable(value.contextUsage, isContextUsage)
    || !isArrayOf(value.contextCompositions, isContextComposition)
    || !isTokenUsage(value.tokenUsage)
    || !isTokenUsage(value.totalTokenUsage)
    || !isTokenUsageHistory(value.tokenUsageHistory)
    || !isNullable(value.run, isRun)
    || !isArrayOf(value.activities, isActivity)
    || !isArrayOf(value.artifacts, isArtifact)
    || !isArrayOf(value.deliverables, isDeliverable)
    || !isNullable(value.terminalError, isLocalAgentError)
  ) {
    throw new Error('conversation_projection_invalid');
  }
  const plans = value.plans as Array<{planId: string; revision: number}>;
  const activePlanRef = value.activePlanRef as {planId: string; revision: number} | null;
  const pendingPlan = value.pendingPlan as {planId: string; revision: number} | null;
  const timeline = value.timeline as Array<Record<string, unknown>>;
  const projectionRevision = value.revision as number;
  const messages = value.messages;
  const narratives = value.narratives as Array<Record<string, unknown>>;
  const activities = value.activities as Array<Record<string, unknown>>;
  const planKeys = plans.map((plan) => planReferenceKey(plan));
  if (
    new Set(planKeys).size !== planKeys.length
    || (activePlanRef !== null
      && !planKeys.includes(planReferenceKey(activePlanRef)))
    || (pendingPlan !== null
      && !planKeys.includes(planReferenceKey(pendingPlan)))
    || timeline.some((item) => (item.sequence as number) > projectionRevision)
    || !timelineReferencesAreValid(timeline, messages, narratives, plans, activities)
  ) {
    throw new Error('conversation_projection_invalid');
  }
  if (expectedSessionId !== undefined && value.sessionId !== expectedSessionId) {
    throw new Error('session_projection_identity_mismatch');
  }
  return value as unknown as SessionProjection;
}

export function isTimelineItem(value: unknown): boolean {
  if (!isRecord(value) || !isIdentifier(value.timelineId) || !isPositiveNaturalNumber(value.sequence)) {
    return false;
  }
  switch (value.kind) {
    case 'message':
      return isExactRecord(
        value,
        ['kind', 'timelineId', 'sequence', 'messageId'],
        ['outputIndex', 'streamId'],
      )
        && isIdentifier(value.messageId)
        && (value.streamId === undefined || isStreamId(value.streamId))
        && (value.outputIndex === undefined || isNaturalNumber(value.outputIndex));
    case 'narrative':
      return isExactRecord(
        value,
        ['kind', 'timelineId', 'sequence', 'providerRequestId', 'narrativeId', 'streamId'],
        ['outputIndex'],
      )
        && isIdentifier(value.providerRequestId)
        && isIdentifier(value.narrativeId)
        && isStreamId(value.streamId)
        && (value.outputIndex === undefined || isNaturalNumber(value.outputIndex));
    case 'plan':
      return isExactRecord(value, [
        'kind', 'timelineId', 'sequence', 'providerRequestId', 'planId', 'revision',
      ])
        && isIdentifier(value.providerRequestId)
        && isIdentifier(value.planId)
        && isPositiveNaturalNumber(value.revision);
    case 'toolGroup':
      return isExactRecord(value, [
        'kind', 'timelineId', 'sequence', 'activityIds',
      ], ['providerRequestId'])
        && (value.providerRequestId === undefined || isIdentifier(value.providerRequestId))
        && Array.isArray(value.activityIds)
        && value.activityIds.length > 0
        && value.activityIds.every(isIdentifier);
    default:
      return false;
  }
}

export function isQueuedInput(value: unknown): boolean {
  return isExactRecord(value, ['commandId', 'messageId', 'runId', 'text', 'filesystemReferences', 'pluginSelections', 'sequence', 'createdAt', 'status'], ['guidanceReferences','interactionId'])
    && (value.interactionId === undefined || isIdentifier(value.interactionId))
    && isIdentifier(value.commandId) && isIdentifier(value.messageId) && isIdentifier(value.runId)
    && typeof value.text === 'string'
    && isArrayOf(value.filesystemReferences, isFilesystemReference)
    && isArrayOf(value.pluginSelections, isPluginSelection)
    && isPositiveNaturalNumber(value.sequence) && isNonEmptyText(value.createdAt)
    && (value.status === 'queued' || value.status === 'notApplied');
}

export function timelineReferencesAreValid(
  timeline: Array<Record<string, unknown>>,
  messages: ProjectionMessage[],
  narratives: Array<{ narrativeId?: unknown; providerRequestId?: unknown }>,
  plans: Array<{ planId: string; revision: number }>,
  activities: Array<{ activityId?: unknown; kind?: unknown }>,
): boolean {
  const messagesById = new Map(messages.map(message => [message.messageId, message]));
  const narrativesById = new Map(narratives.map(narrative => [narrative.narrativeId, narrative]));
  const plansByReference = new Set(plans.map(planReferenceKey));
  const activitiesById = new Map(activities.map(activity => [activity.activityId, activity]));
  const timelineIds = new Set<string>();
  const messageIds = new Set<string>();
  const narrativeIds = new Set<string>();
  const planRefs = new Set<string>();
  const activityIds = new Set<string>();
  const addUnique = (values: Set<string>, value: string): boolean => {
    if (values.has(value)) return false;
    values.add(value);
    return true;
  };
  const valid = timeline.every((item) => {
    const timelineId = item.timelineId as string;
    if (!addUnique(timelineIds, timelineId)) return false;
    switch (item.kind) {
      case 'message': {
        const messageId = item.messageId as string;
        const message = messagesById.get(messageId);
        return addUnique(messageIds, messageId) && Boolean(message)
          && isStringChoice(message!.role, ['user', 'assistant'])
          && (message!.role === 'assistant' ? isStreamId(item.streamId) : item.streamId === undefined);
      }
      case 'narrative': {
        const narrativeId = item.narrativeId as string;
        return addUnique(narrativeIds, narrativeId)
          && narrativesById.get(narrativeId)?.providerRequestId === item.providerRequestId;
      }
      case 'plan': {
        const reference = planReferenceKey({
          planId: item.planId as string,
          revision: item.revision as number,
        });
        return addUnique(planRefs, reference)
          && plansByReference.has(reference);
      }
      case 'toolGroup':
        return (item.activityIds as string[]).every((activityId) => {
          const activity = activitiesById.get(activityId);
          return addUnique(activityIds, activityId) && Boolean(activity)
            && isStringChoice(activity!.kind, ['tool', 'providerHosted', 'approval', 'interaction', 'agent'])
            && (item.providerRequestId !== undefined || activity!.kind === 'agent');
        });
      default:
        return false;
    }
  });
  return valid
    && messageIds.size === messages.filter((message) => (
      isStringChoice(message.role, ['user', 'assistant'])
    )).length
    && narrativeIds.size === narratives.length
    && planRefs.size === plans.length
    && activityIds.size === activities.filter((activity) => (
      isStringChoice(activity.kind, ['tool', 'providerHosted', 'approval', 'interaction', 'agent'])
    )).length;
}
