import { t } from '../i18n';
import { getHostConnectionHeaders, getKernelApiBase } from './hostTarget';

export interface PastedImageInput {
  inputId: string;
  name: string;
  mediaType: string;
  byteLength: number;
  dataUrl: string;
}

export const MAX_PASTED_IMAGE_BYTES = 8 * 1024 * 1024;
const MAX_SOURCE_BYTES = 32 * 1024 * 1024;

export function clipboardImages(clipboard: DataTransfer): File[] {
  return Array.from(clipboard.items)
    .filter((item) => item.kind === 'file' && item.type.startsWith('image/'))
    .map((item) => item.getAsFile()).filter((file): file is File => file !== null);
}

export async function readPastedImage(file: File, inputId: string, chinese: boolean): Promise<PastedImageInput> {
  const language = chinese ? 'zh-CN' : 'en-US';
  if (!['image/png', 'image/jpeg', 'image/gif', 'image/webp'].includes(file.type)) {
    throw new Error(t(language, 'conversation.pastedImage.supportedFormats'));
  }
  if (file.size > MAX_SOURCE_BYTES) {
    throw new Error(t(language, 'conversation.pastedImage.sourceSizeLimit'));
  }
  let prepared: Blob = file;
  if (file.size > MAX_PASTED_IMAGE_BYTES) {
    // Prepare a bounded draft before creating a data URL; no Session, upload archive or model request yet.
    try {
      const response = await fetch(`${getKernelApiBase()}/conversation/input-resources/prepare-image`, {
        method: 'POST', headers: { ...getHostConnectionHeaders(), 'Content-Type': file.type }, body: file,
      });
      if (!response.ok || !response.headers.get('Content-Type')?.startsWith('image/')) {
        const failure = await response.json().catch(() => null) as { message?: string } | null;
        throw new Error(failure?.message || `HTTP ${response.status}`);
      }
      prepared = await response.blob();
      if (!['image/png', 'image/jpeg'].includes(prepared.type) || !prepared.size || prepared.size > MAX_PASTED_IMAGE_BYTES) {
        throw new Error(t(language, 'conversation.pastedImage.invalidCompressedImage'));
      }
    } catch (error) {
      const detail = error instanceof Error ? error.message : String(error);
      throw new Error(t(language, 'conversation.pastedImage.compressionFailed', { detail }));
    }
  }
  const dataUrl = await new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(reader.result as string);
    reader.onerror = () => reject(reader.error ?? new Error('clipboard_image_read_failed'));
    reader.readAsDataURL(prepared);
  });
  return { inputId, name: file.name, mediaType: prepared.type, byteLength: prepared.size, dataUrl };
}

export function pastedImageBytes(image: PastedImageInput): Uint8Array<ArrayBuffer> {
  const data = atob(image.dataUrl.slice(image.dataUrl.indexOf(',') + 1));
  return Uint8Array.from(data, (character) => character.charCodeAt(0));
}
