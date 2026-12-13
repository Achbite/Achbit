import type { LlmReasoningEffort, PluginCatalogProjection, PluginSelectionInput } from '@achbit/protocol';
import {
  createLocalAgentSession,
  ConversationRequestError,
  getDesktopSessionProjection,
} from '../../services/localAgentApi';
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

export function requiredFilesystemPluginSelections(
  catalog: PluginCatalogProjection,
  filesystemPaths: readonly PendingFilesystemPath[],
  explicitSelections: readonly PluginSelectionInput[],
  nativePdfInput: boolean,
): PluginSelectionInput[] {
  const selections = explicitSelections.map((selection) => ({ ...selection }));
  const selectedUris = new Set(selections.map((selection) => selection.uri));
  const requiredMediaTypes = new Set(filesystemPaths.flatMap((reference) => (
    !nativePdfInput && reference.kind === 'file' && reference.path.toLocaleLowerCase().endsWith('.pdf')
      ? ['application/pdf']
      : []
  )));
  for (const mediaType of requiredMediaTypes) {
    const matches = catalog.plugins.filter((plugin) => (
      plugin.activationMediaTypes.includes(mediaType)
    ));
    if (matches.length !== 1) {
      throw new Error(`plugin_selection_unavailable:${mediaType}`);
    }
    const plugin = matches[0]!;
    if (!plugin.enabled || !plugin.available) {
      throw new Error(plugin.error ? `${plugin.error.code}: ${plugin.error.message}` : `plugin_selection_unavailable:${plugin.uri}`);
    }
    if (selectedUris.has(plugin.uri)) continue;
    selections.push({
      selectionId: nextId('plugin-selection'),
      uri: plugin.uri,
      label: plugin.displayName,
    });
    selectedUris.add(plugin.uri);
  }
  return selections;
}
