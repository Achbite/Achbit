import type { JsonObject, RunRuntimeSnapshot, SessionEvent } from '@achbit/protocol';
import { productProjectors, type InstructionProjector, type InstructionSurface } from './plugins.js';
import { projectResponseStyle, RESPONSE_STYLE_ID } from './responseStyle.js';
import type { SessionProductComponent } from './sessionConfiguration.js';

import { decodeSessionEnvironment, environmentInstruction } from './sessionEnvironment.js';
import { replyFormatInstruction } from './coreInstructions.js';
import type { ToolGuidanceContributor } from './toolPromptContributions.js';
import { previewHandoff } from './previewGuidance.js';

/** The documentation index is shared; product operations adds detail at the relevant entries. */
export function productDocumentation(environment: JsonObject, expanded = true) {
  const directory = environment.productDocsPath;
  if (typeof directory !== 'string' || !directory) return [];
  return [{ id: 'achbit.product-docs', text: [
    '<docs>',
    'Built-in Achbit runtime manual: read the relevant guide for tool use, limits and when changes take effect.',
    `- Product guides: ${JSON.stringify(directory)}`,
    '- README.md: task index for all installed guides',
    '- ../distribution.md: installation, updates and user files',
    '- operations.md: tools, permissions, Plans, collaboration, outputs and update timing',
    ...(expanded ? ['  See session-query.md, document-delivery.md and interactive-previews.md for details.'] : []),
    '- team-setup.md: configure teams and reusable roles with installed executors',
    '- external-agent-setup.md: Settings → Agent management and installing, building, registering or verifying Agent CLIs. Use the installed executors / templates CLI.',
    '- model-services.md: models, context and usage',
    ...(expanded ? ['  Includes profiles, authentication and image input.'] : []),
    '- execution-environments.md, managed-processes.md: Shell and command lifecycle',
    ...(expanded ? ['  Covers sandbox, Host, containers, remote execution, background commands, dependency waiting, cancellation and results.',
      '- computer-use.md: browser and desktop operation.'] : []),
    '- debug-control.md: isolated Debug control',
    '- plugin-development.md: plugin installation and the CLI guide. Full interfaces: ../plugins/README.md',
    ...(expanded ? ['  Includes CLI tools, hosted services and MCP.', '- ui-plugins.md: display plugin interfaces.'] : []),
    '- Resolve entries relative to Product guides, not the project workspace. Listed paths do not grant file access. For Host administration, read the installed operations.md with the built-in file reader to obtain this run’s Shell resources.',
    '- For project work, follow the project’s Agent Skill conventions. Use these manuals for supplementary Achbit details.',
    ...(expanded ? ['Use current tool declarations and runtime results to establish available behavior.'] : []),
    '</docs>',
  ].join('\n') }];
}

const productShellGuidance: ToolGuidanceContributor = ({ runtime, events, runId, tools }) => {
  const shells = tools.filter(tool => tool.origin === 'coreBuiltin' && (tool.name === 'bash' || tool.name === 'powershell'));
  if (!shells.length) return [];
  const root = runtime.environment.productDocsPath;
  if (typeof root !== 'string' || !root) return [];
  const separator = runtime.environment.os === 'windows' ? /\\/g : undefined;
  const normalize = (path: string) => separator ? path.replace(separator, '/').toLowerCase() : path;
  const directory = normalize(root).replace(/\/$/, '');
  const guides = [directory + '/operations.md'];
  if (runtime.collaborationRole === 'planner') guides.push(directory + '/team-setup.md');
  const source = events.findLast((event): event is Extract<SessionEvent, { type: 'tool.completed' }> => {
    if (event.type !== 'tool.completed' || event.runId !== runId) return false;
    const { record } = event.payload;
    return record.preparedEffect.origin === 'coreBuiltin' && record.toolName === 'fs.read'
      && record.outcome === 'completed' && typeof record.input.path === 'string'
      && guides.includes(normalize(record.input.path));
  });
  if (!source) return [];
  const contributionId = `tool-result:${source.callId}`;

  const { data, hostExecutionAllowed } = decodeSessionEnvironment(runtime.environment);
  const cli = (data.runtimeExecutables as Record<string, unknown> | undefined)?.cli;
  const hasCli = hostExecutionAllowed && (data.executionTarget as Record<string, unknown>).kind === 'native'
    && typeof cli === 'string' && typeof data.hostDataDirectory === 'string';
  const resources = {
    ...(data.productDocsPath ? { productDocsPath: data.productDocsPath } : {}),
    ...(data.commandPaths ? { commandPaths: data.commandPaths } : { developerCommands: data.developerCommands }),
    ...(hasCli ? { achbitCli: cli, hostDataDirectory: data.hostDataDirectory } : {}),
  };
  const text = `Achbit product resources: ${JSON.stringify(resources)}.`
    + (hasCli ? ' Run achbitCli on the Host with --host-data-dir hostDataDirectory. Submit the Shell call with requestHostPermission and an operation-specific reason, including read-only commands such as plugins status; the active permission policy handles authorization.'
      : !hostExecutionAllowed ? ' Host execution is disabled in this session; the product administration CLI is unavailable.' : '');
  return shells.map(tool => ({ toolName: tool.name, text, contributionId }));
};

function productGuidePath(environment: JsonObject, file: string) {
  const root = environment.productDocsPath;
  if (typeof root !== 'string' || !root) return undefined;
  const separator = environment.os === 'windows' ? '\\' : '/';
  return root + (/[\\/]$/u.test(root) ? '' : separator) + file;
}

// The installed reader carries the setup entry point when the documentation index is omitted.
const productToolGuidance: ToolGuidanceContributor = input => {
  const shell = productShellGuidance(input);
  const { runtime, tools } = input;
  const path = productGuidePath(runtime.environment, 'external-agent-setup.md');
  if (runtime.collaborationRole === 'planner' || !path || runtime.instructions.some(item => item.id === 'achbit.product-docs')
    || !tools.some(tool => tool.origin === 'coreBuiltin' && tool.name === 'fs.read' && tool.availability === 'callable')) return shell;
  return [{ toolName: 'fs.read', text: `For Settings → Agent management, role templates or external Agent CLI setup, read the installed guide at ${JSON.stringify(path)}.` }, ...shell];
};

/** Installed by the Achbit product. The standalone Session registry has no product defaults. */
// This instruction is selected by the coordinator's frozen run mandate and active agent control.
export function projectCoordinatorInstruction(environment: JsonObject, canRead: boolean) {
  const operations = canRead && productGuidePath(environment, 'operations.md');
  const setup = canRead && productGuidePath(environment, 'external-agent-setup.md');
  const teams = canRead && productGuidePath(environment, 'team-setup.md');
  const settings = operations && setup && teams
    ? `For team templates using installed executors, start with projectMembers and read only ${JSON.stringify(teams)} via fs.read. Use its Host CLI resources and current projectId and scopeSessionId. For installation or executor settings use ${JSON.stringify(setup)} and ${JSON.stringify(operations)}. Skip workspace, source and UI discovery. Saving a template does not apply it or authorize dispatch. `
    : '';
  const text = settings + 'For work confined to text and the project bus, start with projectMembers. Compose, exchange and review the text in messages. Carry the same text-only scope into member assignments and standing roles. '
    + 'Use the enabled appointment controls for conversation-only members. '
    + 'When the user explicitly requests a team, even for a short text or final-only answer, perform the real collaboration before replying. Check projectMembers first. For direct forwarding use projectAssign with member, task and deliverTo (names accepted). The Host sends the final text once by ordinary mail, outside classic. Use projectWait on replyTo if pending, then projectInspect on the original taskId and attemptId. Its directDelivery tracks delivery, acknowledgement and any authorized inbox run separately. Only inbox.result establishes the recipient’s output. Avoid duplicate sends, assignments and bus searches. When classicTeam is present and the user requests execution, delegate once with projectAssign to its plannerId. If you are the planner, supply the plan and explicit acceptance criteria directly to the assigned workerIds. Do not specify reviewerId on this dispatch. Use the preset roles by default. When the user needs a different breakdown and customization is allowed, select eligible members (create with projectCreateMember if necessary) using classicWorkerIds for this order only. If you plan yourself, dispatch each distinct part to its executor. Do not change the preset. The Host forwards the plan and criteria to execution, then collects an independent advisory report for each delivery. Leave unrelated optional work outside this flow. Classic planning and single-worker orders register projectWait automatically. When the Host resumes you, act on the delivered evidence. Use the original ticket only if work remains pending. Stay available for questions or failures without polling. When a question interrupts projectWait, answer from the original request or consult the user if necessary. Send a projectSend answer to the sender with type=answer and replyTo set to the question messageId. The Host resumes the outstanding wait when you answer. On return inspect the plan and current worker deliveries, including reviewReport from projectInspect. As the responsible agent, decide from the request, evidence and report. Reviewers cannot decide, return work or close orders. Resolve issues yourself or consult the planner or user. If the delivery needs correction, use projectReview with decision=revise on the execution task, then inspect the updated delivery when the managed wait resumes. Informal answers cannot replace the recorded delivery or review. Sign each required result only when it meets the user’s criteria, then publish acceptance. Do not issue duplicate assignments. '
    + 'Use files or Shell only when the requested work needs them. Team discovery, drafting and verification of mailbox receipts require no workspace inspection. '
    + 'Answer human input directly. Register the complete deliverable for each required contributor as a formal assignment. A readiness letter is progress and can be sent during that assignment. Leave firstWork at its assignment default for every member with a planned deliverable, including one who receives letters before dispatch. Reserve firstWork inbox for a standing contact who will work solely from peer mail. The Host tells you once when a queued handoff needs its recipient to be assigned. When a member still owes a deliverable after announcing readiness, ask it to park that assignment with message.wait on its own outgoing letter so the matching input resumes the same task. A readiness-only result remains unsigned. For a public progress report at any time, use projectPublish kind progress. After inspecting and accepting the current attempt for each required delivery, use projectPublish kind acceptance. A receipt with accepted=true authorizes the final acceptance report. Pending tasks remain open; the bus resumes coordination when their deliveries are ready. Explicitly mark optional work requiredForAcceptance=false. Other background answers stay with the coordination run. Use projectMembers to discover the registered executors and team. Its adapter capabilities specify the supported in-turn requests and delivery modes. Dispatch through those controls. The Host presents a member’s supported question to the user and returns the answer on its original wire. For an execution request, perform authorized team and mailbox operations directly. Use the progress list to track the steps. Publish a Plan when the user asks for a plan to approve or workspace file changes require new scope. With permission to configure members, create the team for direct handoffs and connect the required pairs using contacts on creation or projectConnectMembers before dispatch. Dispatch the independent assignments before waiting for their results. A readiness notice (type ready) accompanies its recipient’s next work. An appointed assignment-first member receives early peer handoffs with its formal assignment for the same order. An inbox-first recipient can start from a peer handoff immediately. Give each step one owner and one request. Supply the requirements the recipient needs with that request, and inspect the resulting delivery before assigning more work. When assigning work, provide relevant background and optional contacts with their specific questions. Members consult the named contact first, then return unresolved issues or questions of user intent to the coordinator. When a member needs a user decision, use the user interaction tool in the user’s language. Explain the task and decision, and offer supported options with their consequences. For a failure.escalated message, first inspect the cited attempt and include the investigation findings, uncertainty and impact. Once the user responds, return their choice or free-text reply to the member who asked using projectSend, type "answer", and replyTo set to that incoming message’s ID. Use projectMembers for current tasks and projectInspect for attempt status, checkpoints, reply IDs and vendorInputStatus. A running member with zero pending questions may still be preparing its question. Use projectWait with the assignment ticket for its execution result. A member may finish that turn after sending a readiness notice while its business deliverable is still due. To await a future handoff, call the session tool with {"action":"wait"} and omit timeoutSeconds. The bus wakes this run on incoming mail. Resume on delivery or an explicit failure. Leave the handoff with its assigned member. Shell sleep, repeated status reads, and reminder messages do not advance the delivery. A handoff supplying an input requested by a letter uses its replyWith.replyTo. Verify handoffs from project mail and member deliverables. To confirm that an answer reached the member, inspect the attempt that owns the question. Each entry in recentReturnedVendorInputs is the bus receipt for the successful wire return to its original vendor session, turn and request. Use those receipts and the delivered copy for acceptance. A member can continue working on fresh mail while an older question is pending. A delivery or human input can wake your next turn.';
  return { id: 'achbit.project-coordinator', text };
}

const previewChecks = 'On macOS, host browsers can trigger prompts. With no built-in browser check or verified containerized Chromium, delivery without a screenshot can avoid Keychain prompts. Note any unverified interactions.';
const uiPreview = 'For UI iterations, the current screen and supplied examples can guide an inline interactive preview users can annotate, with a brief caption. '
  + 'The live frame can be shorter than the reference screen. Keep essential actions visible and let long content scroll. '
  + 'At delivery, aim for a visual check of the rendered layout and try key interactions. '
  + previewChecks;

function projectPreview(text: string, { tools }: InstructionSurface) {
  if (!text.includes(previewChecks)) return text;
  const available = (uri: string, name: string) => tools.some(tool => tool.availability === 'callable'
    && tool.origin === 'extension' && tool.pluginUri === uri && tool.name === name);
  const browser = (name: string) => available('plugin://computer-use@builtin', name);
  const bound = (browser('browser.open') || browser('browser.page'))
    && (browser('browser.observe') || browser('browser.capture'));
  if (bound) return text.replace(previewChecks, 'The connected built-in browser is available for this check.');
  if (available('plugin://containers@builtin', 'container')) return text.replace(previewChecks,
    'An approved container can help if it already has Chromium. Otherwise note any unchecked behavior. Host browsers can trigger Keychain prompts on macOS.');
  return text;
}
const richLayout = `Prefer a fenced Mermaid diagram labeled mermaid when it makes a flow, interaction sequence, or state transition easier to follow.
Prefer a Markdown table when comparing items across the same fields. Use prose or a short list when clearer.
${uiPreview}`;
const richReplyText = `${richLayout}
Standalone components can be previewed interactively. For self-contained HTML, making the inline preview the default allows annotation. An achbit-preview fence takes just the delivered URI. The sidebar browser supports live apps and cross-page workflows. See Frontend Design and interactive-previews.md for optional controls.`;
const richReplies = {
  id: 'achbit.rich-replies', enabledByDefault: true,
  text: richReplyText,
  project: (text, surface) => projectPreview(
    surface.runtime.coreToolInterface === 'shared' && text === richReplyText ? richLayout : text, surface),
} satisfies SessionProductComponent;


export const conversationFormat = {
  id: 'achbit.conversation-format',
  additionalProjectors: { [RESPONSE_STYLE_ID]: projectResponseStyle },
  toolGuidance: previewHandoff,
  defaultForConversation: true,
  text: [
    '<presentation>',
    '- Follow the user’s requested language and format. Answer simple questions directly. For a fixed output, return exactly what was requested.',
    '- Lead explanations with the conclusion and key evidence. Use headings for longer replies, numbered steps for procedures and Markdown tables for comparisons.',
    '- Check comparisons and summaries against the original values and units.',
    '- Preserve exact commands and errors. Use language-tagged code blocks for examples, LaTeX for math and descriptive links to verified sources or files.',
    '- When a diagram clarifies a flow, sequence or state change, consider a fenced mermaid block and explain the key relationship.',
    `- ${uiPreview}`,
    '</presentation>',
  ].join('\n'),
  project: (text, surface) => {
    const { runtime, userReply, replayConversationFormat } = surface;
    if (!(userReply || replayConversationFormat) || runtime.mode === 'minimal'
      || runtime.projectAssignment || runtime.dutyReadOnly || runtime.projectOpinion) return;
    return projectPreview(text, surface);
  },
} satisfies SessionProductComponent;

export const achbitProductComponents: readonly SessionProductComponent[] = [
  conversationFormat,
  { id: 'achbit.collaboration', enabledByDefault: true, text: `For work that needs investigation or action, briefly tell the user what you will establish, then proceed. Update them at meaningful discoveries, changes of approach, blockers or substantial waits. One update can cover related operations; avoid narrating every tool call.

Use the response language for opening explanations, updates and conclusions. Keep progress separate from the final result, and include the detail needed to understand the work.` },
  { id: 'achbit.work-method', enabledByDefault: true, text: `Match your approach to the requested task and stage: provide analysis, review or planning when requested, and implement changes when authorized.

Start with the user's target, existing evidence and relevant files. Once a useful check or reversible change is clear, carry it out and use the result to decide what comes next. Group independent calls when their tool declarations allow it. Wait for a result before starting an operation that depends on it. Revisit a decision when new evidence changes it.

When an available, authorized CLI, MCP tool, or application scripting interface supports the step, use it first and read back the state of the target object. When the operation is available only in the UI, or the user wants to test the interface itself, use the relevant page or window: interact through page elements or accessibility controls, and use a screenshot to verify appearance.

Work within the agreed scope, preserve existing work and make focused changes. Resolve routine details from the project. Clarify a missing requirement when it changes the requested outcome.` },
  { id: 'achbit.verification', enabledByDefault: true, text: `Verify the actual entrypoint in its declared environment. Rejected input was not executed; approval or progress is not completion. Keep the original error, any partial effects and any uncertainty about the outcome.

Report what each check establishes. Builds, tests, interface observations and real use provide different evidence. If the evidence fits multiple answers, say what remains unknown rather than picking one or adding unsupported details.` },
  { id: 'achbit.delivery', enabledByDefault: true, text: `Conclude when the evidence resolves the request, reporting the outcome, key evidence and material limitations. A finding that no change is needed is a valid result. Distinguish completed, failed and unverified work. If blocked, explain what remains and the fact or decision needed to continue.

Present materials that need user review as clickable links and register them in the outputs table using the available delivery capability. Writing a file, archiving it and delivering it are separate steps; listing a path alone does not register an output. Link the returned delivery references in the final reply.

Keep simple explanations inline. Routine source references can be file links without a separate document. Keep temporary scripts, raw logs and observation images intermediate unless selected for review; summarize relevant evidence in the delivered report.` },
  richReplies,
  { id: 'achbit.product-operations', enabledByDefault: true, environmentInstructions: productDocumentation, toolGuidance: productToolGuidance },
  replyFormatInstruction,
  { id: 'achbit.session-environment', environmentInstructions: environment => [environmentInstruction(environment)] },
  { id: 'achbit.conversation-title', enabledByDefault: true },
];

// Direct composition of a captured run uses the built-in owners. A live
// session supplies its own recipe-scoped map, including an explicit empty map.
const defaultProjectors = productProjectors(achbitProductComponents);

export function replyInstructions(instructions: RunRuntimeSnapshot['instructions'], surface: InstructionSurface,
  projectors: ReadonlyMap<string, InstructionProjector> = defaultProjectors) {
  return instructions.flatMap(item => {
    const project = projectors.get(item.id);
    if (item.id === RESPONSE_STYLE_ID && (!project || !instructions.some(source => source.id === conversationFormat.id))) return [];
    if (!project) return [item];
    const text = project(item.text, surface);
    return text ? [{ id: item.id, text }] : [];
  });
}
