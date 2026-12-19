import type { LoopSnapshot, LoopCommand } from '../loop.js';
import type { ConversationCommand, CommandReply, NewSessionEvent, SessionMode } from '@achbit/protocol';
import type { AgentComposition } from '../plugins.js';

export type RunInput = Extract<ConversationCommand, { type: 'message.submit' | 'context.focus' }>;

export interface ActiveRun {
  runId: string;
  controller: AbortController;
  task: Promise<void>;
}

export interface AgentAssignmentStart {
  taskId: string;
  beforeRunStart(runId: string): Promise<void>;
}

export interface CommandPort {
  readonly sessionId: string;
  loadSnapshot(): Promise<LoopSnapshot>;
  recordRejection(command: ConversationCommand, code: string, message: string): Promise<CommandReply>;
  commitCommand(command: ConversationCommand, events: readonly NewSessionEvent[],
    reply: Omit<CommandReply, 'revision'>): Promise<CommandReply>;
}

export interface RunCommandPort extends CommandPort {
  readonly active?: ActiveRun;
  nextId(kind: string): string;
  startLoop(command: LoopCommand): void;
  withWrite<T>(operation: () => Promise<T>): Promise<T>;
  commitCommandWithinWrite: CommandPort['commitCommand'];
}

export interface DecisionPort extends RunCommandPort {
  runLoop(command: LoopCommand): Promise<void>;
  planAdmission: AgentComposition['kernel']['planAdmission'];
  appendEvents(events: readonly NewSessionEvent[], current: LoopSnapshot): Promise<void>;
}

export interface RunInputPort extends RunCommandPort {
  readonly agentsEnabled: boolean;
  readonly profileId?: string;
  configureMode(mode: SessionMode): Promise<void>;
  prepareRun: AgentComposition['runPreparation']['prepare'];
  releaseRun: AgentComposition['runPreparation']['release'];
  failAdmission(runId: string, error: unknown): Promise<never>;
}
