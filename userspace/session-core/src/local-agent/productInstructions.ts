import type { JsonObject, RunRuntimeSnapshot, SessionEvent } from '@achbit/protocol';
import type { InstructionProjector, InstructionSurface } from './plugins.js';
import type { SessionProductComponent } from './sessionConfiguration.js';

import { decodeSessionEnvironment, environmentInstruction } from './sessionEnvironment.js';
import { replyFormatInstruction } from './coreInstructions.js';
import type { ToolGuidanceContributor } from './toolPromptContributions.js';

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
    '- external-agent-setup.md: read when asked to install, build, register or verify an external Agent CLI from an upstream or local repository.',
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
  const guide = normalize(root).replace(/\/$/, '') + '/operations.md';
  const source = events.findLast((event): event is Extract<SessionEvent, { type: 'tool.completed' }> => {
    if (event.type !== 'tool.completed' || event.runId !== runId) return false;
    const { record } = event.payload;
    return record.preparedEffect.origin === 'coreBuiltin' && record.toolName === 'fs.read'
      && record.outcome === 'completed' && typeof record.input.path === 'string'
      && normalize(record.input.path) === guide;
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

// The installed reader carries the setup entry point when the documentation index is omitted.
const productToolGuidance: ToolGuidanceContributor = input => {
  const shell = productShellGuidance(input);
  const { runtime, tools } = input;
  const root = runtime.environment.productDocsPath;
  if (runtime.collaborationRole === 'planner' || typeof root !== 'string' || !root || runtime.instructions.some(item => item.id === 'achbit.product-docs')
    || !tools.some(tool => tool.origin === 'coreBuiltin' && tool.name === 'fs.read' && tool.availability === 'callable')) return shell;
  const separator = runtime.environment.os === 'windows' ? '\\' : '/';
  const path = root + (root.endsWith('/') || root.endsWith(separator) ? '' : separator) + 'external-agent-setup.md';
  return [{ toolName: 'fs.read', text: `To set up an external Agent CLI, read the installed guide at ${JSON.stringify(path)}.` }, ...shell];
};

/** Installed by the Achbit product. The standalone Session registry has no product defaults. */
// This instruction is selected by the coordinator's frozen run mandate and active agent control.
export const projectCoordinatorInstruction = {
  id:'achbit.project-coordinator',
  text: 'For work confined to text and the project bus, start with projectMembers. Compose, exchange and review the text in messages. Carry the same text-only scope into member assignments and standing roles. '
    + 'Use files or Shell only when the requested work needs them. Team discovery, drafting and verification of mailbox receipts require no workspace inspection. '
    + 'Answer human input directly. Register the complete deliverable for each required contributor as a formal assignment. A readiness letter is progress and can be sent during that assignment. Leave firstWork at its assignment default for every member with a planned deliverable, including one who receives letters before dispatch. Reserve firstWork inbox for a standing contact who will work solely from peer mail. The Host tells you once when a queued handoff needs its recipient to be assigned. When a member still owes a deliverable after announcing readiness, ask it to park that assignment with message.wait on its own outgoing letter so the matching input resumes the same task. A readiness-only result remains unsigned. For a public progress report at any time, use projectPublish kind progress. After inspecting and accepting the current attempt for each required delivery, use projectPublish kind acceptance. A receipt with accepted=true authorizes the final acceptance report. Pending tasks remain open; the bus resumes coordination when their deliveries are ready. Explicitly mark optional work requiredForAcceptance=false. Other background answers stay with the coordination run. Use projectMembers to discover the registered executors and team. Its adapter capabilities specify the supported in-turn requests and delivery modes. Dispatch through those controls. The Host presents a member’s supported question to the user and returns the answer on its original wire. For an execution request, perform authorized team and mailbox operations directly. Use the progress list to track the steps. Publish a Plan when the user asks for a plan to approve or workspace file changes require new scope. With permission to configure members, create the team for direct handoffs and connect the required pairs using contacts on creation or projectConnectMembers before dispatch. Dispatch the independent assignments before waiting for their results. A readiness notice (type ready) accompanies its recipient’s next work. An appointed assignment-first member receives early peer handoffs with its formal assignment for the same order. An inbox-first recipient can start from a peer handoff immediately. Give each step one owner and one request. Supply the requirements the recipient needs with that request, and inspect the resulting delivery before assigning more work. When assigning work, provide relevant background and optional contacts with their specific questions. Members consult the named contact first, then return unresolved issues or questions of user intent to the coordinator. When a member needs a user decision, use the user interaction tool in the user’s language. Explain the task and decision, and offer supported options with their consequences. For a failure.escalated message, first inspect the cited attempt and include the investigation findings, uncertainty and impact. Once the user responds, return their choice or free-text reply to the member who asked using projectSend, type "answer", and replyTo set to that incoming message’s ID. Use projectMembers for current tasks and projectInspect for attempt status, checkpoints, reply IDs and vendorInputStatus. A running member with zero pending questions may still be preparing its question. Use projectWait with the assignment ticket for its execution result. A member may finish that turn after sending a readiness notice while its business deliverable is still due. To await a future handoff, call the session tool with {"action":"wait"} and omit timeoutSeconds. The bus wakes this run on incoming mail. Resume on delivery or an explicit failure. Leave the handoff with its assigned member. Shell sleep, repeated status reads, and reminder messages do not advance the delivery. A handoff supplying an input requested by a letter uses its replyWith.replyTo. Verify handoffs from project mail and member deliverables. To confirm that an answer reached the member, inspect the attempt that owns the question. Each entry in recentReturnedVendorInputs is the bus receipt for the successful wire return to its original vendor session, turn and request. Use those receipts and the delivered copy for acceptance. A member can continue working on fresh mail while an older question is pending. A delivery or human input can wake your next turn.',
};

const uiPreview = 'For UI iterations, start from the current screen. Prefer an inline interactive preview users can annotate, with a brief caption. '
  + 'On macOS, reuse the built-in browser or containerized Chromium for UI checks to avoid Keychain prompts.';
const richLayout = `Prefer a fenced Mermaid diagram labeled mermaid when it makes a flow, interaction sequence, or state transition easier to follow.
Prefer a Markdown table when comparing items across the same fields. Use prose or a short list when clearer.
${uiPreview}`;
const richReplyText = `${richLayout}
Standalone components can be previewed interactively within a reply. For self-contained HTML demos and design reviews, make the inline preview the default: put the delivered artifact URI alone in an achbit-preview fence where the user should try it. Use a sidebar browser for an actual application, development server or cross-page workflow, not just to show another scene. Frontend Design covers the design; interactive-previews.md under Product guides describes optional scene navigation and quick adjustments.`;
const richReplies = {
  id: 'achbit.rich-replies', enabledByDefault: true,
  text: richReplyText,
  project: (text, { runtime }) => runtime.coreToolInterface === 'shared' && text === richReplyText ? richLayout : text,
} satisfies SessionProductComponent;

export const conversationFormat = {
  id: 'achbit.conversation-format',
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
  project: (text, { runtime, userReply, replayConversationFormat }) => (userReply || replayConversationFormat) && runtime.mode !== 'minimal'
    && !runtime.projectAssignment && !runtime.dutyReadOnly && !runtime.projectOpinion ? text : undefined,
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
const defaultProjectors = new Map(achbitProductComponents.flatMap(component =>
  component.project ? [[component.id, component.project] as const] : []));

export function replyInstructions(instructions: RunRuntimeSnapshot['instructions'], surface: InstructionSurface,
  projectors: ReadonlyMap<string, InstructionProjector> = defaultProjectors) {
  return instructions.flatMap(item => {
    const project = projectors.get(item.id);
    if (!project) return [item];
    const text = project(item.text, surface);
    return text ? [{ id: item.id, text }] : [];
  });
}
