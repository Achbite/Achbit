import { activeT } from '../../i18n';
import type { ContentImage } from './contentImage';
import * as resources from '../../services/conversationResources';
import { useEffect, useState } from 'react';
import { checkedResourcePath, type ResolvedResource, readConversation, readConversationImage, readFileChange, resolveConversationResource, readConversationArtifact } from '../../services/localAgentApi';
import { openExternalUrl } from '../../services/runtimeAdapter';
import type { SourcePosition } from './resourceLinks';
import { isRemoteHost, getKernelApiBase, getHostConnectionHeaders } from '../../services/hostTarget';

/** Web conversation content receives host operations here; it owns no native shell API. */
export interface ConversationHost {
  resources: typeof resources;
  copyText(text: string): Promise<void>;
  saveImage(image: ContentImage): Promise<void>;
  saveDocument?(blob: Blob, filename: string): Promise<void>;
  openExternalLink(url: string): Promise<void>;
  readLocalFile?(path: string): Promise<Blob>;
  selectedFilePath(path: string): Promise<string>;
  inspectSelectedFile?(path: string): Promise<ResolvedResource>;
  readArtifact: typeof readConversationArtifact;
  readChange: typeof readFileChange;
  readConversation: typeof readConversation;
  loadImage(sessionId: string | null, source: string, signal: AbortSignal): Promise<{ url: string; release?(): void }>;
  resolveResource: typeof resolveConversationResource;
  openFile?(path: string, position?: SourcePosition): Promise<void>;
  locatePath?(path: string): Promise<void>;
}

export function downloadBlob(blob: Blob, filename: string) {
  const url = URL.createObjectURL(blob), link = document.createElement('a');
  link.href = url; link.download = filename;
  document.body.append(link);
  try { link.click(); } finally { link.remove(); setTimeout(() => URL.revokeObjectURL(url), 0); }
}

const desktopInvoke = typeof window === 'undefined' ? undefined : window.__TAURI__?.core?.invoke;
// A native Save As dialog must not navigate the app WebView to a blob URL.
// Send compact binary data instead of expanding every pixel byte to a JSON number.
const saveDocument = desktopInvoke && (async (blob: Blob, filename: string) => {
  const encoded = await new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const result = String(reader.result);
      resolve(result.slice(result.indexOf(',') + 1));
    };
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(blob);
  });
  await desktopInvoke<void>('achbit_save_document', { filename, encoded });
});
const defaultHost: ConversationHost = {
  resources,
  copyText: async (text) => navigator.clipboard.writeText(text),
  saveDocument,
  saveImage: async ({ blob, filename }) => {
    if (!blob.size) throw new Error('The image is empty.');
    if (saveDocument) return saveDocument(blob, filename);
    downloadBlob(blob, filename);
  },
  openExternalLink: openExternalUrl,
  selectedFilePath: async (path) => {
    // The remote browser lists entries below a canonical parent and omits symlinks.
    if (isRemoteHost()) return path;
    const invoke = window.__TAURI__?.core?.invoke;
    if (!invoke) throw new Error('Local file selection requires the desktop Host.');
    return invoke<string>('achbit_read_local_file', { path, format: 'path' });
  },
  inspectSelectedFile: !desktopInvoke || isRemoteHost() ? undefined : async path => {
    const result = await desktopInvoke<ResolvedResource>('achbit_read_local_file', { path, format: 'openPath' });
    if (result?.kind !== 'file') throw new Error('selected_file_path_invalid');
    return checkedResourcePath(result, true);
  },
  readLocalFile: async (path) => {
    if (isRemoteHost()) {
      const response = await fetch(`${getKernelApiBase()}/fs/read`, {
        method: 'POST', headers: { 'Content-Type': 'application/json', ...getHostConnectionHeaders() },
        body: JSON.stringify({ path }),
      });
      if (!response.ok) {
        const error = await response.json();
        throw new Error(error.message ?? error.error ?? `file_read_failed:HTTP ${response.status}`);
      }
      return response.blob();
    }
    const invoke = window.__TAURI__?.core?.invoke;
    if (!invoke) throw new Error('Local file reading requires the desktop Host.');
    const bytes = await invoke<ArrayBuffer>('achbit_read_local_file', { path });
    return new Blob([bytes]);
  },
  readArtifact: readConversationArtifact,
  resolveResource: resolveConversationResource,
  openFile: isRemoteHost() ? undefined : async (path, position) => {
    const invoke = window.__TAURI__?.core?.invoke;
    if (!invoke) throw new Error('Open in VS Code requires the desktop Host.');
    await invoke('achbit_open_file', { path, line: position?.line, column: position?.column });
  },
  locatePath: !desktopInvoke || isRemoteHost() ? undefined : async (path) => {
    await desktopInvoke('achbit_locate_path', { path });
  },
  readChange: readFileChange,
  readConversation,
  loadImage: async (sessionId, source, signal) => {
    if (sessionId && source.startsWith('artifact://')) {
      const blob = await readConversationArtifact(sessionId, source.slice('artifact://'.length), signal);
      const url = URL.createObjectURL(blob);
      return {url, release: () => URL.revokeObjectURL(url)};
    }
    if (/^https?:\/\//i.test(source)) return { url: source };
    const resource = /^workspace:\/\/([^/]+)\/(.+)$/.exec(source);
    if (!sessionId || !resource) throw new Error(activeT('preview.imageSource'));
    const blob = await readConversationImage(sessionId, decodeURIComponent(resource[1]), decodeURIComponent(resource[2]), signal);
    const url = URL.createObjectURL(blob);
    return { url, release: () => URL.revokeObjectURL(url) };
  },
};
export const useConversationHost = () => defaultHost;

export function useConversationTheme(): 'vs' | 'vs-dark' {
  const read = () => document.documentElement.dataset.theme === 'dark' ? 'vs-dark' as const : 'vs' as const;
  const [theme, setTheme] = useState(read);
  useEffect(() => {
    const observer = new MutationObserver(() => setTheme(read()));
    observer.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });
    return () => observer.disconnect();
  }, []);
  return theme;
}
