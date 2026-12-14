import { fileLinkLocation, type SourcePosition } from './resourceLinks';

export type DocumentFormat = 'html' | 'pdf' | 'markdown';

export function documentFormat(path: string, mediaType?: string): DocumentFormat | null {
  if (mediaType === 'application/pdf') return 'pdf';
  if (mediaType === 'text/html') return 'html';
  if (mediaType === 'text/markdown') return 'markdown';
  const suffix = path.split('.').at(-1)?.toLowerCase();
  if (suffix === 'html' || suffix === 'htm') return 'html';
  if (suffix === 'md' || suffix === 'markdown') return 'markdown';
  return suffix === 'pdf' ? 'pdf' : null;
}

export function imageMediaType(path: string): string | null {
  const extension = /\.(png|jpe?g|gif|webp|svg|bmp)$/i.exec(path)?.[1].toLowerCase();
  if (!extension) return null;
  return 'image/' + (extension === 'jpg' ? 'jpeg' : extension === 'svg' ? 'svg+xml' : extension);
}

// A generic octet-stream or an unknown suffix alone is not binary evidence.
// Check actual archive names before MIME hints: some producers call every output text/plain.
const binarySuffix = /\.(?:zipx?|7z|rar|tar|t(?:gz|bz2?|xz|zst|lz|az)|gz|bz2?|xz|zst|zstd|lz4?|lzma|br|cab|iso|xar|cpio|ar|apk|apks|aab|ipa|deb|rpm|appimage|app|exe|msi|dmg|pkg|bin|dll|dylib|so(?:\.\d+)*|wasm|jar|war|class|lib|a|o|obj|node|pyd|pyc|rlib|rmeta|sqlite3?|woff2?|[ot]tf|mp[34]|mov|avi|mkv|webm|flac|wav|m4[av]|docx?|xlsx?|pptx?)$/iu;
const binaryMime = /^(?:(?:audio|video|font)\/|application\/(?:vnd\.android\.package-archive|(?:x-)?(?:zip(?:-compressed)?|gzip|bzip2?|tar|xz|zstd|rar(?:-compressed)?)|x-(?:7z-compressed|compressed-tar|executable|msdownload|apple-diskimage)|vnd\.rar|java-archive|wasm)$)/u;

export function isUnpreviewableBinary(path: string, mediaType = ''): boolean {
  if (binarySuffix.test(path)) return true;
  const mime = mediaType.split(';', 1)[0].trim().toLowerCase();
  return !documentFormat(path) && !imageMediaType(path) && binaryMime.test(mime);
}

/** Only sample unrecognized files on a desktop primary click. Ordinary text
 * and supported documents go straight to their existing reader. */
export function needsBinaryProbe(path: string, mediaType = ''): boolean {
  const mime = mediaType.split(';', 1)[0].trim().toLowerCase();
  return !isUnpreviewableBinary(path, mime) && !documentFormat(path, mime) && !imageMediaType(path)
    && !mime.startsWith('image/')
    && !/\.(?:txt|csv|tsv|json[lc]?|xml|log|ini|toml|ya?ml|conf|cfg|env|rst|tex|s?css|less|[cm]?[jt]sx?|vue|svelte|rs|py|sh|bash|zsh|go|[ch](?:pp|xx)?|java|kt|swift|rb|sql|lua|php|patch|diff|lock)$/iu.test(path);
}

/** The file picker returns raw bytes on desktop; supply the image type for its Blob URL. */
export async function selectedFilePreview(path: string, blob: Blob) {
  const imageType = imageMediaType(path);
  if (imageType) return { status: 'document' as const, format: 'image' as const, blob: blob.slice(0, blob.size, imageType) };
  const format = documentFormat(path, blob.type);
  if (format === 'pdf' && await blob.slice(0, 5).text() !== '%PDF-') throw new Error('document_invalid_pdf');
  if (format) return { status: 'document' as const, format, blob };
  return { status: 'source' as const, content: await readDocumentText(blob) };
}

export function workspaceResourceLink(href: string): ({ workspaceId: string; logicalPath: string } & SourcePosition) | null {
  const match = /^workspace:\/\/([^/]+)\/(.+)$/.exec(href);
  if (!match) return null;
  try {
    const workspaceId = decodeURIComponent(match[1]);
    const location = fileLinkLocation(match[2]);
    if (!workspaceId || !location?.path) return null;
    const { path: logicalPath, ...position } = location;
    return { workspaceId, logicalPath, ...position };
  } catch { return null; }
}

export async function readDocumentText(blob: Blob): Promise<string> {
  const bytes = new Uint8Array(await blob.arrayBuffer());
  const encoding = bytes[0] === 0xff && bytes[1] === 0xfe ? 'utf-16le' : bytes[0] === 0xfe && bytes[1] === 0xff ? 'utf-16be' : 'utf-8';
  let content: string;
  try { content = new TextDecoder(encoding, { fatal: true }).decode(bytes); }
  catch (cause) {
    throw new Error('file_encoding_unsupported: ' + (cause instanceof Error ? cause.message : String(cause)), { cause });
  }
  if (content.includes('\0')) throw new Error('file_encoding_unsupported');
  return content;
}
