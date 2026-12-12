import { createContext } from 'react';
import { CONVERSATION_COMMAND_VERSION, type ConversationSessionSummary } from '@achbit/protocol';
import { ConversationRequestError, createLocalAgentSession, submitLocalAgentCommand, updateConversationSession, uploadConversationPastedText } from '../../services/localAgentApi';
import { t, type UiLanguage } from '../../i18n';

export type AgentSetupConversationRequest = {
  requestId: string;
  message: string;
} & ({ agentName: string } | { pluginId: string; snapshot?: string; snapshotLanguage?: UiLanguage });

interface AgentSetupConversations {
  start(request: AgentSetupConversationRequest, onAccepted?: () => void): Promise<void>;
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
    async start(request, onAccepted) {
      const { requestId, message } = request;
      const purpose = 'pluginId' in request ? 'plugin-adaptation' : 'agent-setup';
      const sessionId = `session:${purpose}:${requestId}`;
      // The Host copies the same model, reasoning and delegation defaults as a fresh main chat.
      // A lost HTTP response can be retried against the original session and journal command.
      try {
        await createLocalAgentSession({ sessionId });
      } catch (cause) {
        if (!(cause instanceof ConversationRequestError) || cause.code !== 'conversation_session_exists') throw cause;
      }
      const title = 'pluginId' in request
        ? t(language, 'settings.plugins.market.chatTitle', { name: request.pluginId })
        : t(language, 'collaboration.setup.chatTitle', { name: request.agentName });
      await updateConversationSession(sessionId, { title: Array.from(title).slice(0, 120).join('') });
      // Retry with the same input identity, distinct from the command ID used for long messages.
      let source;
      if ('pluginId' in request && request.snapshot !== undefined) {
        // The Host derives the attachment label from the first line of pasted text.
        const name = t(request.snapshotLanguage ?? language, 'settings.plugins.market.snapshotName', { id: request.pluginId.slice(0, 56) });
        source = await uploadConversationPastedText(sessionId, 'input:plugin-source:' + requestId, name + '\n' + request.snapshot);
      }
      const reply = await submitLocalAgentCommand({ schemaVersion: CONVERSATION_COMMAND_VERSION,
        type: 'message.submit', sessionId, commandId: `command:${purpose}:${requestId}`, text: message,
        ...(source && { filesystemReferences: [source] }) });
      if (reply.status === 'rejected') throw new Error(reply.error?.message ?? reply.error?.code ?? 'conversation_command_rejected');
      // Settings navigation checks for unsaved changes synchronously before leaving.
      onAccepted?.();
      await open(sessionId);
    },
  };
}
