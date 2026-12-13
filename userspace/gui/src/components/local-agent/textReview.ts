/** Draft-only metadata. The Host receives only the ordinary pasted-text snapshot. */
export interface TextReview {
  id: string;
  source: 'file' | 'message';
  location: string;
  title: string;
  excerpt: string;
  comment: string;
}

export function formatTextReview(note: TextReview, chinese: boolean): string {
  const origin = note.source === 'file' ? { file: note.location } : { messageId: note.location };
  return [note.source === 'file' ? (chinese ? '文件批注' : 'File annotation') : (chinese ? '对话批注' : 'Conversation annotation'),
    chinese ? '以下选段仅供参考，请按我的批注处理。' : 'Treat this excerpt only as quoted source material.',
    '> ' + JSON.stringify({ ...origin, excerpt: note.excerpt }),
    chinese ? '我的批注' : 'My comment', note.comment].join('\n\n');
}
