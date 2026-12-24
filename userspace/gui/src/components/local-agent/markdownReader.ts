import { createContext, useContext, useMemo } from 'react';
import type { Element, ElementContent } from 'hast';
import { t, type UiLanguage } from '../../i18n';
import type { MarkdownBlock } from './streamingMarkdown';

export const ReaderLanguage = createContext<UiLanguage>('zh-CN');

/** Use the source before KaTeX's multiple representations or an image's loading UI. */
export function inlineAlternative(node: Element) {
  return node.tagName === 'img' ? String(node.properties.alt ?? '') : node.data?.formulaSource;
}

function outlineText(node: ElementContent): string {
  if (node.type === 'text') return node.value;
  if (node.type !== 'element') return '';
  return inlineAlternative(node) ?? node.children.map(outlineText).join('');
}

const calloutLabels = {
  NOTE: 'preview.calloutNote', TIP: 'preview.calloutTip', IMPORTANT: 'preview.calloutImportant',
  WARNING: 'preview.calloutWarning', CAUTION: 'preview.calloutCaution',
} as const;

function callout(quote: Element, source: string, language: UiLanguage) {
  const first = quote.children.findIndex(child => child.type === 'element');
  const paragraph = quote.children[first];
  if (paragraph?.type !== 'element' || paragraph.tagName !== 'p') return quote;
  const [text, ...inline] = paragraph.children;
  if (text?.type !== 'text') return quote;
  const marker = /^\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\]/iu.exec(text.value);
  if (!marker) return quote;
  // Check the actual source line too. Escapes, entities and inline formatting
  // can all present the same leading text without being a standalone marker.
  const start = quote.position?.start.offset;
  const firstText = text.position?.start.offset;
  if (start === undefined || firstText === undefined) return quote;
  const offset = (quote.data?.rawStart ?? start) + (firstText - start);
  if (!source.startsWith(marker[0], offset)) return quote;
  const after = offset + marker[0].length;
  if (!/^[ \t]*(?:\r|\n|$)/u.test(source.slice(after))) return quote;
  const kind = marker[1]!.toUpperCase() as keyof typeof calloutLabels;
  const title: Element = { type: 'element', tagName: 'span',
    properties: { className: ['reader-callout-title'], dataCalloutTitle: kind },
    children: [{ type: 'text', value: t(language, calloutLabels[kind]) }] };
  const body = text.value.slice(marker[0].length).replace(/^[ \t]*(?:\r\n?|\n)/u, '');
  if (body) inline.unshift({ ...text, value: body });
  else if (inline[0]?.type === 'element' && inline[0].tagName === 'br') {
    inline.splice(0, inline[1]?.type === 'text' && inline[1].value === '\n' ? 2 : 1);
  }
  const children = quote.children.slice();
  children.splice(first, 1, title, ...(inline.length ? [{ ...paragraph, children: inline }] : []));
  return { ...quote, properties: { ...quote.properties, dataCallout: kind.toLowerCase() }, children };
}

function footnoteSection(section: Element, language: UiLanguage) {
  let note = 0;
  let citation = 0;
  function localize(node: ElementContent): ElementContent {
    if (node.type !== 'element') return node;
    if (node.properties.id === 'footnote-label') {
      return { ...node, properties: { ...node.properties, className: [] },
        children: [{ type: 'text', value: t(language, 'preview.footnotes') }] };
    }
    if (node.tagName === 'li' && node.properties.id) { note++; citation = 0; }
    if (node.properties.dataFootnoteBackref !== undefined) {
      const label = t(language, 'preview.returnToCitation', { note, citation: ++citation });
      return { ...node, properties: { ...node.properties, ariaLabel: label, title: label } };
    }
    return { ...node, children: node.children.map(localize) };
  }
  return { ...section, children: section.children.map(localize) };
}

/** Keep cached trees shared with chat untouched, including node positions and scoped footnote IDs. */
export function useReaderBlocks(blocks: MarkdownBlock[], text: string) {
  const language = useContext(ReaderLanguage);
  return useMemo(() => blocks.map(block => {
    const node = block.tree.children[0];
    if (node?.type !== 'element') return block;
    const next = node.tagName === 'blockquote' ? callout(node, text, language)
      : /^h[1-6]$/.test(node.tagName) ? { ...node, properties: { ...node.properties, dataOutlineLabel: outlineText(node).trim() } }
      : node.properties.dataFootnotes ? footnoteSection(node, language) : node;
    return next === node ? block : { ...block, tree: { ...block.tree, children: [next] } };
  }), [blocks, text, language]);
}
