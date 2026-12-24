import { unified } from 'unified';
import { parseMarkdown, sourceOffset } from './markdownGrammar';
import { appendCode, openCodeFence, type OpenCodeFence } from './streamingCode';
import remarkRehype from 'remark-rehype';
import rehypeKatex from 'rehype-katex';
import { defaultUrlTransform } from 'react-markdown';
import { artifactLinkId, parseLocalTarget } from './resourceLinks';
import type { Nodes as MarkdownNode, Root as MarkdownRoot } from 'mdast';
import type { Element, Root, RootContent } from 'hast';

declare module 'hast' { interface ElementData { formulaSource?: string; formulaError?: string; rawStart?: number } }

export { formatDecisionProse } from './markdownGrammar';

const converter = unified().use(remarkRehype, { allowDangerousHtml: true });
// rehype-katex reports the actual parser error on VFile even when its recovery pass
// can draw a red fragment. Keep that diagnostic on the exact original formula, rather
// than presenting a partially typeset expression as a successful, exportable one.
const typesetter = unified().use(rehypeKatex).use(() => (_tree, file) => {
  for (const diagnostic of file.messages) {
    const input = diagnostic.ancestors?.at(-1);
    if (diagnostic.source !== 'rehype-katex' || input?.type !== 'element') continue;
    const element = input as Element;
    element.data = { ...element.data, formulaError: diagnostic.cause instanceof Error ? diagnostic.cause.message : diagnostic.reason };
  }
});
export interface MarkdownBlock { key: string; tree: Root; streaming: boolean; previewPending?: boolean }

// The Markdown parser determines the math scope (including quoted/list items and math code fences).
// At EOF it also accepts an implicit close: while streaming this is not yet a finished equation.
function openMathTail(position: Element['position'], source: string) {
  const start = position?.start.offset, end = position?.end.offset;
  if (start === undefined || end === undefined || end < source.trimEnd().length) return false;
  const span = source.slice(start, end), fence = /^(\${2,}|`{3,}|~{3,})/u.exec(span)?.[0];
  if (!fence) return false;
  const close = /[\r\n][ \t>]*(\${2,}|`{3,}|~{3,})[ \t]*$/u.exec(span)?.[1];
  return !close || close[0] !== fence[0] || close.length < fence.length;
}

function typesetMath(tree: Root, liveSource?: string) {
  const math: { parent: Element | Root; index: number; code: Element; position: Element['position']; source: string }[] = [];
  const visit = (parent: Element | Root) => parent.children.forEach((node, index) => {
    if (node.type !== 'element') return;
    const code = node.tagName === 'pre' ? node.children[0] : node;
    if (code?.type !== 'element' || code.tagName !== 'code' || !Array.isArray(code.properties.className) || !code.properties.className.includes('language-math')) {
      visit(node); return;
    }
    if (node.tagName === 'pre' && liveSource !== undefined && openMathTail(node.position, liveSource)) {
      parent.children[index] = { type: 'element', tagName: 'span', position: node.position,
        properties: { className: ['conversation-math__pending'] }, children: [] };
      return;
    }
    math.push({ parent, index, code, position: node.position, source: code.children.map(n => n.type === 'text' ? n.value : '').join('') });
  });
  visit(tree);
  if (!math.length) return;
  // rehype-katex replaces each original scope with a single span. Keep its parser location
  // for stable save actions, and a single textual representation for inline-only controls.
  typesetter.runSync(tree);
  for (const { parent, index, code, position, source } of math) {
    const error = code.data?.formulaError;
    if (error) {
      parent.children[index] = { type: 'element', tagName: 'span', position, data: { formulaSource: source },
        properties: { className: ['katex-error'], title: error, ariaLabel: error }, children: [{ type: 'text', value: source }] };
      continue;
    }
    const result = parent.children[index];
    if (result?.type === 'element') { result.position = position; result.data = { ...result.data, formulaSource: source }; }
  }
}

function renderTree(root: MarkdownRoot, liveSource?: string, rawOffset = 0) {
  let nodes = 0;
  const tree = converter.runSync(root) as Root;
  // Reader alerts match their original marker in both the first page and the
  // complete document, even after compact TeX inserted its own line breaks.
  for (const node of tree.children) {
    if (node.type === 'element' && node.tagName === 'blockquote' && node.position) {
      node.data = { ...node.data, rawStart: rawOffset + sourceOffset(root, node.position.start.offset!) };
    }
  }
  typesetMath(tree, liveSource);
  // Preserve react-markdown's literal HTML and URL policy with the same grammar.
  const clean = (node: Root | RootContent): void => {
    nodes++;
    if (node.type === 'raw') { Object.assign(node, { type: 'text' }); return; }
    if (node.type === 'element') {
      for (const name of ['href', 'src']) {
        const value = node.properties[name];
        if (typeof value !== 'string' || /^workspace:\/\/[^/]+\/.+/.test(value)) continue;
        const artifactId = artifactLinkId(value);
        if (artifactId !== null) { node.properties[name] = 'artifact://' + artifactId; continue; }
        const url = defaultUrlTransform(value);
        const target = !url && node.tagName === 'a' && name === 'href' ? parseLocalTarget(value) : null;
        // A relative filename followed by a line number looks like a URL scheme.
        node.properties[name] = target ? (target.absolute ? value : './' + value) : url;
      }
    }
    if ('children' in node) node.children.forEach(clean);
  };
  clean(tree);
  return { tree, nodes };
}

// Formula expansion and rich tables can produce large trees from short source text.
const maximumCachedNodes = 24_000;
const maximumCachedCharacters = 500_000;
const completedDocuments = new Map<string, { blocks: MarkdownBlock[]; nodes: number }>();
let completedCharacters = 0;
let completedNodes = 0;

function markdownBlocks(root: MarkdownRoot, liveSource?: string): { blocks: MarkdownBlock[]; nodes: number } {
  const { tree, nodes } = renderTree(root, liveSource);
  const blocks = tree.children.flatMap((node, index) => {
    if (node.type === 'text' && !node.value.trim()) return [];
    return [{ key: String(node.position?.start.offset ?? `generated:${index}`), tree: { type: 'root' as const, children: [node] }, streaming: false }];
  });
  return { blocks, nodes };
}

export function cachedMarkdown(text: string): MarkdownBlock[] | undefined {
  const entry = completedDocuments.get(text);
  if (entry) {
    completedDocuments.delete(text);
    completedDocuments.set(text, entry);
  }
  return entry?.blocks;
}

export function completeMarkdown(root: MarkdownRoot, cacheKey?: string): MarkdownBlock[] {
  const cached = cacheKey === undefined ? undefined : cachedMarkdown(cacheKey);
  if (cached) return cached;
  const { blocks, nodes } = markdownBlocks(root);
  // Cache parsed display content across component remounts, with a bounded LRU.
  // Live tails bypass this cache; reference-bearing streams reconcile separately.
  if (cacheKey !== undefined && cacheKey.length <= maximumCachedCharacters && nodes <= maximumCachedNodes) {
    completedDocuments.set(cacheKey, { blocks, nodes });
    completedCharacters += cacheKey.length;
    completedNodes += nodes;
    while (completedDocuments.size > 128 || completedCharacters > maximumCachedCharacters || completedNodes > maximumCachedNodes) {
      const [oldest, entry] = completedDocuments.entries().next().value!;
      completedCharacters -= oldest.length;
      completedNodes -= entry.nodes;
      completedDocuments.delete(oldest);
    }
  }
  return blocks;
}

const liveTailBlocks = 2;

function containsDefinition(node: MarkdownNode): boolean {
  return node.type === 'definition' || node.type === 'footnoteDefinition'
    || ('children' in node && node.children.some(containsDefinition));
}

function containsDisplayCode(node: MarkdownNode): boolean {
  if (node.type === 'code') return !/^achbit-preview(?:\s|$)/u.test(node.lang ?? '');
  return 'children' in node && node.children.some(containsDisplayCode);
}

/** Definitions can change links in an earlier list or quote. Rebuild that content
 * with the whole document, but keep already settled fences and their live views. */
function referencedBlocks(root: MarkdownRoot, source: string, previous: MarkdownBlock[]) {
  const settled = new Map(previous.filter(block => !block.streaming).map(block => [block.key, block]));
  const settledCode = new Set(root.children.slice(0, -liveTailBlocks)
    .filter(containsDisplayCode).map(node => String(node.position!.start.offset!)));
  return markdownBlocks(root, source).blocks.map(block => {
    if (!settledCode.has(block.key)) return { ...block, streaming: true };
    const node = block.tree.children[0];
    const prior = settled.get(block.key);
    if (node.type === 'element' && node.tagName === 'pre' && node.position) {
      // Only strictly appended text reaches this comparison. A matching source
      // range of a standalone literal cannot depend on a new definition.
      const old = prior?.tree.children[0];
      if (prior && old?.type === 'element' && old.tagName === 'pre' && old.position
        && old.position.end.offset! - old.position.start.offset! === node.position.end.offset! - node.position.start.offset!) return prior;
      return block;
    }
    // A quote or list can contain both a settled diagram and a preview. Keep
    // reference-bearing previews pending until the whole document settles.
    return { ...block, previewPending: true };
  });
}

/** Only the parser-confirmed prefix freezes. Lists, tables and open fences stay in the tail. */
export class StreamingMarkdownParser {
  private text = '';
  private rawOffset = 0;
  private normalizedOffset = 0;
  private openCode?: OpenCodeFence & { index: number };
  private frozen: MarkdownBlock[] = [];
  private blocks: MarkdownBlock[] = [];
  private streaming = true;
  private documentReferences = false;

  update(text: string, streaming: boolean): MarkdownBlock[] {
    if (this.text === text && this.streaming === streaming) return this.blocks;
    const appending = this.streaming && streaming && text.startsWith(this.text);
    if (appending && this.openCode) {
      const code = appendCode(this.openCode, this.text, text);
      if (code) {
        const { index } = this.openCode;
        this.text = text;
        this.openCode.node = code;
        this.blocks = this.blocks.slice();
        this.blocks[index] = { ...this.blocks[index]!, tree: renderTree({ type: 'root', children: [code] }).tree };
        return this.blocks;
      }
    }
    this.openCode = undefined;
    // A committed document owns its final tree; the streaming prefix can now be released.
    if (!appending) {
      this.rawOffset = this.normalizedOffset = 0;
      this.frozen = []; this.blocks = []; this.documentReferences = false;
    }
    this.text = text; this.streaming = streaming;
    if (!streaming) {
      this.blocks = cachedMarkdown(text) ?? completeMarkdown(parseMarkdown(text).root, text);
      return this.blocks;
    }
    const tailDocument = parseMarkdown(text.slice(this.rawOffset));
    const { root, source } = tailDocument;
    // Definitions have document-wide meaning. Reconcile those documents as a whole.
    if (!this.documentReferences && containsDefinition(root)) this.documentReferences = true;
    if (this.documentReferences) {
      const document = this.rawOffset ? parseMarkdown(text) : tailDocument;
      this.rawOffset = this.normalizedOffset = 0;
      this.frozen = [];
      this.blocks = referencedBlocks(document.root, document.source, this.blocks);
      // A generated footnote section can follow the last source block.
      const fence = openCodeFence(document.root, document.source, text.length);
      if (fence) {
        const key = String(fence.node.position!.start.offset!);
        const index = this.blocks.findIndex(block => block.key === key);
        if (index >= 0) this.openCode = { ...fence, index };
      }
      return this.blocks;
    }
    const freezeCount = Math.max(0, root.children.length - liveTailBlocks);
    const tail = root.children.map((node, index): MarkdownBlock => ({
      key: String(this.normalizedOffset + node.position!.start.offset!),
      tree: renderTree({ type: 'root', children: [node], data: root.data }, index >= freezeCount ? source : undefined, this.rawOffset).tree,
      streaming: index >= freezeCount,
    }));
    this.blocks = [...this.frozen, ...tail];
    const fence = openCodeFence(root, source, text.length);
    if (fence) this.openCode = { ...fence, index: this.blocks.length - 1 };
    if (freezeCount > 0) {
      this.frozen = [...this.frozen, ...tail.slice(0, freezeCount)];
      const end = root.children[freezeCount - 1]!.position!.end.offset!;
      this.rawOffset += sourceOffset(root, end);
      this.normalizedOffset += end;
    }
    return this.blocks;
  }
}
