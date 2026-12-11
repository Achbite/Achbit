import { createContext } from 'react';
import { CONVERSATION_COMMAND_VERSION, type ConversationSessionSummary } from '@achbit/protocol';
import { ConversationRequestError, createLocalAgentSession, submitLocalAgentCommand, updateConversationSession } from '../../services/localAgentApi';
import { t, type UiLanguage } from '../../i18n';

export interface AgentSetupConversationRequest {
  requestId: string;
  agentName: string;
  message: string;
}

interface AgentSetupConversations {
  start(request: AgentSetupConversationRequest): Promise<void>;
  recent: { sessionId: string; title: string }[];
  open(sessionId: string): Promise<void>;
}

export const AgentSetupConversationContext = createContext<AgentSetupConversations | null>(null);
const setupPrefix = 'session:agent-setup:';

export function agentSetupConversations(
  sessions: ConversationSessionSummary[],
  language: UiLanguage,
  open: (id: string) => Promise<boolean>,
): AgentSetupConversations {
  return {
    recent: sessions.filter(session => session.id.startsWith(setupPrefix))
      .map(session => ({ sessionId: session.id, title: session.title })),
    async open(id) { await open(id); },
    async start({ requestId, agentName, message }) {
      const sessionId = setupPrefix + requestId;
      // The Host copies the same model, reasoning and delegation defaults as a fresh main chat.
      // A lost HTTP response can be retried against the original session and journal command.
      try {
        await createLocalAgentSession({ sessionId });
      } catch (cause) {
        if (!(cause instanceof ConversationRequestError) || cause.code !== 'conversation_session_exists') throw cause;
      }
      const title = t(language, 'collaboration.setup.chatTitle', { name: agentName });
      await updateConversationSession(sessionId, { title: Array.from(title).slice(0, 120).join('') });
      const reply = await submitLocalAgentCommand({ schemaVersion: CONVERSATION_COMMAND_VERSION,
        type: 'message.submit', sessionId, commandId: 'command:agent-setup:' + requestId, text: message });
      if (reply.status === 'rejected') throw new Error(reply.error?.message ?? reply.error?.code ?? 'conversation_command_rejected');
      await open(sessionId);
    },
  };
}
