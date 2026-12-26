import { type AgentOperation, type AgentCapabilities, type JsonObject, LLM_REASONING_EFFORTS, PROJECT_DELIVERY_MODES, teamKeyPattern } from '@achbit/protocol';


const deliveryMode = { type: 'string', enum: [...PROJECT_DELIVERY_MODES],
  description: 'Direct mail only. notify queues without waking an idle recipient, text is for text-only inbox work, work keeps normal tools (default).' };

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
      operation('projectInspect', 'Read the original evidence and error for an authorized task attempt. When available, compare the delegated task with userRequest.text and the linked answers in userRequest.supplements. If userRequest.version changes, reassess the delivery. Earlier decisions cover only their recorded version. For an interactive CLI, vendorInputStatus counts pending questions, answers awaiting return, answers already returned, and closed requests. recentReturnedVendorInputs identifies up to 16 recent returned cards by their original vendor session, turn, request ID and conversation bus request sequence. Use projectWait for an outstanding execution result. Await a later business handoff with session action=wait.', { taskId: id, attemptId: id }, ['taskId', 'attemptId']),
      ...(delegation && options.projectPlanner ? [operation('projectConfigureModel',
        'Apply a direct user instruction in this planner run to change one member’s model or reasoning effort for future assignments. Use the member name and the requested model ID or profile name. Set a field to inherit to restore its default. Example: Set "Pi reviewer" model to deepseek-v4-pro. The Host checks the actual user input.',
        { member: id, model: id, effort: { type: 'string', enum: [...LLM_REASONING_EFFORTS, 'inherit'] } },
        ['member'], { anyOf: [{ required: ['model'] }, { required: ['effort'] }] })] : []),
      ...(delegation && options.opinionReviewerIds?.length !== 0 ? [operation('projectRequestOpinion', 'Request independent advice. Send a proposal, or name a pending delivery by task and attempt. The project supplies the original request and evidence.',
        { taskId: id, attemptId: id, reviewerId: options.opinionReviewerIds ? { ...id, enum: options.opinionReviewerIds } : id, proposal: id, question: id }, ['reviewerId'],
        { oneOf: [
          { required: ['taskId', 'attemptId'] },
          { required: ['proposal'], not: { anyOf: [{ required: ['taskId'] }, { required: ['attemptId'] }] } },
        ] })] : []),
      ...(delegation ? [operation('projectReview', 'As responsible coordinator, inspect the current successful attempt with projectInspect. Compare its evidence with the user request, explain your decision, and accept or return it for revision. Ask the user through the interaction control if a material decision belongs to them.',
        { taskId: id, attemptId: id, decisionId: id, decision: { type: 'string', enum: ['accept', 'revise'] }, note: id },
        ['taskId', 'attemptId', 'decisionId', 'decision', 'note'])] : []),
      ...(delegation ? [operation('projectRetry', 'Dispatch a revision of returned work with its recorded feedback, or retry a failed attempt after inspecting its cause.', { taskId: id, attemptId: id }, ['taskId', 'attemptId']), operation('projectAssign', 'Assign project work to an authorized member by display name. The project routes the assignment and returns its receipt.', { member: id, task: id, ...selection,
        ...(options.projectCoordinator ? {deliveryMode, deliverTo:{...id,description:'For a direct assignment only, name the teammate (display name or ID) the user wants to receive the successful conclusion. The Host sends it once as ordinary mail instead of starting the classic workflow. Do not also request a review or a separate send.'}} : {}),
        ...(options.projectCoordinator && options.allowCustomMembers ? {classicWorkerIds:{type:'array',items:id,minItems:1,maxItems:512,uniqueItems:true,description:'For one classic order only. Optionally select eligible executor member IDs instead of the preset when assigning a plan.'}} : {}),
        requiredForAcceptance:{type:'boolean',description:'Defaults to true. Use false only for optional work whose result is outside the acceptance criteria.'}, referenceIds:delegatedReferenceIdsSchema, reviewerId:{...id,description:'Optional registered native reviewer for this delivery.'}, failureReviewerId:{...id,description:'Optional specialist for failures on this task. The user’s team assignment takes precedence.'}, consult:{type:'array',maxItems:8,
          items:{type:'object',additionalProperties:false,required:['member','topic'],properties:{member:id,topic:id}},
          description:'Optional authorized contacts and the specific question each can answer.'} }, ['member', 'task'])] : []),
      ...(messaging ? [
        operation('projectSend', 'Name the recipients, write the message and choose its business type and optional tags. The project routes it to each authorized inbox. For a reply, set replyTo to the original message ID. To return a decision across a failure.escalated route, send type "answer" to its reporting member.', { to: { type: 'array', items: id, maxItems: 32, description: 'Project member display names or existing IDs. Use [] to reply to a delivered question by replyTo, or for authorized subscription or broadcast delivery.' }, text: id, deliveryMode, replyTo: id, type: id, tags: { type: 'array', items: id, maxItems: 32 }, subscribers: { type: 'boolean' }, broadcast: { type: 'boolean' } }, ['to', 'text']),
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
