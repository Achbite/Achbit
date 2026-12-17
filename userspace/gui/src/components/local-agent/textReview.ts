import { t, type UiLanguage } from '../../i18n';
/** Draft-only metadata. The Host receives only the ordinary pasted-text snapshot. */
export interface TextReview {
  id: string;
  source: 'file' | 'message';
  location: string;
  title: string;
  excerpt: string;
  comment: string;
}

export function formatTextReview(note: TextReview, language: UiLanguage): string {
  const origin = note.source === 'file' ? { file: note.location } : { messageId: note.location };
  return [note.source === 'file' ? (t(language, 'preview.fileAnnotation')) : (t(language, 'preview.messageAnnotation')),
    t(language, 'preview.quoted'),
    '> ' + JSON.stringify({ ...origin, excerpt: note.excerpt }),
    t(language, 'preview.mine'), note.comment].join('\n\n');
}
