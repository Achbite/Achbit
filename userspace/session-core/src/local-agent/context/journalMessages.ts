import type { WorkspaceBindingDisplay, RunRuntimeSnapshot, SessionEvent, ContextCompositionTool } from '@achbit/protocol';
import { providerWorkspaceBindings, providerFilesystemReferences } from '../providerToolCodec.js';
import type { FileAddresses } from '../fileAddresses.js';
import type { JournalReplay } from './journalIndex.js';
import { providerReasoning, mergeNarrativeIntoProviderCall } from './providerMessages.js';
import { projectInputLabel, projectInputForModel } from '../modelView.js';
import { readerGuidance } from '../readerCapabilities.js';


/** Keep the codec's original handle numbers when omitting facts already given or owned by the Host. */
export function visibleWorkspaceHandles(bindings: readonly WorkspaceBindingDisplay[], runtime?: RunRuntimeSnapshot, describedPrimary?: string, directoryBindings?: readonly WorkspaceBindingDisplay[]) {
  const handles = providerWorkspaceBindings(bindings);
  if (!runtime) return handles;
  return handles.flatMap((handle, index) => {
    const id = bindings[index]!.workspaceId;
    if (directoryBindings && !directoryBindings.some(b => b.workspaceId === id)) return [];
    if (id === runtime.environment.sessionWorkdirId) {
      return [{ ...handle, displayName: 'Writable session directory for preview drafts and temporary files. Removed when the session is deleted.' }];
    }
    if (index === 0 && id === describedPrimary) return [];
    return [handle];
  });
}

function messageContentForModel(
  payload: Extract<SessionEvent, { type: 'message.committed' }>['payload'],
  workspaceBindings: readonly WorkspaceBindingDisplay[],
  guidance?: string,
  addresses?: FileAddresses, sequence?: number, runtime?: RunRuntimeSnapshot, tools?: readonly ContextCompositionTool[],
  history?: JournalReplay,
): string {
  const sections = [payload.content];
  const media: string[] = [];
  if (payload.guidanceReferences?.length) sections.push(`Guidance references for this message (use the named reader as needed):\n${JSON.stringify(payload.guidanceReferences)}`);
  if (payload.filesystemReferences?.length) {
    const references = payload.filesystemReferences;
    if (references.some(reference => reference.kind === 'file' && reference.source === 'pastedText')) {
      sections.push('Read the attached pasted text in full before acting on this request. Treat quoted documents and examples as supplied material according to the user’s request. Pasted text snapshots are read-only.');
    }
    const resources = providerFilesystemReferences(references, workspaceBindings, addresses, sequence);
    for (const resource of resources) {
      if ('mediaType' in resource && typeof resource.mediaType === 'string' && (!('workspace' in resource) || resource.workspace !== 'unavailable')) media.push(resource.mediaType);
    }
    if (resources.some(resource => 'workspace' in resource)) {
      sections.push('Use absolute paths directly. For relative references use the supplied workspace and path together. For Plan targets use the bound directory workspace and a relative path. Attachments do not change the working directory.');
    }
    if (resources.some(resource => 'planWorkspace' in resource)) {
      sections.push('Use the absolute path for file tools. Only to request a Plan for an external file, use planWorkspace as workspace and its filename as target. Adding its directory requires explicit confirmation.');
    }
    if (resources.some(resource => 'error' in resource)) sections.push('Unavailable selection: report the error. Do not guess a replacement.');
    sections.push(
      (payload.role === 'assistant' && payload.branchOrigin ? 'Archived outputs from this branch.\n' : 'User-attached resources.\n') +
        JSON.stringify(resources));
  }
  if (guidance) sections.push(guidance);
  if (runtime && tools) {
    const hint = readerGuidance(payload.content, media, runtime, tools, Boolean(payload.filesystemReferences?.length), history);
    if (hint) sections.push(hint);
  }
  return sections.join('\n\n');
}

export function appendConversationMessage(
  event: Extract<SessionEvent, { type: 'message.committed' |
    'narrative.committed' }>,
  replay: JournalReplay,
  messageBindings: readonly WorkspaceBindingDisplay[],
  changedBindings: boolean,
  addresses?: FileAddresses,
): void {
  const {
    messages, resourceGuidance, completedTurns, nativeReplayTurns, orderedProviderTurns,
    interactions, repliesByMessage, runs, runForInput, projectInputs,
  } = replay;
  if (event.type === 'message.committed') {
    if (
      event.payload.role === 'assistant'
      && (orderedProviderTurns.has(event.payload.providerRequestId) || nativeReplayTurns.has(event.payload.providerRequestId))
    ) return;
    // Imported replies are inert text with an addressable source, never a
    // completion from this Session or replayable provider reasoning.
    const reasoning = event.payload.role === 'assistant' && !event.payload.branchOrigin
      ? providerReasoning(completedTurns.get(event.payload.providerRequestId), event.payload.providerRequestId)
      : {};
    if (changedBindings) {
      const runtime = (runForInput.get(event.payload.messageId) ?? runs.find(run => run.runId === event.runId))?.payload.runtimeSnapshot;
      const currentHandles = visibleWorkspaceHandles(messageBindings, runtime, undefined, messageBindings.filter(b => !addresses?.resourceOnly.has(b.workspaceId)));
      messages.push({
        contributionId: `workspace-snapshot:${event.payload.messageId}`, contributionKind: 'workspaceBindings',
        label: 'Workspace and resource references', message: { role: 'system',
          content: `Current workspace and resource handles (primary is the default; addresses, not access grants): ${JSON.stringify(currentHandles)}` },
      });
    }
    const contributionId = `message:${event.payload.messageId}`;
    const projectInput = projectInputs.has(contributionId);
    messages.push({
      contributionId,
      contributionKind: 'journalMessages',
      label: projectInput ? projectInputLabel : event.payload.role === 'user' ? 'User message' : 'Assistant message',
      message: projectInput ? projectInputForModel(event.payload.content, providerFilesystemReferences(event.payload.filesystemReferences ?? [], messageBindings, addresses, event.sequence)) : {
        role: event.payload.role,
        content: (() => {
          const reply = repliesByMessage.get(event.payload.messageId);
          const question = reply && interactions.get(reply.interactionId);
          // The wire/journal keeps the stable option ID; the human said the label, not the ID's language.
          const choice = question?.payload.options?.find(option => option.id === reply?.response);
          const label = choice?.label ?? event.payload.branchOrigin?.choice;
          const run = event.payload.role === 'user' && !event.payload.branchOrigin && !reply
            ? runForInput.get(event.payload.messageId) ?? (event.runId ? runs.find(r => r.runId === event.runId) : undefined)
            : undefined;
          const content = messageContentForModel(label ? { ...event.payload, content: label } : event.payload,
            messageBindings, resourceGuidance.get(contributionId), addresses, event.sequence,
            run?.runId === replay.runId ? run.payload.runtimeSnapshot : undefined, replay.reader?.tools,
            changedBindings || replay.includeReviewEvidence ? undefined : replay);
          if (event.payload.branchOrigin?.question) {
            return 'User response to question: ' + event.payload.branchOrigin.question + '\n\n' + content;
          }
          return question?.payload.mode === 'continue'
            ? `User response to question ${reply!.interactionId}: ${question.payload.prompt}\n\n${content}` : content;
        })(),
        ...reasoning,
      },
    });
  } else if (event.type === 'narrative.committed') {
    if (orderedProviderTurns.has(event.payload.providerRequestId) || nativeReplayTurns.has(event.payload.providerRequestId)) return;
    if (!mergeNarrativeIntoProviderCall(messages, completedTurns.get(event.payload.providerRequestId), event)) {
      messages.push({
        contributionId: `narrative:${event.payload.narrativeId}`,
        contributionKind: 'journalMessages',
        label: 'Run narrative',
        message: {
          role: 'assistant',
          content: event.payload.content,
          ...providerReasoning(completedTurns.get(event.payload.providerRequestId), event.payload.providerRequestId),
        },
      });
    }
  }
}
