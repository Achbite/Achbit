import { useSettingsStore } from '../../state/settingsStore';
import type { AttachmentSource } from './attachmentPreview';
import type { ConversationHost } from './ConversationHost';
import type { ArtifactProjection } from '@achbit/protocol';
import { artifactReaderTarget, type ReaderFileTarget, type ReaderTarget } from './readerState';
import { isUnpreviewableBinary, needsBinaryProbe } from './documentResources';
import type { SourcePosition } from './resourceLinks';

export type OpenAttachment = (source: AttachmentSource, kind: 'directory' | 'file', mediaType?: string, beforePreview?: () => void) => Promise<void>;

export async function openDirectory(host: ConversationHost, path: string) {
  if (!host.locatePath) throw new Error('Directory opening requires the desktop Host.');
  await host.locatePath(path);
}

export async function openPreferredFile(host: ConversationHost, path: string, target: ReaderFileTarget,
  openReader: (target: ReaderFileTarget) => void, position?: SourcePosition, readerOnly = false, binary = false) {
  if (binary || isUnpreviewableBinary(path, target.mediaType)
      || (target.kind === 'workspace' && isUnpreviewableBinary(target.logicalPath, target.mediaType))) {
    if (host.locatePath) await host.locatePath(path);
    else return openReader(target); // No desktop file manager on a remote Host.
  } else if (!readerOnly && useSettingsStore.getState().effectiveSettings['gui.defaultFileOpen'] === 'vscode') {
    if (!host.openFile) throw new Error('Open in VS Code is unavailable in this Host.');
    await host.openFile(path, position);
  } else return openReader(target);
}

type ReferencedFile = Extract<ReaderFileTarget, { kind: 'resource' | 'workspace' }>;
type OpenReader = (target: ReaderTarget) => void;

/** Only a primary click may reveal a file. Restoration, reload and explicit Preview never enter here. */
export async function openReferencedFile(host: ConversationHost, sessionId: string, target: ReferencedFile,
  openReader: OpenReader, current: () => boolean, archive?: ArtifactProjection) {
  if (!current()) return;
  const reference = target.kind === 'resource' ? target.resource : { workspaceId: target.workspaceId, logicalPath: target.logicalPath };
  const name = reference.logicalPath || (target.kind === 'resource' ? target.name : '');
  const mediaType = archive?.contentType ?? target.mediaType;
  const probe = !!host.locatePath && needsBinaryProbe(name, mediaType);
  if (!probe && !isUnpreviewableBinary(name, mediaType)) return openReader(target);
  const unavailable = () => openReader(archive ? { kind: 'artifact', artifact: archive } : target);
  if (!host.locatePath) return unavailable();
  let resolved;
  try { resolved = await host.resources.resolveResourceReference(sessionId, reference, undefined, probe); }
  catch (error) {
    if (!current()) return;
    if (archive && typeof error === 'object' && error && 'code' in error &&
      (error.code === 'host_inspection_path_not_found' || error.code === 'conversation_resource_not_found')) return unavailable();
    throw error; // A denied grant or a failed Host is not evidence that the original was deleted.
  }
  if (!current()) return;
  if (resolved.kind !== 'file') throw new Error('resource_not_file');
  if (probe && !resolved.binary && !isUnpreviewableBinary(resolved.path, mediaType)) {
    return openReader({ ...target, canonicalPath: resolved.path });
  }
  await host.locatePath(resolved.path); // Pass the file itself, not its parent or the archive cache.
}

export async function openFixedArtifact(host: ConversationHost, sessionId: string, artifact: ArtifactProjection,
  intent: 'document' | 'delivery', openReader: OpenReader, current: () => boolean) {
  const knownBinary = isUnpreviewableBinary(artifact.logicalPath ?? '', artifact.contentType);
  const target = artifactReaderTarget(artifact, knownBinary ? 'document' : intent);
  if (target.kind === 'workspace') return openReferencedFile(host, sessionId, target, openReader, current, artifact);
  if (current()) openReader(target);
}

/** Resolve only a clicked original. Never turn a retained logical path into a physical picker read. */
export async function openFilesystemAttachment(host: ConversationHost, source: AttachmentSource, kind: 'file' | 'directory',
  openReader: (target: ReaderFileTarget) => void, current: () => boolean, mediaType?: string) {
  if (!current()) return;
  if ('path' in source) {
    if (kind === 'directory') return openDirectory(host, source.path);
    const resolved = host.locatePath && host.inspectSelectedFile && needsBinaryProbe(source.path, mediaType)
      ? await host.inspectSelectedFile(source.path)
      : { path: await host.selectedFilePath(source.path), binary: false };
    if (current()) await openPreferredFile(host, resolved.path, { kind: 'file', path: source.path, canonicalPath: resolved.path,
      ...(mediaType && { mediaType }) }, openReader, undefined, false, resolved.binary || isUnpreviewableBinary(source.path, mediaType));
  } else {
    const { sessionId, workspaceId, logicalPath } = source;
    if (!sessionId) throw new Error('conversation_session_required');
    const probe = !!host.locatePath && kind === 'file' && needsBinaryProbe(logicalPath, mediaType);
    const resource = await (probe ? host.resolveResource(sessionId, workspaceId, logicalPath, true)
      : host.resolveResource(sessionId, workspaceId, logicalPath));
    if (!current()) return;
    if (resource.kind !== kind) throw new Error('attachment_kind_changed: ' + logicalPath);
    if (kind === 'directory') return openDirectory(host, resource.path);
    await openPreferredFile(host, resource.path, { kind: 'workspace', workspaceId, logicalPath,
      canonicalPath: resource.path, ...(mediaType && { mediaType }) }, openReader, undefined, false, resource.binary);
  }
}
