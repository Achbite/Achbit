import type {
  ContextCompositionReceipt,
  ContextModelViewContribution,
  SessionEvent,
} from '@achbit/protocol';

import { modelContextEvents } from './modelContext.js';

export const projectInputLabel = 'Project mailbox input';
// Older receipts used a localized label to mark an already wrapped mailbox message.
const previousProjectInputLabel = '项目协作输入';

// Mail carries task data at user-message priority. Only the Host assigns its origin.
export function projectInputForModel(text: string, resources: readonly unknown[] = []): ContextModelViewContribution['message'] {
  return { role: 'user', content: JSON.stringify({ source: 'projectMailbox', text, ...(resources.length ? {resources} : {}) }) };
}

/** Read derived views from the same journal; execution facts remain authoritative. */
export function journalModelViews(events: readonly SessionEvent[]): {
  throughSequence: number;
  contributions: Map<string, ContextModelViewContribution>;
} {
  let throughSequence = 0;
  const contributions = new Map<string, ContextModelViewContribution>();
  const projectInputs = new Set(events.flatMap(event => event.type === 'run.started'
    && event.payload.runtimeSnapshot.projectAssignment ? [`message:${event.payload.inputMessageId}`] : []));
  for (const event of modelContextEvents(events)) {
    if (event.type !== 'context.composed' || !event.payload.modelView) continue;
    throughSequence = Math.max(throughSequence, event.payload.modelView.throughSequence);
    for (const contribution of event.payload.modelView.additions) {
      const legacy = projectInputs.has(contribution.contributionId) && contribution.label !== projectInputLabel
        && contribution.label !== previousProjectInputLabel;
      contributions.set(contribution.contributionId, legacy ? { ...contribution, label: projectInputLabel,
        message: projectInputForModel(contribution.message.content) } : contribution);
    }
  }
  return { throughSequence, contributions };
}

/** Check new journal writes once, at Session admission, without re-rendering history. */
export function admitModelView(receipt: ContextCompositionReceipt, events: readonly SessionEvent[]): void {
  if (receipt.purpose === 'approvalReview') {
    if (receipt.modelView !== undefined) throw new Error('context_model_view_purpose_invalid');
    return;
  }
  if (!receipt.modelView) throw new Error('context_model_view_missing');
  const { throughSequence, additions } = receipt.modelView;
  const factSequences = new Set(modelContextEvents(events).map(event => event.sequence));
  if (!Number.isSafeInteger(throughSequence) || !factSequences.has(throughSequence)) {
    throw new Error('context_model_view_boundary_invalid');
  }
  const existing = journalModelViews(events).contributions;
  const selected = new Map(receipt.messages.map(message => [message.contributionId, message]));
  for (const contribution of additions) {
    const message = selected.get(contribution.contributionId);
    if (!message || existing.has(contribution.contributionId)
      || !factSequences.has(contribution.sourceSequence) || contribution.sourceSequence > throughSequence
      || message.role !== contribution.message.role || message.contributionKind !== contribution.contributionKind
      || contribution.message.images?.length || contribution.message.toolImages?.length || contribution.message.files?.length) {
      throw new Error('context_model_view_contribution_invalid');
    }
    existing.set(contribution.contributionId, contribution);
  }
  if (receipt.messages.some(message => message.contributionKind === 'journalMessages'
    && !existing.has(message.contributionId))) {
    throw new Error('context_model_view_contribution_missing');
  }
}
