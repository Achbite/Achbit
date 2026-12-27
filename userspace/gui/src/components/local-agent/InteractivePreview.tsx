import { Button, IconButton, UiIcon, type IconButtonProps } from '../../ui-components';
import { hasNativeBrowser } from '../../services/nativeBrowser';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { t } from '../../i18n';
import { PreviewDesignDock, type PreviewPanel } from './PreviewDesignDock';
import { useAutoDismiss } from '../shared/useAutoDismiss';
import { useDismissibleLayer } from '../shared/useDismissibleLayer';
import { focusOpenedPanel, returnFocusTo, useInteractionFocus } from '../shared/interactionFocus';
import { DocumentDownload } from './DocumentDownload';
import { ReaderFileLocation } from './ReaderFileLocation';
import { ReaderHtmlActions, useDocumentSource, type DocumentSourceView, type ReaderBrowserActions } from './ReaderHtmlActions';
import { ContentImageSave } from './ContentImageSave';
import { previewImage } from './previewImage';
import { fitPopover } from './fitPopover';
import React, { createContext, useContext, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { ArtifactProjection, SessionProjection } from '@achbit/protocol';
import { useDisplayTheme } from '../../ui-plugins/UiPlugins';
import { useUiLanguage } from '../../useUiLanguage';
import { useConversationHost } from './ConversationHost';
import { useConversationRowState, useRetainConversationPreview } from './ConversationVirtualRow';
import { readDocumentText } from './documentResources';
import { artifactReaderTarget, isArchivedHtml, requestReader } from './readerState';
import { CodeContent } from './RichContent';
import { interactivePreviewDocument, previewArtifactId } from './interactivePreviewFrame';
import { PreviewCheckSummary } from './PreviewCheckSummary';
import { readPreviewCheck, previewCheckState, type PreviewCheck } from './previewChecks';
import './interactivePreview.css';
import { usePreviewSurfaceSize } from './usePreviewSurfaceSize';
import { RichContentScope } from './RichContentIdentity';
import { useUiOwner } from '../../ui-ownership/useUiOwner';

export const PreviewArtifactsScope = createContext<(Pick<SessionProjection, 'sessionId' | 'artifacts'> & {
  anchorPreview?: (node: HTMLElement, focusOffset?: number) => void;
}) | null>(null);

export function InlineInteractivePreview({ source, pending }: { source: string; pending: boolean }) {
  const scope = useContext(PreviewArtifactsScope);
  const language = useUiLanguage();
  // Only conversation presentation opts in. Quoted code in a document remains code.
  if (!scope) return <CodeContent code={source} language="achbit-preview" streaming={pending} />;
  if (pending) return <div className="interactive-preview interactive-preview--pending" role="status">{t(language, 'preview.preparing')}</div>;
  const artifactId = previewArtifactId(source);
  const artifact = scope.artifacts.find(item => item.artifactId === artifactId);
  const error = !artifactId ? t(language, 'preview.invalid')
    : !artifact ? t(language, 'preview.missing')
      : !isArchivedHtml(artifact)
        ? t(language, 'preview.html') : null;
  if (error) return <div className="interactive-preview" role="alert">{error}</div>;
  return <ArtifactInteractivePreview key={`${scope.sessionId}:${artifactId}`} sessionId={scope.sessionId} artifact={artifact!} inline />;
}

function PreviewAction({ labelled, icon, ...props }: IconButtonProps & { labelled: boolean }) {
  return labelled ? <Button {...props}><UiIcon name={icon} size={14} />{props['aria-label']}</Button> : <IconButton icon={icon} {...props} />;
}

/** Both placements read the same immutable artifact; each view owns its temporary interaction state. */
export function ArtifactInteractivePreview({ sessionId, artifact, inline = false, browser, sourceView }: {
  sessionId: string; artifact: ArtifactProjection; inline?: boolean; browser?: ReaderBrowserActions; sourceView?: DocumentSourceView;
}) {
  const language = useUiLanguage();
  const host = useConversationHost();
  const contentTarget = useContext(RichContentScope);
  const target = { ...(inline ? contentTarget : null), sessionId, artifactId: artifact.artifactId, location: inline ? 'inline' as const : 'reader' as const };
  const identity = useUiOwner('conversation.preview', undefined, target);
  const frame = useRef<HTMLIFrameElement>(null);
  const retain = useRetainConversationPreview();
  const [source, setSource] = useState<{ blob: Blob; text: string } | null>(null);
  const content = source?.text ?? null;
  const [error, setError] = useState<string | null>(null);
  const [revision, setRevision] = useState(0);
  const [ready, setReady] = useState(false);
  const [check, setCheck] = useState<PreviewCheck | null>(null);
  const [showSource, toggleSource] = useDocumentSource(sourceView);
  const [height, setHeight] = useConversationRowState<number | null>(`preview:${artifact.artifactId}:flowHeight`, null);
  const [page, setPage] = useConversationRowState(`preview:${artifact.artifactId}:viewportPage`, false);
  const [widths, setWidths] = useConversationRowState(`preview:${artifact.artifactId}:widths`, { preferred: 0, minimum: 0 });
  const slot = useRef<HTMLElement>(null);
  const surface = useRef<HTMLDivElement>(null);
  const available = usePreviewSurfaceSize(surface, !page && !showSource && widths.minimum > 0);
  const scale = !page && available.width > 0 && widths.minimum > available.width ? available.width / widths.minimum : 1;
  const { anchorPreview } = useContext(PreviewArtifactsScope) ?? {};
  const [expanded, setExpanded] = useConversationRowState(`preview:${artifact.artifactId}:expanded`, false);
  const limit = useRef<HTMLDivElement>(null);
  const flow = inline && !page && height !== null;
  const limitHeight = usePreviewSurfaceSize(limit, flow).height;
  const long = flow && limitHeight > 0 && height * scale > limitHeight + 1;
  const showFrame = !showSource && content !== null;
  const hasExcerpt = long && showFrame;
  const clipped = hasExcerpt && !expanded;
  const disclosureKey = `preview:${contentTarget?.rowKey}:${contentTarget?.contentKey}:${contentTarget?.nodeOffset}:${artifact.artifactId}`;
  const bodyId = useId();
  const interacted = useRef(false);
  const focusOffset = useRef<number | null>(null);
  useLayoutEffect(() => {
    if (expanded && focusOffset.current !== null && surface.current) {
      anchorPreview?.(surface.current, focusOffset.current);
      focusOffset.current = null;
    }
  }, [expanded, anchorPreview]);
  useEffect(() => {
    if (expanded && ready && !showSource && limitHeight > 0 && !long) setExpanded(false);
  }, [expanded, ready, showSource, limitHeight, long, setExpanded]);
  const [toolsOpen, setToolsOpen] = useState(false);
  const [panel, setPanel] = useState<PreviewPanel>(null);
  const selectedSession = useLocalAgentStore(state => state.sessionId);
  const [frameFocused, setFrameFocused] = useState(false);
  const [frameHovered, setFrameHovered] = useState(false);
  useEffect(() => {
    if (!frameHovered) return;
    // A move back to the host may be delivered without a pointerout in the frame.
    const leave = () => setFrameHovered(false);
    window.addEventListener('pointermove', leave, { capture: true, once: true });
    window.addEventListener('blur', leave, { once: true });
    return () => {
      window.removeEventListener('pointermove', leave, true);
      window.removeEventListener('blur', leave);
    };
  }, [frameHovered]);
  const trigger = useRef<HTMLButtonElement>(null), tools = useRef<HTMLDivElement>(null);
  const toolsId = useId(), interaction = useInteractionFocus();
  useDismissibleLayer({ open: toolsOpen, roots: [trigger, tools], trigger, onDismiss: () => setToolsOpen(false) });
  useLayoutEffect(() => {
    if (toolsOpen && tools.current) focusOpenedPanel(tools.current, tools.current.querySelector('button:not(:disabled)'), interaction);
  }, [toolsOpen, interaction]);
  const finishTool = () => {
    if (!toolsOpen) return;
    setToolsOpen(false); returnFocusTo(trigger.current, interaction, tools.current);
  };
  const [previouslyLoaded, setPreviouslyLoaded] = useConversationRowState(`preview:${artifact.artifactId}:loaded`, false);
  const [reloaded, setReloaded] = useState(previouslyLoaded);
  useAutoDismiss(reloaded && ready, () => setReloaded(false));
  const title = artifact.label.split(/[\\/]/u).at(-1) || t(language, 'preview.title');
  useEffect(() => {
    const controller = new AbortController();
    setSource(null); setError(null); setCheck(null); setReady(false); setFrameFocused(false); setFrameHovered(false); setPanel(null);
    void host.readArtifact(sessionId, artifact.artifactId, controller.signal).then(async blob => {
      const text = await readDocumentText(blob);
      if (!controller.signal.aborted) setSource({ blob, text });
    }).catch(reason => { if (!controller.signal.aborted) setError(String(reason)); });
    return () => controller.abort();
  }, [host, sessionId, artifact.artifactId, revision]);
  const prepared = useMemo(() => content === null ? undefined : interactivePreviewDocument(content, inline), [content, inline]);
  const design = prepared?.design; const document = prepared?.srcDoc;
  useEffect(() => {
    const receive = (event: MessageEvent) => {
      if (!frame.current || event.source !== frame.current.contentWindow || event.data?.type !== 'achbit:preview') return;
      const data = event.data;
      if (data.kind === 'resize' && Number.isFinite(data.height) && data.height >= 0) {
        if (flow && interacted.current && surface.current && frame.current.ownerDocument.activeElement === frame.current
          && data.height !== data.viewportHeight && !data.viewport && !data.useRoomHeight) {
          anchorPreview?.(surface.current);
        }
        interacted.current = false;
        setPage(data.viewport === true);
        const preferred = Number.isFinite(data.preferredWidth) && data.preferredWidth > 0 ? data.preferredWidth : 0;
        const minimum = Number.isFinite(data.minimumWidth) && data.minimumWidth > 0 ? Math.min(preferred, data.minimumWidth) : 0;
        setWidths(old => old.preferred === preferred && old.minimum === minimum ? old : { preferred, minimum });
        // A 100vh page can simply echo its viewport. Leave responsive sizing in
        // charge; content shorter or longer than the frame supplies a real height.
        if (data.useRoomHeight === true) setHeight(null);
        else if (data.viewport !== true && data.height > 0 && data.height !== data.viewportHeight) setHeight(data.height);
      } else if (data.kind === 'ready') {
        setReady(true); setPreviouslyLoaded(true); retain();
      } else if (data.kind === 'check') {
        const report = readPreviewCheck(data);
        if (report) setCheck(report);
      } else if (data.kind === 'focus' && inline) {
        const active = data.focused === true && frame.current.ownerDocument.activeElement === frame.current;
        setFrameFocused(active);
        if (active && clipped && Number.isFinite(data.bottom) && data.bottom <= frame.current.clientHeight
          && surface.current && surface.current.offsetTop + data.bottom * scale > limitHeight - 60) {
          focusOffset.current = data.bottom * scale;
          setExpanded(true);
        }
      } else if (data.kind === 'hover' && inline) {
        setFrameHovered(data.hovered === true);
      } else if (data.kind === 'interaction') {
        interacted.current = true;
        retain(); setReloaded(false); setToolsOpen(false); setPanel(null);
      } else if (data.kind === 'error' && typeof data.message === 'string' && data.message.trim()) {
        setError(previous => previous ?? data.message.slice(0, 512));
      }
    };
    window.addEventListener('message', receive);
    return () => window.removeEventListener('message', receive);
  }, [inline, retain, setPage, setHeight, setWidths, setPreviouslyLoaded, flow, anchorPreview, clipped, scale, limitHeight, setExpanded]);
  const theme = useDisplayTheme();
  useLayoutEffect(() => {
    if (ready) frame.current?.contentWindow?.postMessage({ type: 'achbit:preview-theme', theme }, '*');
  }, [ready, theme]);
  // The outer card spans the conversation/Reader allocation. The surface and
  // iframe *inside* it instead reflect our last fit, so neither is a reset key.
  useLayoutEffect(() => {
    const element = slot.current, child = frame.current?.contentWindow;
    if (!ready || showSource || !element || !child) return;
    let previous = 0;
    const sync = () => {
      const width = element.clientWidth;
      if (width > 0 && width !== previous) { previous = width; child.postMessage({ type: 'achbit:preview-space', width }, '*'); }
    };
    sync(); const observer = new ResizeObserver(sync); observer.observe(element);
    return () => observer.disconnect();
  }, [ready, showSource, revision, document]);
  const sourceLabel = t(language, showSource ? 'preview.back' : 'preview.source');
  const reloadLabel = t(language, 'preview.reload');
  const openLabel = t(language, 'preview.design.reader');
  const moreLabel = t(language, 'preview.more');
  const labelled = inline && (!!design || (!!artifact.label.trim() && !/\.html?$/iu.test(title.trim())));
  useLayoutEffect(() => {
    if (toolsOpen && labelled) return fitPopover(tools.current, 'preview');
  }, [toolsOpen, labelled]);
  const readerAction = <IconButton {...identity.action('open-reader', 'click')} icon="expand" size="compact" aria-label={openLabel}
    onClick={() => { setToolsOpen(false); requestReader(sessionId, artifactReaderTarget(artifact, 'delivery')); }} />;
  const appUrl = design?.applicationUrl;
  const { workspaceId, logicalPath } = artifact;
  const reference = workspaceId && logicalPath ? { workspaceId, logicalPath } : null;
  const resolve = async () => reference ? (await host.resources.resolveResourceReference(sessionId, reference)).path
    : logicalPath || artifact.uri || artifact.artifactId;
  const actions = <>
      {!inline && browser && <>
        <ReaderFileLocation active={browser.active} language={language} resolve={resolve} copy={host.copyText} />
        {reference && source && <ReaderHtmlActions {...browser} language={language} resolve={resolve}
          archive={{ sessionId, reference, blob: source.blob }} />}
      </>}
      <PreviewAction labelled={labelled} {...identity.action('toggle-source', 'click')} icon="code" size={inline ? 'compact' : 'standard'}
        aria-label={sourceLabel} aria-pressed={showSource} disabled={content === null}
        onClick={() => { toggleSource(); setFrameHovered(false); setPanel(null); retain(); finishTool(); }} />
      <ContentImageSave icon={inline ? 'download' : 'image'} withLabel={labelled} {...identity.action('save', 'click')} disabled={!ready || showSource}
        createImage={signal => previewImage(frame.current?.contentWindow ?? null, title, signal)} />
      <PreviewAction labelled={labelled} {...identity.action('reload', 'click')} icon="refresh" size={inline ? 'compact' : 'standard'} aria-label={reloadLabel}
        onClick={() => { setSource(null); setRevision(value => value + 1); setReloaded(false); retain(); finishTool(); }} />
      {appUrl && selectedSession === sessionId && hasNativeBrowser() && <Button {...identity.action('open-application', 'click')} size="compact" title={appUrl}
        onClick={() => { finishTool(); requestReader(sessionId, { kind: 'browser', url: appUrl }); }}>{t(language, 'preview.design.app', { host: new URL(appUrl).host })}</Button>}
  </>;
  return <section ref={slot} {...identity.part('frame')} aria-label={title} tabIndex={inline ? 0 : undefined}
    data-frame-focused={inline && frameFocused || undefined} data-frame-hovered={inline && frameHovered || undefined}
    data-preview-check={error ? 'error' : check && ready ? previewCheckState(check) : undefined}
    data-preview-ready={ready} data-preview-revision={revision} data-preview-titled={labelled || undefined}
    className={`interactive-preview interactive-preview${inline ? '--inline' : '--reader'}`} data-preview-artifact={artifact.artifactId}
    style={!page && !showSource && widths.preferred > 0 ? { '--preview-ideal-width': `${widths.preferred}px` } as React.CSSProperties : undefined}
    data-viewport-page={inline && page || undefined} data-show-source={showSource || undefined} data-preview-design={!!design || undefined}>
    {inline ? <div className="interactive-preview__controls" role="group" aria-label={title}>
      {labelled && <strong className="interactive-preview__name" title={title}>{title}</strong>}
      <div ref={tools} id={toolsId} data-native-overlay={labelled && toolsOpen ? '' : undefined} className="interactive-preview__options" role="group" aria-label={moreLabel} tabIndex={-1} hidden={!toolsOpen}>{actions}
        {toolsOpen && !showSource && ready && <PreviewCheckSummary language={language} report={check}
          scriptError={!!error} artifactId={artifact.artifactId} finish={finishTool} />}
      </div>
      <IconButton {...identity.action('more', 'click')} ref={trigger} icon="more" size="compact" aria-label={moreLabel}
        title={moreLabel}
        aria-expanded={toolsOpen} aria-controls={toolsId} onClick={() => setToolsOpen(open => !open)} />
      {readerAction}
    </div> : <header className="interactive-preview__toolbar document-preview__toolbar document-preview__file-toolbar"
      aria-label={t(language, 'preview.actions')}>
      <span className="document-preview__format" title={title}>HTML</span>
      <div className="document-preview__actions">{actions}
        {source && <DocumentDownload blob={source.blob} filename={logicalPath || title} language={language} />}
      </div>
    </header>}
    <div id={bodyId} className="interactive-preview__body" data-clipped={clipped || undefined}>
      {flow && <div className="interactive-preview__limit" aria-hidden="true" ref={limit} />}
      {error && <p className="interactive-preview__status" role="alert">{error}</p>}
      {!error && !ready && <p className="interactive-preview__status" role="status">{t(language, 'preview.loading')}</p>}
      {!error && reloaded && ready && <small className="interactive-preview__status" role="status">{t(language, 'preview.reloaded')}</small>}
      <div className="interactive-preview__source" hidden={!showSource}>{showSource && content !== null && <RichContentScope.Provider value={{ ...target, contentKey: 'preview-source' }}><CodeContent code={content} language="html" /></RichContentScope.Provider>}</div>
      <div ref={surface} className="interactive-preview__surface" hidden={!showFrame}
        data-conversation-disclosure={inline ? disclosureKey : undefined}
        data-preview-layout={page ? 'adaptive' : 'flow'}
        style={!page && height !== null ? { '--preview-flow-height': `${height * scale}px` } as React.CSSProperties : undefined}>
        {document !== undefined && <iframe ref={frame} key={revision} className="interactive-preview__frame" aria-label={title} sandbox="allow-scripts"
          srcDoc={document} style={scale < 1 ? { position: 'absolute', inset: '0 auto auto 0', width: widths.minimum,
            height: `${100 / scale}%`, transformOrigin: 'top left', transform: `scale(${scale})` } : undefined} />}
      </div>
    </div>
    {hasExcerpt && <Button {...identity.action('toggle-height', 'click')} className="interactive-preview__expand"
      aria-controls={bodyId} aria-expanded={expanded} data-conversation-disclosure={`${disclosureKey}:end`}
      onClick={event => {
        // Reveal content below the reading position. On collapse keep the button in reach.
        anchorPreview?.(expanded ? event.currentTarget : surface.current!);
        setExpanded(!expanded);
        retain();
      }}>
      {t(language, expanded ? 'preview.collapseInline' : 'preview.expandInline')}<UiIcon name="chevronDown" size={14} />
    </Button>}
    {design && ready && !error && <PreviewDesignDock key={revision} design={design} frame={frame} visible={!showSource}
      language={language} identity={identity} panel={panel} setPanel={setPanel} retain={retain} />}
  </section>;
}
