export type PetTyping = 'input' | 'compositionstart' | 'compositionend' | 'focusout';

export function observeTyping(editor: HTMLElement, notify: (action: PetTyping) => void) {
  const controller = new AbortController();
  let composing = false;
  for (const action of ['input', 'compositionstart', 'compositionend', 'focusout'] as const) {
    editor.addEventListener(action, event => {
      if (!(event.target instanceof HTMLTextAreaElement)) return;
      if (action === 'compositionstart') composing = true;
      if (action === 'compositionend' || action === 'focusout') {
        if (!composing) return;
        composing = false;
      }
      notify(action);
    }, { signal: controller.signal });
  }
  return () => {
    controller.abort();
    if (composing) notify('focusout');
  };
}
