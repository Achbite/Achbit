import { t } from '../../../../i18n';
import { Button, CloseButton, ModalDialog, PanelHeader } from '../../../../ui-components';
import type { StorageSession } from '../../../../services/storageManagement';
import type { StorageIdentity } from './SessionFilters';
import { bytes } from './storageFormat';

export function ConfirmSessionRemoval({ identity, zh, rows, busy, completed, light, onClose, onRemove }: {
  identity: StorageIdentity; zh: boolean; rows: StorageSession[]; busy: boolean; completed: number; light: boolean; onClose(): void; onRemove(): void;
}) {
  const language = zh ? 'zh-CN' : 'en-US';
  const title = t(language, 'settings.confirmSessionRemoval.confirmDeletion');
  const total = bytes(rows.reduce((n, row) => n + row.privateBytes, 0));
  const agents = rows.reduce((n, row) => n + row.agents, 0);
  const resume = rows.length === 1 && rows[0].pending;
  return <ModalDialog className="storage-modal storage-confirm" busy={busy} onClose={onClose} aria-label={title}>
    <div className="storage-sheet">
      <PanelHeader><h3>{title}</h3><CloseButton aria-label={t(language, 'settings.confirmSessionRemoval.close')} onClick={onClose} disabled={busy} /></PanelHeader>
      <div className="storage-scroll">
        <p>{t(language, 'settings.storage.remove', { chats: rows.length, agents })}</p>
        <p>{!light && (t(language, 'settings.storage.estimate', { total }))}
          {t(language, 'settings.confirmSessionRemoval.preservedFiles')}</p>
        {rows.some(row => row.active) && <p>{t(language, 'settings.confirmSessionRemoval.runningTasks')}</p>}
        {rows.map(row => <div className="storage-row" key={row.id}>
          <div><strong>{row.title}</strong>
            <p className="settings-field__description">{[
              row.project, (t(language, 'settings.confirmSessionRemoval.childAgents')) + row.agents,
              row.branches > 0 && (t(language, 'settings.confirmSessionRemoval.directBranches')) + row.branches,
              row.archived && (t(language, 'settings.confirmSessionRemoval.archived')),
            ].filter(Boolean).join(' · ')}</p>
          </div>{!light && <span>{bytes(row.privateBytes)}</span>}
        </div>)}
      </div>
      <footer><Button disabled={busy} onClick={onClose}>{t(language, 'settings.confirmSessionRemoval.cancel')}</Button>
        <Button variant="danger" {...identity.action('remove.confirm', 'click')} disabled={busy} onClick={onRemove}>
          {busy ? (t(language, 'settings.confirmSessionRemoval.removing')) + completed + '/' + rows.length
            : resume ? (t(language, 'settings.confirmSessionRemoval.resumeCleanup')) : (t(language, 'settings.confirmSessionRemoval.deletePermanently'))}
        </Button></footer>
    </div>
  </ModalDialog>;
}
