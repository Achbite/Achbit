import type { FilesystemReference, RunRuntimeSnapshot, SessionEvent, WorkspaceBindingDisplay } from '@achbit/protocol';
import type { ResolveAttachmentLocations } from './plugins.js';
import { modelContextStart } from './modelContext.js';
import { inputReferenceMessages } from './workspaceBindings.js';

type Root = { workspaceId: string; path: string };
type RequestScope = {
  sessionId: string; runId: string; runtime: RunRuntimeSnapshot;
  modelViewEvents?: readonly SessionEvent[]; events: readonly SessionEvent[]; historyEvents?: readonly SessionEvent[];
  workspaceBindings: readonly WorkspaceBindingDisplay[];
  directoryBindings?: readonly WorkspaceBindingDisplay[];
  resolveAttachmentLocations?: ResolveAttachmentLocations;
  runFileRoots?: Map<string, string | null>;
};

export type FileAddresses = {
  sessionId: string;
  directories: Root[];
  selected: Map<string, string>;
  resourceOnly: Set<string>;
  locations: Awaited<ReturnType<ResolveAttachmentLocations>>['locations'];
};

export function absoluteFilePath(path: string) {
  return /^(?:\/|[A-Za-z]:[\\/]|\\\\)/u.test(path);
}

// Separators are comparable on Windows. Keep the actual input unchanged, including case.
function comparisonPath(path: string) {
  return path.startsWith('/') && !path.startsWith('//') ? path : path.replace(/\\/gu, '/');
}

/** Select a binding only. The original path remains the execution argument.
 * No basename search, parent traversal or implicit access to siblings. */
export function fileWorkspace(addresses: FileAddresses, path: string) {
  const target = comparisonPath(path);
  if (target.split('/').some(part => part === '..' || part === '.')) return;
  for (const dir of addresses.directories) {
    const root = comparisonPath(dir.path);
    if (target === root || target.startsWith(root.endsWith('/') ? root : root + '/')) return dir.workspaceId;
  }
  return addresses.selected.get(target);
}

function live(ref: FilesystemReference) {
  return ref.kind === 'directory' || (!ref.source && !ref.workspaceId.startsWith('input-workspace-'));
}

/** Workspace names are immutable within a run. Only the Host verifies new
 * selections. Rebinding after resume does not reopen historical attachments. */
export async function fileAddresses(input: RequestScope, signal?: AbortSignal, reviewSequences?: ReadonlySet<number>): Promise<FileAddresses | undefined> {
  const { sessionId, runId, runtime, resolveAttachmentLocations, directoryBindings } = input;
  if (!resolveAttachmentLocations || !directoryBindings?.length
    || (runtime.environment.executionTarget as {kind?: string})?.kind === 'wsl') return;
  const bound = new Set(input.workspaceBindings.map(b => b.workspaceId));
  const dirs = new Set(directoryBindings.map(b => b.workspaceId));
  const roots = input.runFileRoots ?? new Map<string, string | null>();
  const inputs = inputReferenceMessages(input.historyEvents ?? input.events);
  const views = input.modelViewEvents ?? input.events;
  let through = modelContextStart(views)?.payload.contextStart?.historyThroughSequence ?? 0;
  for (const event of views) {
    if (event.type === 'context.composed' && event.payload.modelView) {
      through = Math.max(through, event.payload.modelView.throughSequence);
    }
  }
  // A history page can name a message outside the current context. Recheck
  // the original selection, never a filename extracted from the summary.
  const requested = new Set<number>();
  for (const event of input.events) {
    if (event.sequence <= through || event.type !== 'tool.completed') continue;
    const record = event.payload.record;
    if (record.toolName !== 'session.read' || record.outcome !== 'completed' || record.input.sessionId !== sessionId) continue;
    const page = record.output as {sessionId?: string; items?: { type: string; sequence: number; filesystemReferences?: unknown[] }[]};
    if (page?.sessionId !== sessionId || !Array.isArray(page.items)) continue;
    for (const item of page.items) {
      if (item?.type === 'message.committed' && item.filesystemReferences?.length) requested.add(item.sequence);
    }
  }
  const sequences: number[] = [], prior = new Map<string, number>();
  for (const event of inputs) {
    for (const ref of event.payload.filesystemReferences ?? []) {
      if (!live(ref) || !bound.has(ref.workspaceId)) continue;
      if (requested.has(event.sequence) || (reviewSequences ? reviewSequences.has(event.sequence) : event.sequence > through)) {
        sequences.push(event.sequence);
        break;
      }
      if (!dirs.has(ref.workspaceId) && !roots.has(ref.workspaceId)) prior.set(ref.workspaceId, event.sequence);
    }
  }
  const extra = directoryBindings.slice(1).some(b => b.workspaceId !== runtime.environment.sessionWorkdirId && !roots.has(b.workspaceId));
  let locations: FileAddresses['locations'] = [];
  if (sequences.length || prior.size || extra) {
    const result = await resolveAttachmentLocations({ sessionId, runId, sequences, priorSequences: [...new Set(prior.values())] }, signal);
    for (const root of result.roots) if (bound.has(root.workspaceId)) roots.set(root.workspaceId, root.path);
    locations = result.locations.filter(row => bound.has(row.workspaceId));
    for (const row of locations) {
      if (row.error === 'workspace_not_found') roots.delete(row.workspaceId);
    }
  }
  const directories = directoryBindings.flatMap(({ workspaceId }) => {
    const path = roots.get(workspaceId);
    return path ? [{ workspaceId, path }] : [];
  });
  const selected = new Map<string, string>(), resourceOnly = new Set<string>();
  for (const event of inputs) {
    for (const ref of event.payload.filesystemReferences ?? []) {
      if (!live(ref) || !bound.has(ref.workspaceId) || dirs.has(ref.workspaceId)) continue;
      const root = roots.get(ref.workspaceId);
      if (root === null) continue; // Registered private inputs retain their managed handles.
      resourceOnly.add(ref.workspaceId);
      if (!root) continue;
      // A delegated directory is a readable selection, never a formal workspace.
      if (ref.kind === 'directory') {
        dirs.add(ref.workspaceId);
        directories.push({ workspaceId: ref.workspaceId, path: root });
      }
      if (ref.kind === 'file') selected.set(comparisonPath(root).replace(/\/$/u, '') + '/' + ref.logicalPath, ref.workspaceId);
    }
  }
  directories.sort((a, b) => b.path.length - a.path.length);
  return { sessionId, directories, selected, resourceOnly, locations };
}
