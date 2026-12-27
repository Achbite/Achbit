import { LocalAgentHttpPort } from './transport.js';
import {
  type KernelPort, type FileCallPreparationRequest, type FileCallPreparationReply,
  type ProcessReadRequest, type ManagedProcessSnapshot, isManagedProcessSnapshot,
  type ToolExecutionRequest, type ToolExecutionProgress, type ToolExecutionReply, type ToolCancelReply,
  type ToolExecutionRecord,
} from '@achbit/protocol';
import { isRecord } from './validation.js';


export class HttpKernelPort extends LocalAgentHttpPort implements KernelPort {
  async approvalState(request: Parameters<import('../approvalRecovery.js').ApprovalStateProbe>[0]) {
    const result: unknown = await this.control('/api/local-agent/runtime/approval-state', {
      method: 'POST', body: JSON.stringify(request),
    });
    if (!isRecord(result) || (result.state !== 'live' && result.state !== 'missing'
      && result.state !== 'previous' && result.state !== 'blocked')) throw new Error('approval_state_reply_invalid');
    return result.state;
  }

  async prepareFileCalls(request: FileCallPreparationRequest): Promise<FileCallPreparationReply> {
    const value = await this.control<FileCallPreparationReply>('/api/local-agent/kernel/prepare', {
      method: 'POST', body: JSON.stringify(request),
    });
    if (!Array.isArray(value.calls) || value.calls.length !== request.requests.length
      || value.calls.some((call, index) => call.callId !== request.requests[index]?.callId
        || !Array.isArray(call.conflictsWith) || call.conflictsWith.some(id => typeof id !== 'string'))) {
      throw new Error('kernel_file_preparation_reply_invalid');
    }
    return value;
  }

  async planAdmission(request: Parameters<KernelPort['planAdmission']>[0]): ReturnType<KernelPort['planAdmission']> {
    const result = await this.json<Awaited<ReturnType<KernelPort['planAdmission']>>>('/api/local-agent/plans/admission', {
      method: 'POST', body: JSON.stringify(request),
    });
    if (!['agent', 'parent', 'user', 'review', 'sessionWorkdir'].includes(result.source) || !Array.isArray(result.authorities)
      || result.source === 'parent' && !result.authorities.length
      || (result.source === 'sessionWorkdir' || result.source === 'review') && result.authorities.length
      || result.workspaceRequests !== undefined && (result.source !== 'user' || !Array.isArray(result.workspaceRequests)
        || !result.workspaceRequests.length || result.workspaceRequests.some(request => !isRecord(request)
          || typeof request.workspaceId !== 'string' || !request.workspaceId || typeof request.rootPath !== 'string' || !request.rootPath))) throw new Error('plan_admission_invalid');
    return result;
  }
  async readProcesses(request: ProcessReadRequest, signal?: AbortSignal): Promise<ManagedProcessSnapshot[]> {
    const value: unknown = await this.control('/api/local-agent/kernel/processes', {
      method: 'POST', body: JSON.stringify(request), signal,
    }, request.waitMs);
    if (!isRecord(value) || !Array.isArray(value.jobs) || !value.jobs.every(isManagedProcessSnapshot)
      || value.jobs.some(job => job.sessionId !== request.sessionId || job.runId !== request.runId)) {
      throw new Error('managed_process_snapshot_invalid');
    }
    return value.jobs;
  }

  async execute(request: ToolExecutionRequest, onProgress?: (progress: ToolExecutionProgress) => Promise<void>): Promise<ToolExecutionReply> {
    const controller = new AbortController();
    const response = await this.postStream('/api/local-agent/kernel/execute', request, controller.signal);
    if (!response.ok || !response.headers.get('content-type')?.includes('application/x-ndjson')) {
      const envelope = await response.json() as { error?: string; message?: string };
      throw new Error(`${envelope.error ?? 'kernel_execution_http_failed'}:${envelope.message ?? response.status}`);
    }
    if (!response.body) throw new Error('kernel_execution_stream_missing');
    const reader = response.body.getReader();
    const decoder = new TextDecoder();
    let pending = '';
    try {
      while (true) {
        const { value, done } = await reader.read();
        pending += decoder.decode(value, { stream: !done });
        let newline: number;
        while ((newline = pending.indexOf('\n')) >= 0) {
          const line = pending.slice(0, newline); pending = pending.slice(newline + 1);
          if (!line.trim()) continue;
          const frame: unknown = JSON.parse(line);
          if (!isRecord(frame)) throw new Error('kernel_execution_frame_invalid');
          if (frame.type === 'error') throw new Error(`${frame.code}:${frame.message}`);
          if (frame.type === 'reply') {
            const reply = frame.reply as ToolExecutionReply;
            if (!reply || reply.callId !== request.callId || reply.requestId !== request.requestId) throw new Error('kernel_execution_reply_identity_invalid');
            return reply;
          }
          if (frame.type !== 'progress' || frame.callId !== request.callId || frame.attemptId !== request.attemptId || !isRecord(frame.progress)) {
            throw new Error('kernel_execution_progress_identity_invalid');
          }
          const progress = frame.progress;
          if (progress.type === 'started') {
            if (typeof progress.startedAt !== 'string' || !/^\d+$/u.test(progress.startedAt)) throw new Error('kernel_execution_started_invalid');
          } else if (progress.type !== 'output' || (progress.stream !== 'stdout' && progress.stream !== 'stderr')
            || !Number.isSafeInteger(progress.offset) || Number(progress.offset) < 0 || !Array.isArray(progress.bytes)
            || !progress.bytes.every((byte) => Number.isInteger(byte) && byte >= 0 && byte <= 255)) {
            throw new Error('kernel_execution_output_invalid');
          }
          await onProgress?.(progress as unknown as ToolExecutionProgress);
        }
        if (done) throw new Error('kernel_execution_reply_missing');
      }
    } finally {
      await reader.cancel().catch(() => undefined);
      reader.releaseLock();
      controller.abort();
    }
  }

  async cancel(callId: string, attemptId: string): Promise<ToolCancelReply> {
    return await this.control('/api/local-agent/kernel/cancel', {
      method: 'POST',
      body: JSON.stringify({ callId, attemptId }),
    });
  }

  async readRecord(callId: string): Promise<ToolExecutionRecord | null> {
    return await this.control(
      `/api/local-agent/kernel/records/${encodeURIComponent(callId)}`,
    );
  }
}
