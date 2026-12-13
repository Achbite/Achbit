import type {
  AgentCapabilities,
  AgentOperation,
  SessionOperation,
  ExecutionPlanStep,
  InteractionOption,
  JsonObject,
  ModelInteractionRequest,
  PlanOperation,
  ProviderToolDefinition,
  RunRuntimeSnapshot,
  SessionEvent,
  TodoItem,
  ToolInputIssue,
} from '@achbit/protocol';
import {
  isLlmReasoningEffort,
  decodeAgentContribution,
  decodeAgentRecipe,
  decodeAgentHelpers, teamKey, teamKeyPattern,
  validatePermissionPatches,
  LLM_REASONING_EFFORTS,
  SESSION_CONTROL_INTERACTION_REQUEST,
  SESSION_CONTROL_PLAN_PUBLISH,
  SESSION_CONTROL_TODO_UPDATE,
  SESSION_CONTROL_PLUGIN_ACTIVATE,
  SESSION_CONTROL_ARTIFACT_PRESENT,
  SESSION_CONTROL_AGENT,
  SESSION_CONTROL_SESSION,
} from '@achbit/protocol';

import type { SessionToolStage } from './plugins.js';
import { usesProjectInbox } from './sessionMode.js';
import { canSpawnAgent } from './agentConfiguration.js';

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
  return sessionControlToolDefinitions(runtime.agentCapabilities, canDelegate, runtime.collaborationRole === 'planner').filter(({ name }) => {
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

const INTERACTION_SCHEMA: JsonObject = {
  type: 'object',
  additionalProperties: false,
  required: ['kind', 'prompt', 'allowFreeform'],
  properties: {
    mode: { type: 'string', enum: ['wait', 'continue'], description: 'continue asks a question without pausing independent work. Unanswered questions still prevent final run completion. Confirmations must wait. Omit for wait.' },
    kind: { type: 'string', enum: ['question', 'confirmation'] },
    prompt: { type: 'string', minLength: 1, description: 'Markdown prose. Use actual paragraph breaks, not literal backslash-n text.' },
    options: {
      type: 'array',
      maxItems: 8,
      description: 'Clickable choices. Supply these whenever offering alternatives; do not encode choices only as numbered prose in prompt. Omit for a freeform-only question.',
      items: {
        type: 'object',
        additionalProperties: false,
        required: ['id', 'label'],
        properties: {
          id: { type: 'string', minLength: 1 },
          label: { type: 'string', minLength: 1 },
          description: { type: 'string', minLength: 1 },
        },
      },
    },
    allowFreeform: { type: 'boolean' },
  },
};

const PLAN_OPERATION_SCHEMA: JsonObject = {
  oneOf: [
    {
      type: 'object',
      additionalProperties: false,
      required: ['workspace', 'operation', 'target'],
      properties: {
        workspace: { type: 'string', minLength: 1 },
        operation: {
          type: 'string',
          enum: ['fs.write', 'fs.edit', 'document.render', 'browser.capture'],
        },
        target: { type: 'string', minLength: 1 },
        targetKind: { type: 'string', enum: ['file', 'directoryTree'], description: 'Omit or use file for one file. directoryTree explicitly permits creating and editing descendant files; it does not permit deletion.' },
      },
    },
    {
      type: 'object',
      additionalProperties: false,
      required: ['workspace', 'operation', 'target', 'targetKind'],
      properties: {
        workspace: { type: 'string', minLength: 1 },
        operation: { type: 'string', enum: ['fs.delete'] },
        target: { type: 'string', minLength: 1 },
        targetKind: { type: 'string', enum: ['file', 'directoryTree'] },
      },
    },
    {
      type: 'object',
      additionalProperties: false,
      required: ['workspace', 'operation', 'writablePaths'],
      properties: {
        workspace: { type: 'string', minLength: 1 },
        operation: { type: 'string', enum: ['bash', 'powershell'] },
        command: { type: 'string', minLength: 1, maxLength: 16_384 },
        writablePaths: {
          type: 'array',
          description: 'Normalized workspace-relative directories this command may write. Use [] when no project writes are needed. The workspace root (.) is not a write target.',
          items: { type: 'object', additionalProperties: false, required: ['path', 'kind'], properties: {
            path: { type: 'string', minLength: 1 }, kind: { type: 'string', enum: ['directory'] },
          } },
        },
        terminal: {
          type: 'object',
          additionalProperties: false,
          required: ['stdin'],
          properties: {
            stdin: { type: 'string', maxLength: 65_536 },
          },
        },
      },
    },
  ],
};

const PLAN_TITLE_SCHEMA: JsonObject = {
  type: 'string', minLength: 1, maxLength: 240,
  pattern: '^[^\\s\\u0000-\\u001f\\u007f](?:[^\\u0000-\\u001f\\u007f]*[^\\s\\u0000-\\u001f\\u007f])?$(?![\\s\\S])',
  description: 'Single-line inline Markdown title, at most 240 characters. No leading/trailing whitespace, line breaks or control characters. Put paragraphs in summary/details.',
};

const PLAN_SCHEMA: JsonObject = {
  type: 'object',
  additionalProperties: false,
  required: ['summary', 'mutationManifest'],
  anyOf: [{ required: ['title', 'steps'] }, { required: ['mode'] }],
  properties: {
    mode: { type: 'string', enum: ['extendScope'], description: 'Add scope to the current confirmed Plan using summary (reason) and mutationManifest (additions); omit title and steps. Existing phases and verification are preserved.' },
    title: PLAN_TITLE_SCHEMA,
    summary: { type: 'string', minLength: 1, description: 'Markdown prose. Use actual paragraph breaks, not literal backslash-n text.' },
    steps: {
      type: 'array',
      minItems: 1,
      items: {
        type: 'object',
        additionalProperties: false,
        required: ['stepId', 'title', 'details'],
        properties: {
          stepId: { type: 'string', minLength: 1 },
          title: PLAN_TITLE_SCHEMA,
          details: { type: 'string', minLength: 1 },
          verification: {
            type: 'array',
            items: { type: 'string', minLength: 1 },
          },
        },
      },
    },
    mutationManifest: {
      type: 'array',
      items: PLAN_OPERATION_SCHEMA,
    },
  },
};

export type SessionControlCall =
  | { kind: 'agent'; callId: string; operation: AgentOperation }
  | { kind: 'session'; callId: string; operation: SessionOperation }
  | { kind: 'artifactPresent'; callId: string; items: ArtifactPresentationInput[] }
  | { kind: 'pluginActivate'; callId: string; pluginUris: string[] }
  | {
      kind: 'todoUpdate';
      callId: string;
      items: TodoItem[];
    }
  | {
      kind: 'interaction';
      callId: string;
      request: ModelInteractionRequest;
    }
  | {
      kind: 'plan';
      callId: string;
      draft: PlanPublicationDraft | PlanScopeExtension;
    };

export interface ArtifactPresentationInput { artifactId: string; label: string; deliveryId?: string }

export interface PlanPublicationDraft {
  title: string;
  summary: string;
  steps: ExecutionPlanStep[];
  mutationManifest: PlanOperation[];
}

export interface PlanScopeExtension {
  mode: 'extendScope';
  summary: string;
  mutationManifest: PlanOperation[];
}

const agentTurnPolicies = {
  models: 'tools',
  projectCreateMember: 'exclusive', projectConnectMembers: 'exclusive', projectPublish: 'exclusive', projectMembers: 'tools', projectSend: 'tools', projectAssign: 'agents', projectInspect: 'tools', projectRetry: 'agents', projectReview: 'agents', projectRequestOpinion: 'agents', projectConfigureModel: 'exclusive', projectSetFailureReviewer: 'exclusive', projectWait: 'tools',
  spawn: 'agents',
  assign: 'agents',
  send: 'tools',
  compact: 'exclusive',
  wait: 'exclusive',
  cancel: 'exclusive',
  close: 'exclusive',
} as const satisfies Record<AgentOperation['action'], 'tools' | 'agents' | 'exclusive'>;

export function agentTurnPolicy(input: Record<string, unknown>): 'tools' | 'agents' | 'exclusive' {
  if (typeof input.action !== 'string' || !Object.hasOwn(agentTurnPolicies, input.action)) return 'exclusive';
  if (input.action === 'spawn' && input.delivery !== 'async') return 'exclusive';
  return agentTurnPolicies[input.action as AgentOperation['action']];
}

const delegatedReferenceIdsSchema = { type: 'array', maxItems: 8, uniqueItems: true, items: { type: 'string', minLength: 1 },
  description: 'Select attached file or directory referenceIds from your input to share with this assignee for reading.' };

function selectedReferenceIds(input: Record<string, unknown>): { referenceIds?: string[] } {
  if (input.referenceIds === undefined) return {};
  if (!Array.isArray(input.referenceIds) || input.referenceIds.length > 8 || new Set(input.referenceIds).size !== input.referenceIds.length) {
    throw new SessionControlError('agent_reference_ids_invalid', 'Select up to eight distinct attachment referenceIds.', '$.referenceIds');
  }
  return { referenceIds: input.referenceIds.map(id => requiredIdentifier(id, 'referenceIds')) };
}

/** Detailed contracts are returned by discovery, leaving the provider tool prefix stable. */
export function agentOperationDefinitions({ messaging, delegation, continuation }: AgentCapabilities,
  options: { fullConfiguration?: boolean; helperMenu?: boolean; presetIds?: string[]; profileIds?: string[]; productComponentIds?: string[]; canSpawn?: boolean; project?: boolean; projectPlanner?: boolean; projectCoordinator?: boolean; allowCustomMembers?: boolean; opinionReviewerIds?: string[]; allowChildDelegation?: boolean; coordinator?: boolean } = {}): JsonObject[] {
  const operation = (action: string, description: string, properties: JsonObject = {}, required: string[] = [], constraints?: JsonObject): JsonObject => ({
    action, description, turn: action === 'spawn' ? { async: 'agentCalls', wait: 'singleCall' }
      : agentTurnPolicies[action as AgentOperation['action']] === 'tools' ? 'independentTools'
        : agentTurnPolicies[action as AgentOperation['action']] === 'agents' ? 'agentCalls' : 'singleCall', inputSchema: { type: 'object', additionalProperties: false,
      required: ['action', ...required], properties: { action: { type: 'string', const: action }, ...properties }, ...constraints },
  });
  const id = { type: 'string', minLength: 1 };
  const selection = {model:id, effort:{...id, description:'A reasoning effort supported by the selected executor.'}};
  const routes = {type:'array', maxItems:512, items:id};
  const customExecutor = {type:'object',additionalProperties:false,required:['name','kind','executable','transport'],properties:{
    name:id,kind:{const:'custom'},executable:id,transport:{const:'oneshot-stdio'},
    args:{type:'array',items:{type:'string'},description:'Executable arguments, including optional {model} and {effort} placeholders.'},
    ...selection,timeoutMs:{type:'integer',minimum:1},
  }};
  const vendorExecutor = {type:'object', additionalProperties:false, required:['name','kind','executable','transport'],
    properties:{name:id,kind:{enum:['pi','codex','dsh']},executable:{...id,description:'The installed CLI name matching kind. Use registrationId for a custom installation path.'},transport:{const:'native-protocol'},...selection}};
  const requestCapacity = { ...id, maxLength: 1024, description: 'If this dispatch exceeds subagent capacity, explain why waiting or reusing a member will not suffice. Approval covers this dispatch only.' };
  return [
    operation('models', 'Discover available operations and model profiles.'),
    ...(options.project ? [
      ...(options.projectCoordinator ? [operation('projectPublish', 'Publish a progress report at any point. For final acceptance select acceptance after inspecting and signing all required deliveries. The Host returns the remaining obligations or an acceptance receipt.', {kind:{type:'string',enum:['progress','acceptance']}})] : []),
      ...(delegation && options.projectCoordinator ? [operation('projectSetFailureReviewer',
        'Choose the specialist for failures in this conversation. Check projectMembers for the user’s team and fixed assignment first. Reuse an existing member by ID, or use one available template role when creating members is enabled. The specialist retains the investigation context. An explicit user assignment takes precedence.',
        {reviewerId:id, templateId:id, roleId:id}, [], {oneOf:[{required:['reviewerId'],not:{anyOf:[{required:['templateId']},{required:['roleId']}]}},{required:['templateId','roleId'],not:{required:['reviewerId']}}]})] : []),
      ...(delegation && options.projectCoordinator && options.allowCustomMembers ? [operation('projectCreateMember',
        'Create a member in this conversation using a registered executor or supply a conversation-private CLI. Templates and defaults are optional.',
        {name:id,registrationId:id,executor:{oneOf:[customExecutor,vendorExecutor]},...selection, firstWork:{type:'string',enum:['assignment','inbox'],description:'Omit for everyone who will receive a formal task, including someone whose dispatch must follow a readiness letter. Choose inbox only for a standing mailbox contact with no formal assignment planned.'}, roleDescription:id, canDelegate:{type:'boolean'},
          canBroadcast:{type:'boolean'}, contacts:{...routes,description:'Existing contacts by display name or ID. Listed teammates you appointed receive a reciprocal link for direct messages.'}, subscriptions:routes, sendTypes:routes, receiveTypes:routes}, ['name'], {oneOf:[{required:['registrationId']},{required:['executor']}]}),
        operation('projectConnectMembers', 'Enable direct mailbox delivery between two existing teammates you appointed in this conversation. Connect the pairs needed for handoffs before dispatch. Use their display names or member IDs.',
          {member:id, peer:id}, ['member','peer'])] : []),
      operation('projectMembers', 'Read your authorized project contacts and current tasks. For coordinators, availableExecutors includes the managed CLI adapters, their protocols and supported inTurnRequests.'),
      operation('projectInspect', 'Read the original evidence and error for an authorized task attempt. For an interactive CLI, vendorInputStatus counts pending questions, answers awaiting return, answers already returned, and closed requests. recentReturnedVendorInputs identifies up to 16 recent returned cards by their original vendor session, turn, request ID and conversation bus request sequence. Use projectWait for an outstanding execution result. Await a later business handoff with session action=wait.', { taskId: id, attemptId: id }, ['taskId', 'attemptId']),
      ...(delegation && options.projectPlanner ? [operation('projectConfigureModel',
        'Apply a direct user instruction in this planner run to change one member’s model or reasoning effort for future assignments. Use the member name and the requested model ID or profile name. Set a field to inherit to restore its default. Example: 把 Pi 复核员的模型切换为 deepseek-v4-pro. The Host checks the actual user input.',
        { member: id, model: id, effort: { type: 'string', enum: ['low','medium','high','xhigh','max','inherit'] } }, ['member'])] : []),
      ...(delegation && options.opinionReviewerIds?.length !== 0 ? [operation('projectRequestOpinion', 'Request independent advice. Send a proposal, or name a pending delivery by task and attempt. The project supplies the original request and evidence.',
        { taskId: id, attemptId: id, reviewerId: options.opinionReviewerIds ? { ...id, enum: options.opinionReviewerIds } : id, proposal: id, question: id }, ['reviewerId'],
        { oneOf: [
          { required: ['taskId', 'attemptId'] },
          { required: ['proposal'], not: { anyOf: [{ required: ['taskId'] }, { required: ['attemptId'] }] } },
        ] })] : []),
      ...(delegation ? [operation('projectReview', 'As responsible coordinator, inspect the current successful attempt with projectInspect. Compare its evidence with the user request, explain your decision, and accept or return it for revision. Ask the user through the interaction control if a material decision belongs to them.',
        { taskId: id, attemptId: id, decisionId: id, decision: { type: 'string', enum: ['accept', 'revise'] }, note: id },
        ['taskId', 'attemptId', 'decisionId', 'decision', 'note'])] : []),
      ...(delegation ? [operation('projectRetry', 'Dispatch a revision of returned work with its recorded feedback, or retry a failed attempt after inspecting its cause.', { taskId: id, attemptId: id }, ['taskId', 'attemptId']), operation('projectAssign', 'Assign project work to an authorized member by display name. The project routes the assignment and returns its receipt.', { member: id, task: id, ...selection, requiredForAcceptance:{type:'boolean',description:'Defaults to true. Use false only for optional work whose result is outside the acceptance criteria.'}, referenceIds:delegatedReferenceIdsSchema, reviewerId:{...id,description:'Optional registered native reviewer for this delivery.'}, failureReviewerId:{...id,description:'Optional specialist for failures on this task. The user’s team assignment takes precedence.'}, consult:{type:'array',maxItems:8,
          items:{type:'object',additionalProperties:false,required:['member','topic'],properties:{member:id,topic:id}},
          description:'Optional authorized contacts and the specific question each can answer.'} }, ['member', 'task'])] : []),
      ...(messaging ? [
        operation('projectSend', 'Name the recipients, write the message and choose its business type and optional tags. The project routes it to each authorized inbox. For a reply, set replyTo to the original message ID. To return a decision across a failure.escalated route, send type "answer" to its reporting member.', { to: { type: 'array', items: id, maxItems: 32, description: 'Project member display names or existing IDs. Use [] to reply to a delivered question by replyTo, or for authorized subscription or broadcast delivery.' }, text: id, replyTo: id, type: id, tags: { type: 'array', items: id, maxItems: 32 }, subscribers: { type: 'boolean' }, broadcast: { type: 'boolean' } }, ['to', 'text']),
        operation('projectWait', 'Wait for one replyTo returned by send, assignment or retry. After the ticket resolves, use session action=wait for later independent mail. Independent tool calls in the same turn run before the wait.', { replyTo: id }, ['replyTo']),
      ] : []),
    ] : []),
    ...(delegation && options.canSpawn !== false ? [operation('spawn', 'Create a child agent. Async overlaps work; wait pauses for a result or message. A final answer ends the child task and releases execution; continuation retains history, not an active wait. Permissions and configuration inherit from the parent. Select a template using the returned fields. model-services.md in productDocsPath has examples.', {
      requestCapacity, referenceIds: delegatedReferenceIdsSchema, task: { ...id, description: 'Give the child necessary context, a bounded goal, scope and expected evidence. It receives this task, not the parent conversation.' }, name: id, delivery: { type: 'string', enum: ['wait', 'async'], description: 'Use async to overlap independent work; wait when the next step depends on the result.' },
      preset: { type: options.fullConfiguration ? ['string','null'] : 'string', enum: [...(options.presetIds ?? ['analysis', 'collaboration']), ...(options.fullConfiguration ? [null] : [])], description: 'Select an available template. In full configuration, null creates a fresh instance from inherited components, without a template.' },
      ...(options.fullConfiguration && options.coordinator !== false ? {
        peerGroup: {type:'string',pattern:teamKeyPattern,description:'Optional direct-peer group for sibling workers created in this root run. Both peers must have team messaging and the same group. Does not include their assistants.'},
        helpers: {type:'array',maxItems:16,items:{type:'object',additionalProperties:false,required:['id','preset','maxCalls'],properties:{id:{type:'string',pattern:teamKeyPattern},preset:{type:'string',enum:options.presetIds},maxCalls:{type:'integer',minimum:1},recipe:{type:'object',description:'Optional task-only AgentRecipe overrides; fileScope limits actual file effects.'},helpers:{type:'array',description:'Optional nested menu with the same shape, at most four levels.'}}},description:'Closed menu of assistants for this worker, counted per entry per worker run. [] makes a leaf. Members choose an id, not custom overrides.'},
        fileScope:{type:'object',additionalProperties:false,required:['workspaceId','read','write'],properties:{workspaceId:id,read:{type:'array',items:{type:'string'}},write:{type:'array',items:{type:'string'}}},description:'File-only ceiling in one returned workspace. Relative file/subtree paths; writes also permit reads. No Shell, plugins or external paths; Kernel permissions still apply.'},
      } : {}),
      ...(options.coordinator !== false && options.fullConfiguration ? { capabilities: { type: 'object', additionalProperties: false, properties: {
        messaging: { enum: messaging === true ? [false, 'parent', true] : messaging === 'parent' ? [false, 'parent'] : [false], description: 'false: no messages; parent: only the parent; true: the related team.' },
        continuation: { type: 'boolean', ...(!continuation ? { const: false } : {}), description: 'Accept follow-up tasks in the same Session.' },
        delegation: { type: 'boolean', ...(options.allowChildDelegation === false ? { const: false } : {}), description: 'Create child agents.' },
      } } } : {}),
      ...(!options.helperMenu ? {profileId: { ...id, ...(options.profileIds ? { enum: options.profileIds } : {}), description: 'Use a model allowed by the returned preset rules; omit to follow the selected preset.' }} : {}),
      ...(options.coordinator !== false && options.fullConfiguration ? { reasoningEffort: { type: 'string', enum: [...LLM_REASONING_EFFORTS], description: 'Override using an effort supported by the selected model.' },
        context: { type: 'object', description: 'Optional context override. journal.parameters.maxTokens caps context including output reserve; omit to inherit.' } } : {}),
      ...(options.coordinator !== false && options.fullConfiguration ? { loop: { type: 'object', additionalProperties: false, properties: {
        controls: { type: 'object', description: 'A returned controls contribution id and its supported parameters.' },
        compaction: { type: 'object', description: 'Optional compaction override. summary.parameters supports enabled, thresholdTokens and pressureRatio; omitted values inherit.' },
      } },
      tools: { type: 'object', additionalProperties: false, properties: {
        kernel: { type: 'array', uniqueItems: true, items: { type: 'string' } },
        controls: { type: 'array', uniqueItems: true, items: { type: 'string' } },
        plugins: { type: 'boolean' },
      }, description: 'Select task tools by canonical name; omitted groups inherit. Empty lists install none. Selection may only narrow the parent.' },
      productComponents: { type: 'array', uniqueItems: true,
        items: { type: 'string', ...(options.productComponentIds ? { enum: options.productComponentIds } : {}) },
        description: 'Select installed product prompt components by id. Omit to inherit; an empty list keeps the task core.' },
      permissions: { type: 'object', description: 'Restrict inherited agent.permissions settings for this task.' },
      runner: { type: 'object', description: 'Select an installed Loop driver from runners by id and parameters. Presets are defaults, not fixed agent types.' },
      permissionPolicy: { type: 'object', description: 'Select a returned policy by id and parameters; only narrow parent authority.' },
      workspaceSandbox: { type: 'object', additionalProperties: false, required: ['backendId'], properties: {
        backendId: { type: 'string', description: 'platform-default or the observed available backend.' },
        requireIsolatedProcesses: { type: 'boolean', description: 'Run Shell commands through the selected isolation backend.' },
      } } } : {}),
    }, ['task', 'name', 'delivery', ...(options.helperMenu ? ['preset'] : [])])] : []),
    ...(messaging || delegation ? [operation('send', 'Send a message to an active permitted contact. Independent sends and ordinary tools may share a turn. Delivery records the message, not agreement. Does not start tasks; ask the coordinator to assign an idle member.', { agentId: id, text: id }, ['agentId', 'text'])] : []),
    ...(delegation && options.coordinator !== false && options.canSpawn !== false ? [
      operation('assign', 'Coordinator only: asynchronously assign a new task to an idle retained agent, preserving its Session, model and configuration. Use send for an active task.',
        { agentId: id, requestCapacity, referenceIds: delegatedReferenceIdsSchema, task: { ...id, description: 'Necessary context, scope and expected evidence for the new task.' } }, ['agentId', 'task']),
    ] : []),
    ...(delegation ? [
      operation('compact', 'Request child context compaction at its next safe model boundary, or before its next task if idle. Does not start work or interrupt tools.',
        { agentId: id, focus: { ...id, description: 'Optional focus for preserving relevant existing facts.' } }, ['agentId']),
      operation('wait', 'Pause for child results or incoming messages.' + (options.project ? ' Use projectWait for project assignment receipts.' : '') + ' Returns completed task IDs; result content is delivered separately once.', {
        taskIds: { type: 'array', minItems: 1, uniqueItems: true, items: id, description: 'Omit to wait for current tasks.' },
      }),
      operation('cancel', 'Cancel a task owned by your current run or its active descendants; not a peer or ancestor task.', { taskId: id }, ['taskId']),
      ...(options.coordinator !== false ? [operation('close', 'Coordinator only: close an idle retained agent you will not reuse. Active work in it or its descendants is rejected without cancellation; wait for final task results or explicitly cancel first. Completed tasks already release execution.', { agentId: id }, ['agentId'])] : []),
    ] : []),
  ];
}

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
      description: 'Register requested results and review materials in the outputs table by returned artifactId. Use returned references as clickable Markdown links in the reply. For a self-contained HTML demo, show the primary result inline in an achbit-preview fence containing its returned artifact URI. Writing or archiving a file alone does not deliver it. Re-prepare changed files and reuse deliveryId. Keep scripts, logs and images intermediate unless selected for review. Presentation does not load pixels into model context.',
      inputSchema: { type: 'object', additionalProperties: false, required: ['items'], properties: {
        items: { type: 'array', minItems: 1, items: { type: 'object', additionalProperties: false,
          required: ['artifactId', 'label'], properties: {
            artifactId: {type:'string',minLength:1}, label: {type:'string',minLength:1}, deliveryId: {type:'string',minLength:1,description:'Existing deliveryId returned by an earlier presentation. Omit for the first delivery; do not invent an ID.'},
          } } },
      } },
    },
    {
      name: SESSION_CONTROL_PLUGIN_ACTIVATE,
      description: 'Prepare tools or Skill entry locations from exact discovered URIs in one call per response. When a result matches, activate its URI directly. You may include ordinary tools declared for this request; they settle first. Use new tools when declared on the next request, under their usual permissions.',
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
      throw new SessionControlError('plugin_selection_invalid', 'pluginUris 必须包含至少一个不重复的已发现插件 URI。', '$.pluginUris');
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

function decodeProjectExecutor(value: JsonObject[string]): NonNullable<Extract<AgentOperation,{action:'projectCreateMember'}>['executor']> {
  if (!isRecord(value)) throw new SessionControlError('project_executor_invalid','Supply the private CLI definition.');
  if (value.transport==='native-protocol') {
    assertExactKeys(value,['name','kind','executable','transport','model','effort'],['model','effort']);
    if ((value.kind!=='pi' && value.kind!=='codex' && value.kind!=='dsh') || value.executable!==value.kind)
      throw new SessionControlError('project_executor_invalid','Choose pi, codex or dsh by its installed name, or use a registration for another path.');
    return {kind:value.kind,executable:value.kind,name:requiredText(value.name,'name'),transport:value.transport as 'native-protocol',
      ...(value.model!==undefined && {model:requiredText(value.model,'model')}),...(value.effort!==undefined && {effort:requiredText(value.effort,'effort')})};
  }
  const optional=['args','model','effort','timeoutMs'];
  assertExactKeys(value,['name','kind','executable','transport',...optional],optional);
  if (value.kind!=='custom' || value.transport!=='oneshot-stdio') throw new SessionControlError('project_executor_invalid','Use the custom oneshot-stdio transport.');
  const executor:Extract<AgentOperation,{action:'projectCreateMember';executor:unknown}>['executor']={
    name:requiredText(value.name,'name'), kind:value.kind, executable:requiredText(value.executable,'executable'), transport:value.transport,
  };
  if(value.args!==undefined) {
    if(!Array.isArray(value.args) || !value.args.every((arg):arg is string=>typeof arg==='string')) throw new SessionControlError('project_executor_invalid','CLI args must be strings.');
    executor.args=value.args;
  }
  if(value.timeoutMs!==undefined) {
    if(typeof value.timeoutMs!=='number' || !Number.isSafeInteger(value.timeoutMs) || value.timeoutMs<1)
      throw new SessionControlError('project_executor_invalid','Specify a positive timeoutMs.');
    executor.timeoutMs=value.timeoutMs;
  }
  if(value.model!==undefined) executor.model=requiredText(value.model,'model');
  if(value.effort!==undefined) executor.effort=requiredText(value.effort,'effort');
  return executor;
}

function capacityReason(input: JsonObject): {requestCapacity?: string} {
  if (input.requestCapacity === undefined) return {};
  const reason = requiredText(input.requestCapacity, 'requestCapacity');
  if (reason.length > 1024) throw new SessionControlError('agent_capacity_reason_invalid', 'Capacity reason exceeds 1024 characters.', '$.requestCapacity');
  return {requestCapacity: reason};
}

export function decodeAgentOperation(input: JsonObject): AgentOperation {
  switch (input.action) {
    case 'models':
      assertExactKeys(input, ['action']);
      return { action: 'models' };
    case 'projectPublish':
      assertExactKeys(input,['action','kind'],['kind']);
      if (input.kind === undefined) return {action:'projectPublish'};
      if (input.kind !== 'progress' && input.kind !== 'acceptance') throw new SessionControlError('project_publication_invalid','Choose progress or acceptance.');
      return {action:'projectPublish',kind:input.kind};
    case 'projectMembers':
      assertExactKeys(input, ['action']);
      return { action: input.action };
    case 'projectConnectMembers':
      assertExactKeys(input, ['action','member','peer']);
      return {action:input.action, member:requiredText(input.member,'member'), peer:requiredText(input.peer,'peer')};
    case 'projectCreateMember':
    case 'projectAssign': {
      const optional=['model','effort'];
      const selected={
        ...(input.model===undefined ? {} : {model:requiredText(input.model,'model')}),
        ...(input.effort===undefined ? {} : {effort:requiredText(input.effort,'effort')}),
      };
      if (input.action==='projectCreateMember') {
        const lists=['contacts','subscriptions','sendTypes','receiveTypes'] as const;
        const flags=['canDelegate','canBroadcast'] as const;
        const config=[...optional,'firstWork','roleDescription',...flags,...lists];
        const privateCli=input.executor!==undefined;
        assertExactKeys(input,['action','name',privateCli?'executor':'registrationId',...config],config);
        const member:Extract<AgentOperation,{action:'projectCreateMember'}>={
          action:input.action, name:requiredText(input.name,'name'), ...selected,
          ...(privateCli ? {executor:decodeProjectExecutor(input.executor!)} : {registrationId:requiredIdentifier(input.registrationId,'registrationId')}),
        };
        if (input.firstWork !== undefined) {
          if (input.firstWork !== 'assignment' && input.firstWork !== 'inbox') throw new SessionControlError('project_first_work_invalid','Choose assignment or inbox.');
          member.firstWork = input.firstWork;
        }
        if(input.roleDescription!==undefined) member.roleDescription=requiredText(input.roleDescription,'roleDescription');
        for(const key of flags) {
          if(input[key]===undefined) continue;
          if(typeof input[key]!=='boolean') throw new SessionControlError('project_member_flag_invalid',key+' must be boolean.');
          member[key]=input[key];
        }
        for(const key of lists) {
          const list=input[key];
          if(list===undefined) continue;
          if(!Array.isArray(list) || list.length>512) throw new SessionControlError('project_member_routes_invalid',key+' must be a list of at most 512 entries.');
          member[key]=list.map(value=>requiredText(value,key));
        }
        return member;
      }
      const address=input.member===undefined?'memberId':'member';
      assertExactKeys(input,['action',address,'task','requiredForAcceptance','consult','reviewerId','failureReviewerId','referenceIds',...optional],['requiredForAcceptance','consult','reviewerId','failureReviewerId','referenceIds',...optional]);
      if (input.requiredForAcceptance !== undefined && typeof input.requiredForAcceptance !== 'boolean')
        throw new SessionControlError('project_acceptance_requirement_invalid','requiredForAcceptance must be boolean.');
      const consult=input.consult;
      if (consult!==undefined && (!Array.isArray(consult) || consult.length>8))
        throw new SessionControlError('project_consult_invalid','Supply up to eight contacts.');
      const contacts=Array.isArray(consult) ? consult.map(item=>{
        if (!item || typeof item!=='object' || Array.isArray(item)) throw new SessionControlError('project_consult_invalid','Specify the member and question.');
        assertExactKeys(item,['member','topic']);
        return {member:requiredText(item.member,'member'), topic:requiredText(item.topic,'topic')};
      }) : undefined;
      return {action:input.action,task:requiredText(input.task,'task'),...(input.requiredForAcceptance===undefined ? {} : {requiredForAcceptance:input.requiredForAcceptance}),...selected,...selectedReferenceIds(input),...(input.failureReviewerId === undefined ? {} : {failureReviewerId:requiredIdentifier(input.failureReviewerId,'failureReviewerId')}),...(input.reviewerId === undefined ? {} : {reviewerId:requiredIdentifier(input.reviewerId,'reviewerId')}),...(contacts ? {consult:contacts} : {}),
        ...(address==='member'?{member:requiredText(input.member,'member')}:{memberId:requiredIdentifier(input.memberId,'memberId')})};
    }
    case 'projectSend': {
      const optional = ['replyTo', 'type', 'tags', 'subscribers', 'broadcast'];
      assertExactKeys(input, ['action', 'to', 'text', ...optional], optional);
      if (!Array.isArray(input.to) || input.to.length > 32 || !(input.to.length || input.subscribers === true || input.broadcast === true || (input.type === 'answer' && typeof input.replyTo === 'string'))) {
        throw new SessionControlError('agent_contacts_invalid', 'Choose authorized recipients, a subscription or a broadcast route.');
      }
      if (input.tags !== undefined && (!Array.isArray(input.tags) || input.tags.length > 32)) {
        throw new SessionControlError('agent_message_tags_invalid', 'Choose at most 32 message tags.');
      }
      for (const flag of ['subscribers', 'broadcast']) {
        if (input[flag] !== undefined && typeof input[flag] !== 'boolean') throw new SessionControlError('agent_message_route_invalid', flag + ' must be boolean.');
      }
      return { action: input.action, to: input.to.map(name => requiredText(name, 'to')), text: requiredText(input.text, 'text'),
        ...(input.replyTo === undefined ? {} : { replyTo: requiredIdentifier(input.replyTo, 'replyTo') }),
        ...(input.type === undefined ? {} : { type: requiredIdentifier(input.type, 'type', 128) }),
        ...(Array.isArray(input.tags) ? { tags: input.tags.map(tag => requiredIdentifier(tag, 'tags', 128)) } : {}),
        ...(typeof input.broadcast === 'boolean' ? { broadcast: input.broadcast } : {}),
        ...(typeof input.subscribers === 'boolean' ? { subscribers: input.subscribers } : {}) };
    }
    case 'projectInspect':
    case 'projectRetry':
      assertExactKeys(input, ['action', 'taskId', 'attemptId']);
      return { action: input.action, taskId: requiredIdentifier(input.taskId, 'taskId'), attemptId: requiredIdentifier(input.attemptId, 'attemptId') };
    case 'projectWait':
      assertExactKeys(input, ['action','replyTo']);
      return { action: input.action, replyTo: requiredIdentifier(input.replyTo,'replyTo') };
    case 'projectSetFailureReviewer': {
      if (input.reviewerId !== undefined) {
        assertExactKeys(input,['action','reviewerId']);
        return {action:input.action,reviewerId:requiredIdentifier(input.reviewerId,'reviewerId')};
      }
      assertExactKeys(input,['action','templateId','roleId']);
      return {action:input.action,templateId:requiredIdentifier(input.templateId,'templateId'),roleId:requiredIdentifier(input.roleId,'roleId')};
    }
    case 'projectConfigureModel': {
      assertExactKeys(input, ['action','member','model','effort'], ['model','effort']);
      if (input.model === undefined && input.effort === undefined)
        throw new SessionControlError('project_model_override_missing', 'Specify the model or reasoning effort.');
      if (input.effort !== undefined && input.effort !== 'inherit' && !isLlmReasoningEffort(input.effort))
        throw new SessionControlError('project_model_effort_invalid', 'Choose a supported reasoning effort or inherit.');
      return { action:input.action, member:requiredText(input.member,'member'),
        ...(input.model === undefined ? {} : {model:requiredText(input.model,'model')}),
        ...(input.effort === undefined ? {} : {effort:input.effort}) };
    }
    case 'projectRequestOpinion': {
      assertExactKeys(input, ['action','taskId','attemptId','reviewerId','proposal','question'], ['taskId','attemptId','proposal','question']);
      const common = { action: input.action, reviewerId: requiredIdentifier(input.reviewerId,'reviewerId'),
        ...(input.question != null ? { question: requiredText(input.question,'question') } : {}) } as const;
      if (input.taskId == null && input.attemptId == null) return { ...common, proposal: requiredText(input.proposal,'proposal') };
      return { ...common, taskId: requiredIdentifier(input.taskId,'taskId'), attemptId: requiredIdentifier(input.attemptId,'attemptId'),
        ...(input.proposal != null ? { proposal: requiredText(input.proposal,'proposal') } : {}) };
    }
    case 'projectReview':
      assertExactKeys(input, ['action', 'taskId', 'attemptId', 'decisionId', 'decision', 'note']);
      if (input.decision !== 'accept' && input.decision !== 'revise')
        throw new SessionControlError('project_review_decision_invalid', 'Choose accept or revise.', '$.decision');
      return { action: input.action, taskId: requiredIdentifier(input.taskId, 'taskId'), attemptId: requiredIdentifier(input.attemptId, 'attemptId'),
        decisionId: requiredIdentifier(input.decisionId, 'decisionId'), decision: input.decision, note: requiredText(input.note, 'note') };
    case 'spawn': {
      assertExactKeys(input, ['action', 'task', 'name', 'delivery', 'requestCapacity', 'referenceIds', 'profileId', 'reasoningEffort', 'preset', 'capabilities', 'loop', 'context', 'permissions', 'runner', 'permissionPolicy', 'workspaceSandbox', 'tools', 'productComponents', 'peerGroup', 'helpers', 'fileScope'],
        ['requestCapacity', 'referenceIds', 'profileId', 'reasoningEffort', 'preset', 'capabilities', 'loop', 'context', 'permissions', 'runner', 'permissionPolicy', 'workspaceSandbox', 'tools', 'productComponents', 'peerGroup', 'helpers', 'fileScope']);
      if (input.preset !== undefined && input.preset !== null) requiredText(input.preset, 'preset');
      if (input.capabilities !== undefined && ((!input.capabilities || typeof input.capabilities !== 'object' || Array.isArray(input.capabilities))
        || Object.entries(input.capabilities).some(([key, value]) => !['messaging', 'continuation', 'delegation'].includes(key)
          || typeof value !== 'boolean' && !(key === 'messaging' && value === 'parent')))) {
        throw new SessionControlError('agent_capabilities_invalid', 'continuation/delegation accept booleans; messaging accepts false, parent or true.');
      }
      if (input.delivery !== 'wait' && input.delivery !== 'async') {
        throw new SessionControlError('agent_delivery_invalid', 'delivery 必须是 wait 或 async。', '$.delivery');
      }
      if (input.reasoningEffort !== undefined && !isLlmReasoningEffort(input.reasoningEffort)) {
        throw new SessionControlError('agent_reasoning_effort_invalid', 'reasoningEffort 必须是有效推理强度。');
      }
      let loop: Extract<AgentOperation, { action: 'spawn' }>['loop'];
      if (input.loop !== undefined) {
        if (!isRecord(input.loop) || Object.keys(input.loop).some(key => key !== 'controls' && key !== 'compaction')) {
          throw new SessionControlError('agent_loop_invalid', 'Use the returned Loop contribution choices.');
        }
        loop = Object.fromEntries(Object.entries(input.loop).map(([key, value]) => [key, decodeAgentContribution(value)]));
      }
      if (input.permissions !== undefined) validatePermissionPatches(input.permissions);
      const components = decodeAgentRecipe(Object.fromEntries(['runner', 'permissionPolicy', 'workspaceSandbox', 'tools', 'productComponents', 'fileScope']
        .filter(key => input[key] !== undefined).map(key => [key, input[key]])));
      return { action: input.action, task: requiredText(input.task, 'task'), name: requiredText(input.name, 'name'), delivery: input.delivery,
        ...components, ...capacityReason(input), ...selectedReferenceIds(input),
        ...(input.preset !== undefined ? { preset: input.preset as string | null } : {}),
        ...(input.peerGroup !== undefined ? {peerGroup:teamKey(input.peerGroup)} : {}),
        ...(input.helpers !== undefined ? {helpers:decodeAgentHelpers(input.helpers)} : {}),
        ...(input.capabilities !== undefined ? { capabilities: { ...input.capabilities } as Partial<AgentCapabilities> } : {}),
        ...(input.profileId !== undefined ? { profileId: requiredText(input.profileId, 'profileId') } : {}),
        ...(input.reasoningEffort !== undefined ? { reasoningEffort: input.reasoningEffort } : {}),
        ...(loop ? { loop } : {}),
        ...(input.context !== undefined ? { context: decodeAgentContribution(input.context) } : {}),
        ...(input.permissions !== undefined ? { permissions: structuredClone(input.permissions) } : {}) };
    }
    case 'send':
      assertExactKeys(input, ['action', 'agentId', 'text']);
      return { action: 'send', agentId: requiredIdentifier(input.agentId, 'agentId'), text: requiredText(input.text, 'text') };
    case 'compact':
      assertExactKeys(input, ['action', 'agentId', 'focus'], ['focus']);
      return { action: 'compact', agentId: requiredIdentifier(input.agentId, 'agentId'),
        ...(input.focus !== undefined ? { focus: requiredText(input.focus, 'focus') } : {}) };
    case 'assign':
      assertExactKeys(input, ['action', 'agentId', 'task', 'requestCapacity', 'referenceIds'], ['requestCapacity', 'referenceIds']);
      return { action: 'assign', agentId: requiredIdentifier(input.agentId, 'agentId'), task: requiredText(input.task, 'task'), ...capacityReason(input), ...selectedReferenceIds(input) };
    case 'wait': {
      assertExactKeys(input, ['action', 'taskIds'], ['taskIds']);
      if (input.taskIds === undefined) return { action: 'wait' };
      if (!Array.isArray(input.taskIds) || !input.taskIds.length) {
        throw new SessionControlError('agent_tasks_invalid', 'taskIds 必须是非空任务标识数组，或省略以等待当前任务。');
      }
      const taskIds = input.taskIds.map(value => requiredIdentifier(value, 'taskIds'));
      if (new Set(taskIds).size !== taskIds.length) throw new SessionControlError('agent_tasks_invalid', 'taskIds 不得重复。');
      return { action: 'wait', taskIds };
    }
    case 'cancel':
      assertExactKeys(input, ['action', 'taskId']);
      return { action: 'cancel', taskId: requiredIdentifier(input.taskId, 'taskId') };
    case 'close':
      assertExactKeys(input, ['action', 'agentId']);
      return { action: 'close', agentId: requiredIdentifier(input.agentId, 'agentId') };
    default: throw new SessionControlError('agent_action_invalid', '不支持的 agent action。使用 action=models 查看当前可用操作及其参数。', '$.action');
  }
}

function decodeInteraction(value: Record<string, unknown>): ModelInteractionRequest {
  assertExactKeys(value, ['kind', 'prompt', 'options', 'allowFreeform', 'mode'], ['options', 'mode']);
  if (value.mode !== undefined && value.mode !== 'wait' && value.mode !== 'continue'
    || value.mode === 'continue' && value.kind !== 'question') {
    throw new SessionControlError('session_control_interaction_mode_invalid', '只有澄清问题可以选择继续独立工作；确认必须等待。');
  }
  if (value.kind !== 'question' && value.kind !== 'confirmation') {
    throw new SessionControlError(
      'session_control_interaction_kind_invalid',
      'interaction.request kind 必须是 question 或 confirmation。',
    );
  }
  if (typeof value.allowFreeform !== 'boolean') {
    throw new SessionControlError(
      'session_control_interaction_freeform_invalid',
      'interaction.request 必须明确 allowFreeform。',
    );
  }
  const request: ModelInteractionRequest = {
    ...(value.mode ? { mode: value.mode } : {}),
    kind: value.kind,
    prompt: requiredText(value.prompt, 'prompt'),
    allowFreeform: value.allowFreeform,
    ...(value.options === undefined ? {} : { options: decodeInteractionOptions(value.options) }),
  };
  if (!request.allowFreeform && (request.options?.length ?? 0) === 0) {
    throw new SessionControlError(
      'session_control_interaction_unanswerable',
      '不允许自由输入的 interaction.request 必须提供选项。',
    );
  }
  return request;
}

function decodePlan(value: Record<string, unknown>): PlanPublicationDraft | PlanScopeExtension {
  if (value.mode === 'extendScope') {
    assertExactKeys(value, ['mode', 'summary', 'mutationManifest'], [], 'plan scope extension');
    return { mode: 'extendScope', summary: requiredText(value.summary, 'summary'), mutationManifest: decodeManifest(value.mutationManifest) };
  }
  assertExactKeys(value, ['title', 'summary', 'steps', 'mutationManifest'], [], 'plan');
  if (!Array.isArray(value.steps) || value.steps.length < 1) {
    throw new SessionControlError(
      'session_control_plan_steps_invalid',
      'plan.publish steps 必须包含至少一个阶段。',
    );
  }
  const stepIds = new Set<string>();
  const title = requiredDisplayText(value.title, 'title', 240);
  const summary = requiredText(value.summary, 'summary');
  const steps = value.steps.map((candidate, index) => decodePlanStep(candidate, stepIds, index));
  return { title, summary, steps, mutationManifest: decodeManifest(value.mutationManifest) };
}

function decodeManifest(value: unknown): PlanOperation[] {
  if (!Array.isArray(value)) {
    throw new SessionControlError('session_control_plan_manifest_invalid', 'plan.publish mutationManifest 必须是数组。');
  }
  const mutationManifest: PlanOperation[] = [];
  const shapeErrors: string[] = [];
  for (const [index, candidate] of value.entries()) {
    try { mutationManifest.push(decodePlanOperation(candidate, index)); }
    catch (error) {
      if (!(error instanceof SessionControlError) || error.code !== 'session_control_shape_invalid') throw error;
      shapeErrors.push(error.message);
    }
  }
  // Return every invalid manifest shape in the same correction result.
  // No partially decoded plan is published.
  if (shapeErrors.length) throw new SessionControlError('session_control_shape_invalid', shapeErrors.join('\n'));
  return mutationManifest;
}

function decodePlanStep(value: unknown, seen: Set<string>, index: number): ExecutionPlanStep {
  if (!isRecord(value)) {
    throw new SessionControlError('session_control_plan_step_invalid', 'Plan step 必须是对象。');
  }
  assertExactKeys(value, ['stepId', 'title', 'details', 'verification'], ['verification'], `steps[${index}]`);
  const stepId = requiredIdentifier(value.stepId, 'stepId');
  if (seen.has(stepId)) {
    throw new SessionControlError(
      'session_control_plan_step_duplicate',
      'Plan stepId 不能重复。',
    );
  }
  seen.add(stepId);
  if (
    value.verification !== undefined
    && !Array.isArray(value.verification)
  ) {
    throw new SessionControlError(
      'session_control_plan_verification_invalid',
      'Plan step verification 必须是字符串数组。',
    );
  }
  return {
    stepId,
    title: requiredDisplayText(value.title, 'title', 240),
    details: requiredText(value.details, 'details'),
    ...(value.verification === undefined
      ? {}
      : {
          verification: value.verification.map((entry, index) => (
            requiredText(entry, `verification[${index}]`)
          )),
        }),
  };
}

function decodePlanOperation(value: unknown, index: number): PlanOperation {
  if (!isRecord(value)) {
    throw new SessionControlError(
      'session_control_plan_operation_invalid',
      'Plan operation 必须是对象。',
    );
  }
  const operation = value.operation;
  const workspaceId = requiredIdentifier(value.workspaceId, 'workspaceId');
  if (operation === 'bash' || operation === 'powershell') {
    assertExactKeys(
      value,
      ['workspaceId', 'operation', 'command', 'terminal', 'writablePaths'],
      ['command', 'terminal'],
      `mutationManifest[${index}]`,
    );
    const command = value.command === undefined ? undefined : requiredText(value.command, 'command');
    if (command !== undefined && command.length > 16_384) {
      throw new SessionControlError('session_control_plan_shell_invalid', 'Shell Plan command 不得超过 16384 个字符。');
    }
    const terminal = value.terminal === undefined ? undefined : decodeTerminalInput(value.terminal);
    if (!Array.isArray(value.writablePaths)) {
      throw new SessionControlError('session_control_plan_shell_invalid', 'writablePaths 必须是目录列表，无项目写入时使用 []。');
    }
    const writablePaths = value.writablePaths.map((entry) => {
      if (!isRecord(entry) || entry.kind !== 'directory') {
        throw new SessionControlError('session_control_plan_shell_invalid', 'writablePaths 项必须包含 path 和 kind=directory；项目文件编辑使用文件工具。');
      }
      assertExactKeys(entry, ['path', 'kind'], [], 'writablePaths');
      const path = normalizedTarget(entry.path);
      return { path, kind: 'directory' as const };
    });
    return {
      workspaceId, operation, writablePaths,
      ...(command === undefined ? {} : { command }),
      ...(terminal ? { terminal } : {}),
    };
  }

  const target = normalizedTarget(value.target);
  if (operation === 'fs.delete') {
    assertExactKeys(value, ['workspaceId', 'operation', 'target', 'targetKind'], [], `mutationManifest[${index}]`);
    if (value.targetKind !== 'file' && value.targetKind !== 'directoryTree') {
      throw new SessionControlError(
        'session_control_plan_target_kind_invalid',
        'fs.delete 必须明确 targetKind=file 或 directoryTree。',
      );
    }
    return { workspaceId, operation, target, targetKind: value.targetKind };
  }
  assertExactKeys(value, ['workspaceId', 'operation', 'target', 'targetKind'], ['targetKind'], `mutationManifest[${index}]`);
  if (value.targetKind !== undefined && value.targetKind !== 'file' && value.targetKind !== 'directoryTree') {
    throw new SessionControlError('session_control_plan_target_kind_invalid', '写入范围的 targetKind 必须是 file 或 directoryTree。');
  }
  if (!['fs.write', 'fs.edit', 'document.render', 'browser.capture'].includes(String(operation))) {
    throw new SessionControlError(
      'session_control_plan_operation_unknown',
      'Plan operation 不属于 v2 闭合集合。',
    );
  }
  return {
    workspaceId,
    operation: operation as Exclude<PlanOperation['operation'], 'fs.delete' | 'bash' | 'powershell'>,
    target,
    ...(value.targetKind === undefined ? {} : { targetKind: value.targetKind }),
  };
}

function decodeTerminalInput(value: unknown): { stdin: string } {
  if (!isRecord(value)) {
    throw new SessionControlError(
      'session_control_plan_shell_invalid',
      'bash terminal 必须是对象。',
    );
  }
  assertExactKeys(value, ['stdin']);
  if (
    typeof value.stdin !== 'string'
    || new TextEncoder().encode(value.stdin).byteLength > 65_536
  ) {
    throw new SessionControlError(
      'session_control_plan_shell_invalid',
      'bash terminal.stdin 必须是不超过 65536 bytes 的字符串。',
    );
  }
  return { stdin: value.stdin };
}

function decodeInteractionOptions(value: unknown): InteractionOption[] {
  if (!Array.isArray(value) || value.length > 8) {
    throw new SessionControlError(
      'session_control_interaction_options_invalid',
      'interaction.request options 必须是最多八项的数组。',
    );
  }
  const seen = new Set<string>();
  return value.map((candidate) => {
    if (!isRecord(candidate)) {
      throw new SessionControlError(
        'session_control_interaction_option_invalid',
        '交互选项必须是对象。',
      );
    }
    assertExactKeys(candidate, ['id', 'label', 'description'], ['description']);
    const id = requiredIdentifier(candidate.id, 'id');
    if (seen.has(id)) {
      throw new SessionControlError(
        'session_control_interaction_option_duplicate',
        '交互选项 id 不能重复。',
      );
    }
    seen.add(id);
    return {
      id,
      label: requiredText(candidate.label, 'label'),
      ...(candidate.description === undefined
        ? {}
        : { description: requiredText(candidate.description, 'description') }),
    };
  });
}

function normalizedTarget(value: unknown): string {
  const target = requiredText(value, 'target');
  const segments = target.split('/');
  if (
    target.trim() !== target
    || target.startsWith('/')
    || target.includes('\\')
    || target.includes('\0')
    || segments.some((segment) => !segment || segment === '.' || segment === '..')
  ) {
    throw new SessionControlError(
      'session_control_plan_target_invalid',
      'Plan target 必须是无歧义的 workspace-relative normalized path。',
    );
  }
  return target;
}

function requiredText(value: unknown, field: string): string {
  if (typeof value !== 'string' || !value.trim() || value.length > 2_000_000) {
    throw new SessionControlError(
      'session_control_field_invalid',
      `Session control 字段 ${field} 必须是非空字符串。`,
    );
  }
  return value;
}

function requiredIdentifier(value: unknown, field: string, maxLength?: number): string {
  const id = requiredText(value, field);
  if (maxLength !== undefined && id.length > maxLength || !/^[A-Za-z0-9][A-Za-z0-9._:-]*$/u.test(id)) {
    throw new SessionControlError(
      'session_control_identifier_invalid',
      `Session control 字段 ${field} 不是有效标识。`,
    );
  }
  return id;
}

function requiredDisplayText(value: unknown, field: string, maxLength: number): string {
  const text = requiredText(value, field);
  if (
    text.trim() !== text
    || [...text].length > maxLength
    || [...text].some((character) => /[\u0000-\u001f\u007f]/u.test(character))
  ) {
    throw new SessionControlError(
      'session_control_display_text_invalid',
      `Session control 字段 ${field} 必须是单行标题，最多 ${maxLength} 个字符，首尾不能有空白，不能包含换行或控制字符。段落请写入 summary/details。`,
    );
  }
  return text;
}

function assertExactKeys(
  value: Record<string, unknown>,
  allowed: readonly string[],
  optional: readonly string[] = [],
  location = 'call',
): void {
  const allowedSet = new Set(allowed);
  const optionalSet = new Set(optional);
  const unexpected = Object.keys(value).filter((key) => !allowedSet.has(key));
  const missing = allowed.filter((key) => !optionalSet.has(key) && value[key] === undefined);
  if (unexpected.length || missing.length) {
    const wireField = (key: string) => key === 'workspaceId' ? 'workspace' : key;
    const details = [
      ...(unexpected.length ? [`不支持字段 ${unexpected.map(wireField).join(', ')}`] : []),
      ...(missing.length ? [`缺少字段 ${missing.map(wireField).join(', ')}`] : []),
    ].join('；');
    throw new SessionControlError(
      'session_control_shape_invalid',
      `Session control ${location} 字段与当前 schema 不一致：${details}。允许字段：${allowed.map(wireField).join(', ')}。`,
      // agent/session operations have an exact top-level field contract. Other
      // validators retain their own location (including nested Plan fields).
      allowed.includes('action') ? [
        ...unexpected.map(key => ({ path: `$.${wireField(key)}`, rule: 'additionalProperties', message: `不支持字段 ${wireField(key)}。` })),
        ...missing.map(key => ({ path: `$.${wireField(key)}`, rule: 'required', message: `缺少字段 ${wireField(key)}。` })),
      ] : undefined,
    );
  }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === 'object' && !Array.isArray(value);
}

export class SessionControlError extends Error {
  readonly issues: ToolInputIssue[];
  constructor(readonly code: string, message: string, field: string | ToolInputIssue[] = '$') {
    super(message);
    this.name = 'SessionControlError';
    this.issues = typeof field === 'string' ? [{ path: field, rule: code, message }] : field;
  }
}
