import React from 'react';
import LocalAgentPanel, { type ConversationReaderLayout } from '../../components/local-agent/LocalAgentPanel';
import type { ReaderNavigation } from '../../components/local-agent/readerState';

const AchbitConversationShell: React.FC<{
  headerTarget: HTMLElement | null;
  inspectedAttempt?: string;
  onReaderLayoutChange?: (layout: ConversationReaderLayout) => void;
  readerNavigation?: ReaderNavigation;
  whenChatVisible?: React.ReactNode;
}> = props => (
  <main className="achbit-gui-session-main">
    <LocalAgentPanel mode="workbench" {...props} />
  </main>
);

export default AchbitConversationShell;
