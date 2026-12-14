import { useEffect, useRef, useState } from 'react';
import { Button, ModalDialog, PanelHeader } from '../../ui-components';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { changeArchive } from '../../services/storageManagement';
import { openConversationMessage, type Destination } from '../openConversationMessage';

export function RestoreConversationDialog({ destination, chinese, close }: {
  destination: Destination; chinese: boolean; close(): void;
}) {
  const [restored, setRestored] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const active = useRef(true);
  useEffect(() => {
    active.current = true;
    return () => { active.current = false; };
  }, []);
  const { sessionId, messageId, archivedTitle } = destination;
  const title = restored ? (chinese ? '对话已恢复' : 'Chat restored')
    : (chinese ? '恢复已归档的对话？' : 'Restore archived chat?');
  const restore = async () => {
    if (busy) return;
    setBusy(true);
    setError('');
    try {
      if (!restored) {
        await changeArchive(sessionId, false);
        if (!active.current) return;
        setRestored(true);
      }
      await useLocalAgentStore.getState().refreshCatalog();
      if (!active.current) return;
      const state = useLocalAgentStore.getState();
      if (!state.catalog.sessions.some(item => item.id === sessionId)) {
        throw new Error(state.error ?? 'conversation_session_not_found');
      }
      close();
      openConversationMessage(sessionId, messageId);
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setBusy(false);
    }
  };
  return <ModalDialog className="achbit-gui-text-dialog-backdrop" aria-label={title} busy={busy} onClose={close}>
    <div className="achbit-gui-text-dialog">
      <PanelHeader><h2>{title}</h2></PanelHeader>
      <p className="achbit-gui-text-dialog__message">{restored ? archivedTitle || sessionId : chinese
        ? `“${archivedTitle || sessionId}”将重新显示在侧边栏。`
        : `“${archivedTitle || sessionId}” will return to the sidebar.`}</p>
      {error && <p className="achbit-gui-text-dialog__error" role="alert">{error}</p>}
      <footer>
        <Button autoFocus disabled={busy} onClick={close}>{chinese ? '取消' : 'Cancel'}</Button>
        <Button variant="primary" disabled={busy} onClick={() => void restore()}>
          {restored ? (chinese ? '刷新并打开' : 'Refresh and open') : (chinese ? '恢复并打开' : 'Restore and open')}
        </Button>
      </footer>
    </div>
  </ModalDialog>;
}
