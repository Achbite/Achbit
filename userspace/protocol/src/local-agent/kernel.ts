import type { PlanOperation, PlanWorkspaceRequest } from './commands.js';
import { type JsonObject, KERNEL_REQUEST_VERSION, KERNEL_REPLY_VERSION } from './versions.js';
import type { ShellAuthorizationScope } from '../permissions.js';
import type { LocalAgentError } from './diagnostics.js';
import type { EffectPreview } from './authority.js';
import type { ToolOutputProjection } from './projections.js';


export interface PlanAuthority {
  authorityId: string;
  planId: string;
  revision: number;
  decisionId: string;
  sessionId: string;
  runId: string;
  workspaceId: string;
  coveredOperations: PlanOperation[];
}

export interface PreparedEffectProjection {
  callId: string;
  attemptId: string;
  sessionId: string;
  runId: string;
  extensionGenerationRef: string;
  kernelCatalogSnapshotRef: string;
  toolBindingRef: string;
  contributionRef: string;
  providerRef: string;
  origin: 'coreBuiltin' | 'extension';
  pluginInstanceRef?: string;
  toolName: string;
  workspaceId?: string;
  processWorkspaceMode?: 'read' | 'write';
  processExecutionScope?: 'workspace' | 'host';
  operation: string;
  logicalTargets: string[];
  canonicalInvocation: {
    toolName: string;
    arguments: JsonObject;
  };
}

export interface ToolExecutionRequest {
  schemaVersion: typeof KERNEL_REQUEST_VERSION;
  type: 'tool.execute';
  requestId: string;
  sessionId: string;
  runId: string;
  extensionGenerationRef: string;
  kernelCatalogSnapshotRef: string;
  toolBindingRef: string;
  callId: string;
  attemptId: string;
  toolName: string;
  input: JsonObject;
  workspaceBindings: string[];
  planAuthorities?: PlanAuthority[];
  /** Scheduling hint only. Kernel checks batch membership and admits this attempt independently. */
  sameBatchReadOf?: string;
  nonWorkspaceAuthority?: {
    authorityId: string;
    decision: 'allow' | 'deny';
  };
}

export type WorkspaceAuthorityDecision =
  | { decision: 'allow'; source: 'workspaceBinding'; workspaceId: string }
  | {
      decision: 'allow';
      source: 'plan';
      workspaceId: string;
      authorityId: string;
      planId: string;
      revision: number;
      decisionId: string;
      writablePaths?: Array<{ path: string; kind: 'file' | 'directory' }>;
    }
  | {
      decision: 'allow';
      source: 'userSetting';
      authorityId: string;
      workspaceId: string;
    };

export type NonWorkspaceAuthorityDecision =
  | { decision: 'allow'; source: 'user' | 'agent' | 'userSetting'; authorityId: string; authorizationScope?: 'sessionBrowser' | ShellAuthorizationScope }
  | { decision: 'deny'; source: 'user'; authorityId: string }
  | { decision: 'deny'; source: 'kernel' | 'userSetting'; reason: string };

export type AuthorityDecision =
  | { decision: 'allow'; source: 'localRead' }
  | WorkspaceAuthorityDecision
  | NonWorkspaceAuthorityDecision
  | {
      decision: 'allow' | 'deny';
      source: 'composite';
      workspaceAuthority: WorkspaceAuthorityDecision;
      externalAuthority: NonWorkspaceAuthorityDecision;
    };

interface ToolExecutionRecordBase {
  /** Measured by the Kernel execution owner; absent spans are not zero. */
  timing?: {
    owner: 'kernel';
    source: 'sessionRun';
    clockDomain: string;
    acceptToResultUs: number;
    executor: {
      coverage: 'measured' | 'notApplicable';
      phase?: 'executor';
      clockDomain?: string;
      threadId?: string;
      startedAt?: string;
      completedAt?: string;
      startOffsetUs?: number;
      endOffsetUs?: number;
      durationUs?: number;
    };
    resultStore: { coverage: 'notMeasured' };
  };
  recordId: string;
  sessionId: string;
  runId: string;
  extensionGenerationRef: string;
  kernelCatalogSnapshotRef: string;
  toolBindingRef: string;
  callId: string;
  attemptId: string;
  toolName: string;
  input: JsonObject;
  preparedEffect: PreparedEffectProjection;
  authority: AuthorityDecision;
  startedAt: string;
  completedAt: string;
}

export type ToolExecutionRecord =
  | (ToolExecutionRecordBase & { outcome: 'completed'; output: unknown })
  | (ToolExecutionRecordBase & { outcome: 'denied'; error?: LocalAgentError })
  | (ToolExecutionRecordBase & { outcome: 'failed'; output?: unknown; error: LocalAgentError })
  | (ToolExecutionRecordBase & { outcome: 'cancelled'; output?: unknown })
  | (ToolExecutionRecordBase & { outcome: 'indeterminate'; output?: unknown; error: LocalAgentError });

/** Roles recorded by Session when a control invalidates its entire Provider batch. */
export const CONTROL_TURN_ISSUE = { source: 'control_turn_source', peer: 'control_turn_peer' } as const;

export interface ToolInputIssue {
  path: string;
  rule: string;
  message: string;
  expected?: unknown;
}

/** Kernel input rejection before effect preparation or execution; journaled by Session. */
export interface ToolInputRejection extends Omit<ToolExecutionRecordBase, 'recordId' | 'preparedEffect' | 'authority' | 'startedAt' | 'completedAt' | 'timing'> {
  rejectedAt: string;
  error: LocalAgentError & { issues: ToolInputIssue[] };
}

export type ToolExecutionReply =
  | {
      schemaVersion: typeof KERNEL_REPLY_VERSION;
      type: 'tool.execution';
      requestId: string;
      callId: string;
      status: 'inputRejected';
      rejection: ToolInputRejection;
    }
  | {
      schemaVersion: typeof KERNEL_REPLY_VERSION;
      type: 'tool.execution';
      requestId: string;
      callId: string;
      status: 'approvalRequired';
      approvalId: string;
      preview: EffectPreview;
    }
  | {
      schemaVersion: typeof KERNEL_REPLY_VERSION;
      type: 'tool.execution';
      requestId: string;
      callId: string;
      status: ToolExecutionRecord['outcome'];
      record: ToolExecutionRecord;
    };

export type ToolCancelReply =
  | {
      schemaVersion: typeof KERNEL_REPLY_VERSION;
      type: 'tool.cancelled';
      requestId: string;
      callId: string;
      attemptId: string;
      status: 'notFound';
    }
  | {
      schemaVersion: typeof KERNEL_REPLY_VERSION;
      type: 'tool.cancelled';
      requestId: string;
      callId: string;
      attemptId: string;
      status: ToolExecutionRecord['outcome'];
      record: ToolExecutionRecord;
    };

export type ToolExecutionProgress =
  | { type: 'started'; startedAt: string }
  | { type: 'output'; stream: 'stdout' | 'stderr'; offset: number; bytes: number[] };

/** Current-run execution facts published by Kernel, independent of the start receipt. */
export interface ManagedProcessSnapshot {
  /** Present on native job receipts; older journals need not have this field. */
  attemptId?: string;
  jobId: string;
  sessionId: string;
  runId: string;
  callId: string;
  revision: number;
  /** Captured canonical execution tool, including installed plugin tools. */
  toolName: string;
  command: string;
  targets: string[];
  status: 'active' | 'completed' | 'failed' | 'cancelled';
  startedAt: string;
  lastOutputAt?: string;
  completedAt?: string;
  output: ToolOutputProjection;
  result?: unknown;
  error?: LocalAgentError;
}

export interface ProcessActivityProjection {
  /** A completed main Provider request is positive receipt evidence, not model interpretation. */
  delivery?: 'running' | 'pending' | 'sent';
  host?: import('../hostShellReceipt.js').HostShellReceipt;
  sandbox?: import('../sandboxDiagnostic.js').SandboxDiagnostic;
  jobId: string;
  /** The current run is suspended on this still-active managed execution. */
  blocking?: boolean;
  command: string;
  output: ToolOutputProjection;
  result?: { exitCode: number | null; durationMs: number; timedOut: boolean };
}

/** Durable logical wait; process replacement and model requests do not renew its review. */
export interface ProcessWaitState {
  waitId: string;
  phase: 'waiting' | 'review' | 'resumed' | 'released';
  jobIds: string[];
  startedAt: number;
  reviewAt: number;
  reviewed: boolean;
  afterSequence: number;
}

export interface ProcessReadRequest {
  sessionId: string;
  runId: string;
  revisions?: Record<string, number>;
  waitMs?: number;
  cancel?: boolean;
  cancelJobId?: string;
}

export interface FileCallPreparationRequest { requests: ToolExecutionRequest[] }
export interface FileCallPreparationReply {
  calls: Array<{ callId: string; conflictsWith: string[]; rejection?: ToolInputRejection }>;
}

export interface KernelPort {
  prepareFileCalls(request: FileCallPreparationRequest): Promise<FileCallPreparationReply>;
  planAdmission(request: { sessionId: string; runId: string; mutationManifest: PlanOperation[] }): Promise<{ source: 'agent' | 'parent' | 'user' | 'review' | 'sessionWorkdir'; authorities: PlanAuthority[]; workspaceRequests?: PlanWorkspaceRequest[] }>;
  readProcesses(request: ProcessReadRequest, signal?: AbortSignal): Promise<ManagedProcessSnapshot[]>;
  execute(request: ToolExecutionRequest, onProgress?: (progress: ToolExecutionProgress) => Promise<void>): Promise<ToolExecutionReply>;
  cancel(callId: string, attemptId: string): Promise<ToolCancelReply>;
  readRecord(callId: string): Promise<ToolExecutionRecord | null>;
}
