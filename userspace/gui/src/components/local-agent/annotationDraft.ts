import type { ComposerState } from './composerSubmission';

type Paste = ComposerState['pastedTexts'][number];

function sameAnnotation(a: Paste, b: Paste) {
  if (a.textReview) return a.textReview.id === b.textReview?.id;
  const page = a.browserReview;
  return !!page && page.previewId === b.browserReview?.previewId
    && page.annotation.id === b.browserReview.annotation.id;
}

/** A replacement keeps its slot, but needs a fresh upload identity. */
export function addAnnotation(state: ComposerState, note: Paste) {
  const index = state.pastedTexts.findIndex(item => sameAnnotation(note, item));
  const original = state.pastedTexts[index];
  const next = original ? removeAnnotation(state, original.inputId) : state;
  const pastedTexts = [...next.pastedTexts];
  pastedTexts.splice(index < 0 ? pastedTexts.length : index, 0, note);
  const path = note.browserReview?.screenshot;
  const filesystemPaths = path && !next.filesystemPaths.some(file => file.path === path)
    ? [...next.filesystemPaths, { path, kind: 'file' as const }] : next.filesystemPaths;
  return { ...next, pastedTexts, filesystemPaths };
}

export function removeAnnotation(state: ComposerState, inputId: string) {
  const note = state.pastedTexts.find(item => item.inputId === inputId);
  if (!note?.textReview && !note?.browserReview) return state;
  const pastedTexts = state.pastedTexts.filter(item => item !== note);
  const path = note.browserReview?.screenshot;
  const filesystemPaths = path && !pastedTexts.some(item => item.browserReview?.screenshot === path)
    ? state.filesystemPaths.filter(file => file.path !== path) : state.filesystemPaths;
  return { ...state, pastedTexts, filesystemPaths };
}
