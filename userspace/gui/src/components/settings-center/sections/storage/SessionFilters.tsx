import { useId, useLayoutEffect, useRef, useState } from 'react';
import { Button, IconButton, RadioSegment, SegmentedControl } from '../../../../ui-components';
import type { StorageFilter, StorageQuery, StorageSort } from '../../../../services/storageManagement';
import type { useUiOwner } from '../../../../ui-ownership/useUiOwner';
import { focusOpenedPanel, returnFocusTo, useInteractionFocus } from '../../../shared/interactionFocus';
import { useDismissibleLayer } from '../../../shared/useDismissibleLayer';

export const storageSortLabels: Record<StorageSort, [string, string]> = {
  recent: ['最近更新', 'Newest first'], oldest: ['最早更新', 'Oldest first'],
  largest: ['占用最大', 'Largest first'], smallest: ['占用最小', 'Smallest first'],
};
export const storageFilterLabels: Record<StorageFilter, [string, string]> = {
  all: ['全部对话', 'All chats'], archived: ['已归档', 'Archived'],
  inactive: ['不活跃', 'Inactive'], pending: ['待清理', 'Pending cleanup'],
};

export type StorageIdentity = ReturnType<typeof useUiOwner>;
export type StorageScan = { start(): void; busy: boolean; error: string };

export function SessionFilters({ identity, zh, view, update, busy, scan }: {
  identity: StorageIdentity; zh: boolean; view: StorageQuery; update(patch: Partial<StorageQuery>): void; busy: boolean; scan?: StorageScan;
}) {
  const id = useId();
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const interaction = useInteractionFocus();
  const title = zh ? '排序和筛选' : 'Sort and filter';
  const locale = zh ? 0 : 1;
  useDismissibleLayer({ open, roots: [panel, trigger], trigger, escapeCapture: true, onDismiss: () => setOpen(false) });
  useLayoutEffect(() => {
    if (open && panel.current) focusOpenedPanel(panel.current, panel.current.querySelector('input:checked'), interaction);
  }, [open, interaction]);
  return <>
    <IconButton icon="sort" {...identity.action('sort', 'click')} ref={trigger} disabled={busy}
      aria-label={title} aria-expanded={open} aria-controls={open ? id : undefined} onClick={() => setOpen(!open)} />
    {open && <div className="storage-options" id={id} ref={panel} data-native-overlay role="group" aria-label={title} tabIndex={-1}
      onKeyDown={e => {
        if (e.key !== 'Enter' || e.target instanceof HTMLButtonElement) return;
        e.preventDefault();
        returnFocusTo(trigger.current, interaction, panel.current);
        setOpen(false);
      }}>
      {(['sort', 'filter'] as const).map(key => {
        const heading = key === 'sort' ? (zh ? '排序' : 'Sort by') : (zh ? '筛选' : 'Filter');
        return <div key={key}><strong>{heading}</strong>
          <SegmentedControl role="radiogroup" aria-label={heading}>
            {Object.entries(key === 'sort' ? storageSortLabels : storageFilterLabels).map(([value, labels]) =>
              <RadioSegment key={value} value={value} name={id + key} checked={view[key] === value}
                disabled={!!scan && (value === 'largest' || value === 'smallest' || value === 'inactive')}
                onChange={() => update({ [key]: value })}
                onClick={e => { if (e.detail > 0) setOpen(false); }}>{labels[locale]}</RadioSegment>)}
          </SegmentedControl>
        </div>;
      })}
      {scan && <p>{zh ? '扫描后可按占用排序或查看不活跃的对话。' : 'Scan to sort by size or review inactive chats.'}
        <Button size="compact" variant="secondary" {...identity.action('scan.open', 'click')} disabled={scan.busy}
          onClick={() => { update({}); scan.start(); }}>
          {scan.busy ? (zh ? '扫描中…' : 'Scanning…') : (zh ? '扫描空间' : 'Scan storage')}
        </Button>
      </p>}
      {scan?.error && <p role="alert">{scan.error}</p>}
    </div>}
  </>;
}
