import {
  type CommandReply,
  type ConversationCatalog,
  type ConversationCatalogManagement,
  type PluginCatalogProjection,
  COMMAND_REPLY_VERSION,
} from '@achbit/protocol';
import { isMediaType } from './messages';
import { isLocalAgentError } from './activities';
import { isArrayOf, isExactRecord, isIdentifier, isNonEmptyText, isRecord, isStringChoice } from './shape';

export function decodeCommandReply(value: unknown): CommandReply {
  if (
    !isRecord(value)
    || value.schemaVersion !== COMMAND_REPLY_VERSION
    || typeof value.commandId !== 'string'
    || typeof value.sessionId !== 'string'
    || !Number.isSafeInteger(value.revision)
    || !isStringChoice(value.status, ['accepted', 'replayed', 'rejected'])
  ) {
    throw new Error('conversation_command_reply_invalid');
  }
  return value as unknown as CommandReply;
}

export function decodeCatalog(value: unknown): ConversationCatalog {
  if (!isRecord(value) || !Array.isArray(value.projects) || !Array.isArray(value.sessions)) {
    throw new Error('conversation_catalog_invalid');
  }
  if (value.deletionFailures !== undefined && !isArrayOf(value.deletionFailures, failure =>
    isExactRecord(failure, ['sessionId', 'title', 'message']) && isIdentifier(failure.sessionId)
      && isNonEmptyText(failure.title) && isNonEmptyText(failure.message))) {
    throw new Error('conversation_catalog_invalid');
  }
  for (const project of value.projects) {
    if (
      !isRecord(project)
      || typeof project.id !== 'string'
      || typeof project.title !== 'string'
      || typeof project.createdAt !== 'string'
      || typeof project.updatedAt !== 'string'
      || !isWorkspaceBindings(project.workspaceBindings)
    ) throw new Error('conversation_catalog_invalid');
  }
  for (const session of value.sessions) {
    if (
      !isExactRecord(
        session,
        ['id', 'title', 'workspaceBindings', 'createdAt', 'updatedAt'],
        ['projectId', 'profileId'],
      )
      || typeof session.id !== 'string'
      || typeof session.title !== 'string'
      || typeof session.createdAt !== 'string'
      || typeof session.updatedAt !== 'string'
      || (session.projectId !== undefined && typeof session.projectId !== 'string')
      || (session.profileId !== undefined && typeof session.profileId !== 'string')
      || !isWorkspaceBindings(session.workspaceBindings)
    ) throw new Error('conversation_catalog_invalid');
  }
  return value as unknown as ConversationCatalog;
}

export function decodePluginCatalog(value: unknown): PluginCatalogProjection {
  if (
    !isExactRecord(value, ['revision', 'plugins'], ['setupMediaTypes'])
    || (value.setupMediaTypes !== undefined && (!isArrayOf(value.setupMediaTypes, isMediaType)
      || new Set(value.setupMediaTypes).size !== value.setupMediaTypes.length))
    || !isIdentifier(value.revision)
    || !Array.isArray(value.plugins)
  ) throw new Error('plugin_catalog_invalid');
  const uris = new Set<string>();
  for (const plugin of value.plugins) {
    if (
      !isExactRecord(
        plugin,
        [
          'uri', 'displayName', 'shortDescription', 'activationMediaTypes',
          'enabled', 'available', 'source', 'category', 'contributionKind', 'discovery',
        ],
        ['iconRef', 'error', 'reference', 'management'],
      )
      || typeof plugin.uri !== 'string'
      || !/^plugin:\/\/[A-Za-z0-9][A-Za-z0-9._-]*@[A-Za-z0-9][A-Za-z0-9._-]*$/u.test(plugin.uri)
      || uris.has(plugin.uri)
      || !isNonEmptyText(plugin.displayName)
      || !isNonEmptyText(plugin.shortDescription)
      || (plugin.iconRef !== undefined && !isNonEmptyText(plugin.iconRef))
      || !isArrayOf(plugin.activationMediaTypes, isMediaType)
      || new Set(plugin.activationMediaTypes).size !== plugin.activationMediaTypes.length
      || !isStringChoice(plugin.source, ['builtin', 'mounted'])
      || !isStringChoice(plugin.category, ['functional', 'reference'])
      || !isStringChoice(plugin.contributionKind, ['skill', 'mcp', 'cli', 'host'])
      || !isStringChoice(plugin.discovery, ['default', 'searchOnly'])
      || (plugin.management !== undefined && (!isRecord(plugin.management) || !isStringChoice(plugin.management.key, ['plugins.disabled','plugins.sources','mcp.servers','skills.mounts']) || !isNonEmptyText(plugin.management.id)))
      || typeof plugin.enabled !== 'boolean'
      || typeof plugin.available !== 'boolean'
      || (plugin.error !== undefined && !isLocalAgentError(plugin.error))
    ) throw new Error('plugin_catalog_invalid');
    uris.add(plugin.uri);
  }
  return value as unknown as PluginCatalogProjection;
}

export function decodeCatalogManagement(value: unknown): ConversationCatalogManagement {
  const catalog = decodeCatalog(value);
  if (!isRecord(value) || !Array.isArray(value.workspaces)) {
    throw new Error('conversation_catalog_management_invalid');
  }
  for (const workspace of value.workspaces) {
    if (
      !isRecord(workspace)
      || typeof workspace.workspaceId !== 'string'
      || typeof workspace.displayName !== 'string'
      || typeof workspace.canonicalRoot !== 'string'
      || typeof workspace.createdAt !== 'string'
    ) throw new Error('conversation_catalog_management_invalid');
  }
  return { ...catalog, workspaces: value.workspaces } as ConversationCatalogManagement;
}

export function isWorkspaceBindings(value: unknown): boolean {
  return Array.isArray(value) && value.every((binding) => (
    isExactRecord(binding, ['workspaceId', 'displayName'])
    && isIdentifier(binding.workspaceId)
    && isNonEmptyText(binding.displayName)
  ));
}

export function isSessionDisplay(value: unknown): boolean {
  return isExactRecord(value, ['creationTitle'])
    && typeof value.creationTitle === 'string';
}
