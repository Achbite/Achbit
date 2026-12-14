import { cloneComposerState, emptyComposerState, type ComposerState } from './composerSubmission';

export function readComposerDraft(key: string): ComposerState {
  const saved = sessionStorage.getItem(`achbit:composer:${key}`);
  if (!saved) return emptyComposerState();
  try {
    return cloneComposerState(JSON.parse(saved) as ComposerState);
  } catch (error) {
    console.error('Cannot read the saved composer draft.', error);
    return emptyComposerState();
  }
}

export function saveComposerDraft(key: string, state: ComposerState): void {
  try {
    sessionStorage.setItem(`achbit:composer:${key}`, JSON.stringify(state));
  } catch (error) {
    console.error('Cannot preserve the composer draft across a window reload.', error);
  }
}
