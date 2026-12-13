import type { FilesystemReference, NewSessionEvent, SessionEvent, WorkspaceBindingDisplay } from '@achbit/protocol';

export function validLogicalPath(value: string): boolean {
  if (!value || value.length > 4_096 || value.includes('\0') || value.includes('\\')) return false;
  if (value === '.') return true;
  if (value.startsWith('/') || value.endsWith('/')) return false;
  return value.split('/').every((segment) => segment !== '' && segment !== '.' && segment !== '..');
}

/** Address lookup does not itself grant workspace or file authority. */
export function appendResourceBindings(
  bindings: readonly WorkspaceBindingDisplay[],
  references: readonly FilesystemReference[] = [],
): WorkspaceBindingDisplay[] {
  const result = bindings.map(binding => ({ ...binding }));
  const known = new Set(result.map(binding => binding.workspaceId));
  for (const reference of references) {
    if (known.has(reference.workspaceId)) continue;
    known.add(reference.workspaceId);
    result.push({ workspaceId: reference.workspaceId, displayName: reference.displayName });
  }
  return result;
}

/** Project assignments are recorded as system messages and bound to a specific Run by inputMessageId. */
export function inputReferenceMessages(events: readonly SessionEvent[]): Array<Extract<SessionEvent, { type: 'message.committed' }>> {
  const projectInputs = new Set(events.flatMap(e => e.type === 'run.started' && e.payload.runtimeSnapshot?.projectAssignment
    ? [e.payload.inputMessageId] : []));
  return events.filter((e): e is Extract<SessionEvent, { type: 'message.committed' }> => e.type === 'message.committed'
    && (e.payload.role === 'user' || e.payload.role === 'system' && projectInputs.has(e.payload.messageId))
    && !!e.payload.filesystemReferences?.length);
}

export function requestResourceBindings(
  bindings: readonly WorkspaceBindingDisplay[],
  events: readonly SessionEvent[],
  throughSequence = Infinity,
): WorkspaceBindingDisplay[] {
  const visible = events.filter(event => event.sequence <= throughSequence);
  const start = visible.findLast(event => event.type === 'run.started');
  // Archived outputs in a branch are addressable like files, but never
  // converted to native input parts or delegated as user attachments.
  const inputs = new Set(inputReferenceMessages(visible));
  for (const event of visible) {
    if (event.type === 'message.committed' && event.payload.role === 'assistant'
      && event.payload.branchOrigin && event.payload.filesystemReferences?.length) inputs.add(event);
  }
  const references = [...inputs].flatMap(event => event.payload.filesystemReferences ?? []);
  const available = new Set([...bindings, ...references].map(binding => binding.workspaceId));
  const result = (start?.payload.workspaceBindings ?? bindings).map(binding => ({ ...binding }));
  const known = new Set(result.map(binding => binding.workspaceId));
  const append = (binding: WorkspaceBindingDisplay) => {
    if (!known.has(binding.workspaceId)) {
      known.add(binding.workspaceId);
      result.push({ workspaceId: binding.workspaceId, displayName: binding.displayName });
    }
  };
  // Retain first-seen address order as formal bindings grow, so existing handles
  // do not move when a queued directory becomes a project. Calls retain their receipt.
  for (const event of visible) {
    if (event.type === 'message.committed' && inputs.has(event)) {
      for (const reference of event.payload.filesystemReferences ?? []) append(reference);
    } else if (event.type === 'session.directory-index.attached' && event.sequence > (start?.sequence ?? 0)) {
      append(event.payload.workspaceBinding);
    } else if (event.type === 'session.workspaces.updated' && event.sequence > (start?.sequence ?? 0)) {
      for (const binding of event.payload.workspaceBindings) append(binding);
    }
  }
  for (const binding of bindings) append(binding);
  return result.filter(binding => available.has(binding.workspaceId));
}

/** User-supplied directories become bindings only when their input is consumed. */
export function directoryBindingEvents(
  sessionId: string,
  commandId: string,
  bindings: readonly WorkspaceBindingDisplay[],
  references: readonly FilesystemReference[],
): NewSessionEvent[] {
  const known = new Set(bindings.map(binding => binding.workspaceId));
  return references.flatMap(reference => {
    if (reference.kind !== 'directory' || known.has(reference.workspaceId)) return [];
    known.add(reference.workspaceId);
    return [{ type: 'session.directory-index.attached' as const, sessionId,
      payload: { commandId, workspaceBinding: { workspaceId: reference.workspaceId, displayName: reference.displayName } } }];
  });
}
