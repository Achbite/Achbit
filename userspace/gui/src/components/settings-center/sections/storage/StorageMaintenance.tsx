import { useState } from 'react';
import { t, type UiLanguage } from '../../../../i18n';
import { Button, DisclosureSummary, ModalDialog } from '../../../../ui-components';
import { inspectArchives, compressArchives, reclaimDatabase, type ArchiveGroup, type DatabaseSpace } from '../../../../services/storageManagement';
import { type StorageIdentity } from './SessionFilters';
import { bytes, failure } from './storageFormat';

type Review = { kind: 'database'; row: Exclude<DatabaseSpace, { error: string }> }
  | { kind: 'archives'; groups: ArchiveGroup[]; errors: string[] };

export function StorageMaintenance({ databases, language, identity, disabled, active, setClearing, refresh }: {
  databases: DatabaseSpace[]; language: UiLanguage; identity: StorageIdentity; active: boolean;
  disabled: boolean; setClearing(busy: boolean): void; refresh(): void;
}) {
  const [review, setReview] = useState<Review>();
  const [selected, setSelected] = useState<string[]>([]);
  const [progress, setProgress] = useState('');
  const [status, setStatus] = useState('');
  const [error, setError] = useState('');
  const label = (key: string, vars?: Record<string, string | number>) => t(language, 'settings.maintenance.' + key, vars);
  const busy = Boolean(progress);
  const available = databases.reduce((n, item) => n + ('freeBytes' in item ? item.freeBytes : 0), 0);
  const choice = review?.kind === 'archives' ? review.groups.filter(group => selected.includes(group.sessionId)) : [];
  const title = review?.kind === 'database' ? label('reclaimTitle', { name: label(review.row.database) }) : label('archives');
  function showError(reason: unknown) {
    const raw = String(reason);
    setError(raw.includes('storage_session_active') ? label('active') : raw.includes('storage_preview_changed') ?
      label('changed') : failure(reason, language === 'zh-CN'));
  }
  async function inspect() {
    setStatus(''); setError(''); setSelected([]); setProgress(label('inspecting')); setClearing(true);
    try {
      setReview({ kind: 'archives', ...await inspectArchives() });
    } catch (reason) { showError(reason); }
    finally { setClearing(false); setProgress(''); }
  }
  async function confirm() {
    if (!review || busy || disabled) return;
    let released = 0, done = 0, skipped = 0;
    setClearing(true); setError(''); setStatus(''); setProgress(label('working'));
    try {
      if (review.kind === 'database' && review.row.preview) {
        released = (await reclaimDatabase(review.row.database, review.row.preview)).releasedBytes;
        setStatus(label('reclaimed', { size: bytes(released) }));
      } else {
        for (const [i, group] of choice.entries()) {
          setProgress(label('compressing', { index: i + 1, total: choice.length }));
          const result = await compressArchives(group);
          released += result.releasedBytes; done += result.count; skipped += result.skipped;
          if (result.error) throw Error(result.error);
        }
      }
    } catch (reason) { showError(reason); }
    finally {
      if (review.kind === 'archives') setStatus(label('compressed', { count: done, size: bytes(released), skipped }));
      setProgress(''); setReview(undefined); setClearing(false); refresh();
    }
  }
  return <div className="storage-maintenance">
    <details>
      <DisclosureSummary>{label('databases', { size: bytes(available) })}</DisclosureSummary>
      <table className="storage-databases" aria-label={label('database')}>
        <thead><tr>{['database', 'file', 'used', 'free'].map(key => <th key={key} scope="col">{label(key)}</th>)}</tr></thead>
        <tbody>{databases.map(row => <tr key={row.database}>
          <th scope="row">{label(row.database)}</th>
          {'error' in row ? <td colSpan={3}>{label('unavailable')}</td> :
            <><td>{bytes(row.fileBytes)}</td><td>{bytes(row.usedBytes)}</td><td>{bytes(row.freeBytes)}</td></>}
        </tr>)}</tbody>
      </table>
      <p className="settings-field__description">{label('reuseHint')}</p>
      <div className="storage-actions">{databases.map(row => 'preview' in row && row.preview && row.maintenance &&
        <Button key={row.database} variant="secondary" size="compact" disabled={disabled}
          {...identity.action('database.' + row.database, 'click')}
          onClick={() => { setSelected([]); setReview({ kind: 'database', row }); }}>
          {label('reclaimTitle', { name: label(row.database) })}
        </Button>)}</div>
    </details>
    <div className="storage-row">
      <div><strong>{label('archives')}</strong><p className="settings-field__description">{label('archiveHint')}</p></div>
      <Button variant="secondary" {...identity.action('archives.review', 'click')} disabled={disabled}
        onClick={() => void inspect()}>{busy && !review ? progress : label('inspect')}</Button>
    </div>
    {status && <p role="status" className="settings-field__description">{status}</p>}
    {error && <p role="alert" className="settings-error">{error}</p>}
    {active && review && <ModalDialog className="storage-modal" aria-label={title} busy={busy} onClose={() => setReview(undefined)}>
      <div className="storage-sheet storage-sheet--small">
        <h3>{title}</h3>
        {review.kind === 'database' ? <>
          <p>{label(review.row.maintenance ?? 'incremental', { size: bytes(review.row.freeBytes) })}</p>
          <label className="storage-cache-choice"><input type="checkbox" disabled={busy} checked={!!selected.length}
            onChange={e => setSelected(e.target.checked ? [review.row.database] : [])} />{label('confirmIdle')}</label>
        </> : <>
          <p>{label(review.groups.length ? 'choose' : 'empty')}</p>
          {review.errors.length > 0 && <p role="alert" className="settings-error">{label('scanErrors', { count: review.errors.length })}</p>}
          {review.groups.length > 0 && <>
            <label className="storage-cache-choice"><input type="checkbox" disabled={busy}
              checked={choice.length === review.groups.length}
              onChange={e => setSelected(e.target.checked ? review.groups.map(g => g.sessionId) : [])} />
              {label('all', { count: choice.length, size: bytes(choice.reduce((n, g) => n + g.bytes, 0)) })}</label>
            <div className="storage-scroll storage-archive-choices">{review.groups.map(group =>
              <label className="storage-cache-choice" key={group.sessionId}>
                <input type="checkbox" disabled={busy} checked={selected.includes(group.sessionId)}
                  onChange={e => setSelected(e.target.checked ? [...selected, group.sessionId] : selected.filter(id => id !== group.sessionId))} />
                <span>{group.title}</span><small>{label('files', { count: group.count, size: bytes(group.bytes) })}</small>
              </label>)}</div>
          </>}
        </>}
        <footer>
          {busy && <span role="status">{progress}</span>}
          <Button disabled={busy} onClick={() => setReview(undefined)}>{t(language, 'settings.dataStorage.cancel')}</Button>
          {(review.kind === 'database' || review.groups.length > 0) &&
            <Button variant="primary" disabled={!selected.length || disabled} {...identity.action('maintenance.confirm', 'click')}
              onClick={() => void confirm()}>{label(review.kind === 'database' ? 'reclaim' : 'compress')}</Button>}
        </footer>
      </div>
    </ModalDialog>}
  </div>;
}
