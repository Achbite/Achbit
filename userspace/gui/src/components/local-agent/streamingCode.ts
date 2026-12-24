import type { Code, Root } from 'mdast';

export interface OpenCodeFence { node: Code; marker: string; bodyStart: number }

function bodyEnd(text: string) {
  if (text.endsWith('\r\n')) return text.length - 2;
  return text.endsWith('\n') || text.endsWith('\r') ? text.length - 1 : text.length;
}

/** Only a top-level, unindented opener with a verbatim body can grow as plain code.
 * Markdown still owns indentation, closing fences, language names and special blocks. */
export function openCodeFence(root: Root, source: string, originalLength: number): OpenCodeFence | undefined {
  const node = root.children.at(-1);
  if (node?.type !== 'code' || node.position?.start.column !== 1 || node.position.end.offset !== source.length
    || /^(math|achbit-preview)(\s|$)/u.test(node.lang ?? '')) return;
  const start = node.position.start.offset!;
  const opener = /^(`{3,}|~{3,})[^\r\n]*(?:\r\n?|\n)/u.exec(source.slice(start));
  if (!opener) return;
  const bodyStart = start + opener[0].length;
  // An explicit closing fence at EOF also ends at source.length, but is absent from node.value.
  if (source.slice(bodyStart, bodyEnd(source)) !== node.value) return;
  return { node, marker: opener[1][0], bodyStart: originalLength - (source.length - bodyStart) };
}

/** Reuse the confirmed lines. A possible closer (including one spanning updates)
 * or a NUL that needs replacement goes back through the grammar. */
export function appendCode(fence: OpenCodeFence, previous: string, text: string): Code | undefined {
  const addition = text.slice(previous.length);
  const { start, end } = fence.node.position!;
  if (addition.includes('\0')) return;
  if (addition.includes(fence.marker) && /^ {0,3}(?:`{3}|~{3})/m.test(text.slice(previous.length - end.column + 1))) return;
  const splitCrLf = previous.endsWith('\r') && addition.startsWith('\n');
  if (splitCrLf && fence.bodyStart === previous.length) return; // The opener's own line ending changed.
  const lines = (splitCrLf ? addition.slice(1) : addition).split(/\r\n?|\n/u);
  const position = {
    line: end.line + lines.length - 1,
    column: (lines.length > 1 ? 1 : end.column) + lines.at(-1)!.length,
    offset: end.offset! + addition.length,
  };
  return { ...fence.node, position: { start, end: position }, value: text.slice(fence.bodyStart, bodyEnd(text)) };
}
