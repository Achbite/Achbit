type ReadingAnchor = { key: string; offset: number };

/** The transcript owns anchor membership; row content can mount without changing it. */
export class ConversationAnchors {
  private body: HTMLElement | null = null;
  private snapshot: { nodes: HTMLElement[]; byKey: Map<string, HTMLElement> } | null = null;

  // Keep a block within an unusually tall answer aligned across line wrapping.
  // The stored bookmark stays row-based and cannot keep evicted content alive.
  private blocks = new WeakMap<ReadingAnchor, { node: WeakRef<Element>; offset: number; width: number }>();

  capture(body: HTMLElement): ReadingAnchor | undefined {
    const view = body.getBoundingClientRect();
    const row = firstReadingAnchor(this.read(body).nodes, view.top, view.bottom);
    if (!row) return;
    const bounds = row.getBoundingClientRect();
    const anchor = { key: row.dataset.conversationAnchor!, offset: bounds.top - view.top };
    if (bounds.height > view.height && bounds.top < view.top && bounds.bottom > view.top + 64) {
      const hit = body.ownerDocument.elementFromPoint(view.left + view.width / 2, view.top + 64);
      const block = hit?.closest('tr, p, pre, li, blockquote, h1, h2, h3, h4, h5, h6');
      if (block && row.contains(block)) {
        this.blocks.set(anchor, { node: new WeakRef(block), offset: block.getBoundingClientRect().top - view.top, width: view.width });
      }
    }
    return anchor;
  }

  displacement(row: HTMLElement, anchor: ReadingAnchor, view: DOMRect) {
    const block = this.blocks.get(anchor);
    const target = block?.node.deref();
    if (block && target && row.contains(target)) {
      block.width = view.width;
      return target.getBoundingClientRect().top - view.top - block.offset;
    }
    if (block) this.blocks.delete(anchor);
    return row.getBoundingClientRect().top - view.top - anchor.offset;
  }

  hasBlock(anchor: ReadingAnchor) { return this.blocks.has(anchor); }

  reflowed(anchor: ReadingAnchor, body: HTMLElement) {
    const block = this.blocks.get(anchor);
    return !!block && block.width !== body.getBoundingClientRect().width;
  }

  // The viewport invalidates this after a React commit, before any scheduled reads.
  invalidate(): void { this.snapshot = null; }

  read(body: HTMLElement) {
    if (body !== this.body || !this.snapshot) {
      this.body = body;
      const nodes = [...body.querySelectorAll<HTMLElement>('[data-conversation-anchor], [data-conversation-disclosure]')];
      this.snapshot = {
        // Nested controls are explicit click anchors, not independently ordered rows.
        nodes: nodes.filter(node => !node.hidden && node.dataset.conversationAnchor),
        byKey: new Map(nodes.map(node => [node.dataset.conversationDisclosure ?? node.dataset.conversationAnchor!, node])),
      };
    }
    return this.snapshot;
  }
}

/** Rows are in normal document flow, including the measured offscreen placeholders. */
export function firstReadingAnchor(nodes: HTMLElement[], top: number, bottom?: number): HTMLElement | undefined {
  let left = 0, right = nodes.length;
  while (left < right) {
    const middle = (left + right) >>> 1;
    if (nodes[middle].getBoundingClientRect().bottom <= top) left = middle + 1;
    else right = middle;
  }
  // A pending Markdown block can grow by thousands of lines. Prefer text the
  // reader can already see, without crossing the viewport to a later message.
  const first = nodes[left];
  if (bottom !== undefined && first?.querySelector('.conversation-markdown[data-conversation-pending]')) {
    for (let i = left + 1; i < nodes.length; i++) {
      const row = nodes[i];
      if (row.getBoundingClientRect().top >= bottom) break;
      if (!row.querySelector('.conversation-markdown[data-conversation-pending]')) return row;
    }
  }
  return first;
}
