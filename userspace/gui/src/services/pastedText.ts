import { activeT } from '../i18n';

export interface PastedTextInput {
  inputId: string;
  text: string;
}

export const PASTED_TEXT_THRESHOLD = 2_000;
export const PASTED_TEXT_LINE_THRESHOLD = 20;

// A UTF-16 code unit takes at most three UTF-8 bytes. Only encode near the boundary.
export function shouldUploadMessageText(text: string, referenceCount: number): boolean {
  const limit = 32 * 1024;
  const upload = text.length > limit || (text.length * 3 > limit && new TextEncoder().encode(text).byteLength > limit);
  if (referenceCount + Number(upload) > 8) throw new Error('message_filesystem_reference_limit');
  return upload;
}

export function isLongPastedText(text: string): boolean {
  // This is a composer presentation threshold, not an upload size limit.
  return text.length >= PASTED_TEXT_THRESHOLD
    || text.split(/\r\n|\r|\n/u).length >= PASTED_TEXT_LINE_THRESHOLD;
}

export function pastedTextTitle(text: string): string {
  return (text.split(/\r?\n/u).find((line) => line.trim())?.trim() ?? activeT('conversation.pastedText.fallback')).slice(0, 80);
}
