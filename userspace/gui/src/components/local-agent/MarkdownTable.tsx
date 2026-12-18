import { IconButton } from '../../ui-components';
import { useConversationHost } from './ConversationHost';
import { showContentDialog } from '../shared/interactionFocus';
import { ContentImageSave } from './ContentImageSave';
import { elementImage } from './contentImage';
import React, { memo, useContext, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { t, normalizeUiLanguage } from '../../i18n';
import { useSettingsStore } from '../../state/settingsStore';
import AchbitShellIcon from '../shared/AchbitShellIcon';
import { RichContentScope } from './RichContentIdentity';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import { bindViewerZoom, captureZoomAnchor, restoreZoomAnchor } from './viewerZoom';
import './viewerDialog.css';

type ContentElement = React.ReactElement<{ children?: React.ReactNode; 'data-column'?: string }>;
const isElement = (node: React.ReactNode): node is ContentElement => React.isValidElement(node);

function textContent(node: React.ReactNode): string {
  return React.Children.toArray(node).map((child) => isElement(child) ? textContent(child.props.children)
    : typeof child === 'string' || typeof child === 'number' ? String(child) : '').join('');
}

/** Only add line-break opportunities at existing separators; copied code stays verbatim. */
function readableCode(children: React.ReactNode): React.ReactNode {
  return React.Children.map(children, (child) => {
    if (!isElement(child)) return child;
    if (child.type === 'code' && typeof child.props.children === 'string') {
      const parts = child.props.children.split('/');
      if (parts.length < 2) return child;
      return React.cloneElement(child, {}, parts.map((part, index) => <React.Fragment key={index}>
        {part}{index < parts.length - 1 && <>/<wbr /></>}
      </React.Fragment>));
    }
    return React.cloneElement(child, {}, readableCode(child.props.children));
  });
}

export const MarkdownTable = memo(function MarkdownTable({ children }: { children?: React.ReactNode }) {
  const target = useContext(RichContentScope);
  const identity = useUiOwner('conversation.table', undefined, { ...target });
  const language = useSettingsStore((state) => normalizeUiLanguage(state.effectiveSettings['workbench.language']));
  const titleId = useId();
  const host = useConversationHost();
  const [copyState, setCopyState] = useState<'copied' | 'error'>();
  useEffect(() => {
    if (!copyState) return;
    const timer = window.setTimeout(() => setCopyState(undefined), copyState === 'error' ? 4000 : 1600);
    return () => window.clearTimeout(timer);
  }, [copyState]);
  async function copyTable() {
    const table = viewport.current?.querySelector('table');
    if (!table) return;
    const text = Array.from(table.rows, row => Array.from(row.cells,
      cell => cell.innerText.replace(/[\r\n\t]+/gu, ' ').trim()).join('\t')).join('\n');
    try { await host.copyText(text); setCopyState('copied'); }
    catch { setCopyState('error'); }
  }
  const viewport = useRef<HTMLDivElement>(null);
  const dialog = useRef<HTMLDialogElement>(null);
  const dialogBody = useRef<HTMLDivElement>(null);
  const zoomAnchor = useRef<{ element: Element; point: ReturnType<typeof captureZoomAnchor> } | null>(null);
  const [zoom, setZoom] = useState(1);
  const [expanded, setExpanded] = useState(false);
  const [overflowing, setOverflowing] = useState(false);
  const [scrolled, setScrolled] = useState(false);
  const table = useMemo(() => {
    const sections = React.Children.toArray(children).filter(isElement);
    const rows = sections.flatMap((section) => React.Children.toArray(section.props.children).filter(isElement));
    const widths: number[] = [];
    for (const row of rows) {
      React.Children.toArray(row.props.children).filter(isElement).forEach((cell, column) => {
        widths[column] = Math.max(widths[column] ?? 0, textContent(cell.props.children).length);
      });
    }
    const content = sections.map((section) => React.cloneElement(section, {},
      React.Children.map(section.props.children, (row) => {
        if (!isElement(row)) return row;
        let column = 0;
        return React.cloneElement(row, {}, React.Children.map(row.props.children, (cell) => {
          if (!isElement(cell)) return cell;
          const length = widths[column++];
          return React.cloneElement(cell, { 'data-column': length <= 20 ? 'compact' : length <= 60 ? 'label' : 'prose' }, readableCode(cell.props.children));
        }));
      })));
    return { content, columns: widths.length, rows: Math.max(0, rows.length - 1) };
  }, [children]);

  useLayoutEffect(() => {
    const element = viewport.current!;
    const tableNode = element.querySelector('table')!;
    const first = tableNode.rows[0]?.cells[0];
    const measure = () => {
      const width = element.clientWidth;
      setOverflowing(element.scrollWidth > width + 1);
      // A pinned label must leave room to read and hit the other columns, including in a split pane.
      element.toggleAttribute('data-leading-crowds', !!first && first.offsetWidth > width / 2);
    };
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    observer.observe(tableNode);
    if (first) observer.observe(first);
    // Only leading cells that can enter the reading viewport need compositor layers.
    const leading = new IntersectionObserver(entries => {
      for (const entry of entries) entry.target.toggleAttribute('data-pin-leading', entry.isIntersecting);
    }, { root: element.closest('.local-agent__resource-body, .local-agent__body'), rootMargin: '100% 0px' });
    for (const row of tableNode.rows) leading.observe(row);
    measure();
    return () => { observer.disconnect(); leading.disconnect(); };
  }, [table]);
  useEffect(() => {
    const element = dialog.current!;
    if (expanded && !element.open) showContentDialog(element, dialogBody.current);
    else if (!expanded && element.open) element.close();
    const body = dialogBody.current;
    if (!expanded || !body) return;
    return bindViewerZoom(body, 'modified', (factor, origin) => {
      const cell = document.elementFromPoint(origin.x, origin.y)?.closest('th, td');
      const content = cell && body.contains(cell) ? cell : body.querySelector('table')!;
      zoomAnchor.current = { element: content, point: captureZoomAnchor(body, content, origin) };
      setZoom(previous => Math.min(4, Math.max(.5, previous * factor)));
    });
  }, [expanded]);
  useLayoutEffect(() => {
    const captured = zoomAnchor.current;
    if (captured && dialogBody.current) restoreZoomAnchor(dialogBody.current, captured.element, captured.point);
    zoomAnchor.current = null;
  }, [zoom]);

  return <div className="conversation-table" data-wide={table.columns >= 4}>
    <div className="conversation-table-toolbar">
      <span className="conversation-table-hint" style={{ visibility: overflowing ? 'visible' : 'hidden' }} aria-hidden={!overflowing}>
        {t(language, 'conversation.markdownTable.scrollHorizontally')}
      </span>
      {copyState === 'error' && <small role="alert">{t(language, 'conversation.markdownTable.copyFailed')}</small>}
      <div className="conversation-table-actions">
        <IconButton icon={copyState === 'copied' ? 'check' : 'copy'} size="compact" onClick={() => void copyTable()}
          aria-label={copyState === 'copied' ? (t(language, 'conversation.markdownTable.copied')) : (t(language, 'conversation.markdownTable.copyTable'))} />
        <ContentImageSave {...(target ? identity.action('save', 'click') : {})}
          createImage={() => elementImage(viewport.current?.querySelector('table') ?? null, 'table')} />
        <button {...(target ? identity.action('expand', 'click') : {})} type="button" aria-expanded={expanded} aria-haspopup="dialog" className="conversation-table-expand"
          title={t(language, 'conversation.markdownTable.expandTable')} aria-label={t(language, 'conversation.markdownTable.expandTable')} onClick={() => setExpanded(true)}>
          <AchbitShellIcon name="expand" />
        </button>
      </div>
    </div>
    <div className="conversation-table-scroll" ref={viewport} tabIndex={0} role="region"
      aria-label={t(language, 'conversation.markdownTable.scrollableTable')} data-scrolled={scrolled}
      onScroll={(event) => setScrolled(event.currentTarget.scrollLeft > 1)}>
      <table>{table.content}</table>
    </div>
    <dialog {...(target ? identity.part('dialog') : {})} ref={dialog} className="conversation-viewer-dialog conversation-table-dialog" aria-labelledby={titleId}
      onCancel={event => event.stopPropagation()}
      onKeyDown={event => event.stopPropagation()}
      onClose={() => { setExpanded(false); setZoom(1); zoomAnchor.current = null; }} onClick={(event) => { if (event.target === event.currentTarget) dialog.current?.close(); }}>
      {expanded && <>
        <header className="conversation-table-dialog-header">
          <div><strong id={titleId}>{t(language, 'conversation.markdownTable.table')}</strong><small>{t(language, 'conversation.markdownTable.rowsColumns', { rows: table.rows, columns: table.columns })}</small></div>
          <ContentImageSave {...(target ? identity.action('save-expanded', 'click') : {})}
            createImage={() => elementImage(viewport.current?.querySelector('table') ?? null, 'table')} />
          {zoom !== 1 && <button type="button" className="conversation-table-zoom-reset" title={t(language, 'conversation.markdownTable.resetZoom')}
            onClick={() => { zoomAnchor.current = null; setZoom(1); }}>{Math.round(zoom * 100)}%</button>}
          <button {...(target ? identity.action('close', 'click') : {})} type="button" className="conversation-table-close" aria-label={t(language, 'conversation.markdownTable.closeTable')} onClick={() => dialog.current?.close()}><AchbitShellIcon name="close" /></button>
        </header>
        <div ref={dialogBody} className="conversation-table-dialog-body" tabIndex={0}><table style={{ zoom }}>{table.content}</table></div>
      </>}
    </dialog>
  </div>;
});
