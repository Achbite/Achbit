import {
  type RunRuntimeSnapshot, type SessionEvent, type ProviderToolDefinition, SESSION_CONTROL_AGENT,
  SESSION_CONTROL_PLUGIN_ACTIVATE, SESSION_CONTROL_PLAN_PUBLISH, SESSION_CONTROL_INTERACTION_REQUEST,
  SESSION_CONTROL_ARTIFACT_PRESENT, SESSION_CONTROL_SESSION, SESSION_CONTROL_TODO_UPDATE,
  type AgentCapabilities, type JsonObject, type SessionOperation, type TodoItem,
} from '@achbit/protocol';
import type { SessionToolStage } from './plugins.js';
import { canSpawnAgent } from './agentConfiguration.js';
import { usesProjectInbox } from './sessionMode.js';
import { INTERACTION_SCHEMA, decodeInteraction } from './controls/interaction.js';
import { PLAN_SCHEMA, decodePlan } from './controls/plan.js';
import type { SessionControlCall, ArtifactPresentationInput } from './controls/contracts.js';
import { requiredIdentifier, assertExactKeys, SessionControlError, requiredText, isRecord } from './controls/validation.js';
import { decodeAgentOperation } from './controls/agentOperation.js';


/** Resolve Session controls for this stage before their schemas and instructions are exposed. */
export function activeSessionControls(
  runtime: RunRuntimeSnapshot, events: readonly SessionEvent[], stage: SessionToolStage | undefined,
  optional: readonly string[] | undefined, hasWorkspace: boolean, hasPluginDiscovery: boolean,
): ProviderToolDefinition[] {
  const selected = runtime.toolSelection?.controls;
  if (selected?.length === 0 || stage?.controls?.length === 0) return [];
  const supportsAgent = runtime.agentToolsEnabled === true && (!selected || selected.includes(SESSION_CONTROL_AGENT))
    && (!stage?.controls || stage.controls.includes(SESSION_CONTROL_AGENT));
  const { hasAgent, canDelegate } = supportsAgent ? agentControlAccess(runtime, events) : { hasAgent: false, canDelegate: false };
  const throughCoordinator = runtime.classicWorker === true && usesProjectInbox(runtime)
    && hasAgent && runtime.agentCapabilities.messaging === true;
  const definitions = sessionControlToolDefinitions(runtime.agentCapabilities, canDelegate, runtime.collaborationRole === 'planner');
  if (throughCoordinator) {
    const agent = definitions.find(definition => definition.name === SESSION_CONTROL_AGENT);
    if (agent) agent.description = 'Send questions to the coordinator with action=projectSend, type=question, to=[coordinatorId] and text. '
      + 'A direct question is managed by the Host. Only use projectWait on its messageId if another event interrupts the wait. The coordinator can involve the user. '
      + 'Deliver work in your final response. Do not send a separate result. ' + agent.description;
  }
  return definitions.filter(({ name }) => {
    if (throughCoordinator && name === SESSION_CONTROL_INTERACTION_REQUEST) return false;
    if (selected && !selected.includes(name) || stage?.controls && !stage.controls.includes(name)) return false;
    if (optional && optionalControlNames.has(name) && !optional.includes(name)) return false;
    if (name === SESSION_CONTROL_AGENT) return hasAgent;
    if (name === SESSION_CONTROL_PLUGIN_ACTIVATE) return hasPluginDiscovery;
    if (name === SESSION_CONTROL_PLAN_PUBLISH && runtime.permissions['agent.permissions.workspaceMutation'] === 'allow') return false;
    return hasWorkspace || !!stage?.controls?.includes(name) || name === SESSION_CONTROL_INTERACTION_REQUEST
      || name === SESSION_CONTROL_ARTIFACT_PRESENT || name === SESSION_CONTROL_SESSION;
  });
}

function agentControlAccess(runtime: RunRuntimeSnapshot, events: readonly SessionEvent[]) {
  const settings = runtime.subagentSettings;
  if (!settings) throw new Error('agent_settings_missing');
  let isChild = false;
  const children = new Set<string>();
  for (const event of events) {
    if (event.type === 'session.created') isChild = event.payload.agentContext !== undefined;
    if (event.type === 'agent.task.created' && event.payload.createsAgent) children.add(event.payload.agentSessionId);
    if (event.type === 'agent.closed') children.delete(event.payload.agentSessionId);
  }
  const canDelegate = canSpawnAgent(settings, runtime.agentCapabilities, isChild);
  const projectContact = usesProjectInbox(runtime);
  const hasAgent = canDelegate || (projectContact || isChild || children.size > 0) && (runtime.agentCapabilities.messaging || runtime.agentCapabilities.delegation);
  return { hasAgent, canDelegate };
}

const optionalControlNames = new Set<string>([SESSION_CONTROL_TODO_UPDATE, SESSION_CONTROL_SESSION, SESSION_CONTROL_ARTIFACT_PRESENT]);
export const RESPONSE_PHASE_INSTRUCTION = 'Explicit commentary is progress and may continue without calls; unphased text without calls is the final answer.';

// The declaration and pre-dispatch gate share this policy. `agent` has per-action rules instead.
export const soloControls: ReadonlySet<string> = new Set([
  SESSION_CONTROL_SESSION, SESSION_CONTROL_ARTIFACT_PRESENT, SESSION_CONTROL_INTERACTION_REQUEST, SESSION_CONTROL_PLAN_PUBLISH,
]);

export function sessionControlToolDefinitions(capabilities?: AgentCapabilities, canDelegate = true, projectCoordinator = false): readonly ProviderToolDefinition[] {
  const definitions: ProviderToolDefinition[] = [
    {
      name: SESSION_CONTROL_SESSION,
      description: projectCoordinator
        ? 'Use action=wait without a timeout to await the next project delivery or user input. The bus wakes this run. Use action=describe for other operations.'
        : 'Schedule a follow-up or wait in this task; action=describe lists operations. A statement about later work does not schedule it.',
      inputSchema: { type: 'object', additionalProperties: true, required: ['action'], properties: {
        action: { type: 'string', minLength: 1 },
      } },
    },
    {
      name: SESSION_CONTROL_AGENT,
      description: projectCoordinator
        ? 'Work directly or collaborate with available project members. Call action=models for members and supported operations.'
        : capabilities && (!capabilities.delegation || !canDelegate)
        ? capabilities.messaging === 'parent'
          ? 'Contact your task owner with findings, questions or scope needs. Return a final answer with evidence when the task is complete. Call action=models for contacts and operations.'
          : 'Coordinate with available teammates, agree on shared interfaces and one writer per shared file. Return a final answer with evidence when the task is complete. Call action=models for contacts and operations.'
        : 'Proactively delegate useful independent work using available templates; keep short or tightly coupled work local. Supply necessary context, scope, file references and expected evidence. Coordinate one writer per shared file, wait at dependencies, and verify final results before integrating them. Call action=models for operations and configuration.',
      inputSchema: { type: 'object', additionalProperties: true, required: ['action'], properties: {
        action: { type: 'string', minLength: 1, description: 'models lists arguments and turn rules. models and send may accompany ordinary tools and at most one todo.update. Keep agentCalls separate from ordinary tools; submit singleCall alone.' },
      } },
    },
    {
      name: SESSION_CONTROL_ARTIFACT_PRESENT,
      description: 'Register requested results and review materials in the outputs table by returned artifactId. Use returned references as clickable Markdown links in the reply. To preview a UI iteration or other self-contained HTML demo, show it inline in an achbit-preview fence containing only its returned artifact URI. Writing or archiving a file alone does not deliver it. Re-prepare changed files to reuse deliveryId. Presentation does not load pixels into model context.',
      inputSchema: { type: 'object', additionalProperties: false, required: ['items'], properties: {
        items: { type: 'array', minItems: 1, items: { type: 'object', additionalProperties: false,
          required: ['artifactId', 'label'], properties: {
            artifactId: {type:'string',minLength:1}, label: {type:'string',minLength:1}, deliveryId: {type:'string',minLength:1,description:'Existing deliveryId returned by an earlier presentation. Omit for the first delivery; do not invent an ID.'},
          } } },
      } },
    },
    {
      name: SESSION_CONTROL_PLUGIN_ACTIVATE,
      description: 'Prepare tools or Skill entry locations from exact discovered URIs in one call per response. If the matching tool is already callable, use it directly without activating again. You may include ordinary tools declared for this request; they settle first. Use new tools when declared on the next request, under their usual permissions.',
      inputSchema: { type: 'object', additionalProperties: false, required: ['pluginUris'], properties: {
        pluginUris: { type: 'array', minItems: 1, uniqueItems: true,
          items: { type: 'string', pattern: '^plugin://[A-Za-z0-9][A-Za-z0-9._-]*@[A-Za-z0-9][A-Za-z0-9._-]*$' } },
      } },
    },
    {
      name: SESSION_CONTROL_INTERACTION_REQUEST,
      description: 'Ask once for missing facts or decisions; unanswered questions stay pending. Offer clickable options for alternatives. Confirmations wait; silence is not a choice or authorization.',
      inputSchema: structuredClone(INTERACTION_SCHEMA) as JsonObject,
    },
    {
      name: SESSION_CONTROL_PLAN_PUBLISH,
      description: 'Publish a plan for the user to approve when requested, or request new workspace write scope before making file or directory changes. Include phases and verification. Execute the proposed scope after approval. A full revision replaces the plan and manifest. Plan confirmation, execution permission and engineering decisions remain separate.',
      inputSchema: structuredClone(PLAN_SCHEMA) as JsonObject,
    },
    {
      name: SESSION_CONTROL_TODO_UPDATE,
      description: 'Replace the full progress list when it changes; [] clears it. Use meaningful phases and skip trivial or unchanged updates. Keep unfinished items honest. Todo grants no authority and unfinished items do not prevent answering. At most one update per turn; ordinary calls may accompany it.',
      inputSchema: {
        type: 'object', additionalProperties: false, required: ['items'],
        properties: { items: { type: 'array', items: {
          type: 'object', additionalProperties: false, required: ['text', 'status'],
          properties: {
            text: { type: 'string', minLength: 1 },
            status: { type: 'string', enum: ['pending', 'inProgress', 'completed', 'blocked'] },
          },
        } } },
      },
    },
  ];
  return definitions.map(tool => soloControls.has(tool.name)
    ? { ...tool, description: `${tool.description} Submit alone: the only tool call in the response, outside any parallel batch.` }
    : tool);
}

export function decodeSessionControlCall(
  callId: string,
  name: string,
  input: JsonObject,
): SessionControlCall | null {
  if (
    name !== SESSION_CONTROL_INTERACTION_REQUEST
    && name !== SESSION_CONTROL_PLAN_PUBLISH
    && name !== SESSION_CONTROL_TODO_UPDATE
    && name !== SESSION_CONTROL_PLUGIN_ACTIVATE
    && name !== SESSION_CONTROL_ARTIFACT_PRESENT
    && name !== SESSION_CONTROL_AGENT
    && name !== SESSION_CONTROL_SESSION
  ) return null;
  const canonicalCallId = requiredIdentifier(callId, 'callId');
  if (name === SESSION_CONTROL_SESSION) {
    let operation: SessionOperation;
    if (input.action === 'describe') { assertExactKeys(input, ['action']); operation = { action: 'describe' }; }
    else if (input.action === 'schedule' || input.action === 'wait') {
      const schedule = input.action === 'schedule';
      assertExactKeys(input, schedule ? ['action', 'afterSeconds', 'text'] : ['action', 'timeoutSeconds'], schedule ? [] : ['timeoutSeconds']);
      const seconds = schedule ? input.afterSeconds : input.timeoutSeconds;
      if ((schedule || seconds !== undefined) && (typeof seconds !== 'number' || !Number.isFinite(seconds) || seconds <= 0 || seconds > 2147483)) {
        throw new SessionControlError('session_delay_invalid', `${schedule ? 'afterSeconds' : 'timeoutSeconds'} must be positive and fit a native timer (at most 2147483).`, schedule ? '$.afterSeconds' : '$.timeoutSeconds');
      }
      operation = schedule ? { action: 'schedule', afterSeconds: seconds as number, text: requiredText(input.text, 'text') }
        : { action: 'wait', ...(seconds === undefined ? {} : { timeoutSeconds: seconds as number }) };
    } else if (input.action === 'cancelSchedule') {
      assertExactKeys(input, ['action', 'scheduleId']); operation = { action: 'cancelSchedule', scheduleId: requiredIdentifier(input.scheduleId, 'scheduleId') };
    } else throw new SessionControlError('session_action_invalid', 'Unsupported session action. Call action=describe for the operation contracts.', '$.action');
    return { kind: 'session', callId: canonicalCallId, operation };
  }
  if (name === SESSION_CONTROL_AGENT) {
    try {
      return { kind: 'agent', callId: canonicalCallId, operation: decodeAgentOperation(input) };
    } catch (error) {
      if (error instanceof SessionControlError) throw error;
      // Shared recipe/permission decoders validate model input here, before any Agent execution.
      throw new SessionControlError('agent_configuration_invalid', error instanceof Error ? error.message : String(error));
    }
  }
  if (name === SESSION_CONTROL_ARTIFACT_PRESENT) {
    assertExactKeys(input, ['items']);
    if (!Array.isArray(input.items) || !input.items.length) throw new SessionControlError('artifact_presentation_invalid', 'items must select at least one resource.');
    const items = input.items.map((item): ArtifactPresentationInput => {
      if (!isRecord(item)) throw new SessionControlError('artifact_presentation_invalid', 'Each delivery must be an object.');
      assertExactKeys(item, ['artifactId', 'label', 'deliveryId'], ['deliveryId']);
      return { artifactId: requiredIdentifier(item.artifactId, 'artifactId'), label: requiredText(item.label, 'label'),
        ...(item.deliveryId === undefined ? {} : {deliveryId: requiredIdentifier(item.deliveryId, 'deliveryId')}) };
    });
    return {kind:'artifactPresent', callId:canonicalCallId, items};
  }
  if (name === SESSION_CONTROL_PLUGIN_ACTIVATE) {
    assertExactKeys(input, ['pluginUris']);
    if (!Array.isArray(input.pluginUris) || input.pluginUris.length < 1
      || input.pluginUris.some(uri => typeof uri !== 'string' || !/^plugin:\/\/[A-Za-z0-9][A-Za-z0-9._-]*@[A-Za-z0-9][A-Za-z0-9._-]*$/u.test(uri))
      || new Set(input.pluginUris).size !== input.pluginUris.length) {
      throw new SessionControlError('plugin_selection_invalid', 'pluginUris must be a nonempty array of discovered plugin URIs without duplicates.', '$.pluginUris');
    }
    return { kind: 'pluginActivate', callId: canonicalCallId, pluginUris: input.pluginUris as string[] };
  }
  if (name === SESSION_CONTROL_TODO_UPDATE) {
    assertExactKeys(input, ['items']);
    if (!Array.isArray(input.items)) {
      throw new SessionControlError('todo_update_invalid', 'items must be the complete ordered task list.');
    }
    const items = input.items.map((item): TodoItem => {
      if (!isRecord(item)) throw new SessionControlError('todo_update_invalid', 'Each task must be an object.');
      assertExactKeys(item, ['text', 'status']);
      if (typeof item.status !== 'string' || !['pending', 'inProgress', 'completed', 'blocked'].includes(item.status)) {
        throw new SessionControlError('todo_update_invalid', 'Task status must be pending, inProgress, completed or blocked.');
      }
      return { text: requiredText(item.text, 'text'), status: item.status as TodoItem['status'] };
    });
    return { kind: 'todoUpdate', callId: canonicalCallId, items };
  }
  if (name === SESSION_CONTROL_INTERACTION_REQUEST) {
    return {
      kind: 'interaction',
      callId: canonicalCallId,
      request: decodeInteraction(input),
    };
  }
  return {
    kind: 'plan',
    callId: canonicalCallId,
    draft: decodePlan(input),
  };
}

export type { SessionControlCall, ArtifactPresentationInput, PlanPublicationDraft, PlanScopeExtension } from './controls/contracts.js';
export { agentTurnPolicy, agentOperationDefinitions } from './controls/agentDefinitions.js';
export { decodeAgentOperation } from './controls/agentOperation.js';
export { SessionControlError } from './controls/validation.js';
