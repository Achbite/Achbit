import { EditorState, Text } from '@codemirror/state';
import { readChangedRanges } from './fileChangeSummary';
import { Decoration, EditorView } from '@codemirror/view';
import { Change, diff, getChunks, MergeView, uncollapseUnchanged, unifiedMergeView } from '@codemirror/merge';
import type { Language } from '@codemirror/language';
import { t, type UiLanguage } from '../../i18n';
import { UI_PALETTE } from '../../theme/palette';
import { codeViewerExtensions } from './codeViewer';

export type CodeDiffView = Awaited<ReturnType<typeof createCodeDiffView>>;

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
  const colors = UI_PALETTE.diff[dark ? 'dark' : 'light'];
  const config = { diffConfig, collapseUnchanged: { margin: 2, minSize: 3 } };
  const expanded = new Set<number>();
  let target: number | undefined;
  const extensions = [
    codeViewerExtensions(language, dark),
    EditorView.lineWrapping,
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
    EditorView.theme({
      '&': {
        '--diff-added': colors['diffEditor.insertedLineBackground'],
        '--diff-removed': colors['diffEditor.removedLineBackground'],
        '--diff-added-text': colors['diffEditor.insertedTextBackground'],
        '--diff-removed-text': colors['diffEditor.removedTextBackground'],
        '--diff-fold': colors['diffEditor.unchangedRegionBackground'],
        '--diff-fold-label': colors['diffEditor.unchangedRegionForeground'],
      },
    }),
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

  // Both layouts share the same read-only documents and modified-side offsets.
  // Keep just one editor mounted, carrying the current reading line across a switch.
  function centerOffset() {
    const view = right(), box = scroller().getBoundingClientRect();
    return view.lineBlockAtHeight(box.top + box.height / 2 - view.documentTop).from;
  }
  function reveal(pos: number) {
    right().dispatch({ effects: EditorView.scrollIntoView(Math.min(pos, current.length), { y: 'center' }) });
  }
  if (chunks.length) reveal(chunks[0]!.fromB);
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
      reveal(chunks[target]!.fromB);
    },
    destroy() { editor.destroy(); },
  };
}
