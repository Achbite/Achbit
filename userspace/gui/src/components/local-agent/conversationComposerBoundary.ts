// One owner computes overlap for each live viewport. A read during its first layout
// commit can use the same measurement as ResizeObserver, without a fixed reveal delay.
const boundaries = new WeakMap<HTMLElement, () => void>();

// Blank composer chrome delegates to the draft. Nested controls keep their own hit targets.
export function isComposerInputTarget(target: EventTarget | null, textarea: HTMLTextAreaElement | null): boolean {
  if (!textarea || textarea.disabled || !(target instanceof Element) || !textarea.parentElement?.contains(target)) return false;
  return target === textarea || !target.closest('button, input, select, textarea, label, a, [role="button"], [contenteditable]:not([contenteditable="false"]), [data-native-overlay], [role="dialog"], [role="menu"], [role="listbox"], .local-agent__interaction-panel, .local-agent__decision');
}

const sizeProbes = new WeakMap<HTMLTextAreaElement, HTMLTextAreaElement>();

export function resizeComposerTextarea(textarea: HTMLTextAreaElement): void {
  const parent = textarea.parentElement;
  if (!parent || !textarea.isConnected || !textarea.clientWidth) return;
  const style = getComputedStyle(textarea);
  // Both a live height:auto measurement and native content sizing can briefly
  // return rows to the transcript while the browser replaces a selection. Only
  // the committed draft should affect its scroll range, even for cap-to-cap edits.
  let probe = sizeProbes.get(textarea);
  if (!probe) {
    probe = textarea.ownerDocument.createElement('textarea');
    probe.inert = true;
    // Use the same CSS resting height as the live field, not its native rows
    // or a height previously assigned to the draft.
    probe.style.cssText = 'position:absolute;inset:0 auto auto 0;visibility:hidden;pointer-events:none;overflow:hidden';
    sizeProbes.set(textarea, probe);
  }
  probe.rows = textarea.rows;
  probe.wrap = textarea.wrap;
  probe.dir = textarea.dir;
  probe.placeholder = textarea.placeholder;
  probe.value = textarea.value;
  probe.style.width = style.width;
  parent.appendChild(probe);
  try {
    const content = probe.scrollHeight;
    const cap = Number.parseFloat(style.maxHeight);
    const height = content > probe.clientHeight ? `${Math.min(content, Number.isFinite(cap) ? cap : Infinity)}px` : '';
    if (textarea.style.height !== height) textarea.style.height = height;
  } finally {
    probe.remove();
    probe.value = ''; // Do not retain the user's draft in the detached measuring node.
  }
}

/** A panel resize can rewrap an unchanged draft. Ignore height changes from autosizing itself. */
export function observeComposerTextareaWidth(textarea: HTMLTextAreaElement | null) {
  if (!textarea) return;
  let previousWidth = textarea.getBoundingClientRect().width;
  const observer = new ResizeObserver(() => {
    const width = textarea.getBoundingClientRect().width;
    if (width === previousWidth) return;
    previousWidth = width;
    resizeComposerTextarea(textarea);
  });
  observer.observe(textarea);
  return () => observer.disconnect();
}

/** Allow ordinary text to fade behind the editor; decisions and queued actions still reserve space. */
export function observeConversationComposerBoundary(shell: HTMLElement, viewport: HTMLElement | null, hasAccessory = false, childInline = false): () => void {
  // UiRegion commits the composer into a detached portal host before attaching it.
  // The conversation owner supplies its viewport; ancestor lookup here is too early.
  const surface = shell.querySelector<HTMLElement>(childInline ? '[data-agent-review="inline"]' : hasAccessory ? '.local-agent__composer-content' : '.local-agent__composer');
  // A standalone composer or an entirely replaced region need not own a transcript.
  if (!viewport || !surface) return () => {};
  const property = '--conversation-composer-overlap';
  const dock = shell.querySelector<HTMLElement>(':scope > .conversation-change-dock');
  const setInset = (name: string, height: number) => {
    const value = height > 0 ? `${height}px` : '';
    if (viewport.style.getPropertyValue(name) === value) return;
    if (value) viewport.style.setProperty(name, value);
    else viewport.style.removeProperty(name);
  };
  let connected = false;
  const update = () => {
    const ready = surface.isConnected !== false && viewport.isConnected !== false && viewport.clientHeight > 0;
    if (ready && !connected) {
      // Size restored drafts in the attached portal before revealing the reading target.
      // Waiting for textarea ResizeObserver would expose a different viewport for one frame.
      connected = true;
      const input = surface.querySelector?.<HTMLTextAreaElement>(hasAccessory ? '.local-agent__composer > textarea' : ':scope > textarea')
        ?? surface.querySelector?.<HTMLTextAreaElement>('.local-agent__feedback-input > textarea[data-ui-action="composer.controls.input"]');
      if (input) resizeComposerTextarea(input);
    }
    let overlap = 0;
    let clearance = 0;
    let editorOverlap = 0;
    if (ready) {
      const bottom = viewport.getBoundingClientRect().bottom;
      const box = surface.getBoundingClientRect();
      const readingBehindEditor = !childInline && !hasAccessory && surface.matches('.local-agent__composer--message')
        && !shell.matches('.local-agent__composer-shell--decision');
      overlap = Math.max(0, (readingBehindEditor ? box.bottom - Math.min(10, box.height / 5) : box.top) - bottom);
      clearance = readingBehindEditor ? box.height : 0;
      // Only in-flow footer rows own reading space. A popup may cover the
      // transcript; its position, scrolling and async content must not resize it.
      for (const row of shell.children) {
        if (row === dock && !dock.childElementCount) continue;
        if (clearance && row.classList.contains('local-agent__composer-content')
          && !row.querySelector('.local-agent__shell-wait, [data-agent-review="inline"]')) {
          // Measure the editor's flow footprint, excluding the animated rise.
          // Selection still uses the visible edge, including during the transition.
          clearance += Number.parseFloat(getComputedStyle(row).marginBlockStart) || 0;
          continue;
        }
        const { position } = getComputedStyle(row);
        if (position === 'absolute' || position === 'fixed') continue;
        const rect = row.getBoundingClientRect();
        if (rect.height > 0 && rect.width > 0) overlap = Math.min(overlap, rect.top - bottom);
      }
      if (readingBehindEditor) editorOverlap = bottom + overlap - box.top;
    }
    setInset('--reading-clearance', Math.round(clearance));
    setInset('--selection-scroll-inset', editorOverlap);
    const value = `${overlap}px`;
    if (viewport.style.getPropertyValue(property) !== value) viewport.style.setProperty(property, value);
  };
  boundaries.set(viewport, update);
  const resize = new ResizeObserver(update);
  resize.observe(viewport);
  resize.observe(shell);
  resize.observe(surface);
  // An empty dock and a populated one can have exactly the same outer dimensions.
  const children = new MutationObserver(update);
  children.observe(shell, { childList: true });
  if (dock) children.observe(dock, { childList: true });
  update();
  return () => {
    children.disconnect();
    resize.disconnect();
    if (boundaries.get(viewport) === update) {
      boundaries.delete(viewport);
      viewport.style.removeProperty(property);
      viewport.style.removeProperty('--reading-clearance');
      viewport.style.removeProperty('--selection-scroll-inset');
    }
  };
}
