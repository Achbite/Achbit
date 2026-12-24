import React, { createContext, memo, startTransition, useContext, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { Fragment, jsx, jsxs } from 'react/jsx-runtime';
import { toJsxRuntime } from 'hast-util-to-jsx-runtime';
import { CodeContent, ImageContent } from './RichContent';
import { MathContent } from './MathContent';
import { MermaidContent } from './MermaidContent';
import { MarkdownTable } from './MarkdownTable';
import { formatDecisionProse, cachedMarkdown, completeMarkdown, StreamingMarkdownParser, type MarkdownBlock } from './streamingMarkdown';
import { StreamingTextBuffer } from './streamingText';
import { inlineAlternative, useReaderBlocks } from './markdownReader';
import { scopeFootnotes } from './markdownFootnotes';
import { parseMarkdownDocument, prioritizeMarkdown } from './markdownParseQueue';
import type { Element, ElementContent, Root, RootContent } from 'hast';
import './richContent.css';
import { artifactLinkId, parseLocalTarget, readableResourceLinks } from './resourceLinks';
import { documentFormat, imageMediaType, workspaceResourceLink } from './documentResources';
import { UiIcon, type UiIconName } from '../../ui-components';
import { ConversationBodyLinkScope } from './useConversationBodyLinks';
import { defaultUrlTransform } from 'react-markdown';
import 'katex/dist/katex.min.css';
import { InlineInteractivePreview } from './InteractivePreview';

import { RichContentScope } from './RichContentIdentity';
import { t } from '../../i18n';
import { useUiLanguage } from '../../useUiLanguage';

import { MarkdownLayout, MarkdownReading } from './MarkdownReading';

const FootnoteScope = createContext<string | undefined>(undefined);

function useFootnoteScope(text: string) {
  const id = useId();
  return text.includes('[^') ? `achbit-md-${id}-` : undefined;
}

const MarkdownBlockScope = createContext<{ key: string; start: number | undefined; streaming: boolean; copyPending: boolean; previewPending?: boolean } | null>(null);

/** Nested tables/fences share a parsed block, but have distinct source positions within it. */
function MarkdownNodeScope({ node, children }: { node?: Element; children: React.ReactNode }) {
  const content = useContext(RichContentScope);
  const block = useContext(MarkdownBlockScope);
  const start = node?.position?.start.offset;
  const target = content && block && block.start !== undefined && start !== undefined
    ? { ...content, blockKey: block.key, nodeOffset: String(start - block.start) } : null;
  return <RichContentScope.Provider value={target}>{children}</RichContentScope.Provider>;
}
const COMPONENTS = {
  pre: function MarkdownCode({ node, children }: { node?: Element; children?: React.ReactNode }) {
    const block = useContext(MarkdownBlockScope);
    const streaming = block?.streaming ?? false;
    const child = React.Children.toArray(children)[0];
    if (!React.isValidElement<{ className?: string; children?: React.ReactNode }>(child)) return <pre>{children}</pre>;
    const language = /language-([^\s]+)/.exec(child.props.className ?? '')?.[1] ?? '';
    const code = String(child.props.children ?? '');
    return <MarkdownNodeScope node={node}>{language === 'achbit-preview'
      ? <InlineInteractivePreview source={code} pending={streaming || !!block?.previewPending} />
      : language === 'mermaid' && !streaming
        ? <MermaidContent source={code} /> : <CodeContent code={code} language={language} streaming={streaming} copyPending={block?.copyPending} />}</MarkdownNodeScope>;
  },
  table: function ScopedMarkdownTable({ node, children }: { node?: Element; children?: React.ReactNode }) {
    return <MarkdownNodeScope node={node}><MarkdownTable>{children}</MarkdownTable></MarkdownNodeScope>;
  },
  img: function MarkdownImage({ src, alt, width, height }: React.ComponentPropsWithoutRef<'img'>) {
    return <ImageContent source={src ?? ''} alt={alt ?? ''} width={Number(width)} height={Number(height)} />;
  },
  span: function MarkdownSpan({ node, children, ...attributes }: React.ComponentPropsWithoutRef<'span'> & { node?: Element }) {
    if (attributes.className === 'conversation-math__pending') return <MarkdownStatus math />;
    if (attributes.className === 'reader-callout-title') {
      const kind = node?.properties.dataCalloutTitle;
      const icon = kind === 'NOTE' ? 'info' : kind === 'TIP' ? 'appearance' : 'warning';
      return <strong className="reader-callout-title"><UiIcon name={icon} size={16} />{children}</strong>;
    }
    const span = <span {...attributes}>{children}</span>;
    return attributes.className?.split(' ').includes('katex-display')
      ? <MarkdownNodeScope node={node}><MathContent>{span}</MathContent></MarkdownNodeScope> : span;
  },
  a: ScopedMarkdownLink,
  ul: ScopedMarkdownList,
};

// A file preview preserves its author's list markers. Conversation lists can
// replace bullets only if each item is one file link, without surrounding prose.
const FileLinkIcons = createContext<ReadonlyMap<Element, UiIconName> | null>(new Map());

function onlyElement(parent: Element) {
  const content = parent.children.filter(child => child.type !== 'text' || child.value.trim());
  return content.length === 1 && content[0].type === 'element' ? content[0] : null;
}

function fileListIcons(list: Element) {
  const icons = new Map<Element, UiIconName>();
  for (const item of list.children) {
    if (item.type === 'text' && !item.value.trim()) continue;
    if (item.type !== 'element' || item.tagName !== 'li') return null;
    const content = onlyElement(item);
    const link = content?.tagName === 'p' ? onlyElement(content) : content;
    if (link?.tagName !== 'a' || typeof link.properties.href !== 'string') return null;
    const href = link.properties.href;
    const path = parseLocalTarget(href)?.path ?? workspaceResourceLink(href)?.logicalPath;
    if (!path || !/\.[^./\\]+$/u.test(path)) return null;
    icons.set(link, imageMediaType(path) ? 'image' : documentFormat(path) ? 'artifact' : /\.log$/iu.test(path) ? 'terminal' : 'file');
  }
  return icons.size ? icons : null;
}

function ScopedMarkdownList({ node, children, ...attributes }: React.ComponentPropsWithoutRef<'ul'> & { node?: Element }) {
  const open = useContext(ConversationBodyLinkScope);
  const enabled = useContext(FileLinkIcons) !== null;
  const icons = open && enabled && node && fileListIcons(node);
  if (!icons) return <ul {...attributes}>{children}</ul>;
  return <FileLinkIcons.Provider value={icons}>
    <ul {...attributes} role="list" data-file-links="">{children}</ul>
  </FileLinkIcons.Provider>;
}

function ScopedMarkdownLink({ href, children, node, ...attributes }: React.ComponentPropsWithoutRef<'a'> & { node?: Element }) {
  const open = useContext(ConversationBodyLinkScope);
  const icons = useContext(FileLinkIcons);
  // An artifact URI is a conversation-scoped identifier, not a desktop URL.
  if (href && artifactLinkId(href) !== null) {
    if (!open) return <span>{children}</span>;
    return <a {...attributes} role="link" tabIndex={0} data-artifact-link={href} onClick={open} onAuxClick={open}
      onKeyDown={event => {
        if (event.key !== 'Enter' || event.repeat) return;
        event.preventDefault();
        event.currentTarget.click();
      }}>{children}</a>;
  }
  const target = !open && href && parseLocalTarget(href) ? defaultUrlTransform(href) : href;
  const icon = node && icons?.get(node);
  return <a {...attributes} href={target} onClick={open ?? undefined} onAuxClick={open ?? undefined}>
    {icon && <UiIcon name={icon} size={16} />}{children}
  </a>;
}

// Only a growing literal paragraph receives a short fade. Rich inline nodes
// retain their original links, ranges and Markdown ownership.
function StreamingParagraph({ children, node: _node, ...attributes }: React.ComponentPropsWithoutRef<'p'> & { node?: Element }) {
  const text = typeof children === 'string' ? children : '';
  const previous = useRef(text);
  const prefix = previous.current;
  useLayoutEffect(() => { previous.current = text; }, [text]);
  return <p {...attributes}>{prefix && text.length > prefix.length && text.startsWith(prefix)
    ? <>{prefix}<span key={prefix.length} className="local-agent__arrival">{text.slice(prefix.length)}</span></>
    : children}</p>;
}
const STREAMING_COMPONENTS = { ...COMPONENTS, p: StreamingParagraph };

// Cached documents can be reopened or shown twice. Reuse each immutable block's
// path layout, but assign footnote IDs and action owners separately on each mount.
const readingTrees = new WeakMap<Root, Root>();
function readingTree(tree: Root, scope?: string) {
  let reading = readingTrees.get(tree);
  if (!reading) {
    reading = readableResourceLinks(tree);
    readingTrees.set(tree, reading);
  }
  return scopeFootnotes(reading, scope);
}

const RenderedBlock = memo(function RenderedBlock({ block, provisional }: { block: MarkdownBlock; provisional: boolean }) {
  const scope = useContext(FootnoteScope);
  const tree = useMemo(() => readingTree(block.tree, scope), [block.tree, scope]);
  return <MarkdownBlockScope.Provider value={{ key: block.key, start: block.tree.children[0]?.position?.start.offset,
    streaming: block.streaming, copyPending: provisional && block.streaming, previewPending: block.previewPending }}>
    {toJsxRuntime(tree, { Fragment, jsx, jsxs, components: block.streaming ? STREAMING_COMPONENTS : COMPONENTS, passNode: true })}
  </MarkdownBlockScope.Provider>;
});

interface MarkdownContentProps { children: string; streaming?: boolean; decisionProse?: boolean; active?: boolean; documentPreview?: boolean }

function MarkdownBlocks({ blocks, provisional = false }: { blocks: MarkdownBlock[]; provisional?: boolean }) {
  return <>{blocks.map(block => <RenderedBlock key={block.key} block={block} provisional={provisional} />)}</>;
}

function MarkdownStatus({ math = false }: { math?: boolean }) {
  return <span role="status">{t(useUiLanguage(), math ? 'content.math.composing' : 'agent.chat.preparingText')}</span>;
}

// Bound synchronous work by both lines and characters, including unbroken paragraphs.
function firstPage(text: string): string {
  const prefix = text.slice(0, 4096);
  const lines = prefix.match(/^(?:[^\n]*\n){32}/u)?.[0];
  if (lines) return lines;
  // Keep unbroken source on one side of the boundary for native selection and find.
  return prefix.slice(0, prefix.lastIndexOf('\n') + 1);
}

// Only the file Reader offers a provisional, searchable source view. In a
// conversation even the first paragraph can depend on definitions at EOF.
function DocumentMarkdownBlocks({ text, decisionProse, blocks }: { text: string; decisionProse: boolean; blocks?: MarkdownBlock[] }) {
  const first = useMemo(() => blocks ? '' : firstPage(text), [blocks, text]);
  const visible = useMemo(() => blocks ?? new StreamingMarkdownParser().update(decisionProse ? formatDecisionProse(first) : first, true), [blocks, first, decisionProse]);
  const readerBlocks = useReaderBlocks(visible, text);
  // Keep completed prefix blocks mounted so an action started during parsing can finish.
  return <FileLinkIcons.Provider value={null}>
    <MarkdownBlocks blocks={readerBlocks} provisional={!blocks} />
    {!blocks && <pre className="conversation-markdown__pending-source">{text.slice(first.length)}</pre>}
  </FileLinkIcons.Provider>;
}

export const MarkdownContent = memo(function MarkdownContent(props: MarkdownContentProps) {
  const text = props.children;
  // A single literal paragraph has no grammar, inline resources or document-wide references.
  if (!props.streaming && !props.documentPreview && !props.decisionProse && text.length <= 24_000
    && text.trim() === text && /^[\p{L}\p{N} ，。？！、；：]+$/u.test(text)) {
    return <div className="conversation-markdown"><p>{text}</p></div>;
  }
  return <ParsedMarkdownContent {...props} />;
});

function ParsedMarkdownContent({ children: text, streaming = false, decisionProse = false, active = true, documentPreview = false }: MarkdownContentProps) {
  const scope = useFootnoteScope(text);
  const reading = useContext(MarkdownReading);
  const target = useContext(RichContentScope);
  const opening = !!reading.rowKey && target?.rowKey === reading.rowKey;
  const queued = useRef<AbortController | null>(null);
  useLayoutEffect(() => {
    if (opening && queued.current) prioritizeMarkdown(queued.current.signal);
  }, [opening]);
  const surface = useRef<HTMLDivElement>(null);
  const parser = useRef<StreamingMarkdownParser | null>(null);
  const lastLive = useRef<{ text: string; decisionProse: boolean; blocks: MarkdownBlock[] } | null>(null);
  const deferred = !streaming && text.length > 24_000;
  const parsed = useMemo(() => {
    if (deferred) { parser.current = null; return decisionProse ? undefined : cachedMarkdown(text); }
    parser.current ??= new StreamingMarkdownParser();
    return parser.current.update(decisionProse ? formatDecisionProse(text) : text, streaming);
  }, [deferred, text, decisionProse, streaming]);
  const [result, setResult] = useState<{ text: string; decisionProse: boolean; blocks?: MarkdownBlock[]; error?: string } | null>(null);
  const current = deferred && result?.text === text && result.decisionProse === decisionProse ? result : null;
  const blocks = current?.blocks ?? parsed;
  // Only retain what this mount actually committed, and only for that exact final text.
  const prior = lastLive.current;
  const displayed = blocks ?? (!documentPreview && prior?.text === text && prior.decisionProse === decisionProse ? prior.blocks : undefined);
  useLayoutEffect(() => {
    if (streaming && blocks) lastLive.current = { text, decisionProse, blocks };
    else if (blocks || !displayed) lastLive.current = null;
  }, [streaming, text, decisionProse, blocks, displayed]);
  useEffect(() => {
    if (!deferred || !active || blocks || current?.error) return;
    const controller = new AbortController();
    queued.current = controller;
    void parseMarkdownDocument(text, decisionProse, controller.signal).then(root => {
      if (controller.signal.aborted) return;
      const completed = completeMarkdown(root, decisionProse ? undefined : text);
      const publish = () => {
        const selection = document.getSelection();
        const replacingReadableText = documentPreview || !!displayed;
        if (replacingReadableText && surface.current && selection && !selection.isCollapsed && selection.containsNode(surface.current, true)) return;
        document.removeEventListener('selectionchange', publish);
        const show = () => setResult({ text, decisionProse, blocks: completed });
        // The only content of a cold row is waiting for this result. Do not leave its
        // first formal tree on a transition lane behind scroll and resize work.
        if (replacingReadableText) startTransition(show); else show();
      };
      // A selection in the provisional view remains usable until the reader releases it.
      document.addEventListener('selectionchange', publish, { signal: controller.signal });
      publish();
    }).catch((reason: unknown) => {
      if (!controller.signal.aborted) setResult({ text, decisionProse, error: reason instanceof Error ? reason.message : String(reason) });
    });
    if (opening) prioritizeMarkdown(controller.signal);
    return () => { queued.current = null; controller.abort(); };
  }, [deferred, text, decisionProse, active, blocks, current?.error, displayed, documentPreview]);
  const pending = deferred && !blocks && !current?.error;
  const content = <FootnoteScope.Provider value={scope}><div className="conversation-markdown" ref={surface} aria-busy={deferred ? pending : undefined} data-conversation-pending={pending && !displayed && !documentPreview || undefined}>
    {documentPreview ? <DocumentMarkdownBlocks text={text} decisionProse={decisionProse} blocks={displayed} />
      : displayed ? <MarkdownBlocks blocks={displayed} /> : pending && <MarkdownStatus />}
    {current?.error && <p role="alert">{current.error}</p>}
  </div></FootnoteScope.Provider>;
  return <MarkdownLayout pending={pending && !displayed && !documentPreview} beforeLayout={reading.beforeLayout}>
    {content}
  </MarkdownLayout>;
}

// Reading surfaces share the grammar. Only a scoped conversation can open a
// resource; static opening-page text mounts neither links nor image requests.
const READER_COMPONENTS = {
  pre: function ReaderCode({node,children}:{node?:Element;children?:React.ReactNode}) {
    const child=React.Children.toArray(children)[0];
    if (React.isValidElement<{className?:string;children?:React.ReactNode}>(child) &&
      child.props.className?.split(/\s+/).includes('language-mermaid')) {
      return <MarkdownNodeScope node={node}><MermaidContent source={String(child.props.children ?? '')}/></MarkdownNodeScope>;
    }
    // Keep executor/archived previews inert; only render the same local diagrams and table geometry as the conversation.
    return <pre>{children}</pre>;
  },
  table: COMPONENTS.table,
  ul: COMPONENTS.ul,
  img: ({alt}:{alt?:string}) => <span>{alt}</span>,
  input: ({checked}:{checked?:boolean}) => <span>{checked ? '☑' : '☐'}</span>,
};

export const ReadingMarkdown = memo(function ReadingMarkdown({ text }: { text: string }) {
  const scope = useFootnoteScope(text);
  const open = useContext(ConversationBodyLinkScope);
  const blocks = useMemo(() => new StreamingMarkdownParser().update(text, false), [text]);
  return <div className="conversation-markdown">{blocks.map(block =>
    <MarkdownBlockScope.Provider key={block.key} value={{key:block.key,start:block.tree.children[0]?.position?.start.offset,
      streaming:false,copyPending:false}}>
      {toJsxRuntime(open ? readingTree(block.tree, scope) : scopeFootnotes(block.tree, scope), { Fragment, jsx, jsxs, passNode:true, components: {
        ...READER_COMPONENTS, a: open ? ScopedMarkdownLink : ({ children }) => <span>{children}</span>,
      } })}
    </MarkdownBlockScope.Provider>)}</div>;
});

/** Inline fields share the Markdown grammar, without nested links or block layout in buttons/headings. */
export const MarkdownInline = memo(function MarkdownInline({ children }: { children: string }) {
  const tree = useMemo(() => {
    const blocks = new StreamingMarkdownParser().update(children, false);
    const inline = (node: RootContent): ElementContent[] => {
      if (node.type === 'text') return [node];
      if (node.type !== 'element') return [];
      const alternative = inlineAlternative(node);
      if (alternative !== undefined) return [{ type: 'text', value: alternative }];
      const descendants = node.children.flatMap(inline);
      return ['strong', 'em', 'del', 'code', 'br'].includes(node.tagName)
        ? [{ ...node, children: descendants }] : descendants;
    };
    const content: ElementContent[] = [];
    for (const block of blocks) {
      const parts = block.tree.children.flatMap(inline);
      if (!parts.length) continue;
      if (content.length) content.push({ type: 'text', value: ' ' });
      content.push(...parts);
    }
    return { type: 'root', children: content } as Root;
  }, [children]);
  return <span className="conversation-markdown-inline">{toJsxRuntime(tree, { Fragment, jsx, jsxs })}</span>;
});

/** Smooth snapshot-sized deltas over a short, bounded window without a character-rate backlog. */
export const BufferedMarkdown = memo(function BufferedMarkdown({ text, streamIdentity, streaming = true, active = true, onDisplayed }: {
  text: string;
  streamIdentity: string;
  streaming?: boolean;
  active?: boolean;
  onDisplayed?(identity: string, text: string): void;
}) {
  // Mounting a row (including a restored live draft) is not a text delta.
  // Only additions observed by this mounted stream should animate.
  const [playback] = useState(() => ({ identity: streamIdentity, active, buffer: new StreamingTextBuffer(text) }));
  const [visible, setVisible] = useState(() => ({ identity: streamIdentity, text }));
  useLayoutEffect(() => {
    if (!active) { playback.active = false; return; }
    if (!playback.active || playback.identity !== streamIdentity || window.matchMedia?.('(prefers-reduced-motion: reduce)').matches) {
      playback.active = true;
      playback.identity = streamIdentity;
      playback.buffer = new StreamingTextBuffer(text);
    }
    const { buffer } = playback;
    buffer.update(text, performance.now());
    let frame: number | null = null;
    const publish = () => setVisible((current) => current.identity === streamIdentity && current.text === buffer.text
      ? current : { identity: streamIdentity, text: buffer.text });
    const tick = (now: number) => {
      buffer.advance(now);
      publish();
      frame = buffer.complete ? null : requestAnimationFrame(tick);
    };
    publish();
    if (!buffer.complete) frame = requestAnimationFrame(tick);
    return () => { if (frame !== null) cancelAnimationFrame(frame); };
  }, [playback, streamIdentity, text, active]);
  // A retained node becoming visible again starts at the received prefix, not an animation backlog.
  const displayed = playback.active && visible.identity === streamIdentity && text.startsWith(visible.text) ? visible.text : text;
  const caughtUp = displayed === text;
  useLayoutEffect(() => {
    if (active && !streaming && caughtUp) onDisplayed?.(streamIdentity, displayed);
  }, [active, streaming, caughtUp, streamIdentity, displayed, onDisplayed]);
  return <MarkdownContent key={streamIdentity} active={active} streaming={streaming || !caughtUp}>{displayed}</MarkdownContent>;
});
