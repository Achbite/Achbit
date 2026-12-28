import type { FilesystemReference, LlmReasoningEffort, PluginCatalogProjection, PluginSelectionInput } from '@achbit/protocol';
import {
  createLocalAgentSession,
  ConversationRequestError,
  getDesktopSessionProjection,
} from '../../services/localAgentApi';
import { pdfReaderUri } from '../../services/managedNative';
import type { PendingFilesystemPath, LocalAgentState } from './types';
import { nextId } from './selectors';

export async function createDraftSession(state: LocalAgentState, profileId: string | null,
  reasoningEffort: LlmReasoningEffort | null | undefined, sessionId?: string) {
  try {
    return await createLocalAgentSession({
      ...(sessionId ? { sessionId } : {}),
      ...(profileId ? { profileId } : {}),
      ...(reasoningEffort ? { recipe: { reasoningEffort } } : {}),
      ...(state.draftProjectId ? { projectId: state.draftProjectId } : {}),
      ...(state.draftSubagentSettings ? { subagentSettings: state.draftSubagentSettings } : {}),
    });
  } catch (cause) {
    if (!sessionId || !(cause instanceof ConversationRequestError) || cause.code !== 'conversation_session_exists') throw cause;
    return getDesktopSessionProjection(sessionId);
  }
}

// The composer and the final send check must agree even if the catalog
// changed while the user was managing readers on the executing Host.
export function pdfReaderSelection(
  catalog: PluginCatalogProjection,
  filesystemPaths: readonly PendingFilesystemPath[],
  explicitSelections: readonly PluginSelectionInput[],
  nativePdfInput: boolean,
  retained: readonly FilesystemReference[] = [],
) {
  if (nativePdfInput) return null;
  // Recovered handles already belong to the Session. Inspect only their
  // metadata, never re-resolve a display name or logical path on the Host.
  const hasPdf = filesystemPaths.some(file => file.kind === 'file' && /\.pdf$/iu.test(file.path))
    || retained.some(file => file.kind === 'file' && (
      file.mediaType?.split(';', 1)[0]?.trim().toLowerCase() === 'application/pdf'
      || /\.pdf$/iu.test(file.displayName) || /\.pdf$/iu.test(file.logicalPath)
    ));
  if (!hasPdf) return null;
  const readers = catalog.plugins.filter(plugin => plugin.activationMediaTypes.includes('application/pdf'));
  const explicit = readers.filter(reader => explicitSelections.some(selection => selection.uri === reader.uri));
  // A removed reader disappears from the catalog. A recovered @ mention
  // still names that reader, even when a different one is available.
  const firstParty = readers.find(reader => reader.uri === pdfReaderUri);
  if (!firstParty && explicitSelections.some(selection => selection.uri === pdfReaderUri)) {
    return { issue: 'missing' as const, guidance: 'selectedUnavailable' as const };
  }
  const choices = (explicit.length ? explicit : readers).filter(plugin => plugin.enabled && plugin.available);
  if (!choices.length) {
    // Send the file reference without inventing a binding. Setup still needs
    // a separate approval in the conversation on a Host offering this path.
    if (!explicit.length && catalog.setupMediaTypes?.includes('application/pdf')) return null;
    const guidance = explicit.some(reader => reader.uri !== pdfReaderUri) ? 'selectedUnavailable'
      : !firstParty ? 'missing'
      : !firstParty.enabled && !firstParty.error ? 'readerDisabled' : 'readerUnavailable';
    return { issue: 'missing' as const, guidance };
  }
  if (choices.length > 1 || explicit.length > 1) return { issue: 'choose' as const };
  return { reader: choices[0]!, explicit: explicit.length === 1 };
}

export function requiredFilesystemPluginSelections(
  catalog: PluginCatalogProjection,
  filesystemPaths: readonly PendingFilesystemPath[],
  explicitSelections: readonly PluginSelectionInput[],
  nativePdfInput: boolean,
  retained: readonly FilesystemReference[] = [],
): PluginSelectionInput[] {
  const selections = explicitSelections.map(selection => ({ ...selection }));
  const selected = pdfReaderSelection(catalog, filesystemPaths, selections, nativePdfInput, retained);
  if (selected?.issue) throw new Error('plugin_selection_unavailable:application/pdf');
  if (selected && !selected.explicit) {
    selections.push({
      selectionId: nextId('plugin-selection'),
      uri: selected.reader.uri,
      label: selected.reader.displayName,
    });
  }
  return selections;
}
