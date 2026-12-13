import { Button, CloseButton, ModalDialog, PanelHeader } from '../../../../ui-components';
import type { StorageSession } from '../../../../services/storageManagement';
import type { StorageIdentity } from './SessionFilters';
import { bytes } from './storageFormat';

export function ConfirmSessionRemoval({ identity, zh, rows, busy, completed, light, onClose, onRemove }: {
  identity: StorageIdentity; zh: boolean; rows: StorageSession[]; busy: boolean; completed: number; light: boolean; onClose(): void; onRemove(): void;
}) {
  const title = zh ? '确认删除' : 'Confirm deletion';
  const total = bytes(rows.reduce((n, row) => n + row.privateBytes, 0));
  const agents = rows.reduce((n, row) => n + row.agents, 0);
  const resume = rows.length === 1 && rows[0].pending;
  return <ModalDialog className="storage-modal storage-confirm" busy={busy} onClose={onClose} aria-label={title}>
    <div className="storage-sheet">
      <PanelHeader><h3>{title}</h3><CloseButton aria-label={zh ? '关闭' : 'Close'} onClick={onClose} disabled={busy} /></PanelHeader>
      <div className="storage-scroll">
        <p>{zh ? '永久删除 ' + rows.length + ' 个对话、' + agents + ' 个子代理及其附件和运行输出。执行删除时，私有工作目录及其中的全部内容都会被移除。'
          : 'Permanently remove the selected chats (' + rows.length + '), child agents (' + agents + '), attachments and run outputs. This deletes their private workspaces and everything in them at the time of deletion.'}</p>
        <p>{!light && (zh ? '预计释放 ' + total + '，实际释放量可能不同。' : 'Estimated space freed is ' + total + '. Actual space freed may vary. ')}
          {zh ? '保留共享文件及未选中的独立分支。' : 'Shared files and unselected branches are kept.'}</p>
        {rows.some(row => row.active) && <p>{zh ? '请先停止正在运行的任务，再删除对话。' : 'Stop running tasks before deleting the chat.'}</p>}
        {rows.map(row => <div className="storage-row" key={row.id}>
          <div><strong>{row.title}</strong>
            <p className="settings-field__description">{[
              row.project, (zh ? '子代理 ' : 'Child agents ') + row.agents,
              row.branches > 0 && (zh ? '直接分支 ' : 'Direct branches ') + row.branches,
              row.archived && (zh ? '已归档' : 'Archived'),
            ].filter(Boolean).join(' · ')}</p>
          </div>{!light && <span>{bytes(row.privateBytes)}</span>}
        </div>)}
      </div>
      <footer><Button disabled={busy} onClick={onClose}>{zh ? '取消' : 'Cancel'}</Button>
        <Button variant="danger" {...identity.action('remove.confirm', 'click')} disabled={busy} onClick={onRemove}>
          {busy ? (zh ? '正在清理 ' : 'Removing ') + completed + '/' + rows.length
            : resume ? (zh ? '继续清理' : 'Resume cleanup') : (zh ? '永久删除' : 'Delete permanently')}
        </Button></footer>
    </div>
  </ModalDialog>;
}
