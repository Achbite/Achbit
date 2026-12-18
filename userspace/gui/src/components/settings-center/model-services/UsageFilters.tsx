import { ModelServiceFailure } from './ModelServiceFailure';
import { t } from '../../../i18n';
import { useEffect, useId, useLayoutEffect, useRef, useState, type KeyboardEvent } from 'react';
import type { ConnectionSummary, UsageQuery, UsageReport } from '@achbit/protocol';
import { Button, UiIcon } from '../../../ui-components';
import { queryModelUsage } from '../../../services/apiClient';
import { nextEnabledIndex } from '../../shared/keyboardNavigation';
import { useDismissibleLayer } from '../../shared/useDismissibleLayer';
import { requireServiceData, asServiceError, useModelLanguage } from './modelServiceSettings';
import { reportedTokens } from './UsageTrends';

type Filter = 'connection' | 'group';
type Group = NonNullable<UsageQuery['groupBy']> | 'tokenType';
interface Option<T extends string> { id: T; name: string }

function UsagePicker<T extends string>({ kind, label, options, value, onSelect, open, setOpen, amounts, error }: {
  kind: Filter; label: string; options: Option<T>[]; value: T; onSelect(value: T): void;
  open: boolean; setOpen(open: boolean): void; amounts?: Map<string, number | null>; error?: Error;
}) {
  const { language } = useModelLanguage();
  const id = useId(), trigger = useRef<HTMLButtonElement>(null), menu = useRef<HTMLDivElement>(null);
  const [cursor, setCursor] = useState<number | null>(null);
  const prefix = useRef({at: 0, input: ''});
  const selected = Math.max(0, options.findIndex(o => o.id === value));
  const active = cursor !== null && cursor < options.length ? cursor : selected;
  function close() { setOpen(false); setCursor(null); prefix.current = {at: 0, input: ''}; }
  function choose(index: number) {
    const option = options[index];
    if (option && value !== option.id) onSelect(option.id);
    close();
  }
  useDismissibleLayer({open, roots:[trigger, menu], trigger, onDismiss: close});
  useLayoutEffect(() => {
    const anchor = trigger.current, popup = menu.current;
    if (!open || !anchor || !popup) return;
    popup.showPopover?.();
    const margin = 8, gap = 5;
    function place() {
      if (!anchor || !popup) return;
      const bounds = anchor.getBoundingClientRect();
      const container = anchor.closest('.model-usage-view')?.getBoundingClientRect();
      const left = Math.max(margin, (container?.left ?? 0) + 2);
      const right = Math.min(innerWidth - margin, (container?.right ?? innerWidth) - 2);
      const width = Math.min(kind === 'connection' ? 272 : 184, Math.max(0, right - left));
      popup.style.width = width + 'px';
      const natural = Math.min(320, popup.scrollHeight + 2);
      const below = innerHeight - bounds.bottom - gap - margin, above = bounds.top - gap - margin;
      const upwards = below < natural && above > below;
      const height = Math.max(40, Math.min(320, upwards ? above : below));
      popup.style.maxHeight = height + 'px';
      popup.style.left = Math.max(left, Math.min(bounds.left, right - width)) + 'px';
      popup.style.top = (upwards ? bounds.top - gap - Math.min(natural, height) : bounds.bottom + gap) + 'px';
    }
    place();
    const onScroll = (event: Event) => { if (!(event.target instanceof Node && popup.contains(event.target))) place(); };
    window.addEventListener('resize', place);
    window.addEventListener('scroll', onScroll, true);
    return () => {
      window.removeEventListener('resize', place);
      window.removeEventListener('scroll', onScroll, true);
      if (popup.matches(':popover-open')) popup.hidePopover();
    };
  }, [open, kind, options.length, error]);
  useEffect(() => {
    const popup = menu.current;
    if (!open || !popup || cursor === null) return;
    const item = popup.querySelectorAll<HTMLElement>('[role=option]')[cursor];
    if (!item) return;
    if (item.offsetTop < popup.scrollTop) popup.scrollTop = item.offsetTop;
    else if (item.offsetTop + item.offsetHeight > popup.scrollTop + popup.clientHeight)
      popup.scrollTop = item.offsetTop + item.offsetHeight - popup.clientHeight;
  }, [open, cursor]);
  function keyDown(event: KeyboardEvent<HTMLButtonElement>) {
    if (event.nativeEvent.isComposing || event.metaKey || event.ctrlKey) return;
    const key = event.key;
    if (key === 'Tab') { if (open) close(); return; }
    if (key === 'Escape' && open) { event.preventDefault(); event.stopPropagation(); close(); return; }
    if (key === ' ' || key === 'Enter') {
      event.preventDefault();
      if (event.repeat) return;
      if (open) choose(active); else { setCursor(selected); setOpen(true); }
    } else if (['ArrowDown','ArrowUp','Home','End'].includes(key)) {
      event.preventDefault();
      setCursor(!open && key.startsWith('Arrow') ? selected : nextEnabledIndex(options.map(() => true), active, key));
      setOpen(true);
    } else if (key.length === 1 && !event.altKey) {
      const at = performance.now(), character = key.toLocaleLowerCase(language);
      const input = at - prefix.current.at < 650 && prefix.current.input !== character ? prefix.current.input + character : character;
      prefix.current = {at,input};
      const index = options.findIndex(option => option.name.toLocaleLowerCase(language).startsWith(input));
      if (index >= 0) { event.preventDefault(); setCursor(index); setOpen(true); }
    }
  }
  return <div className="usage-filter">
    <span className="usage-filter-label" id={id + '-label'}>{label}</span>
    <Button ref={trigger} className="usage-filter-trigger" size="compact" role="combobox" data-usage-filter={kind}
      aria-labelledby={id + '-label ' + id + '-value'} aria-haspopup="listbox" aria-expanded={open}
      aria-controls={open ? id : undefined} aria-activedescendant={open ? id + '-' + active : undefined}
      onKeyDown={keyDown} onClick={event => {
        if (open) close();
        else { event.currentTarget.focus({preventScroll:true}); setCursor(null); setOpen(true); }
      }}>
      <span id={id + '-value'}>{options[selected].name}</span><UiIcon name="chevronDown" size={14}/>
    </Button>
    {open && <div className="usage-filter-menu" data-menu={kind} ref={menu} popover="manual" data-native-overlay="">
      {kind === 'connection' && <div className="usage-filter-columns" aria-hidden="true">
        <span>{t(language, 'settings.usageFilters.connection')}</span><span>{t(language, 'settings.usageFilters.reportedTokens')}</span>
      </div>}
      <div id={id} role="listbox" aria-labelledby={id + '-label'}>
        {options.map((option, i) => {
          const count = amounts?.get(option.id);
          return <div key={option.id} className="usage-filter-option" data-value={option.id} id={id + '-' + i}
            role="option" aria-selected={option.id === value} data-key-active={cursor === i || undefined}
            aria-label={count == null ? option.name : `${option.name} · ${count.toLocaleString(language)} tokens`}
            onPointerMove={() => setCursor(null)} onMouseDown={e => e.preventDefault()} onClick={() => choose(i)}>
            <span className="usage-filter-name">{option.name}</span>
            {kind === 'connection' && <span className="usage-filter-number">{count?.toLocaleString(language) ?? '—'}</span>}
            <span className="usage-filter-check">{option.id === value && <UiIcon name="check" size={14}/>}</span>
          </div>;
        })}
      </div>
      {error && <ModelServiceFailure error={error} language={language} />}
    </div>}
  </div>;
}

export function connectionAmounts(report: UsageReport) {
  const amounts = new Map<string, number | null>([['', reportedTokens(report.totals)]]);
  for (const c of report.connections) amounts.set(c.connectionId, reportedTokens(c));
  return amounts;
}

export default function UsageFilters({connections, connection, setConnection, group, setGroup, showGroups, report, query}: {
  connections: ConnectionSummary[]; connection: string; setConnection(value: string): void;
  group: Group; setGroup(value: Group): void; showGroups: boolean; report: UsageReport | null; query: UsageQuery;
}) {
  const { language } = useModelLanguage();
  const [open, setOpen] = useState<Filter | null>(null);
  const [otherScopes, setOtherScopes] = useState<{query: UsageQuery; report?: UsageReport; error?: Error} | null>(null);
  useEffect(() => {
    if (open !== 'connection' || !query.connectionId) return;
    const controller = new AbortController();
    const {connectionId: _selected, groupBy: _group, ...allConnections} = query;
    void queryModelUsage(allConnections, controller.signal).then(requireServiceData).then(data => {
      if (!controller.signal.aborted) setOtherScopes({query, report: data});
    }).catch(error => {
      if (!controller.signal.aborted) setOtherScopes({query, error: asServiceError(error)});
    });
    return () => controller.abort();
  }, [open, query]);
  const scoped = otherScopes?.query === query ? otherScopes : null;
  const all = query.connectionId ? scoped?.report :
    report && !report.query.connectionId && report.query.from === query.from && report.query.to === query.to ? report : null;
  const amounts = open === 'connection' && all ? connectionAmounts(all) : undefined;
  const setPicker = (kind: Filter, show: boolean) => setOpen(current => show ? kind : current === kind ? null : current);
  return <>
    <UsagePicker kind="connection" label={t(language, 'settings.usageFilters.connectionScope')} open={open === 'connection'} setOpen={v => setPicker('connection', v)}
      value={connection} onSelect={setConnection} amounts={amounts} error={query.connectionId ? scoped?.error : undefined}
      options={[{id:'',name:t(language, 'settings.usageFilters.allConnections')}, ...connections.map(c => ({id:c.id, name:c.name}))]} />
    {showGroups && <UsagePicker<Group> kind="group" label={t(language, 'settings.usageFilters.groupBy')} open={open === 'group'} setOpen={v => setPicker('group', v)}
      value={group} onSelect={setGroup} options={[{id:'requestedModel',name:t(language, 'settings.usageFilters.byRequestedModel')},
        {id:'connection',name:t(language, 'settings.usageFilters.byConnection')}, {id:'tokenType',name:t(language, 'settings.usageFilters.byTokenType')}]} />}
  </>;
}
