import { IconButton, RadioSegment, SegmentedControl } from '../../ui-components';
import { InterfaceLoadBoundary } from '../shared/InterfaceUpdateNotice';
import { loadInterfaceModule } from '../../services/interfaceUpdates';
import React, { lazy, Suspense, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { localizedError, t, type UiLanguage } from '../../i18n';
import { fileLinkLocation, type SourcePosition } from './resourceLinks';
import { MarkdownContent } from './BufferedMarkdown';
import { MarkdownOutline, useMarkdownOutline } from './MarkdownOutline';
import { ReaderLanguage } from './markdownReader';
import { readDocumentText, type DocumentFormat } from './documentResources';
import './documentPreview.css';
import { UiPluginSlotView, useDisplayTheme } from '../../ui-plugins/UiPlugins';
import { useDocumentSource, type DocumentSourceView } from './ReaderHtmlActions';
import SourceFileView from './SourceFileView';
import { DocumentDownload } from './DocumentDownload';
import { ImageReview } from './ImageReview';
import { HtmlDocumentFrame } from './HtmlDocumentFrame';

const PdfDocumentPreview = lazy(() => loadInterfaceModule(() => import('./PdfDocumentPreview')));

function revealFragment(target: HTMLElement, focus: boolean) {
  target.scrollIntoView({ block: 'start' });
  const scroller = target.closest('.local-agent__resource-body') ?? target.ownerDocument.scrollingElement;
  const toolbar = target.closest('.document-preview')?.querySelector('.document-preview__file-toolbar');
  if (scroller && toolbar) {
    // The sticky toolbar belongs to this pane. Its actual height can change with font size.
    const overlap = toolbar.getBoundingClientRect().bottom - target.getBoundingClientRect().top;
    if (overlap > 0) scroller.scrollTop -= Math.ceil(overlap);
  }
  if (focus) {
    if (target.matches('h1,h2,h3,h4,h5,h6')) target.tabIndex = -1;
    target.focus({ preventScroll: true });
  }
}

function scrollToFragment(document: HTMLElement, fragment: string, focus: boolean): boolean {
  // Prefer the current document's actual target (footnote call, definition or return).
  // Upstream names remain valid for links opening this file from a different view.
  const target = document.querySelector<HTMLElement>('#' + CSS.escape(fragment))
    ?? document.querySelector<HTMLElement>(`[data-footnote-anchor="${CSS.escape(fragment)}"]`);
  if (target) {
    revealFragment(target, focus);
    return true;
  }
  const used = new Set<string>();
  for (const heading of document.querySelectorAll<HTMLElement>('h1,h2,h3,h4,h5,h6')) {
    // Existing #footnotes links refer to the generated heading, even in a localized Reader.
    const title = heading.dataset.footnoteAnchor === 'footnote-label' ? 'Footnotes' : heading.textContent;
    const base = (title ?? '').toLowerCase().trim()
      .replace(/[^\p{L}\p{M}\p{N}_ -]/gu, '').replace(/ /gu, '-');
    let id = base, occurrence = 0;
    while (used.has(id)) id = base + '-' + ++occurrence;
    if (id === fragment) { revealFragment(heading, focus); return true; }
    used.add(id);
  }
  return false;
}

function MarkdownDocument({ content, location, active, language, onOutline }: {
  content: string; location?: SourcePosition; active: boolean; language: UiLanguage; onOutline(headings: HTMLElement[]): void;
}) {
  const container = useRef<HTMLDivElement>(null);
  useMarkdownOutline(container, content, language, onOutline);
  const pending = useRef<MutationObserver | null>(null);
  const followedLocation = useRef<SourcePosition | undefined>(undefined);
  const follow = (fragment?: string, focus = false) => {
    pending.current?.disconnect();
    pending.current = null;
    const surface = container.current;
    if (!fragment || !surface) return;
    const reveal = () => {
      if (!scrollToFragment(surface, fragment, focus)) return false;
      followedLocation.current = location;
      return true;
    };
    if (reveal() || !surface.querySelector('[aria-busy="true"]')) return;
    const observe = new MutationObserver(() => {
      if (reveal() || !surface.querySelector('[aria-busy="true"]')) {
        observe.disconnect();
        pending.current = null;
      }
    });
    observe.observe(surface, { childList: true, subtree: true, attributes: true, attributeFilter: ['aria-busy'] });
    pending.current = observe;
  };
  useLayoutEffect(() => {
    // Reopening a tab preserves manual scrolling. An explicit file link supplies a new location.
    if (active && followedLocation.current !== location) follow(location?.fragment);
    return () => pending.current?.disconnect();
  }, [location, content, active]);
  const followLink = (event: React.MouseEvent<HTMLDivElement>) => {
    const href = event.target instanceof Element ? event.target.closest('a[href]')?.getAttribute('href') : null;
    if (!href || !/^[?#]/u.test(href) || event.defaultPrevented) return;
    const fragment = fileLinkLocation(href)?.fragment;
    if (!fragment) return;
    event.preventDefault();
    follow(fragment, true);
  };
  return <div className="document-preview__markdown" ref={container} onClickCapture={followLink} onAuxClickCapture={followLink}>
    <ReaderLanguage.Provider value={language}>
      <MarkdownContent active={active} documentPreview>{content}</MarkdownContent>
    </ReaderLanguage.Provider>
  </div>;
}

export function DocumentPreview({ sourceView, blob, format, filename, language, readingKey, location, actions, active = true, pluginPath }: { sourceView?: DocumentSourceView; pluginPath?: string; active?: boolean; blob: Blob; format: DocumentFormat | 'image'; filename: string; language: UiLanguage; readingKey?: string; location?: SourcePosition; actions?: React.ReactNode }) {
  const theme = useDisplayTheme();
  const [source, setSource] = useState<{ blob: Blob; text: string } | null>(null);
  const [imageUrl, setImageUrl] = useState('');
  const viewGroup = React.useId();
  const [showSource, toggleSource] = useDocumentSource(sourceView);
  const [headings, setHeadings] = useState<HTMLElement[]>([]);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let active = true;
    setError(null);
    const url = format === 'image' ? URL.createObjectURL(blob) : '';
    setImageUrl(url);
    if (format !== 'pdf' && format !== 'image') void readDocumentText(blob).then((text) => { if (active) setSource({ blob, text }); })
      .catch((reason: unknown) => { if (active) setError(reason instanceof Error ? reason.message : String(reason)); });
    return () => { active = false; if (url) URL.revokeObjectURL(url); };
  }, [blob, format]);
  const content = source?.blob === blob ? source.text : null;
  const loading = <p role="status">{t(language, 'preview.readDocument')}</p>;
  return <div className="document-preview" data-format={format}>
    <div className="document-preview__toolbar document-preview__file-toolbar" aria-label={t(language, 'preview.documentActions')}>
      {format !== 'markdown' && <span className="document-preview__format">{format === 'image' ? t(language, 'preview.image') : format.toUpperCase()}</span>}
      <div className="document-preview__actions">
        {format === 'markdown' && <SegmentedControl className="document-preview__mode" role="radiogroup"
          aria-label={t(language, 'preview.documentView')}>
          <RadioSegment name={viewGroup} checked={!showSource} value="markdown" onChange={toggleSource}>
            {t(language, 'preview.rendered')}
          </RadioSegment>
          <RadioSegment name={viewGroup} checked={showSource} value="source" onChange={toggleSource}>
            {t(language, 'preview.sourceFile')}
          </RadioSegment>
        </SegmentedControl>}
        <div className="document-preview__tools">
          {format === 'markdown' && active && !showSource && headings.length > 0 &&
            <MarkdownOutline headings={headings} language={language} reveal={target => revealFragment(target, true)} />}
          {actions}
          {format === 'html' && <IconButton icon="code" className="reader-icon-button" aria-pressed={showSource} onClick={toggleSource}
            aria-label={showSource ? t(language, 'preview.back') : t(language, 'preview.source')} />}
          <DocumentDownload blob={blob} filename={filename} language={language} />
        </div>
      </div>
    </div>
    {error ? <p role="alert" className="local-agent__resource-error" title={error}>{localizedError(language, error)}</p>
      : showSource ? (content === null ? loading : <SourceFileView content={content} filename={filename} viewKey={`${readingKey ?? filename}:source`} wrap />)
        : format === 'image' ? <div className="document-preview__image-surface">
          <ImageReview source={imageUrl || undefined} alt={filename} imageClassName="document-preview__image"
            onError={() => setError(t(language, 'preview.imageError', { file: filename }))} />
        </div> : <UiPluginSlotView pluginPath={pluginPath} slot={`document.${format}`} input={{ kind: 'document', blob, format, filename, locale: language, theme }}>
          {format === 'pdf' ? <InterfaceLoadBoundary><Suspense fallback={loading}><PdfDocumentPreview blob={blob} language={language} readingKey={readingKey} /></Suspense></InterfaceLoadBoundary>
            : content === null ? loading
            : format === 'html' ? <HtmlDocumentFrame content={content} title={filename} />
              : <MarkdownDocument content={content} location={location} active={active} language={language} onOutline={setHeadings} />}
          </UiPluginSlotView>}
  </div>;
}
