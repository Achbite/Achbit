import { isLlmReasoningEffort } from '@achbit/protocol';
import { isExactRecord, validDisplayName } from '../ports/validation.js';
import { validLogicalPath } from '../workspaceBindings.js';


const MAX_FILESYSTEM_REFERENCE_COUNT = 8;

export function validWorkspaceBinding(value: unknown): value is {
  workspaceId: string;
  displayName: string;
} {
  return isExactRecord(value, ['workspaceId', 'displayName'])
    && validSessionIdentity(value.workspaceId) && validDisplayName(value.displayName, 120);
}

export function validProfileId(value: string): boolean {
  return validSessionIdentity(value) && value.length <= 128;
}

export function validSessionIdentity(value: unknown): value is string {
  return typeof value === 'string' && value.length > 0
    && value.trim() === value
    && !/[\u0000-\u001f\u007f]/u.test(value);
}

export function validReasoningOverride(value: unknown): boolean {
  return value === null || isLlmReasoningEffort(value);
}

export function validateFilesystemReferences(references: unknown): string | null {
  if (references === undefined) return null;
  if (!Array.isArray(references) || references.length > MAX_FILESYSTEM_REFERENCE_COUNT) {
    return `A message can include at most ${MAX_FILESYSTEM_REFERENCE_COUNT} filesystem references.`;
  }
  const referenceIds = new Set<string>();
  const targets = new Set<string>();
  const common = ['referenceId', 'workspaceId', 'logicalPath', 'displayName', 'kind'];
  for (const reference of references) {
    const file = reference?.kind === 'file';
    if (
      !isExactRecord(reference, file ? [...common, 'mediaType', 'byteLength'] : common, file ? ['source'] : [])
      || !validSessionIdentity(reference.referenceId)
      || referenceIds.has(reference.referenceId)
      || !validSessionIdentity(reference.workspaceId)
      || !validDisplayName(reference.displayName, 120)
      || typeof reference.logicalPath !== 'string'
      || !validLogicalPath(reference.logicalPath)
      || targets.has(`${reference.workspaceId}\0${reference.logicalPath}`)
    ) {
      return 'A filesystem reference has an invalid or duplicate identity, workspace or logical path.';
    }
    if (reference.kind === 'file') {
      if (
        reference.logicalPath === '.'
        || typeof reference.mediaType !== 'string' || reference.mediaType.length > 128
        || !/^[A-Za-z0-9!#$&^_.+-]+\/[A-Za-z0-9!#$&^_.+-]+$/u.test(reference.mediaType)
        || reference.source !== undefined && reference.source !== 'pastedText'
        || typeof reference.byteLength !== 'number'
        || !Number.isSafeInteger(reference.byteLength)
        || reference.byteLength < 0
      ) return 'Invalid file reference kind, mediaType or byteLength.';
    } else if (reference.kind === 'directory') {
      if (reference.logicalPath !== '.') return 'Directory references must point to a workspace root and carry no file metadata.';
    } else {
      return 'Invalid filesystem reference kind.';
    }
    referenceIds.add(reference.referenceId);
    targets.add(`${reference.workspaceId}\0${reference.logicalPath}`);
  }
  return null;
}
