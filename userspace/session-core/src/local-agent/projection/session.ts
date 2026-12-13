import { type SessionState, cloneRun, cloneApproval, cloneTodoList } from '../reducer/state.js';
import { projectSourceContent, projectDraftSourceContent } from '../sourceReferences.js';
import { projectTimeline } from './timeline.js';
import {
  type TranscriptContent, type AssistantDraftProjection, type TranscriptRun, permissionSettings,
  type SessionProjection, SESSION_PROJECTION_VERSION, type ActivityProjection,
} from '@achbit/protocol';
import { isInternalOutput } from '../conversationHistory.js';
import { cloneInteraction, clonePlanProjection, pendingInteraction } from '../reducer/plans.js';
import { cloneContextComposition } from '../reducer/context.js';
import { compareDeliverables } from '../deliverables.js';


function sourceReferenceProjection(state: SessionState, content: string, requestId: string, referenceId: string) {
  const block = state.providerTurns[requestId]?.orderedOutputBlocks?.find(candidate => (
    candidate.kind === 'finalMessage' && candidate.messageId === referenceId
    || candidate.kind === 'narrative' && candidate.narrativeId === referenceId
  ));
  return projectSourceContent(content, block?.item);
}

function publicationLabel(message: {role:string;providerRequestId?:string}, state: SessionState): {publicationKind?:'progress'|'acceptance'} {
  const kind = message.role === 'assistant' && message.providerRequestId ? state.providerTurns[message.providerRequestId]?.outputAudience : undefined;
  return kind === 'progress' || kind === 'acceptance' ? {publicationKind:kind} : {};
}

export function transcriptContent(state: SessionState, timeline = projectTimeline(state)): TranscriptContent {
  const hasInternal = Object.values(state.providerTurns).some(isInternalOutput);
  const visibleActivities=hasInternal ? new Set(timeline.flatMap(row=>row.kind==='toolGroup'?row.activityIds:[])) : undefined;
  const visiblePlans=hasInternal ? new Set(timeline.flatMap(row=>row.kind==='plan'?[row.planId]:[])) : undefined;
  const rounds = new Map<string, string[]>();
  for (const activity of Object.values(state.activities).sort((left, right) => left.sequence - right.sequence)) {
    if (!activity.tool?.fileChanges?.length || !activity.tool.recordId) continue;
    const records = rounds.get(activity.runId) ?? [];
    records.push(activity.tool.recordId); rounds.set(activity.runId, records);
  }
  const wait = state.processWait;
  const blockingCalls = new Map<string, string>();
  if (wait && state.run?.runId === wait.runId && state.run.status === 'running') {
    for (const id of wait.jobIds) {
      const job = state.processes[id];
      if (job?.status === 'active' && job.sessionId === state.sessionId && job.runId === wait.runId) {
        blockingCalls.set(job.callId, id);
      }
    }
  }
  return {
    messages: state.messages.filter(message => message.role !== 'assistant'
      || !isInternalOutput(state.providerTurns[message.providerRequestId])).map((message) => ({
      ...message,
      ...publicationLabel(message, state),
      ...(message.role === 'assistant' ? sourceReferenceProjection(state, message.content, message.providerRequestId, message.messageId) : {}),
      ...(message.replyToInteraction ? { replyToInteraction: { ...message.replyToInteraction } } : {}),
      filesystemReferences: message.filesystemReferences.map((reference) => ({ ...reference })),
      pluginSelections: message.pluginSelections.map((selection) => ({ ...selection })),
    })),
    narratives: state.narratives.filter(narrative => !isInternalOutput(state.providerTurns[narrative.providerRequestId])).map((narrative) => ({ ...narrative,
      ...sourceReferenceProjection(state, narrative.content, narrative.providerRequestId, narrative.narrativeId) })),
    timeline,
    interactions: state.interactions.map(item => cloneInteraction(item)!),
    plans: state.plans.filter(plan=>!visiblePlans || visiblePlans.has(plan.planId)).map((plan) => clonePlanProjection(plan)),
    activities: Object.values(state.activities)
      .filter(a=>!visibleActivities || !['tool','providerHosted','approval','interaction','agent'].includes(a.kind) || visibleActivities.has(a.activityId))
      .sort((left, right) => left.sequence - right.sequence)
      .map(activity => {
        const copy = cloneActivity(activity);
        if (copy.tool?.process && copy.status === 'active' && copy.runId === wait?.runId && copy.callId
          && blockingCalls.get(copy.callId) === copy.tool.process.jobId) {
          // Never annotate the reducer's original activity or its nested process in-place.
          copy.tool.process = { ...copy.tool.process, blocking: true };
        }
        return copy;
      }),
    artifacts: Object.values(state.artifacts).map((artifact) => ({ ...artifact })),
    ...(Object.keys(state.runTimings).length ? { runTimings: Object.values(state.runTimings).map(value => structuredClone(value)) } : {}),
    ...(rounds.size ? { fileChangeRounds: [...rounds].map(([runId, recordIds]) => ({ runId, recordIds })) } : {}),
    sessionId: state.sessionId,
    revision: state.revision,
    workspaceBindings: state.workspaceBindings.map((binding) => ({ ...binding })),
  };
}

export function projectTranscriptRun(
  state: SessionState,
  assistantDraft: AssistantDraftProjection | null = null,
): TranscriptRun {
  const draft = assistantDraft ? structuredClone(assistantDraft) : null;
  for (const block of draft?.blocks ?? []) {
    if (block.kind !== 'providerHosted') Object.assign(block, projectDraftSourceContent(block.content));
  }
  // Journals without an explicit Session preference can still show their recorded task selection.
  const savedSubagents = state.subagentSettings ?? (state.run ? state.runRuntimeSnapshots[state.run.runId]?.subagentSettings : undefined);
  return {
    sessionId: state.sessionId, revision: state.revision, mode: state.mode, collaborationRole: state.collaborationRole,
    run: state.run ? cloneRun(state.run) : null,
    modelSettings: state.modelSettings ? { ...state.modelSettings } : null,
    terminalError: state.terminalError ? { ...state.terminalError } : null,
    effectivePermissions: state.run ? state.publishedPermissions ?? permissionSettings({ ...state.runRuntimeSnapshots[state.run.runId]?.permissions, ...state.permissionOverrides }) : null,
    pendingPlan: state.pendingPlan ? clonePlanProjection(state.pendingPlan) : null,
    ...(savedSubagents ? { subagentSettings: structuredClone(savedSubagents) } : {}),
    ...(state.agentContext ? { agentContext: structuredClone(state.agentContext) } : {}),
    ...(state.agentTasks.length ? { agentTasks: structuredClone(state.agentTasks) } : {}),
    ...(state.agentChildren.length ? { agentChildren: structuredClone(state.agentChildren) } : {}),
    ...(Object.keys(state.providerAttempts).length ? { providerAttempts: Object.values(state.providerAttempts)
      .filter((attempt) => attempt.runId === state.run?.runId).map((attempt) => structuredClone(attempt)) } : {}),
    ...(state.run && state.failureSnapshots[state.run.runId] ? { failureSnapshot: structuredClone(state.failureSnapshots[state.run.runId]) } : {}),
    queuedInputs: state.queuedInputs.map((input) => ({
      ...input,
      filesystemReferences: input.filesystemReferences.map((reference) => ({ ...reference })),
      pluginSelections: input.pluginSelections.map((selection) => ({ ...selection })),
      status: state.tokenUsageHistory[input.runId]?.outcome ? 'notApplied' : 'queued',
    })),
    assistantDraft: draft,
    pendingInteraction: cloneInteraction(pendingInteraction(state)),
    pendingApprovals: state.pendingApprovals.map(item => cloneApproval(item)!),
    pendingApproval: cloneApproval(state.pendingApproval),
    ...(state.contextHandoff ? { contextHandoff: { ...state.contextHandoff } } : {}),
  };
}

export function projectSession(state: SessionState, assistantDraft: AssistantDraftProjection | null = null): SessionProjection {
  return {
    ...transcriptContent(state),
    ...projectTranscriptRun(state, assistantDraft),
    ...(state.recipe ? { recipe: structuredClone(state.recipe) } : {}),
    permissionOverrides: structuredClone(state.permissionOverrides),
    shellAuthorizations: structuredClone(state.shellAuthorizations),
    schemaVersion: SESSION_PROJECTION_VERSION,
    display: { ...state.display },
    mode: state.mode, collaborationRole: state.collaborationRole,
    sessionDirectoryIndexes: state.sessionDirectoryIndexes.map((binding) => ({ ...binding })),
    activePlanRef: state.activePlanRef ? { ...state.activePlanRef } : null,
    todoList: cloneTodoList(state.todoList),
    contextUsage: state.contextUsage ? { ...state.contextUsage } : null,
    // Keep the latest Agent usage receipt and the pending call composition.
    contextCompositions: state.contextCompositions.filter((receipt, index) => (
      receipt.providerRequestId === state.contextUsage?.providerRequestId
      || index === state.contextCompositions.length - 1
    )).map(cloneContextComposition),
    tokenUsage: { ...state.tokenUsage },
    // SessionService adds descendants at the public snapshot boundary.
    totalTokenUsage: { ...state.tokenUsage },
    tokenUsageHistory: Object.values(state.tokenUsageHistory)
      .sort((left, right) => right.sequence - left.sequence)
      .map((usage) => ({ ...usage })),
    deliverables: Object.values(state.deliverables).sort(compareDeliverables).map(item => ({ ...item })),
  };
}

function cloneActivity(activity: ActivityProjection): ActivityProjection {
  return {
    ...activity,
    ...(activity.approvalReview ? { approvalReview: { ...activity.approvalReview } } : {}),
    ...(activity.inputRejection ? { inputRejection: structuredClone(activity.inputRejection) } : {}),
    ...(activity.notExecuted ? { notExecuted: { ...activity.notExecuted } } : {}),
    ...(activity.interruption ? { interruption: { ...activity.interruption } } : {}),
    ...(activity.tool
      ? {
          tool: {
            ...activity.tool,
            ...(activity.tool.error ? { error: structuredClone(activity.tool.error) } : {}),
            resources: activity.tool.resources.map((resource) => ({ ...resource })),
            ...(activity.tool.shellIntents ? { shellIntents: structuredClone(activity.tool.shellIntents) } : {}),
            ...(activity.tool.fileChanges ? { fileChanges: structuredClone(activity.tool.fileChanges) } : {}),
            ...(activity.tool.shell
              ? {
                  shell: {
                    ...activity.tool.shell,
                    ...(activity.tool.shell.result
                      ? { result: { ...activity.tool.shell.result } }
                      : {}),
                  },
                }
              : {}),
          },
        }
      : {}),
    ...(activity.providerHosted
      ? {
          providerHosted: {
            ...activity.providerHosted,
            ...(activity.providerHosted.action === undefined
              ? {} : { action: structuredClone(activity.providerHosted.action) }),
          },
        }
      : {}),
  };
}
