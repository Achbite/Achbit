import { t } from '../../../../i18n';
import { useId, useLayoutEffect, useRef, useState } from 'react';
import { Button, IconButton, RadioSegment, SegmentedControl } from '../../../../ui-components';
import type { StorageFilter, StorageQuery, StorageSort } from '../../../../services/storageManagement';
import type { useUiOwner } from '../../../../ui-ownership/useUiOwner';
import { focusOpenedPanel, returnFocusTo, useInteractionFocus } from '../../../shared/interactionFocus';
import { useDismissibleLayer } from '../../../shared/useDismissibleLayer';

export const storageSortLabels: Record<StorageSort, string> = {
  recent: 'settings.sessionFilters.newestFirst', oldest: 'settings.sessionFilters.oldestFirst',
  largest: 'settings.sessionFilters.largestFirst', smallest: 'settings.sessionFilters.smallestFirst',
};
export const storageFilterLabels: Record<StorageFilter, string> = {
  all: 'settings.sessionFilters.allChats', archived: 'settings.sessionFilters.archived',
  inactive: 'settings.sessionFilters.inactive', pending: 'settings.sessionFilters.pendingCleanup',
};

export type StorageIdentity = ReturnType<typeof useUiOwner>;
export type StorageScan = { start(): void; busy: boolean; error: string };

export function SessionFilters({ identity, zh, view, update, busy, scan }: {
  identity: StorageIdentity; zh: boolean; view: StorageQuery; update(patch: Partial<StorageQuery>): void; busy: boolean; scan?: StorageScan;
}) {
  const language = zh ? 'zh-CN' : 'en-US';
  const id = useId();
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const interaction = useInteractionFocus();
  const title = t(language, 'settings.sessionFilters.sortAndFilter');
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
        const heading = key === 'sort' ? (t(language, 'settings.sessionFilters.sortBy')) : (t(language, 'settings.sessionFilters.filter'));
        return <div key={key}><strong>{heading}</strong>
          <SegmentedControl role="radiogroup" aria-label={heading}>
            {Object.entries(key === 'sort' ? storageSortLabels : storageFilterLabels).map(([value, labels]) =>
              <RadioSegment key={value} value={value} name={id + key} checked={view[key] === value}
                disabled={!!scan && (value === 'largest' || value === 'smallest' || value === 'inactive')}
                onChange={() => update({ [key]: value })}
                onClick={e => { if (e.detail > 0) setOpen(false); }}>{t(language, labels)}</RadioSegment>)}
          </SegmentedControl>
        </div>;
      })}
      {scan && <p>{t(language, 'settings.sessionFilters.scanToSortBySizeOr')}
        <Button size="compact" variant="secondary" {...identity.action('scan.open', 'click')} disabled={scan.busy}
          onClick={() => { update({}); scan.start(); }}>
          {scan.busy ? (t(language, 'settings.sessionFilters.scanning')) : (t(language, 'settings.sessionFilters.scanStorage'))}
        </Button>
      </p>}
      {scan?.error && <p role="alert">{scan.error}</p>}
    </div>}
  </>;
}
