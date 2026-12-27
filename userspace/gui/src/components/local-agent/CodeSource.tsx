import { memo, useEffect, useMemo, useRef, useState } from 'react';
import type { CodeSpan } from './codeLanguage';

interface CodeRange { start: number; end: number }

/** Adjacent inline spans keep the original source searchable, selectable and copyable. */
export function codeRanges(code: string): CodeRange[] {
  const ranges: CodeRange[] = [];
  let start = 0, lines = 0;
  for (let i = 0; i < code.length; i++) {
    if (code[i] === '\n') lines++;
    if (lines < 64 && i - start < 4095) continue;
    if ((code[i] === '\r' && code[i + 1] === '\n') || code.codePointAt(i)! > 0xffff) i++;
    const end = Math.min(i + 1, code.length);
    ranges.push({ start, end });
    start = end;
    lines = 0;
  }
  if (start < code.length || !ranges.length) ranges.push({ start, end: code.length });
  return ranges;
}

export const renderTokens = (tokens: CodeSpan[]) => tokens.map((span, index) =>
  span.className ? <span key={index} className={span.className}>{span.text}</span> : span.text);

type Highlighted = Map<number, CodeSpan[]>;

/** Keep all text mounted. Only create token nodes for the parts near the viewport. */
export const CodeSource = memo(function CodeSource({ code, language, streaming, onError }: {
  code: string; language: string; streaming: boolean; onError(error: string): void;
}) {
  const source = useRef<HTMLElement>(null);
  const ranges = useMemo(() => streaming ? [] : codeRanges(code), [code, streaming]);
  const [result, setResult] = useState<{ ranges: CodeRange[]; language: string; tokens: Highlighted }>();
  useEffect(() => {
    onError('');
    const node = source.current;
    if (!node || streaming) return;
    const visible = new Set<number>();
    let disposed = false;
    const load = () => {
      const controller = new AbortController();
      const ready = import('./codeLanguage').then(module => module.loadCodeHighlighter(code, language, controller.signal));
      return { controller, ready };
    };
    let highlighter: ReturnType<typeof load> | undefined;
    let version = 0;
    const publish = async () => {
      const request = ++version;
      if (!visible.size) {
        highlighter?.controller.abort();
        highlighter = undefined;
      }
      try {
        const highlight = visible.size ? await (highlighter ??= load()).ready : null;
        if (disposed || request !== version) return;
        const selection = node.ownerDocument.getSelection();
        if (selection && !selection.isCollapsed && selection.containsNode(node, true)) {
          node.ownerDocument.addEventListener('selectionchange', publish, { once: true });
          return;
        }
        const tokens: Highlighted = new Map();
        if (highlight) for (const index of visible) {
          const { start, end } = ranges[index]!;
          tokens.set(index, highlight(start, end));
        }
        setResult({ ranges, language, tokens });
      } catch (error) {
        if (!disposed && request === version) onError(String(error));
      }
    };
    let observer: IntersectionObserver | undefined;
    if (ranges.length === 1 || typeof IntersectionObserver === 'undefined') {
      ranges.forEach((_, index) => visible.add(index));
      void publish();
    } else {
      observer = new IntersectionObserver(entries => {
        let changed = false;
        for (const entry of entries) {
          const index = Number((entry.target as HTMLElement).dataset.codeRange);
          if (entry.isIntersecting === visible.has(index)) continue;
          if (entry.isIntersecting) visible.add(index);
          else visible.delete(index);
          changed = true;
        }
        if (changed) void publish();
      }, { rootMargin: '400px' });
      for (const child of node.children) observer.observe(child);
    }
    return () => {
      disposed = true;
      highlighter?.controller.abort();
      observer?.disconnect();
      node.ownerDocument.removeEventListener('selectionchange', publish);
    };
  }, [code, language, ranges, streaming, onError]);

  const tokens = result?.ranges === ranges && result.language === language ? result.tokens : undefined;
  const content = (index: number, text: string) => {
    const spans = tokens?.get(index);
    return spans ? renderTokens(spans) : text;
  };
  return <code ref={source}>{ranges.length <= 1 ? content(0, code) : ranges.map(({ start, end }, index) =>
    <span key={start} data-code-range={index}>{content(index, code.slice(start, end))}</span>)}</code>;
});
