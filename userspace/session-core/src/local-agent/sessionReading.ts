import type { JsonObject, PreparedToolDescriptor, SessionEvent } from '@achbit/protocol';
import { eventImages, visualContextInstruction } from './visualContext.js';
import { modelContextStart, isHandoffRead } from './modelContext.js';
import { isRecord } from './controls/validation.js';

export const SESSION_DIAGNOSTICS_URI = 'plugin://session-diagnostics@builtin';

export interface SessionReadScope {
  currentId: string;
  history: string[];
  currentViews: string[];
  childWorkdirs: string[];
  historyThroughSequence?: number;
  handoffPending?: boolean;
  discovery?: boolean;
}

/** Only human input can name history. In a managed Session every run starts from
 * an assignment, even on continuation; its sender and text are not read grants. */
export function sessionReadScope(currentId: string, events: readonly SessionEvent[], indexed = false): SessionReadScope {
  const managed = events.find(event => event.type === 'session.created')?.payload.agentContext;
  const assignments = new Set(events.flatMap(event => event.type === 'run.started'
    && (managed || event.payload.runtimeSnapshot.projectAssignment) ? [event.payload.inputMessageId] : []));
  const named = new Set<string>();
  let images = false;
  const children = new Set<string>();
  for (const event of events) {
    if (event.type === 'message.committed' && event.payload.role === 'user' && !event.payload.assignmentTaskId && !event.payload.branchOrigin && !assignments.has(event.payload.messageId)) {
      // The normal Session identifier is session:<id>. An explicit sessionId="..." also
      // names caller-assigned identifiers supported by the public Session API.
      for (const match of event.payload.content.matchAll(/(?<![\w:./-])(session:[\w:@./-]+)|\bsessionId\s*=\s*"([^"\r\n]+)"/gu)) {
        const id = match[2] ?? match[1]!.replace(/[.:]+$/u, '');
        if (id !== 'session') named.add(id);
      }
    }
    if (!images) images = eventImages(event).length > 0;
    if (event.type === 'agent.task.created' && event.payload.createsAgent) children.add(event.payload.agentSessionId);
  }
  const namedCurrent = named.delete(currentId);
  const boundary = modelContextStart(events)?.payload.contextStart?.historyThroughSequence;
  const hasArchive = boundary !== undefined || events.some(event => event.type === 'context.compacted');
  const handoffPending = boundary !== undefined && !events.some(event => event.type === 'tool.completed'
    && event.sequence > boundary && isHandoffRead(event.payload.record, currentId, boundary));
  const discovery = indexed && !managed && !events.some(event => event.type === 'run.started' && event.payload.runtimeSnapshot?.projectAssignment);
  return { currentId, discovery, history: [...named], childWorkdirs: [...children].filter(id => !named.has(id)),
    ...(boundary === undefined ? {} : { historyThroughSequence: boundary, handoffPending }), currentViews: [
    ...(hasArchive ? ['summary', 'messages', 'tools', 'plans', 'context', 'reasoning'] : []),
    ...(images ? ['images'] : []), ...(children.size || namedCurrent ? ['resources'] : []),
  ] };
}

const indexedHistoryViews = new Set(['summary', 'messages', 'tools', 'plans', 'around', 'run', 'failures']);

export function sessionReadAllowed(scope: SessionReadScope, input: JsonObject): boolean {
  const { view = 'summary' } = input;
  if (typeof view !== 'string' || view === 'readingWindow') return false; // The reading window is desktop-only.
  if (scope.handoffPending && (input.sessionId !== scope.currentId || view !== 'summary')) return false;
  if (input.sessionId === scope.currentId && scope.historyThroughSequence !== undefined
    && input.throughSequence !== undefined && input.throughSequence !== scope.historyThroughSequence) return false;
  if (scope.discovery && !scope.handoffPending) {
    if (view === 'search') return input.sessionId === undefined && input.throughSequence === undefined
      && typeof input.query === 'string' && input.query.trim().length > 0;
    // A candidate ID is not a grant. The bound Host verifies the live project,
    // opt-outs, branch ancestry and deletion state before any data is returned.
    if (typeof input.sessionId === 'string' && input.sessionId && !scope.childWorkdirs.includes(input.sessionId)
      && indexedHistoryViews.has(view)) {
      if (view === 'around') return typeof input.messageId === 'string';
      if (view === 'run' || view === 'failures') return typeof input.runId === 'string';
      return true;
    }
  }
  return typeof input.sessionId === 'string' && (scope.history.includes(input.sessionId)
    || view === 'resources' && scope.childWorkdirs.includes(input.sessionId)
    || input.sessionId === scope.currentId && scope.currentViews.includes(view));
}

export function sessionReadTool(tool: PreparedToolDescriptor, scope: SessionReadScope): PreparedToolDescriptor[] {
  const { currentId, currentViews, history, childWorkdirs } = scope;
  if (scope.handoffPending) return [{ ...tool,
    description: 'Read the previous work before continuing. This read is fixed to the history before the model switch. It does not send pending user messages or repeat previous actions.',
    inputSchema: { type: 'object', additionalProperties: false, required: ['sessionId', 'view'], properties: {
      sessionId: { type: 'string', const: currentId }, view: { type: 'string', const: 'summary' },
    } },
  }];
  if (scope.discovery) {
    const schema = structuredClone(tool.inputSchema);
    const properties = schema.properties as JsonObject;
    delete properties.throughSequence;
    // A user-named session can expose the full reader. Indexed hits alone cannot.
    const view = properties.view;
    if (!history.length && isRecord(view) && Array.isArray(view.enum)) {
      const allowed = new Set(['search', ...indexedHistoryViews, ...currentViews]);
      if (childWorkdirs.length) allowed.add('resources');
      const views = view.enum.filter(name => allowed.has(name));
      view.enum = views;
      if (!views.includes('images')) delete properties.imageIds;
      if (!views.includes('context') && !views.includes('reasoning')) delete properties.providerRequestId;
      if (!views.includes('resources')) {
        delete properties.resource;
        delete properties.startLine;
        delete properties.startByte;
      }
    }
    const current = ` For this conversation use sessionId=${JSON.stringify(currentId)}.`;
    const guidance = currentViews.includes('images') ? ' ' + visualContextInstruction(currentId) : '';
    return [{ ...tool, description: tool.description + current + guidance, inputSchema: schema }];
  }
  const targets = [...history, ...childWorkdirs, ...(currentViews.length ? [currentId] : [])];
  if (!targets.length) return [];
  const schema = structuredClone(tool.inputSchema);
  const properties = schema.properties as JsonObject;
  properties.sessionId = { type: 'string', enum: targets };
  const groups: JsonObject[] = [];
  if (history.length) groups.push({ properties: { sessionId: { enum: history } } });
  if (childWorkdirs.length) groups.push({ properties: { sessionId: { enum: childWorkdirs }, view: { const: 'resources' } }, required: ['view'] });
  if (currentViews.length) groups.push({ properties: { sessionId: { const: currentId }, view: { enum: currentViews } }, required: ['view'] });
  if (groups.length > 1) schema.oneOf = groups;
  const imageGuidance = currentViews.includes('images') ? ' ' + visualContextInstruction(currentId) : '';
  // The inclusive handoff cutoff is applied by the Session decoder, not chosen by the model.
  delete properties.throughSequence;
  if (history.length || currentViews.includes('messages')) return [{ ...tool, description: tool.description + imageGuidance, inputSchema: schema }];

  const views = [...new Set([...currentViews, ...(childWorkdirs.length ? ['resources'] : [])])];
  const fields = new Set(['sessionId', 'view', 'before', 'limit']);
  if (views.includes('images')) fields.add('imageIds');
  if (views.includes('resources')) for (const field of ['resource', 'startLine', 'startByte']) fields.add(field);
  schema.required = ['sessionId', 'view'];
  schema.properties = { ...Object.fromEntries(Object.entries(properties).filter(([name]) => fields.has(name))),
    view: { type: 'string', enum: views } };
  const description = views.includes('resources') ? 'Read selected session resources.' : 'Read archived image references.';
  return [{ ...tool, description: description + imageGuidance, inputSchema: schema }];
}
