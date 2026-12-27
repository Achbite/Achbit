import { LanguageDescription, type Language } from '@codemirror/language';
import { languages } from '@codemirror/language-data';
import { classHighlighter, highlightTree } from '@lezer/highlight';
import './codeViewer.css';

export async function loadCodeLanguage(name: string, filename = ''): Promise<Language | null> {
  const description = (name ? LanguageDescription.matchLanguageName(languages, name) : null)
    ?? LanguageDescription.matchFilename(languages, filename);
  return description ? (await description.load()).language : null;
}

export interface CodeSpan { text: string; className?: string }

/** Parse once so comments and strings crossing visible ranges retain their grammar. */
export async function loadCodeHighlighter(code: string, name: string, signal?: AbortSignal, filename = '') {
  const language = await loadCodeLanguage(name, filename);
  if (!language) return null;
  signal?.throwIfAborted();
  const parser = language.parser.startParse(code);
  let deadline = performance.now() + 6;
  let tree = parser.advance();
  while (!tree) {
    if (performance.now() >= deadline) {
      // Yield between parser steps, without losing the grammar state across lines.
      await new Promise<void>(resolve => setTimeout(resolve, 0));
      signal?.throwIfAborted();
      deadline = performance.now() + 6;
    }
    tree = parser.advance();
  }
  return (start: number, end: number): CodeSpan[] => {
    const spans: CodeSpan[] = [];
    let offset = start;
    highlightTree(tree, classHighlighter, (from, to, className) => {
      if (from > offset) spans.push({ text: code.slice(offset, from) });
      spans.push({ text: code.slice(from, to), className });
      offset = to;
    }, start, end);
    if (offset < end) spans.push({ text: code.slice(offset, end) });
    return spans;
  };
}
