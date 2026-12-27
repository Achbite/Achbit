import { CONVERSATION_COMMAND_VERSION, COMMAND_REPLY_VERSION } from './versions.js';
import type { WorkspaceBindingDisplay, FilesystemReference, PluginSelectionInput, GuidanceReference } from './catalog.js';
import type { AgentSettings } from './agents.js';
import type { UserSettings } from '../userSettings.js';
import type { SessionModelSettings } from './projections.js';
import type { LlmReasoningEffort } from '../llm.js';
import type { ShellAuthorizationScope } from '../permissions.js';
import type { LocalAgentError } from './diagnostics.js';


export type PlanOperationName =
  | 'fs.write'
  | 'fs.edit'
  | 'document.render'
  | 'browser.capture'
  | 'fs.delete'
  | 'bash'
  | 'powershell';

export type PlanOperation =
  | {
      workspaceId: string;
      operation: Exclude<PlanOperationName, 'fs.delete' | 'bash' | 'powershell'>;
      target: string;
      /** Omitted/file covers this file; directoryTree covers files beneath this directory. */
      targetKind?: 'file' | 'directoryTree';
    }
  | {
      workspaceId: string;
      operation: 'fs.delete';
      target: string;
      targetKind: 'file' | 'directoryTree';
    }
  | {
      workspaceId: string;
      operation: 'bash' | 'powershell';
      /** Representative project entrypoint, for review; Kernel applies configured Shell permissions. */
      command?: string;
      /** Source paths and output directories this operation may modify. */
      writablePaths: Array<{ path: string; kind: 'file' | 'directory' }>;
      terminal?: { stdin: string };
    };

export interface ExecutionPlanStep {
  stepId: string;
  /** Inline Markdown for display; stepId remains the task identity. */
  title: string;
  details: string;
  verification?: string[];
}

export interface PlanWorkspaceRequest {
  workspaceId: string;
  rootPath: string;
}

export interface ExecutionPlan {
  /** Kernel-resolved directories requiring explicit workspace inclusion. */
  workspaceRequests?: PlanWorkspaceRequest[];
  planId: string;
  revision: number;
  /** Inline Markdown, never an execution or authorization input. */
  title: string;
  summary: string;
  steps: ExecutionPlanStep[];
  mutationManifest: PlanOperation[];
}

export type PlanResponse =
  | { kind: 'confirm' }
  | { kind: 'requestRevision'; text: string }
  | { kind: 'cancel' };

export type MessageFeedback = 'up' | 'down';

export interface HostWindowBinding { hostInstanceId: string; windowLabel: string }

/** Full restores the creation recipe; minimal narrows it without granting permissions. */
export type CollaborationRole = 'standard' | 'planner';
export type SessionMode = 'minimal' | 'full';

export type ConversationCommand =
  | { schemaVersion: typeof CONVERSATION_COMMAND_VERSION; type: 'session.collaboration.set'; commandId: string; sessionId: string; role: CollaborationRole }
  | { schemaVersion: typeof CONVERSATION_COMMAND_VERSION; type: 'session.mode.set'; commandId: string; sessionId: string; mode: SessionMode }
  | { schemaVersion: typeof CONVERSATION_COMMAND_VERSION; type: 'session.workspaces.set'; commandId: string; sessionId: string; workspaceBindings: WorkspaceBindingDisplay[] }
  | { schemaVersion: typeof CONVERSATION_COMMAND_VERSION; type: 'session.subagent-settings.set'; commandId: string; sessionId: string; settings: AgentSettings }
  | { schemaVersion: typeof CONVERSATION_COMMAND_VERSION; type: 'run.reassess'; commandId: string; sessionId: string; runId: string }
  | { schemaVersion: typeof CONVERSATION_COMMAND_VERSION; type: 'provider.continue'; commandId: string; sessionId: string; runId: string }
  | { schemaVersion: typeof CONVERSATION_COMMAND_VERSION; type: 'run.host.rebind'; commandId: string; sessionId: string; runId: string; expectedHostBinding: HostWindowBinding; hostBinding: HostWindowBinding }
  | { schemaVersion: typeof CONVERSATION_COMMAND_VERSION; type: 'session.permissions.set'; commandId: string; sessionId: string; patches: UserSettings }
  | { schemaVersion: typeof CONVERSATION_COMMAND_VERSION; type: 'approval.revoke'; commandId: string; sessionId: string; runId: string; authorityId: string }
  | {
      schemaVersion: typeof CONVERSATION_COMMAND_VERSION;
      type: 'session.model-settings.set';
      rememberAsDefault?: boolean;
      commandId: string;
      sessionId: string;
      settings: SessionModelSettings;
    }
  | {
      schemaVersion: typeof CONVERSATION_COMMAND_VERSION;
      type: 'session.directory-index.attach';
      commandId: string;
      sessionId: string;
      workspaceBinding: WorkspaceBindingDisplay;
    }
  | {
      schemaVersion: typeof CONVERSATION_COMMAND_VERSION;
      type: 'session.directory-index.detach';
      commandId: string;
      sessionId: string;
      workspaceId: string;
    }
  | {
      schemaVersion: typeof CONVERSATION_COMMAND_VERSION;
      type: 'message.submit';
      planMode?: 'manual';
      commandId: string;
      sessionId: string;
      runId?: string;
      text: string;
      filesystemReferences?: FilesystemReference[];
      profileId?: string;
      reasoningEffortOverride?: LlmReasoningEffort | null;
      pluginSelections?: PluginSelectionInput[];
      guidanceReferences?: GuidanceReference[];
      hostBinding?: { hostInstanceId: string; windowLabel: string };
    }
  | {
      schemaVersion: typeof CONVERSATION_COMMAND_VERSION;
      type: 'context.focus';
      commandId: string;
      sessionId: string;
      task: string;
      filesystemReferences?: FilesystemReference[];
      profileId?: string;
      reasoningEffortOverride?: LlmReasoningEffort | null;
      pluginSelections?: PluginSelectionInput[];
      guidanceReferences?: GuidanceReference[];
      hostBinding?: { hostInstanceId: string; windowLabel: string };
    }
  | {
      schemaVersion: typeof CONVERSATION_COMMAND_VERSION;
      type: 'message.edit';
      commandId: string;
      sessionId: string;
      messageId: string;
      expectedRevision: number;
      text: string;
      hostBinding?: { hostInstanceId: string; windowLabel: string };
    }
  | {
      schemaVersion: typeof CONVERSATION_COMMAND_VERSION;
      type: 'message.feedback.set';
      commandId: string;
      sessionId: string;
      messageId: string;
      feedback: MessageFeedback | null;
    }
  | {
      schemaVersion: typeof CONVERSATION_COMMAND_VERSION;
      type: 'tool.cancel';
      commandId: string;
      sessionId: string;
      runId: string;
      callId: string;
    }
  | {
      schemaVersion: typeof CONVERSATION_COMMAND_VERSION;
      type: 'run.cancel';
      commandId: string;
      sessionId: string;
      runId: string;
    }
  | {
      schemaVersion: typeof CONVERSATION_COMMAND_VERSION;
      type: 'interaction.respond';
      commandId: string;
      sessionId: string;
      runId: string;
      interactionId: string;
      response: string;
    }
  | {
      schemaVersion: typeof CONVERSATION_COMMAND_VERSION;
      type: 'approval.respond';
      commandId: string;
      sessionId: string;
      runId: string;
      callId: string;
      approvalId: string;
      decision: 'allow' | 'deny';
      authorizationScope?: ShellAuthorizationScope;
    }
  | {
      schemaVersion: typeof CONVERSATION_COMMAND_VERSION;
      type: 'plan.respond';
      commandId: string;
      sessionId: string;
      runId: string;
      planId: string;
      revision: number;
      response: PlanResponse;
    };

export interface CommandReply {
  schemaVersion: typeof COMMAND_REPLY_VERSION;
  commandId: string;
  sessionId: string;
  status: 'accepted' | 'replayed' | 'rejected';
  revision: number;
  error?: LocalAgentError;
}
