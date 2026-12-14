import { elementImage } from './contentImage';
import type { CodeSpan } from './codeLanguage';

/** Sample the active theme once per token class, without mounting a second source document. */
function tokenStyles(pre: HTMLElement, spans: CodeSpan[]) {
  const styles = new Map<string, string>();
  const sample = pre.ownerDocument.createElement('span');
  pre.append(sample);
  try {
    for (const { className } of spans) {
      if (!className || styles.has(className)) continue;
      sample.className = className;
      const style = getComputedStyle(sample);
      styles.set(className, `color:${style.color};font-style:${style.fontStyle};font-weight:${style.fontWeight};text-decoration:${style.textDecoration}`);
    }
  } finally { sample.remove(); }
  return styles;
}

export async function codeImage(pre: HTMLElement | null, code: string, language: string, signal: AbortSignal) {
  const title = language || 'code';
  if (!pre?.querySelector('[data-code-range]')) return elementImage(pre, title);
  const { loadCodeHighlighter } = await import('./codeLanguage');
  const highlight = await loadCodeHighlighter(code, language, signal);
  signal.throwIfAborted();
  if (!highlight) return elementImage(pre, title);
  const spans = highlight(0, code.length);
  const styles = tokenStyles(pre, spans);
  // Keep the live geometry and embedded fonts. Only the SVG copy needs all token nodes.
  return elementImage(pre, title, {
    exclude: '[data-code-range]',
    populate(svg) {
      signal.throwIfAborted();
      const source = svg.querySelector('pre code');
      if (!source) throw new Error('The code block is no longer available.');
      for (const { className, text } of spans) {
        if (!className) source.append(text);
        else {
          const token = svg.createElementNS(source.namespaceURI, 'span');
          token.setAttribute('class', className);
          token.setAttribute('style', styles.get(className)!);
          token.textContent = text;
          source.append(token);
        }
      }
    },
  });
}
