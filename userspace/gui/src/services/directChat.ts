import type { CollaborationRegistration } from '@achbit/protocol';
import { getKernelApiBase } from './hostTarget';
import { request } from './localAgentApi';
import {
  isArrayOf, isExactRecord, isIdentifier, isNonEmptyText, isPositiveNaturalNumber, isRecord, isStringChoice,
} from './local-agent/shape';

export interface DirectChatSession {
  sessionId: string;
  projectId: string;
  detached: boolean;
  registrationId: string;
  registrationRevision: number;
  memberId: string;
  name: string;
  title: string;
}

const statuses = ['running', 'stopping', 'completed', 'cancelled', 'failed', 'unknown'] as const;
export interface DirectChatReceipt {
  sessionId: string;
  turnId: string;
  status: typeof statuses[number];
}

export interface DirectChatTurn extends Omit<DirectChatReceipt, 'sessionId'> {
  requestId: string;
  text: string;
  answer: string | null;
  error: string | null;
  released: boolean | null;
}

export interface DirectChatHistory extends DirectChatSession {
  hasEarlier: boolean;
  turns: DirectChatTurn[];
}

type Create = {
  projectId: string;
  registrationId: string;
  requestId: string;
  nativeSandbox: 'none';
  title?: string;
};
type Send = { sessionId: string; requestId: string; text: string };
type Stop = { sessionId: string; requestId: string; turnId: string };
type TurnCommand = (Send & { action: 'direct.send' }) | (Stop & { action: 'direct.stop' });
type DirectCommand =
  | TurnCommand
  | (Create & { action: 'direct.create' })
  | { action: 'direct.read'; projectId: string }
  | { action: 'direct.read'; detached: true }
  | { action: 'direct.read'; sessionId: string; beforeTurnId?: string };

export function isDirectChatRegistration(entry: CollaborationRegistration): boolean {
  return entry.directChatAvailable === true;
}

function isSession(value: unknown): value is DirectChatSession {
  return isRecord(value) && isIdentifier(value.sessionId) && isIdentifier(value.projectId) && typeof value.detached === 'boolean'
    && isIdentifier(value.registrationId) && isPositiveNaturalNumber(value.registrationRevision)
    && isIdentifier(value.memberId) && isNonEmptyText(value.name) && isNonEmptyText(value.title);
}

function isTurn(value: unknown): value is DirectChatTurn {
  return isRecord(value) && isIdentifier(value.turnId) && isIdentifier(value.requestId)
    && isNonEmptyText(value.text) && isStringChoice(value.status, statuses)
    && (value.answer === null || typeof value.answer === 'string')
    && (value.error === null || typeof value.error === 'string')
    && (value.released === null || typeof value.released === 'boolean');
}

function post<T>(command: DirectCommand, signal?: AbortSignal) {
  return request<T>(getKernelApiBase() + '/conversation/collaboration', {
    method: 'POST', body: JSON.stringify(command), signal,
  });
}

async function turnReceipt(command: TurnCommand, signal?: AbortSignal) {
  const receipt = await post<DirectChatReceipt>(command, signal);
  if (receipt.sessionId !== command.sessionId || !isIdentifier(receipt.turnId)
    || (command.action === 'direct.stop' && receipt.turnId !== command.turnId) || !isStringChoice(receipt.status, statuses)) {
    throw new Error('direct_chat_receipt_invalid');
  }
  return receipt;
}

export const directChat = {
  async list(projectId: string, signal?: AbortSignal) {
    if (!isIdentifier(projectId)) throw new Error('direct_chat_project_invalid');
    const result = await post<{ sessions: DirectChatSession[] }>({ action: 'direct.read', projectId }, signal);
    if (!isArrayOf(result.sessions, isSession) || result.sessions.some(item => item.detached || item.projectId !== projectId)) {
      throw new Error('direct_chat_list_invalid');
    }
    return result.sessions;
  },

  async detached(signal?: AbortSignal) {
    const result = await post<{ sessions: DirectChatSession[] }>({ action: 'direct.read', detached: true }, signal);
    if (!isArrayOf(result.sessions, isSession) || result.sessions.some(item => !item.detached)) {
      throw new Error('direct_chat_list_invalid');
    }
    return result.sessions;
  },

  async read(sessionId: string, signal?: AbortSignal, beforeTurnId?: string) {
    if (!isIdentifier(sessionId) || (beforeTurnId !== undefined && !isIdentifier(beforeTurnId))) {
      throw new Error('direct_chat_cursor_invalid');
    }
    const page = await post<DirectChatHistory>({ action: 'direct.read', sessionId, beforeTurnId }, signal);
    if (!isSession(page) || page.sessionId !== sessionId || typeof page.hasEarlier !== 'boolean'
      || !isArrayOf(page.turns, isTurn) || (page.hasEarlier && page.turns.length === 0)) {
      throw new Error('direct_chat_history_invalid');
    }
    const ids = new Set(page.turns.map(turn => turn.turnId));
    if (ids.size !== page.turns.length || (beforeTurnId !== undefined && ids.has(beforeTurnId))) {
      throw new Error('direct_chat_cursor_invalid');
    }
    return page;
  },

  async create(input: Create, signal?: AbortSignal) {
    if (!isExactRecord(input, ['projectId', 'registrationId', 'requestId', 'nativeSandbox'], ['title'])
      || input.nativeSandbox !== 'none' || !isIdentifier(input.projectId) || !isIdentifier(input.registrationId)
      || !isIdentifier(input.requestId) || (input.title !== undefined && !isNonEmptyText(input.title))) {
      throw new Error('direct_chat_create_invalid');
    }
    const { projectId, registrationId } = input;
    const result = await post<DirectChatSession>({ ...input, action: 'direct.create' }, signal);
    if (!isSession(result) || result.projectId !== projectId || result.registrationId !== registrationId) {
      throw new Error('direct_chat_session_invalid');
    }
    return result;
  },

  async send(input: Send, signal?: AbortSignal) {
    if (!isExactRecord(input, ['sessionId', 'requestId', 'text']) || !isIdentifier(input.sessionId)
      || !isIdentifier(input.requestId) || !isNonEmptyText(input.text)) throw new Error('direct_chat_send_invalid');
    return turnReceipt({ ...input, action: 'direct.send' }, signal);
  },

  async stop(input: Stop, signal?: AbortSignal) {
    if (!isExactRecord(input, ['sessionId', 'requestId', 'turnId']) || !isIdentifier(input.sessionId)
      || !isIdentifier(input.requestId) || !isIdentifier(input.turnId)) throw new Error('direct_chat_stop_invalid');
    return turnReceipt({ ...input, action: 'direct.stop' }, signal);
  },
};
