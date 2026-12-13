/** Preserve the source independently of the live selection, which moves into the textarea. */
export type ReviewAnchor = { range: Range; surface: Element; initial: DOMRect; pointerY: number } | { row: DOMRect };

function positionEditor(panel: HTMLElement, anchor: ReviewAnchor) {
  const margin = 8, gap = 6;
  const width = panel.offsetWidth, height = panel.offsetHeight;
  const clamp = (value: number, limit: number) => Math.max(margin, Math.min(value, limit - margin));
  let left: number, top: number;
  if ('row' in anchor) {
    // The list closes when editing. Keep the editor on the row that launched it.
    left = anchor.row.left;
    top = anchor.row.top + (anchor.row.height - height) / 2;
  } else {
    const { range, surface, initial, pointerY } = anchor;
    const live = surface.isConnected && !range.collapsed ? range.getBoundingClientRect() : null;
    const rect = live?.height ? live : initial;
    left = rect.left;
    const above = rect.top - height - gap, below = rect.bottom + gap;
    if (above >= margin) top = above;
    else if (below + height <= innerHeight - margin) top = below;
    else {
      // A selection taller than the viewport has no free side. Stay near the invoked line.
      const line = rect.top + pointerY - initial.top;
      top = line - height - 18 >= margin ? line - height - 18 : line + 18;
    }
  }
  panel.style.left = clamp(left, innerWidth - width) + 'px';
  panel.style.top = clamp(top, innerHeight - height) + 'px';
}

export function followReviewAnchor(panel: HTMLElement, anchor: ReviewAnchor) {
  const align = () => positionEditor(panel, anchor);
  const observer = new ResizeObserver(align);
  observer.observe(panel);
  const name = 'achbit-review-passage';
  if ('range' in anchor) {
    observer.observe(anchor.surface);
    if (typeof Highlight !== 'undefined' && CSS.highlights) {
      CSS.highlights.set(name, new Highlight(anchor.range));
    }
  }
  const scroll = (event: Event) => {
    if (event.target instanceof Node && !panel.contains(event.target)) align();
  };
  align();
  window.addEventListener('resize', align);
  window.addEventListener('scroll', scroll, true);
  return () => {
    observer.disconnect();
    window.removeEventListener('resize', align);
    window.removeEventListener('scroll', scroll, true);
    if ('range' in anchor) CSS.highlights?.delete(name);
  };
}
