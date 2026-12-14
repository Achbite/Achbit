import type { FilesystemReference, GuidanceReference, PluginSelectionInput } from '@achbit/protocol';
import type { BrowserAnnotationDraft } from './browserReview';
import type { PastedImageInput } from '../../services/pastedImage';
import type { PastedTextInput } from '../../services/pastedText';

export interface ComposerState {
  draft: string;
  /** Stable view identity is separate from the versioned upload inputId. */
  pastedTexts: Array<PastedTextInput & { viewId?: string; expanded: boolean; browserReview?: BrowserAnnotationDraft; textReview?: import('./textReview').TextReview }>;
  pastedImages: PastedImageInput[];
  filesystemPaths: Array<{ path: string; kind: 'file' | 'directory' }>;
  pluginSelections: PluginSelectionInput[];
  /** Accepted resource handles stay handles; never reinterpret them as host paths. */
  filesystemReferences?: FilesystemReference[];
  guidanceReferences?: GuidanceReference[];
  restoredInputIds?: string[];
  /** GUI send ownership only; never included in a Session command. */
  submissionId?: string;
  selectionStart: number;
  selectionEnd: number;
  /** Older saved drafts contain endpoints only. */
  selectionDirection?: HTMLTextAreaElement['selectionDirection'];
  focused: boolean;
}

export function emptyComposerState(): ComposerState {
  return { draft: '', pastedTexts: [], pastedImages: [], filesystemPaths: [], pluginSelections: [], selectionStart: 0, selectionEnd: 0, focused: false };
}

export function composerStateIsEmpty(state: ComposerState): boolean {
  return !state.draft && !state.pastedTexts.length && !state.pastedImages.length && !state.filesystemPaths.length && !state.pluginSelections.length && !state.filesystemReferences?.length && !state.guidanceReferences?.length;
}

export function cloneComposerState(state: ComposerState): ComposerState {
  return { ...state,
    ...(state.filesystemReferences ? { filesystemReferences: structuredClone(state.filesystemReferences) } : {}),
    ...(state.guidanceReferences ? { guidanceReferences: structuredClone(state.guidanceReferences) } : {}),
    ...(state.restoredInputIds ? { restoredInputIds: [...state.restoredInputIds] } : {}),
    pastedImages: (state.pastedImages ?? []).map((item) => ({ ...item })), pastedTexts: state.pastedTexts.map((item) => ({ ...item })),
    filesystemPaths: state.filesystemPaths.map((item) => ({ ...item })),
    pluginSelections: state.pluginSelections.map((item) => ({ ...item })) };
}

/** A reply owns the submitted draft, never edits made while that reply was pending. */
export async function submitComposerState(
  key: string,
  submitted: ComposerState,
  actions: {
    read(key: string): ComposerState;
    write(key: string, state: ComposerState): void;
    retainFailed(key: string, state: ComposerState): void;
    send(): Promise<unknown>;
  },
): Promise<boolean> {
  const original = cloneComposerState(submitted);
  actions.write(key, { ...emptyComposerState(), focused: original.focused });
  try {
    await actions.send();
    return true;
  } catch {
    if (composerStateIsEmpty(actions.read(key))) actions.write(key, original);
    else actions.retainFailed(key, original);
    return false;
  }
}
