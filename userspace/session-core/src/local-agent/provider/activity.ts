import type { ProviderRequest, AssistantDraftProjection, ProviderEvent, ProviderActivityProjection } from '@achbit/protocol';
import type { AgentLoopDeps } from '../loopTypes.js';


export function trackProviderActivity(request: ProviderRequest, deps: AgentLoopDeps): {
  updateDraft(draft: AssistantDraftProjection | null): void;
  updatePlanPreview(preview: NonNullable<AssistantDraftProjection['planPreview']>): void;
  observe(event: ProviderEvent): void;
} {
  let draft: AssistantDraftProjection = { runId: request.runId, turnId: request.requestId, blocks: [] };
  const activity: ProviderActivityProjection = {
    purpose: request.purpose, phase: 'waitingResponse', startedAt: new Date().toISOString(),
  };
  const publish = () => deps.updateAssistantDraft({ ...draft, providerAttemptId: request.providerAttemptId, activity: { ...activity } });
  publish();
  return {
    updateDraft(next) {
      // Independent reviews and compaction report activity, never dialogue content.
      if (request.purpose !== 'agent') return;
      draft = next ? { ...next, ...(draft.planPreview ? { planPreview: draft.planPreview } : {}) }
        : { runId: request.runId, turnId: request.requestId, blocks: [] };
      publish();
    },
    updatePlanPreview(preview) {
      if (request.purpose !== 'agent') return;
      draft = { ...draft, planPreview: preview };
      publish();
    },
    observe(event) {
      if (event.type === 'reasoning.delta' && event.data.text) {
        activity.phase = 'reasoning';
        deps.updateReasoning?.(request.requestId, request.runId, event.data.text, event.data.kind ?? 'text');
      }
      else if (event.type === 'text.delta' && event.data.text || event.type === 'tool.call.delta') activity.phase = 'generatingOutput';
      else if (event.type === 'assistant.message') activity.phase = 'generatingOutput';
      else if (event.type === 'output.item.completed') {
        activity.phase = event.data.item.type === 'message' ? 'generatingOutput' : 'awaitingOutput';
      } else if (event.type === 'tool.call' || event.type === 'hosted.web-search.completed') {
        activity.phase = 'awaitingOutput';
      } else return;
      activity.lastContentAt = new Date().toISOString();
      publish();
    },
  };
}
