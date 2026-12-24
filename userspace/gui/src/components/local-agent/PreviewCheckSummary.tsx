import { createContext, useContext } from 'react';
import { t, type UiLanguage } from '../../i18n';
import { Button, UiIcon } from '../../ui-components';
import { nextPanelId } from './panelId';
import { previewControlLimit, type PreviewCheck } from './previewChecks';
import type { TextReview } from './textReview';

type Review = (note: TextReview, anchor: HTMLElement) => void;
export const PreviewReview = createContext<Review | null>(null);

export function describeCheck(language: UiLanguage, report: PreviewCheck | null, scriptError: boolean, summaryOnly = false) {
  const lines: string[] = [];
  if (scriptError) lines.push(t(language, 'preview.check.script'));
  if (!report) return scriptError && summaryOnly ? lines : [...lines, t(language, 'preview.check.unavailable')];
  const { width, height, checked, outside, obstructed, partial } = report;
  if (!summaryOnly) {
    lines.push(t(language, 'preview.check.size', { width, height }), t(language, 'preview.check.inside', { count: checked }));
  }
  if (obstructed) lines.push(t(language, summaryOnly ? 'preview.check.obscured' : 'preview.check.blocked', { count: obstructed }));
  if (outside) lines.push(t(language, 'preview.check.outside', { count: outside }));
  if (partial) lines.push(t(language, 'preview.check.partial', { count: previewControlLimit }));
  return lines;
}

export function PreviewCheckSummary({ language, report, scriptError, artifactId, finish }: {
  language: UiLanguage; report: PreviewCheck | null; scriptError: boolean; artifactId: string; finish(): void;
}) {
  const annotate = useContext(PreviewReview);
  // The menu shows only actionable findings. A requested annotation keeps the measurements.
  const lines = describeCheck(language, report, scriptError, true);
  if (!lines.length && !annotate) return null;
  const title = t(language, 'preview.check.title');
  return <div className="interactive-preview__checks" aria-label={title} role="group">
    {lines.map(line => <span key={line}>{line}</span>)}
    {annotate && <Button size="compact" onClick={event => {
      const button = event.currentTarget;
      const location = button.closest<HTMLElement>('[data-message-id]')?.dataset.messageId;
      if (!location) return;
      // Only the explicit annotation action can put this summary in a draft.
      // Do not include script errors, authored content, or input values.
      annotate({ id: nextPanelId('excerpt'), source: 'message', location, title, comment: '',
        excerpt: [`artifact://${artifactId}`, ...describeCheck(language, report, scriptError)].join('\n') }, button);
      finish();
    }}><UiIcon name="compose" size={14} />{t(language, lines.length ? 'preview.check.note' : 'preview.check.annotate')}</Button>}
  </div>;
}
