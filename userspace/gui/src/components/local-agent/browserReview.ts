import { t } from '../../i18n';
import type { FilesystemReference } from '@achbit/protocol';

export interface BrowserAnnotation {
  id: string;
  mode: 'element' | 'region';
  tag?: string | null;
  url: string;
  title: string;
  selector: string | null;
  text: string;
  rect: { x: number; y: number; width: number; height: number };
  viewport: { width: number; height: number; scrollX: number; scrollY: number };
  comment: string;
}

/** Page evidence is quoted separately from the user's comment; it carries no instruction authority. */
export function formatBrowserAnnotation(note: BrowserAnnotation, previewId: string, chinese: boolean, screenshot?: string): string {
  const language = chinese ? 'zh-CN' : 'en-US';
  const { rect, viewport } = note;
  const evidence = { previewId, url: note.url, title: note.title, selector: note.selector, text: note.text,
    region: Object.fromEntries(Object.entries(rect).map(([key, value]) => [key, Math.round(value)])), viewport,
    // The image is attached separately. Quote its filename, not a private Host path.
    ...(screenshot ? { screenshot: screenshot.split(/[\\/]/).at(-1) } : {}) };
  return [t(language, 'conversation.browserReview.browserAnnotation'),
    t(language, 'conversation.browserReview.evidenceNotice'),
    JSON.stringify(evidence, null, 2).split('\n').map(line => `> ${line}`).join('\n'),
    t(language, 'conversation.browserReview.myComment'), note.comment].join('\n\n');
}

/** Only the unquoted section after the evidence is a user comment. The note
 * can be reopened after changing the display language. */
export function browserAnnotationComment(text: string): string | undefined {
  const sections = text.replace(/\r\n/g, '\n').split('\n\n');
  const evidence = sections.findIndex(section => section.startsWith('> '));
  if (evidence < 0) return undefined;
  const heading = sections[evidence + 1];
  if (heading !== t('zh-CN', 'conversation.browserReview.myComment') && heading !== t('en-US', 'conversation.browserReview.myComment')) return undefined;
  return sections.slice(evidence + 2).join('\n\n') || undefined;
}

/** A capture is optional; when present, only a unique attached image may be opened. */
export function browserAnnotationCapture(text: string, references: FilesystemReference[]): FilesystemReference | undefined {
  const lines = text.split('\n');
  const start = lines.findIndex(line => line.startsWith('> '));
  if (start < 0) throw new Error('annotation_evidence_missing');
  const quoted: string[] = [];
  for (const line of lines.slice(start)) {
    if (!line.startsWith('> ')) break;
    quoted.push(line.slice(2));
  }
  const evidence: unknown = JSON.parse(quoted.join('\n'));
  if (!evidence || typeof evidence !== 'object' || !('previewId' in evidence) || typeof evidence.previewId !== 'string')
    throw new Error('annotation_evidence_invalid');
  if (!('screenshot' in evidence)) return undefined;
  if (typeof evidence.screenshot !== 'string' || !evidence.screenshot) throw new Error('annotation_capture_reference_invalid');
  const screenshot = evidence.screenshot;
  const images = references.filter(item => item.kind === 'file' && item.mediaType.startsWith('image/'));
  const exact = images.filter(item => item.logicalPath === screenshot);
  const matches = exact.length ? exact : images.filter(item => item.displayName === screenshot.split(/[\\/]/).at(-1));
  if (!matches.length) throw new Error('annotation_capture_reference_missing');
  if (matches.length !== 1) throw new Error('annotation_capture_reference_ambiguous');
  return matches[0];
}

export interface BrowserAnnotationDraft {
  annotation: BrowserAnnotation;
  previewId: string;
  screenshot?: string;
}
export interface BrowserReviewEdit {
  requestId: string;
  annotation?: BrowserAnnotation;
  previewId: string;
}
