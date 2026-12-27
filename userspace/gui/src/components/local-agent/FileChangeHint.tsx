import { Fragment, useEffect, useMemo, useState, type ReactNode } from 'react';
import { localizedError, t } from '../../i18n';
import { useUiLanguage } from '../../useUiLanguage';
import { isBinaryFileChange } from '../../services/localAgentApi';
import { useConversationHost, useConversationTheme } from './ConversationHost';
import { diffColors } from '../../theme/palette';
import { changeStatisticsRevision, previewChangedLines, readRoundChange, type ChangeCounts, type ChangedFile } from './fileChangeSummary';
import type { ChangePreview, HighlightRange } from './fileChangeLineCounts';
import type { loadCodeHighlighter } from './codeLanguage';
import { renderTokens } from './CodeSource';

export function DiffCounts({ counts }: { counts: ChangeCounts }) {
  const language = useUiLanguage();
  return <span className="conversation-diff-counts" aria-label={t(language, 'changes.lineCounts', { added: counts.added, removed: counts.removed })}><span className="is-added">+{counts.added}</span><span className="is-removed">-{counts.removed}</span></span>;
}

/** Inline details and the hover card use the same immutable first/last receipts.
 * Only the bounded excerpt, never the full source, survives the worker request. */
export function useChangePreview(sessionId: string, file: ChangedFile, mode: 'preview' | 'hover'): { preview?: ChangePreview; binary?: boolean; error?: string } {
  const { readChange } = useConversationHost();
  const revision = JSON.stringify([sessionId, file.key, changeStatisticsRevision(file), mode]);
  const [result, setResult] = useState<{ revision: string; preview?: ChangePreview; binary?: boolean; error?: string }>();
  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    void readRoundChange(readChange, sessionId, file, signal)
      .then(change => previewChangedLines(change.before, change.after, signal, mode))
      .then(preview => { if (!signal.aborted) setResult({ revision, preview }); })
      .catch(error => {
        if (!signal.aborted) setResult(isBinaryFileChange(error) ? { revision, binary: true } : { revision, error: String(error) });
      });
    return () => controller.abort();
  }, [readChange, revision]);
  return result?.revision === revision ? result : {};
}

type Highlight = Awaited<ReturnType<typeof loadCodeHighlighter>>;

// Keep old and new grammars separate: a deleted multiline string must not color inserted code.
function excerpt(preview: ChangePreview) {
  let old = '', current = '', next = 1;
  const rows = preview.hunks.flatMap(hunk => {
    const omitted = hunk.newStart - next;
    let previous = hunk.oldStart;
    next = hunk.newStart;
    return hunk.lines.map((line, i) => {
      const removed = line[0] === '-', added = line[0] === '+';
      const text = line.slice(1).replace(/\r$/, '');
      const start = removed ? old.length : current.length;
      const number = removed ? previous : next;
      if (!added) { old += text + '\n'; previous++; }
      if (!removed) { current += text + '\n'; next++; }
      return { text, number, start, removed, added, omitted: i ? 0 : omitted, marks: hunk.marks?.[i] };
    });
  });
  return { rows, old, current };
}

function sourceLine(text: string, offset: number, highlight?: Highlight, marks: HighlightRange[] = []) {
  const piece = (start: number, end: number) => highlight
    ? renderTokens(highlight(offset + start, offset + end)) : text.slice(start, end);
  const parts: ReactNode[] = [];
  let at = 0;
  for (const [start, end] of marks) {
    if (start > at) parts.push(piece(at, start));
    parts.push(<mark key={start}>{piece(start, end)}</mark>);
    at = end;
  }
  if (at < text.length) parts.push(piece(at, text.length));
  return parts;
}

function DiffExcerpt({ preview, path }: { preview: ChangePreview; path: string }) {
  const language = useUiLanguage();
  const sample = useMemo(() => excerpt(preview), [preview]);
  const [syntax, setSyntax] = useState<{ sample: typeof sample; old: Highlight; current: Highlight }>();
  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    void import('./codeLanguage').then(async ({ loadCodeHighlighter }) => {
      const parse = (code: string) => code ? loadCodeHighlighter(code, '', signal, path) : null;
      const [old, current] = await Promise.all([parse(sample.old), parse(sample.current)]);
      if (!signal.aborted) setSyntax({ sample, old, current });
    }).catch(() => { /* A missing grammar leaves the original, selectable text intact. */ });
    return () => controller.abort();
  }, [sample, path]);
  const highlight = syntax?.sample === sample ? syntax : undefined;
  return <span className="change-hint-lines">
    {sample.rows.map((row, index) => <Fragment key={index}>
      {row.omitted > 0 && <span className="change-hint-gap"><span>{t(language, 'changes.omitted', { count: row.omitted })}</span></span>}
      <span className={`change-hint-line${row.removed ? ' is-removed' : row.added ? ' is-added' : ''}`}>
        <span className="change-hint-number">{row.number}</span>
        <code>{sourceLine(row.text, row.start, row.removed ? highlight?.old : highlight?.current, row.marks)}</code>
      </span>
    </Fragment>)}
    {preview.truncated && <span className="change-hint-gap"><span>{t(language, 'conversation.fileChanges.showingPartOfTheChanges')}</span></span>}
  </span>;
}

export function FileChangeHint({ sessionId, file, resolvedPath }: { sessionId: string; file: ChangedFile; resolvedPath: string }) {
  const language = useUiLanguage();
  const theme = useConversationTheme();
  const { preview, binary, error } = useChangePreview(sessionId, file, 'hover');
  const notice = error ? localizedError(language, error) : binary ? t(language, 'changes.binaryDescription')
    : !preview ? t(language, 'changes.loading') : !preview.hunks.length ? t(language, 'changes.noTextChanges') : null;
  return <>
    <span className="change-hint-heading">
      <span className="change-hint-path"><span>{file.path}</span><span className="change-hint-full-path">{resolvedPath}</span></span>
      {preview && <DiffCounts counts={preview.counts} />}
    </span>
    <span className="change-hint-code" data-selectable-text="" style={diffColors(theme === 'vs-dark') as React.CSSProperties}>
      {notice ? <span className="change-hint-notice">{notice}</span> : preview && <DiffExcerpt preview={preview} path={file.path} />}
    </span>
  </>;
}
