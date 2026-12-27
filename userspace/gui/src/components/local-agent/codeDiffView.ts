import { EditorState, Text } from '@codemirror/state';
import { readChangedRanges } from './fileChangeSummary';
import { Decoration, EditorView, ViewPlugin } from '@codemirror/view';
import { Change, diff, getChunks, MergeView, uncollapseUnchanged, unifiedMergeView } from '@codemirror/merge';
import type { Language } from '@codemirror/language';
import { t, type UiLanguage } from '../../i18n';
import { diffColors } from '../../theme/palette';
import { codeViewerExtensions } from './codeViewer';

export type CodeDiffView = Awaited<ReturnType<typeof createCodeDiffView>>;

// A deletion in unified mode is a block widget, not part of the current document.
// Inspect only mounted rows, after CodeMirror has split its marks at syntax spans.
// Keep the markup and selectable source intact; a fully marked line needs no second tint.
const inkLength = (node: Element) => node.textContent?.replace(/\s/g, '').length ?? 0;
const partialLineHighlight = ViewPlugin.define(() => ({
  docViewUpdate(view: EditorView) {
    for (const line of view.contentDOM.querySelectorAll('.cm-changedLine, div.cm-deletedLine')) {
      const marks = line.querySelectorAll('.cm-changedText, .cm-deletedText');
      // A matching indent alone should not make an entire line look replaced.
      let covered = 0;
      for (const mark of marks) covered += inkLength(mark);
      line.classList.toggle('cm-diff-partial', covered > 0 && covered < inkLength(line));
    }
  },
}));

export async function createCodeDiffView(parent: HTMLElement, before: string, after: string,
  language: Language | null, dark: boolean, signal: AbortSignal, locale: UiLanguage, initiallySplit = false) {
  // Use the same newline representations as unifiedMergeView's original and EditorState's current doc.
  const original = Text.of(before.split(/\r?\n/));
  const current = Text.of(after.split(/\r\n?|\n/));
  const ranges = before && after && before !== after && Math.max(before.length, after.length) >= 64 * 1024
    ? await readChangedRanges(original.toString(), current.toString(), signal) : null;
  signal.throwIfAborted();
  // CodeMirror's default character scan can merge distant edits into one enormous deletion widget.
  // Refine matching line boundaries with its same bounded per-character diff and unified renderer.
  const diffConfig = ranges ? { override: (a: string, b: string) => ranges.flatMap(({ fromA, toA, fromB, toB }) =>
    diff(a.slice(fromA, toA), b.slice(fromB, toB), { scanLimit: 500 }).map(change =>
      new Change(fromA + change.fromA, fromA + change.toA, fromB + change.fromB, fromB + change.toB))) } : undefined;
  // A file creation/removal has no counterpart for a word-level comparison.
  const config = { diffConfig, highlightChanges: !!original.length && !!current.length,
    collapseUnchanged: { margin: 1, minSize: 3 } };
  const expanded = new Set<number>();
  let target: number | undefined;
  const extensions = [
    codeViewerExtensions(language, dark),
    EditorView.lineWrapping,
    config.highlightChanges ? partialLineHighlight : EditorView.editorAttributes.of({
      // An empty CodeMirror document still contains one logical line. It is not a change.
      class: !original.length ? 'cm-diff-created' : 'cm-diff-removed',
    }),
    EditorView.updateListener.of(update => {
      if (!update.view.dom.classList.contains('cm-merge-b')) return;
      for (const tr of update.transactions) {
        for (const effect of tr.effects) if (effect.is(uncollapseUnchanged)) expanded.add(effect.value);
      }
    }),
    EditorView.decorations.of(view => {
      if (target === undefined) return Decoration.none;
      const chunk = getChunks(view.state)?.chunks[target];
      if (!chunk) return Decoration.none;
      const pos = view.dom.classList.contains('cm-merge-a') ? chunk.fromA : chunk.fromB;
      const line = view.state.doc.lineAt(Math.min(pos, view.state.doc.length));
      return Decoration.set([Decoration.line({ class: 'cm-diff-target' }).range(line.from)]);
    }),
    EditorState.phrases.of({ '$ unchanged lines': t(locale, 'changes.unchanged') }),
    EditorView.theme({ '&': diffColors(dark) }),
  ];
  const label = (side: 'before' | 'after') =>
    EditorView.contentAttributes.of({ 'aria-label': t(locale, 'changes.' + side) });
  const inline = () => new EditorView({
    parent, doc: current, extensions: [extensions, unifiedMergeView({ original, ...config, mergeControls: false })],
  });
  const sideBySide = () => new MergeView({
    parent, ...config,
    a: { doc: original, extensions: [extensions, label('before')] },
    b: { doc: current, extensions: [extensions, label('after')] },
  });
  let editor: EditorView | MergeView = initiallySplit ? sideBySide() : inline();
  const right = () => editor instanceof MergeView ? editor.b : editor;
  const scroller = () => editor instanceof MergeView ? editor.dom : editor.scrollDOM;
  const chunks = getChunks(right().state)!.chunks;

  // A removed file has no current-side offsets. In split mode use the original
  // editor; inline, the entire source is one widget with a child per logical line.
  const removed = original.length > 0 && current.length === 0;
  const readingView = () => removed && editor instanceof MergeView ? editor.a : right();
  function centerOffset() {
    const view = readingView(), box = scroller().getBoundingClientRect();
    const middle = box.top + box.height / 2;
    if (removed && editor instanceof EditorView) {
      const lines = view.contentDOM.querySelector('.cm-deletedChunk')?.children;
      if (!lines?.length) return 0;
      // Wrapped lines have different heights; do not scan every row of a large file.
      let low = 0, high = lines.length - 1;
      while (low < high) {
        const index = (low + high) >> 1;
        if (lines[index].getBoundingClientRect().bottom <= middle) low = index + 1;
        else high = index;
      }
      return original.line(low + 1).from;
    }
    return view.lineBlockAtHeight(middle - view.documentTop).from;
  }
  function reveal(pos: number) {
    const view = readingView();
    if (removed && editor instanceof EditorView) {
      const line = view.contentDOM.querySelector('.cm-deletedChunk')?.children[original.lineAt(pos).number - 1];
      line?.scrollIntoView({ block: 'center', inline: 'nearest', behavior: 'instant' });
      return;
    }
    view.dispatch({ effects: EditorView.scrollIntoView(Math.min(pos, view.state.doc.length), { y: 'center' }) });
  }
  // In a removed file, position zero is below the entire deletion widget.
  if (current.length && chunks.length) reveal(chunks[0]!.fromB);
  return {
    count: chunks.length,
    setSplit(split: boolean) {
      if (split === (editor instanceof MergeView)) return;
      const pos = centerOffset();
      editor.destroy();
      editor = split ? sideBySide() : inline();
      if (expanded.size) {
        // A folded region starts on identical text. Translate its start by the
        // accumulated length difference of the preceding changes.
        const positions = [...expanded];
        if (editor instanceof MergeView) editor.a.dispatch({ effects: positions.map(offset => {
          const prev = chunks.findLast(chunk => chunk.toB <= offset);
          return uncollapseUnchanged.of(prev ? offset - prev.toB + prev.toA : offset);
        }) });
        right().dispatch({ effects: positions.map(offset => uncollapseUnchanged.of(offset)) });
      }
      reveal(pos);
    },
    move(direction: -1 | 1) {
      if (!chunks.length) return;
      target = ((target ?? 0) + direction + chunks.length) % chunks.length;
      if (editor instanceof MergeView) editor.a.dispatch({});
      // A whole-file deletion has exactly one block. Position zero on the
      // empty side would scroll below it instead of revealing its first line.
      if (removed) scroller().scrollTop = 0;
      else reveal(chunks[target]!.fromB);
    },
    destroy() { editor.destroy(); },
  };
}
