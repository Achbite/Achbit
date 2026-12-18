import type { WorkspaceBindingDisplay } from '@achbit/protocol';
import { setTimeout as delay } from 'node:timers/promises';
import { CONVERSATION_COMMAND_VERSION, isLlmReasoningEffort } from '@achbit/protocol';
import type { ConversationCommand, FilesystemReference, JsonObject, CommandReply } from '@achbit/protocol';
import { RemoteRejection } from './ports/transport.js';
import type { HttpAgentHostPort } from './httpPorts.js';
import { actionableProjectMessage, senderAwaitsProjectReply } from './projectMailbox.js';

function continuationText(recovery: JsonObject): string {
  const delivery = recovery.delivery as JsonObject | undefined;
  const ref = delivery?.resultRef as JsonObject | undefined;
  if (!delivery || typeof delivery.text !== 'string' || typeof recovery.replyTo !== 'string'
    || typeof recovery.previousRunId !== 'string' || typeof recovery.checkpoint !== 'string') throw new Error('invalid_project_continuation');
  if (recovery.pendingInputs !== undefined) {
    const inputs = recovery.pendingInputs;
    if (!Array.isArray(inputs) || !inputs.length || !inputs.every(input => input && typeof input === 'object' && !Array.isArray(input)
      && actionableProjectMessage(input.type, senderAwaitsProjectReply(input)) && typeof input.messageId === 'string' && typeof input.text === 'string')
      || typeof delivery.deliveryId !== 'string' || !delivery.deliveryId || !inputs.some(input => (input as JsonObject).deliveryId === delivery.deliveryId && (input as JsonObject).messageId === delivery.messageId))
      throw new Error('invalid_project_continuation');
    return [
      'Continue coordinating the existing task after the Host restart. These member messages arrived while the result was outstanding. Handle them and keep the original dependency pending until its answer arrives.',
      JSON.stringify({checkpoint:recovery.checkpoint, replyTo:recovery.replyTo, messages:inputs.map(input => {
        const delivery = input as JsonObject;
        const {type, text, messageId, deliveryMode, reviewStatus} = delivery;
        return {type, text, messageId, deliveryMode, reviewStatus, ...(type === 'question' ? {replyWith:{action:'projectSend',to:[],type:'answer',replyTo:messageId}}
          : senderAwaitsProjectReply(delivery) ? {replyWith:{replyTo:messageId}} : {})};
      })}),
    ].join('\n');
  }
  if (delivery.replyTo !== recovery.replyTo && ref?.taskId !== recovery.replyTo && ref?.attemptId !== recovery.replyTo)
    throw new Error('invalid_project_continuation');
  return [
    'The Host restarted while you were waiting for a specific reply. Continue the same project task from its preserved conversation.',
    'Use the reply below as evidence. The earlier dispatch and question were delivered. Do not send them again.',
    JSON.stringify({ previousRunId: recovery.previousRunId, checkpoint: recovery.checkpoint, replyTo: recovery.replyTo, from: delivery.from, answer: delivery.text }),
  ].join('\n');
}

type Submit = (command: Extract<ConversationCommand, { type: 'message.submit' }>, runId: string, dutyReadOnly: boolean, requiresPlanner: boolean, projectOpinion: boolean, workspaceBindings?: readonly WorkspaceBindingDisplay[], classicWorker?: boolean) => Promise<CommandReply>;

/** One dispatcher per Session service. A lease covers admission only. Independent runs overlap. */
export async function runProjectWorker(host: HttpAgentHostPort, submit: Submit, cancel: (cmd: ConversationCommand) => Promise<CommandReply>, recover: (sessionId: string, runId: string) => Promise<void>, signal: AbortSignal) {
  let retryMs = 250;
  let nextRecoveryAt = 0;
  while (!signal.aborted) {
    try {
      if (Date.now() >= nextRecoveryAt) {
        let retryRecovery = false;
        const { runs } = await host.collaboration('native.recover', {}, signal);
        if (!Array.isArray(runs)) throw new Error('invalid_recovery_manifest');
        for (const entry of runs) {
          signal.throwIfAborted();
          const item = entry as JsonObject | null;
          if (!item || typeof item.sessionId !== 'string' || typeof item.runId !== 'string') throw new Error('invalid_recovery_identity');
          try {
            await recover(item.sessionId, item.runId);
          } catch (error) {
            if (signal.aborted) throw error;
            retryRecovery = true;
            process.stderr.write(`Project recovery ${item.sessionId}/${item.runId}: ${error instanceof Error ? error.message : String(error)}\n`);
          }
        }
        nextRecoveryAt = retryRecovery ? Date.now() + 10000 : Infinity;
      }
      const { job, cancel: cancellation } = await host.collaboration('native.next', { waitMs: 25000 }, signal);
      if (cancellation && typeof cancellation === 'object' && !Array.isArray(cancellation)) {
        const { attemptId, sessionId, runId } = cancellation as JsonObject;
        if (typeof attemptId !== 'string' || typeof sessionId !== 'string' || typeof runId !== 'string') throw new Error('invalid_cancel_claim');
        const reply = await cancel({ schemaVersion: CONVERSATION_COMMAND_VERSION, type: 'run.cancel', commandId: 'cancel-'+attemptId, sessionId, runId });
        if (reply.error) throw new Error(reply.error.message);
        continue;
      }
      if (!job) continue;
      if (typeof job !== 'object' || Array.isArray(job)) throw new Error('invalid_native_claim');
      const { projectId, memberId, taskId, attemptId, title, runId, profileId, effort } = job as JsonObject;
      if (typeof projectId !== 'string' || typeof memberId !== 'string' || typeof taskId !== 'string'
        || typeof attemptId !== 'string' || typeof title !== 'string' || typeof runId !== 'string') throw new Error('invalid_native_claim');
      const address = { projectId, memberId, taskId, attemptId };
      let sessionId: string;
      try {
        ({ sessionId } = await host.json<{ sessionId: string }>('/api/local-agent/collaboration/session',
          { method: 'POST', signal, body: JSON.stringify(address) }));
      } catch (error) {
        // A profile refusal precedes submission. A lost reply may hide a committed session.
        if (!(error instanceof RemoteRejection) || !['llm_profile_unavailable', 'llm_profile_store_invalid'].includes(error.code)) throw error;
        await host.collaboration('native.fail', { ...address, result: `${error.code}: ${error.message}` }, signal);
        continue;
      }
      if (typeof sessionId !== 'string') throw new Error('invalid_project_session');
      await host.collaboration('native.bind', { ...address, sessionId, runId }, signal);
      const recovery = (job as JsonObject).recovery;
      const checkpoint = recovery && typeof recovery === 'object' && !Array.isArray(recovery) ? recovery as JsonObject : undefined;
      const text = checkpoint ? continuationText(checkpoint) : title;
      const references = (job as JsonObject).filesystemReferences as FilesystemReference[] | undefined;
      const rawBindings = (job as JsonObject).workspaceBindings;
      if (rawBindings !== undefined && (!Array.isArray(rawBindings) || rawBindings.some(binding =>
        !binding || typeof binding !== 'object' || Array.isArray(binding) ||
        typeof binding.workspaceId !== 'string' || typeof binding.displayName !== 'string'))) {
        throw new Error('invalid_attempt_workspace_bindings');
      }
      const reply = await submit({
        schemaVersion: CONVERSATION_COMMAND_VERSION, type: 'message.submit', commandId: attemptId, sessionId, text,
        ...(references?.length ? {filesystemReferences:references} : {}),        ...(typeof profileId === 'string' ? { profileId } : {}),
        ...(isLlmReasoningEffort(effort) ? { reasoningEffortOverride: effort } : {}),
      }, runId, (job as JsonObject).dutyReadOnly === true, checkpoint?.planner === true || (job as JsonObject).requiresPlanner === true, (job as JsonObject).projectOpinion === true, rawBindings as WorkspaceBindingDisplay[] | undefined, (job as JsonObject).classicWorker === true);
      if (reply.error || reply.status === 'rejected') {
        await host.collaboration('native.fail', { ...address, result: reply.error?.message ?? 'Project task rejected.' }, signal);
      }
      retryMs = 250;
    } catch (error) {
      if (signal.aborted) break;
      // An uncertain submit is retried by its durable command identity after the claim expires.
      process.stderr.write(`Project dispatcher: ${error instanceof Error ? error.message : String(error)}\n`);
      await delay(retryMs, undefined, { signal }).catch(() => undefined);
      retryMs = Math.min(10000, retryMs * 2);
    }
  }
}
