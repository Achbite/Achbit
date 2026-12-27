import { useFilePathHint } from './useFilePathHint';
import { DiffCounts, useChangePreview } from './FileChangeHint';
import type { CodeDiffView } from './codeDiffView';
import { whenPreviewVisible } from './visibleImageReads';
import { useSettingsStore } from '../../state/settingsStore';
import { Button, DisclosureSummary, IconButton, NativeSelect } from '../../ui-components';
import { localizedError, t } from '../../i18n';
import { useUiLanguage } from '../../useUiLanguage';
import { changedFileTarget, requestReader } from './readerState';
import { resourceFilename } from './resourceLinks';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import { useEffect, useEffectEvent, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react';
import { useConversationHost, useConversationTheme } from './ConversationHost';
import { useConversationSessionId } from './ConversationSessionScope';
import { useConversationRowState } from './ConversationVirtualRow';
import AchbitShellIcon from '../shared/AchbitShellIcon';
import { useViewportBounds } from '../shared/useViewportBounds';
import { useDismissibleLayer } from '../shared/useDismissibleLayer';
import { focusOpenedPanel, useInteractionFocus } from '../shared/interactionFocus';
import { isBinaryFileChange } from '../../services/localAgentApi';

import { changedFiles, changeStatisticsRevision, displayedChangedFiles, readRoundChange, readChangeStatistics, type FileChangeActivity, type FileChangeStatistics, type ChangedFile } from './fileChangeSummary';
export { roundChangeActivities } from './fileChangeSummary';

type RevealFile = (target: HTMLButtonElement, end: boolean) => void;

function navigateChangedFiles(event: KeyboardEvent<HTMLDivElement>, reveal?: RevealFile) {
  if (event.defaultPrevented || event.nativeEvent.isComposing || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey
    || !['ArrowUp', 'ArrowDown', 'Home', 'End'].includes(event.key)) return;
  const list = event.currentTarget;
  const rows = [...list.querySelectorAll<HTMLButtonElement>('.conversation-change-file')];
  const index = rows.findIndex(row => row === event.target);
  if (!rows.length || (index < 0 && event.target !== list)) return;
  const next = event.key === 'Home' ? 0 : event.key === 'End' ? rows.length - 1 : index + (event.key === 'ArrowDown' ? 1 : -1);
  event.preventDefault();
  event.stopPropagation();
  const target = rows[Math.max(0, Math.min(rows.length - 1, next))];
  target.focus({ preventScroll: true });
  if (reveal) reveal(target, event.key === 'End');
  else target.scrollIntoView({ block: 'nearest', inline: 'nearest' });
}

export function FileChanges({ activities, compact = false, inlineDiff = false, onScrollPastList, onRevealFile }: {
  activities: FileChangeActivity[]; compact?: boolean; inlineDiff?: boolean; onScrollPastList?(event: WheelEvent): void;
  onRevealFile?: RevealFile;
}) {
  const language = useUiLanguage();
  const { readChange } = useConversationHost();
  const sessionId = useConversationSessionId();
  const listRef = useRef<HTMLDivElement>(null);
  const identity = useUiOwner('conversation.changes', undefined, { sessionId, groupId: activities[0]?.activityId });
  const [expanded, setExpanded] = useConversationRowState('file-changes:expanded', !compact);
  const [showAll, setShowAll] = useConversationRowState('file-changes:show-all', false);
  const previousView = useRef({ sessionId, compact });
  useEffect(() => {
    if (previousView.current.sessionId !== sessionId) setShowAll(false);
    if (previousView.current.compact !== compact) setExpanded(!compact);
    previousView.current = { sessionId, compact };
  }, [sessionId, compact, setShowAll, setExpanded]);
  const all = useMemo(() => changedFiles(activities), [activities]);
  const rootRef = useRef<HTMLElement>(null);
  const [visible, setVisible] = useState(false);
  useEffect(() => {
    if (rootRef.current && !visible) return whenPreviewVisible(rootRef.current, async () => setVisible(true));
  }, [visible, all.length > 0]);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const interaction = useInteractionFocus();
  const [hovered, setHovered] = useState(false);
  const pointerInside = useRef(false);
  const transient = compact && !inlineDiff;
  const open = expanded || (transient && hovered);
  const dismissList = () => { setExpanded(false); setHovered(false); setShowAll(false); };
  const scrollPastList = useEffectEvent((event: WheelEvent) => {
    if (event.defaultPrevented || event.ctrlKey || event.metaKey || event.shiftKey || Math.abs(event.deltaY) <= Math.abs(event.deltaX)) return;
    const list = listRef.current;
    if (event.target instanceof Element && event.target.closest('.conversation-file-path-hint')) return;
    if (list && event.target instanceof Node && list.contains(event.target)) {
      const remaining = event.deltaY < 0 ? list.scrollTop : list.scrollHeight - list.clientHeight - list.scrollTop;
      if (remaining > 0.5) return;
    }
    event.preventDefault();
    dismissList();
    onScrollPastList?.(event);
  });
  const chainScroll = transient && !!onScrollPastList && !!sessionId && all.length > 0;
  useEffect(() => {
    const root = rootRef.current;
    if (!root || !chainScroll) return;
    // A passive listener can run after native scrolling has already reached
    // the edge. Never apply that same gesture to the conversation as well.
    root.addEventListener('wheel', scrollPastList, { passive: false });
    return () => root.removeEventListener('wheel', scrollPastList);
  }, [chainScroll]);
  useViewportBounds(listRef, transient && open && all.length > 0);
  useDismissibleLayer({ open: transient && open && all.length > 0, roots: [rootRef], trigger: triggerRef,
    onDismiss: dismissList });
  useEffect(() => {
    if (transient && expanded && listRef.current && !listRef.current.contains(document.activeElement)) {
      focusOpenedPanel(listRef.current, listRef.current.querySelector<HTMLButtonElement>('button'), interaction);
    }
  }, [transient, expanded, interaction]);
  const revisions = useMemo(() => new Map(all.map(file => [file.key, changeStatisticsRevision(file)])), [all]);
  const signature = useMemo(() => JSON.stringify([...revisions]), [revisions]);
  type Statistics = { sessionId: string; read: typeof readChange; signature: string; revisions: Map<string, string>;
    files: Map<string, FileChangeStatistics>; errors: Map<string, string> };
  const [statistics, setStatistics] = useState<Statistics | null>(null);
  const displayed = useMemo(() => displayedChangedFiles(all, open, showAll), [all, open, showAll]);
  const fileHint = useFilePathHint(open ? sessionId : null, displayed, compact ? listRef : undefined);
  // The running capsule needs a round total even while closed. History reads only disclosed rows.
  const statisticsFiles = compact ? all : displayed;
  const current = statistics?.sessionId === sessionId && statistics.read === readChange && statistics.signature === signature ? statistics : null;
  useEffect(() => {
    if (!visible || inlineDiff || !sessionId || !statisticsFiles.length || current?.files.size === all.length) return;
    const controller = new AbortController();
    const files = new Map<string, FileChangeStatistics>(), errors = new Map(current?.errors);
    if (statistics?.sessionId === sessionId && statistics.read === readChange) {
      for (const [key, value] of statistics.files) {
        if (revisions.get(key) === statistics.revisions.get(key)) files.set(key, value);
      }
    }
    let frame: number | null = null;
    const publish = () => setStatistics({ sessionId, read: readChange, signature, revisions, files: new Map(files), errors: new Map(errors) });
    if (!current) publish();
    void (async () => {
      for (const file of statisticsFiles) {
        if (files.has(file.key)) continue;
        try {
          files.set(file.key, await readChangeStatistics(readChange, sessionId, file, controller.signal));
          errors.delete(file.key);
        } catch (error) {
          if (controller.signal.aborted) return;
          errors.set(file.key, error instanceof Error ? error.message : String(error));
        }
        if (controller.signal.aborted) return;
        // Concurrently completed cached stats must not copy/render the growing list once per file.
        if (frame === null) frame = requestAnimationFrame(() => { frame = null; publish(); });
      }
      if (!controller.signal.aborted && frame !== null) { cancelAnimationFrame(frame); frame = null; publish(); }
    })();
    return () => { controller.abort(); if (frame !== null) cancelAnimationFrame(frame); };
  }, [visible, sessionId, signature, compact, statisticsFiles.length, readChange, inlineDiff]);
  const counts = current?.files ?? new Map<string, FileChangeStatistics>();
  const binaryCount = [...counts.values()].filter((value) => value.kind === 'binary').length;
  const partial = counts.size > 0 && counts.size < all.length;
  const total = counts.size > binaryCount ? [...counts.values()].reduce((total, value) => value.kind === 'text' ? ({ added: total.added + value.counts.added, removed: total.removed + value.counts.removed }) : total, { added: 0, removed: 0 }) : null;
  if (!all.length || !sessionId) return null;
  if (inlineDiff) return <section className="conversation-changes conversation-changes--inline">
    {all.map(file => <InlineFileChange key={file.key} sessionId={sessionId} groupId={activities[0]?.activityId} file={file} />)}
  </section>;
  const entries = displayed.map((file) => {
    const statistic = counts.get(file.key);
    const link = fileHint(file.changes.at(-1)!.change.workspaceId, file.path);
    const name = resourceFilename(file.path);
    const directory = file.path.slice(0, file.path.length - name.length);
    return <div className="conversation-change-row" key={file.key}>
      <button {...identity.action('open-file', 'click', { fileKey: file.key })} type="button" className="conversation-change-file" {...link.button} onClick={() => requestReader(sessionId, { kind: 'diff', file })}>
        {compact ? <span {...link.name}>{name}</span> : <span className="conversation-change-path"><span>{directory}</span><span {...link.name}>{name}</span></span>}
        {statistic?.kind === 'text' && <DiffCounts counts={statistic.counts} />}
        {statistic?.kind === 'binary' && <small>{t(language, 'changes.binary')}</small>}
      </button>
      {link.hint}
    </div>;
  });
  return <section ref={rootRef} className={`conversation-changes${compact ? ' conversation-changes--compact' : ' conversation-changes--round'}${open ? ' is-expanded' : ''}`}
    // A new total or a disappearing jump button can move the capsule under a stationary pointer.
    onPointerMove={event => {
      if (!transient || pointerInside.current || event.pointerType === 'touch') return;
      pointerInside.current = true;
      setHovered(true);
    }}
    onPointerLeave={() => {
      pointerInside.current = false;
      if (!interaction?.keyboard || !rootRef.current?.contains(document.activeElement)) {
        setHovered(false); if (compact && !expanded) setShowAll(false);
      }
    }}>
    <div className="conversation-changes-header">
      <button {...identity.action('toggle', 'click')} ref={triggerRef} type="button" className="conversation-changes-heading" aria-expanded={open}
        onClick={() => { setHovered(false); if (compact && expanded) setShowAll(false); setExpanded(value => !value); }}>
        <AchbitShellIcon name={compact ? 'compose' : 'fileDiff'} />
        <span>
          <strong>{t(language, compact ? 'changes.files' : 'changes.edited', { count: all.length })}</strong>
          {!compact && <span className="conversation-changes-stats">
            {total && <DiffCounts counts={total} />}
            {binaryCount > 0 && <small>{t(language, 'changes.binaryCount', { count: binaryCount })}</small>}
            {!counts.size && <small>{t(language, 'changes.round')}</small>}
          </span>}
        </span>
        {compact && !partial && total && <DiffCounts counts={total} />}
        <AchbitShellIcon name="chevronDown" className="conversation-disclosure-chevron" />
      </button>
      {!compact && <Button {...identity.action('review', 'click')} className="conversation-review-changes"
        onClick={() => requestReader(sessionId, { kind: 'diff', file: all[0]!, round: all.length > 1 ? all : undefined })}>
        {t(language, 'changes.review')}
      </Button>}
    </div>
    {(compact || expanded) && <div ref={listRef} className="conversation-change-list" data-help-group="" hidden={!open} tabIndex={compact ? -1 : undefined}
      data-native-overlay={compact && open || undefined} onKeyDown={event => navigateChangedFiles(event, onRevealFile)}>{entries}
      {open && all.length > 3 && <button {...identity.action('more', 'click')} className="conversation-change-more" type="button" aria-expanded={showAll} onClick={() => { if (compact) setExpanded(true); setShowAll(value => !value); }}><span>{showAll ? t(language, 'changes.collapse') : t(language, 'changes.more', { count: all.length - 3 })}</span><AchbitShellIcon name="chevronDown" className="conversation-disclosure-chevron" /></button>}
      {open && current && current.errors.size > 0 && <details className="conversation-change-error"><DisclosureSummary>{t(language, 'changes.unavailable', { count: current.errors.size })}</DisclosureSummary>{all.filter(file => current.errors.has(file.key)).map(file => <p key={file.key}><strong>{file.path}</strong><br />{localizedError(language, current.errors.get(file.key)!)}</p>)}</details>}
    </div>}
  </section>;
}

function InlineFileChange({ sessionId, groupId, file }: { sessionId: string; groupId: string | undefined; file: ChangedFile }) {
  const identity = useUiOwner('conversation.inline-change', undefined, { sessionId, groupId, fileKey: file.key });
  const language = useUiLanguage();
  const state = useChangePreview(sessionId, file, 'preview');
  const latest = file.changes.at(-1)!.change;
  const link = useFilePathHint(sessionId, [file])(latest.workspaceId, file.path);
  return <div className="conversation-change-row">
    <button {...identity.action('open-file', 'click')} type="button" className="conversation-change-file" {...link.button} onClick={() => requestReader(sessionId, changedFileTarget(file))}>
      <span {...link.name}>{resourceFilename(file.path)}</span>{state.preview && <DiffCounts counts={state.preview.counts} />}
    </button>
    {link.hint}
    {state.error ? <p className="conversation-inline-notice" role="alert" title={state.error}>{localizedError(language, state.error)}</p>
      : state.binary ? <p className="conversation-inline-notice">{t(language, 'changes.binaryDescription')}</p>
      : !state.preview ? <p className="conversation-inline-notice" role="status">{t(language, 'changes.loading')}</p>
      : <>
        <div className="conversation-inline-code" aria-label={t(language, 'changes.diffTitle', { path: file.path })}>
          {state.preview.hunks.map((hunk, index) => {
            let oldLine = hunk.oldStart, newLine = hunk.newStart;
            return <div key={index}>
              <div className="conversation-inline-hunk">@@ -{hunk.oldStart} +{hunk.newStart} @@</div>
              {hunk.lines.map((line, lineIndex) => <div key={lineIndex} className={`conversation-inline-line${line[0] === '+' ? ' is-added' : line[0] === '-' ? ' is-removed' : ''}`}>
                <span className="conversation-inline-number">{line[0] !== '+' ? oldLine++ : ''}</span>
                <span className="conversation-inline-number">{line[0] !== '-' ? newLine++ : ''}</span>
                <code>{line}</code>
              </div>)}
            </div>;
          })}
        </div>
        {state.preview.truncated && <p className="conversation-inline-notice">{t(language, 'conversation.fileChanges.showingPartOfTheChanges')}</p>}
      </>}
  </div>;
}

export function FileChangePreview({ sessionId, file, round }: { sessionId: string; file: ChangedFile; round?: ChangedFile[] }) {
  const language = useUiLanguage();
  const { readChange } = useConversationHost();
  const theme = useConversationTheme();
  const container = useRef<HTMLDivElement>(null);
  const [status, setStatus] = useState('changes.loading');
  const [error, setError] = useState('');
  const [binary, setBinary] = useState(false);
  const [diff, setDiff] = useState<CodeDiffView>();
  const split = useSettingsStore(state => state.effectiveSettings['gui.diffLayout'] === 'split');
  useLayoutEffect(() => { diff?.setSplit(split); }, [diff, split]);
  const before = file.changes[0]!.change.before;
  const after = file.changes.at(-1)!.change.after;
  useEffect(() => {
    const controller = new AbortController();
    let dispose: (() => void) | undefined;
    setDiff(undefined);
    setStatus('changes.loading'); setError(''); setBinary(false);
    void Promise.all([readRoundChange(readChange, sessionId, file, controller.signal), import('./codeDiffView'), import('./codeLanguage')])
      .then(async ([change, { createCodeDiffView }, { loadCodeLanguage }]) => {
        const syntax = await loadCodeLanguage('', change.path);
        if (controller.signal.aborted || !container.current) return;
        const view = await createCodeDiffView(container.current, change.before ?? '', change.after ?? '', syntax, theme === 'vs-dark', controller.signal,
          language, useSettingsStore.getState().effectiveSettings['gui.diffLayout'] === 'split');
        if (controller.signal.aborted) { view.destroy(); return; }
        dispose = () => view.destroy();
        setDiff(view);
        setStatus('');
      }).catch((error: unknown) => { if (!controller.signal.aborted) {
        if (isBinaryFileChange(error)) { setBinary(true); setStatus('changes.binary'); }
        else { setError(String(error)); setStatus('changes.failed'); }
      } });
    return () => { controller.abort(); dispose?.(); };
  }, [readChange, sessionId, file, theme, language]);
  return <section aria-label={t(language, 'changes.diffTitle', { path: file.path })} className="reader-diff">
      {(round || diff) && <div className="reader-diff__toolbar">
        {round && <NativeSelect aria-label={t(language, 'changes.selectFile')} title={file.path} value={file.key}
          onChange={event => {
            const selected = round.find(item => item.key === event.target.value);
            if (selected) requestReader(sessionId, { kind: 'diff', file: selected, round });
          }}>
          {round.map((item, i) => <option key={item.key} value={item.key}>{i + 1} / {round.length} · {item.path}</option>)}
        </NativeSelect>}
        {diff && <>
          <span>{t(language, 'changes.regions', { count: diff.count })}</span>
          <IconButton className="reader-diff__previous" icon="chevronDown" size="compact"
            aria-label={t(language, 'changes.previous')} disabled={!diff.count} onClick={() => diff.move(-1)} />
          <IconButton icon="chevronDown" size="compact" aria-label={t(language, 'changes.next')}
            disabled={!diff.count} onClick={() => diff.move(1)} />
        </>}
      </div>}
      {status && <small role="status">{t(language, status)}</small>}
      {error && <p role="alert">{error}</p>}
      {binary && <div className="conversation-diff-binary">{t(language, 'changes.binaryDescription')}<small>{before.exists ? t(language, 'changes.beforeSize', { size: before.sizeBytes ?? t(language, 'changes.unknown') }) : t(language, 'changes.beforeAbsent')} · {after.exists ? t(language, 'changes.afterSize', { size: after.sizeBytes ?? t(language, 'changes.unknown') }) : t(language, 'changes.afterAbsent')}</small></div>}
      <div ref={container} className="conversation-diff-editor" />
    </section>;
}
