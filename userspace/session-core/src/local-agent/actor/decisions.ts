import {
  type InteractionProjection, type ConversationCommand, type CommandReply, validatePermissionPatches,
  type NewSessionEvent,
} from '@achbit/protocol';
import type { DecisionPort } from './commandPorts.js';
import { isTerminal, acceptedReply } from './receipts.js';
import { confirmationFacts } from '../planStage.js';


function validInteractionResponse(interaction: InteractionProjection, response: string): boolean {
  if (!response) return false;
  return interaction.allowFreeform || Boolean(interaction.options?.some((option) => (
    option.id === response || option.label === response
  )));
}

export async function handlePermissions(
  port: DecisionPort,
  command: Extract<ConversationCommand, { type: 'session.permissions.set' }>,
): Promise<CommandReply> {
  try { validatePermissionPatches(command.patches); }
  catch { return port.recordRejection(command, 'permission_settings_invalid', 'Invalid permission settings.'); }
  const snapshot = await port.loadSnapshot();
  const events: NewSessionEvent[] = [{ type: 'session.permissions.updated', sessionId: port.sessionId,
    payload: { commandId: command.commandId, patches: command.patches } }];
  // A change to execution/access policy invalidates outstanding reusable grants, visibly.
  if (Object.keys(command.patches).some(key => ['agent.permissions.shell', 'agent.permissions.shellAccess', 'agent.permissions.commandRules', 'agent.permissions.commandDenylist', 'agent.permissions.networkRead', 'agent.permissions.external'].includes(key))) {
    events.push(...snapshot.state.shellAuthorizations.map(grant => ({ type: 'approval.revoked' as const,
      sessionId: port.sessionId, runId: grant.runId, payload: { commandId: command.commandId, authorityId: grant.authorityId } })));
  }
  const manualRun = snapshot.state.run && snapshot.state.runRuntimeSnapshots[snapshot.state.run.runId]?.planMode === 'manual';
  const mode = manualRun ? undefined : command.patches['agent.permissions.workspaceMutation'];
  if (mode === 'allow') {
    const pending = snapshot.state.pendingPlan;
    if (pending) events.push({ type: 'plan.cancelled', sessionId: port.sessionId, runId: pending.runId, callId: pending.callId,
      payload: { planId: pending.planId, revision: pending.revision, commandId: command.commandId } });
    const active = snapshot.state.activePlanRef;
    const plan = active && snapshot.state.plans.find(item => item.planId === active.planId && item.revision === active.revision);
    if (plan && snapshot.state.run?.runId === plan.runId && !isTerminal(snapshot.state.run.status)) events.push({
      type: 'plan.invalidated', sessionId: port.sessionId, runId: plan.runId,
      payload: { planId: plan.planId, revision: plan.revision, sourceFactRef: command.commandId, reason: 'The plan is closed.' } });
  }
  const reply = await port.commitCommand(command, events, acceptedReply(command));
  let reviewStarted = false;
  if (mode === 'review' && snapshot.state.pendingPlan && snapshot.state.pendingPlan.review?.status !== 'reviewing') {
    const plan = snapshot.state.pendingPlan;
    const admission = await port.planAdmission({ sessionId: port.sessionId, runId: plan.runId, mutationManifest: plan.mutationManifest });
    if (admission.source === 'review') {
      await port.withWrite(async () => {
        const current = await port.loadSnapshot();
        if (current.state.pendingPlan?.planId !== plan.planId || current.state.pendingPlan.revision !== plan.revision) return;
        await port.appendEvents([{ type: 'plan.review.requested', sessionId: port.sessionId, runId: plan.runId, callId: plan.callId,
          payload: { planId: plan.planId, revision: plan.revision, providerRequestId: port.nextId('provider-request') } }], current);
        reviewStarted = true;
      });
    }
  }
  const resumePlan = Boolean(snapshot.state.pendingPlan && (mode === 'allow' || reviewStarted));
  if (resumePlan && snapshot.state.run?.status === 'waiting' && port.active && snapshot.state.pendingPlan?.review?.status !== 'reviewing') await port.active.task;
  if (!port.active && snapshot.state.run?.status === 'waiting'
    && (snapshot.state.run.waitingReason === 'approval' || resumePlan)) {
    port.startLoop({ type: 'resume', runId: snapshot.state.run.runId });
  }
  return reply;
}

export async function handleInteraction(
  port: DecisionPort,
  command: Extract<ConversationCommand, { type: 'interaction.respond' }>,
): Promise<CommandReply> {
  let resume = false;
  const reply = await port.withWrite(async () => {
    const snapshot = await port.loadSnapshot();
    const interaction = snapshot.state.interactions.find(item => item.interactionId === command.interactionId
      && item.runId === command.runId && item.status === 'pending');
    const run = snapshot.state.run;
    const continuing = interaction?.mode === 'continue';
    if (!interaction || run?.runId !== command.runId || !['running', 'waiting'].includes(run.status)
      || !continuing && (run.status !== 'waiting' || run.waitingReason !== 'userInput')) {
      return port.commitCommandWithinWrite(command, [], { ...acceptedReply(command), status: 'rejected',
        error: { code: 'interaction_not_pending', message: 'The interaction is closed or belongs to another run.' } });
    }
    const response = command.response.trim();
    if (!validInteractionResponse(interaction, response)) {
      return port.commitCommandWithinWrite(command, [], { ...acceptedReply(command), status: 'rejected',
        error: { code: 'interaction_response_invalid', message: 'The response does not match the current interaction.' } });
    }
    const messageId = port.nextId('message');
    const events: NewSessionEvent[] = [continuing ? {
      type: 'input.queued', sessionId: port.sessionId, runId: command.runId,
      payload: { commandId: command.commandId, messageId, text: response, interactionId: interaction.interactionId },
    } : {
      type: 'input.accepted', sessionId: port.sessionId,
      payload: { commandId: command.commandId, messageId, text: response },
    }, {
      type: 'interaction.resolved', sessionId: port.sessionId, runId: command.runId,
      payload: { interactionId: interaction.interactionId, commandId: command.commandId, response },
    }];
    if (!continuing) events.push({ type: 'message.committed', sessionId: port.sessionId, runId: command.runId,
      payload: { messageId, role: 'user', content: response } });
    // A reply never answers an outstanding Plan/permission or another blocking question.
    resume = run.status === 'waiting' && run.waitingReason === 'userInput'
      && !snapshot.state.interactions.some(item => item !== interaction && item.runId === run.runId
        && item.status === 'pending' && item.mode !== 'continue');
    return port.commitCommandWithinWrite(command, events, acceptedReply(command));
  });
  if (resume) {
    // The waiting fact may be visible just before the owned Loop task returns.
    // Join that task; never start a second Loop beside it.
    if (port.active) await port.active.task;
    port.startLoop({ type: 'resume', runId: command.runId });
  }
  return reply;
}

export async function handleApproval(
  port: DecisionPort,
  command: Extract<ConversationCommand, { type: 'approval.respond' }>,
): Promise<CommandReply> {
  const snapshot = await port.loadSnapshot();
  const approval = snapshot.state.pendingApprovals.find(item => item.approvalId === command.approvalId);
  if (
    !approval
    || approval.approvalId !== command.approvalId
    || approval.callId !== command.callId
    || approval.runId !== command.runId
    || snapshot.state.run?.runId !== command.runId
    || !['running', 'waiting'].includes(snapshot.state.run.status)
  ) {
    return await port.recordRejection(
      command,
      'approval_not_pending',
      'The effect decision is closed or belongs to another run.',
    );
  }
  if (command.authorizationScope && (command.decision !== 'allow' || !(approval.preview.authorizationScopes ?? [approval.preview.authorizationScope]).includes(command.authorizationScope))) {
    return await port.recordRejection(command, 'approval_scope_invalid', 'This action does not offer the requested authorization scope.');
  }
  const reply = await port.commitCommand(
    command,
    [{
      type: 'approval.resolved',
      sessionId: port.sessionId,
      runId: command.runId,
      callId: command.callId,
      payload: {
        approvalId: command.approvalId,
        commandId: command.commandId,
        decision: command.decision,
        source: 'user',
        authorityId: port.nextId('authority'),
        ...(command.authorizationScope ? { authorizationScope: command.authorizationScope } : {}),
      },
    }],
    acceptedReply(command),
  );
  if (!port.active) port.startLoop({ type: 'resume', runId: command.runId });
  return reply;
}

export async function handlePlan(
  port: DecisionPort,
  command: Extract<ConversationCommand, { type: 'plan.respond' }>,
): Promise<CommandReply> {
  const snapshot = await port.loadSnapshot();
  const plan = snapshot.state.pendingPlan;
  const mode = snapshot.state.publishedPermissions?.['agent.permissions.workspaceMutation']
    ?? snapshot.state.permissionOverrides['agent.permissions.workspaceMutation']
    ?? snapshot.state.runRuntimeSnapshots[command.runId]?.permissions['agent.permissions.workspaceMutation'];
  const manualTakeover = mode === 'plan' && plan?.review?.status === 'reviewing'
    && snapshot.state.run?.status === 'running' && port.active?.runId === command.runId;
  if (
    !plan
    || plan.planId !== command.planId
    || plan.revision !== command.revision
    || plan.runId !== command.runId
    || snapshot.state.run?.runId !== command.runId
    || !manualTakeover && (snapshot.state.run.status !== 'waiting' || snapshot.state.run.waitingReason !== 'plan')
  ) {
    return await port.recordRejection(
      command,
      'plan_not_pending',
      'The plan is closed, has changed or belongs to another run.',
    );
  }
  if (command.response.kind === 'confirm' && plan.workspaceRequests?.some(request =>
    !snapshot.state.workspaceBindings.some(binding => binding.workspaceId === request.workspaceId))) {
    return port.recordRejection(command, 'plan_workspace_binding_required', 'Confirm adding the listed directories to the workspace first.');
  }
  if (command.response.kind === 'requestRevision' && !command.response.text.trim()) {
    return await port.recordRejection(
      command,
      'plan_response_invalid',
      'Plan revision notes cannot be empty.',
    );
  }

  const events: NewSessionEvent[] = [];
  if (command.response.kind === 'confirm') {
    events.push(...confirmationFacts(snapshot.state, plan, command.commandId, 'user', port.nextId));
  } else if (command.response.kind === 'requestRevision') {
    const messageId = port.nextId('message');
    events.push({
      type: 'input.accepted',
      sessionId: port.sessionId,
      payload: { commandId: command.commandId, messageId, text: command.response.text },
    });
    events.push({
      type: 'plan.revision.requested',
      sessionId: port.sessionId,
      runId: command.runId,
      callId: plan.callId,
      payload: {
        planId: plan.planId,
        revision: plan.revision,
        commandId: command.commandId,
        text: command.response.text,
      },
    });
    events.push({
      type: 'message.committed',
      sessionId: port.sessionId,
      runId: command.runId,
      payload: { messageId, role: 'user', content: command.response.text },
    });
  } else {
    events.push({
      type: 'plan.cancelled',
      sessionId: port.sessionId,
      runId: command.runId,
      callId: plan.callId,
      payload: {
        planId: plan.planId,
        revision: plan.revision,
        commandId: command.commandId,
      },
    });
  }
  const reply = await port.commitCommand(command, events, acceptedReply(command));
  if (command.response.kind === 'cancel') {
    if (port.active?.runId === command.runId) {
      port.active.controller.abort('user_cancelled_plan');
      await port.active.task;
    } else {
      await port.runLoop({ type: 'cancel', runId: command.runId });
    }
  } else if (!manualTakeover) {
    if (port.active) await port.active.task;
    port.startLoop({ type: 'resume', runId: command.runId });
  }
  return reply;
}
