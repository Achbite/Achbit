import { isLlmReasoningEffort, type ConversationCommand } from '@achbit/protocol';
import { validLogicalPath } from '../workspaceBindings.js';


const MAX_FILESYSTEM_REFERENCE_COUNT = 8;

export function validWorkspaceBinding(value: unknown): value is {
  workspaceId: string;
  displayName: string;
} {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return false;
  const binding = value as Record<string, unknown>;
  return Object.keys(binding).every((key) => ['workspaceId', 'displayName'].includes(key))
    && typeof binding.workspaceId === 'string'
    && validSessionIdentity(binding.workspaceId)
    && typeof binding.displayName === 'string'
    && Boolean(binding.displayName.trim())
    && binding.displayName.length <= 160
    && !/[\u0000-\u001f\u007f]/u.test(binding.displayName);
}

export function validProfileId(value: string): boolean {
  return validSessionIdentity(value) && value.length <= 128;
}

export function validSessionIdentity(value: string): boolean {
  return typeof value === 'string' && value.length > 0
    && value.trim() === value
    && !/[\u0000-\u001f\u007f]/u.test(value);
}

export function validReasoningOverride(value: unknown): boolean {
  return value === null || isLlmReasoningEffort(value);
}

export function validateFilesystemReferences(
  references: Extract<ConversationCommand, { type: 'message.submit' }>['filesystemReferences'],
): string | null {
  if (references === undefined) return null;
  if (!Array.isArray(references) || references.length > MAX_FILESYSTEM_REFERENCE_COUNT) {
    return `A message can include at most ${MAX_FILESYSTEM_REFERENCE_COUNT} filesystem references.`;
  }
  const referenceIds = new Set<string>();
  const targets = new Set<string>();
  for (const reference of references) {
    if (
      !reference
      || typeof reference !== 'object'
      || typeof reference.referenceId !== 'string'
      || !validSessionIdentity(reference.referenceId)
      || referenceIds.has(reference.referenceId)
      || !validWorkspaceBinding({
        workspaceId: reference.workspaceId,
        displayName: reference.displayName,
      })
      || typeof reference.logicalPath !== 'string'
      || !validLogicalPath(reference.logicalPath)
      || targets.has(`${reference.workspaceId}\0${reference.logicalPath}`)
    ) {
      return 'A filesystem reference has an invalid or duplicate identity, workspace or logical path.';
    }
    if (reference.kind === 'file') {
      if (
        reference.logicalPath === '.'
        || typeof reference.mediaType !== 'string'
        || !reference.mediaType.trim()
        || reference.mediaType.length > 128
        || !Number.isSafeInteger(reference.byteLength)
        || reference.byteLength < 0
      ) return 'Invalid file reference kind, mediaType or byteLength.';
    } else if (reference.kind === 'directory') {
      if (
        reference.logicalPath !== '.'
        || Object.hasOwn(reference, 'mediaType')
        || Object.hasOwn(reference, 'byteLength')
      ) return 'Directory references must point to a workspace root and carry no file metadata.';
    } else {
      return 'Invalid filesystem reference kind.';
    }
    referenceIds.add(reference.referenceId);
    targets.add(`${reference.workspaceId}\0${reference.logicalPath}`);
  }
  return null;
}
