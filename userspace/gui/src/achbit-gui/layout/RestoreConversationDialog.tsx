import { t } from '../../i18n';
import { useEffect, useRef, useState } from 'react';
import { Button, ModalDialog, PanelHeader } from '../../ui-components';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { changeArchive } from '../../services/storageManagement';
import { openConversationMessage, type Destination } from '../openConversationMessage';

export function RestoreConversationDialog({ destination, chinese, close }: {
  destination: Destination; chinese: boolean; close(): void;
}) {
  const language = chinese ? 'zh-CN' : 'en-US';
  const [restored, setRestored] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const active = useRef(true);
  useEffect(() => {
    active.current = true;
    return () => { active.current = false; };
  }, []);
  const { sessionId, messageId, archivedTitle } = destination;
  const title = restored ? (t(language, 'workbench.restoreConversationDialog.chatRestored'))
    : (t(language, 'workbench.restoreConversationDialog.restoreArchivedChat'));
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
      <p className="achbit-gui-text-dialog__message">{restored ? archivedTitle || sessionId : t(language, 'workbench.restoreConversationDialog.willReturnToTheSidebar', { value: archivedTitle || sessionId })}</p>
      {error && <p className="achbit-gui-text-dialog__error" role="alert">{error}</p>}
      <footer>
        <Button autoFocus disabled={busy} onClick={close}>{t(language, 'workbench.restoreConversationDialog.cancel')}</Button>
        <Button variant="primary" disabled={busy} onClick={() => void restore()}>
          {restored ? (t(language, 'workbench.restoreConversationDialog.refreshAndOpen')) : (t(language, 'workbench.restoreConversationDialog.restoreAndOpen'))}
        </Button>
      </footer>
    </div>
  </ModalDialog>;
}
