import { parsePreviewDesign } from './previewDesign';
import { installPreviewChecks, previewControlLimit } from './previewChecks';
import imageRenderer from 'html-to-image/dist/html-to-image.js?raw';
import { renderElementPng, rasterizeSvg } from './contentImage';

/** Display-only reference: archived bytes and identity remain owned by Kernel/Session. */
export function previewArtifactId(source: string): string | null {
  return /^artifact:\/\/([^\s/?#]+)$/u.exec(source.trim())?.[1] ?? null;
}

// In the scripts-only sandbox the browser stops before firing submit. Let an
// addressless demo update its own UI, without granting forms or navigating.
function installLocalPreviewForms() {
  if (typeof HTMLFormElement === 'undefined' || typeof SubmitEvent === 'undefined') return;
  type Submitter = HTMLButtonElement | HTMLInputElement;
  const isSubmitter = (element: Element): element is Submitter =>
    (element instanceof HTMLButtonElement || element instanceof HTMLInputElement) && element.type === 'submit';
  const local = (form: HTMLFormElement, button?: Submitter | null) =>
    !form.hasAttribute('action') && form.method !== 'dialog' && !button?.hasAttribute('formaction') && !button?.hasAttribute('formmethod');
  const submitting = new WeakSet<HTMLFormElement>();
  function notify(form: HTMLFormElement, submitter: Submitter | null) {
    if (submitting.has(form)) return;
    submitting.add(form);
    try {
      if (!form.noValidate && !submitter?.formNoValidate && !form.reportValidity()) return;
      form.dispatchEvent(new SubmitEvent('submit', { bubbles: true, cancelable: true, submitter }));
    } finally { submitting.delete(form); }
  }
  addEventListener('click', event => {
    if (event.defaultPrevented || !(event.target instanceof Element)) return;
    const button = event.target.closest('button, input');
    if (!button || !isSubmitter(button) || !button.form || button.matches(':disabled') || !local(button.form, button)) return;
    event.preventDefault();
    notify(button.form, button);
  });
  // The preview has its own realm. Keep native validation of invalid submitters
  // and the sandbox's native behavior for every form with a destination.
  const nativeRequest = HTMLFormElement.prototype.requestSubmit;
  HTMLFormElement.prototype.requestSubmit = function (submitter) {
    if (submitter != null && (!isSubmitter(submitter) || submitter.form !== this)) return nativeRequest.call(this, submitter);
    if (!local(this, submitter)) return nativeRequest.call(this, submitter);
    notify(this, submitter ?? null);
  };
}

function installPreviewTheme(plain: boolean) {
  // WebKit can use the system appearance inside srcdoc even when the shell
  // selects another theme. Only choose a scheme the document supports.
  let appearance: HTMLStyleElement | undefined;
  addEventListener('message', event => {
    if (event.source !== parent || event.data?.type !== 'achbit:preview-theme') return;
    const theme = event.data.theme;
    if (theme !== 'dark' && theme !== 'light') return;
    appearance?.remove();
    const root = getComputedStyle(document.documentElement);
    const meta = document.querySelector<HTMLMetaElement>('meta[name="color-scheme"]');
    const schemes = (root.colorScheme === 'normal' && meta ? meta.content : root.colorScheme).split(/\s+/);
    if (!plain && !(schemes.includes('light') && schemes.includes('dark'))) return;
    // Leave painted documents alone, including backgrounds propagated from body.
    const transparent = [root, getComputedStyle(document.body)].every(style =>
      style.backgroundColor === 'rgba(0, 0, 0, 0)' && style.backgroundImage === 'none');
    appearance = document.createElement('style');
    appearance.textContent = `:root { color-scheme: ${theme}; }` +
      (transparent ? ':where(html) { background-color: Canvas; }' : '');
    document.head.append(appearance);
  });
}

/** Runs inside the preview frame. No Host APIs, settings or model messages cross this bridge. */
function installPreviewBridge(exportElement: typeof renderElementPng, toSvg: typeof import('html-to-image').toSvg, rasterize: typeof rasterizeSvg, inline: boolean) {
  const send = (message: Record<string, unknown>) => parent.postMessage({ type: 'achbit:preview', ...message }, '*');
  addEventListener('message', event => {
    if (event.source !== parent || event.data?.type !== 'achbit:preview-export' || typeof event.data.requestId !== 'string') return;
    const requestId = event.data.requestId;
    void exportElement(document.body, toSvg, rasterize).then(blob => send({ kind: 'export', requestId, blob }))
      .catch(error => send({ kind: 'export', requestId, error: error instanceof Error ? error.message : String(error) }));
  });
  // Focus inside this sandboxed document does not match :focus-within on the host card.
  if (inline) {
    addEventListener('focus', () => send({ kind: 'focus', focused: true }));
    addEventListener('blur', () => send({ kind: 'focus', focused: false }));
    document.addEventListener('focusin', event => {
      if (event.target instanceof Element) send({ kind: 'focus', focused: true, bottom: event.target.getBoundingClientRect().bottom });
    });
    // Entering a sandboxed frame directly can leave :hover on the previous host element.
    for (const name of ['pointerover', 'pointerout'] as const) {
      addEventListener(name, event => {
        if (!event.relatedTarget && event.pointerType !== 'touch') send({ kind: 'hover', hovered: name === 'pointerover' });
      }, true);
    }
  }
  let scheduled = 0, previous = '';
  let minimumWidth = 0, pendingWidth = false;
  let lastHeight: { width: number; clientWidth: number; viewport: number; content: number } | undefined;
  let useRoomHeight = false, holdingHeight = false;
  let slotWidth = 0, lastViewport = 0, lastNatural = 0, measuredAt = 0, preferredWidth = 0, followSlot = false;
  let responsiveDocument = false, awaitSlot = false, verifyAtSlot: { natural: number; sampled: boolean } | undefined;
  // Only the host knows the width *before* fitting the iframe. A fit changes
  // innerWidth, but must not start a new negotiation in the same outer slot.
  addEventListener('message', event => {
    const data = event.data;
    if (event.source !== parent || data?.type !== 'achbit:preview-space' || !Number.isFinite(data.width)
      || data.width <= 0 || data.width === slotWidth) return;
    // Responsive layouts must see the *new* wide pane, not their old narrow
    // canvas. A known intrinsic button/poster need not flash full-width first.
    if (responsiveDocument || verifyAtSlot) {
      awaitSlot = Math.abs(innerWidth - data.width) > 2;
      followSlot = false; lastViewport = measuredAt = 0; verifyAtSlot = undefined;
    }
    slotWidth = data.width;
    schedule();
  });
  // scrollWidth includes the live viewport floor. Ask CSS for the actual
  // preferred and minimum contributions; restore before paint, without cloning
  // the page, remounting its controls, or changing the archived document.
  const intrinsicWidths = (root: HTMLElement) => {
    const style = root.style, width = style.getPropertyValue('width'), priority = style.getPropertyPriority('width');
    const authoredBox = root.getBoundingClientRect().width, viewportWidth = root.clientWidth;
    // Probing min-content can wrap a perfectly fitting button and create a classic
    // vertical scrollbar. Preserve the live gutter policy before restoring the
    // width, or the next frame measures that probe-induced wrap as real content.
    const noGutter = viewportWidth === innerWidth;
    const overflow = style.getPropertyValue('overflow-y'), overflowPriority = style.getPropertyPriority('overflow-y');
    try {
      if (noGutter) style.setProperty('overflow-y', 'hidden', 'important');
      style.setProperty('width', 'max-content', 'important');
      const natural = Math.ceil(Math.abs(authoredBox - viewportWidth) > 1 ? authoredBox : root.getBoundingClientRect().width);
      style.setProperty('width', 'min-content', 'important');
      const minimum = Math.ceil(Math.max(root.getBoundingClientRect().width, authoredBox > innerWidth + 1 ? authoredBox : 0));
      return { natural, minimum };
    } finally {
      if (width) style.setProperty('width', width, priority); else style.removeProperty('width');
      if (noGutter) {
        if (overflow) style.setProperty('overflow-y', overflow, overflowPriority); else style.removeProperty('overflow-y');
      }
    }
  };
  // A responsive component may have fluid padding around a centered, capped
  // root. Follow its authored width through single-child wrappers only.
  const centeredWidth = (body: HTMLElement) => {
    const available = document.documentElement.clientWidth;
    let node = body, inset = 0;
    for (;;) {
      const box = node.getBoundingClientRect(), style = getComputedStyle(node);
      if (Math.abs(box.left + box.right - available) > 1 || node.scrollWidth > node.clientWidth + 1) return 0;
      const edges = parseFloat(style.paddingLeft) + parseFloat(style.paddingRight)
        + parseFloat(style.borderLeftWidth) + parseFloat(style.borderRightWidth);
      if (style.maxWidth.endsWith('px')) {
        const limit = parseFloat(style.maxWidth) + (style.boxSizing === 'border-box' ? 0 : edges);
        if (Math.abs(box.width - limit) <= 1) return Math.ceil(limit + inset);
      }
      let child: HTMLElement | undefined;
      for (const item of node.childNodes) {
        if (item.nodeType === Node.TEXT_NODE && item.textContent?.trim()) return 0;
        if (!(item instanceof Element) || !item.getClientRects().length) continue;
        if (child || !(item instanceof HTMLElement)) return 0;
        child = item;
      }
      if (!child) return 0;
      inset = available - box.width + edges;
      node = child;
    }
  };
  const measure = () => {
    scheduled = 0;
    if (!document.body || !innerWidth || !innerHeight) return;
    const body = document.body, root = document.documentElement, style = getComputedStyle(body);
    const bodyHeight = body.getBoundingClientRect().height;
    const box = Math.ceil(bodyHeight + (parseFloat(style.marginTop) || 0) + (parseFloat(style.marginBottom) || 0));
    const clipped = [style.overflowY, getComputedStyle(root).overflowY].some(value => value === 'hidden' || value === 'clip');
    // App shells scroll inside a viewport-sized (or fixed-position) root. Feeding
    // that height back as intrinsic content permanently pins the initial frame.
    const viewport = clipped && (Math.abs(bodyHeight - innerHeight) <= 1 || bodyHeight === 0);
    const extent = Math.max(body.scrollHeight, root.scrollHeight);
    const clientWidth = root.clientWidth;
    let height = Math.max(box, extent > innerHeight + 1 ? extent : 0);
    // A temporary max-content width can shorten a responsive document and
    // permanently clamp its scroll offset. Keep reporting real height changes
    // while reading, and negotiate width again once back at the origin.
    pendingWidth = !viewport && (scrollX !== 0 || scrollY !== 0);
    if (!viewport && !pendingWidth) {
      minimumWidth = 0;
      // Compare CSS pixels before any zoom or scaling.
      const atSlot = slotWidth > 0 && Math.abs(innerWidth - slotWidth) <= 2;
      if (awaitSlot && !atSlot) preferredWidth = 0;
      else if (!followSlot) {
        awaitSlot = false;
        const { natural, minimum } = intrinsicWidths(root);
        const changed = Math.abs(natural - lastNatural) > 1;
        if (verifyAtSlot) {
          // The fitted content changed *after* resize delivery. Recheck at the
          // independent slot, allowing its resize handler to finish a layout.
          if (atSlot) {
            if (Math.abs(natural - verifyAtSlot.natural) > 1) { followSlot = true; verifyAtSlot = undefined; }
            else if (verifyAtSlot.sampled) { verifyAtSlot = undefined; measuredAt = innerWidth; }
            else { verifyAtSlot.sampled = true; schedule(); }
          }
        } else if (responsiveDocument && !lastViewport && atSlot && minimum === natural && natural < innerWidth) {
          // After a split reopens, a grid can still report the narrow breakpoint
          // until its resize handler runs. Verify before capping the frame again.
          verifyAtSlot = { natural, sampled: false };
          schedule();
        } else if (lastViewport && changed && innerWidth !== measuredAt) {
          if (innerWidth !== lastViewport) followSlot = true;
          else if (slotWidth && !atSlot) verifyAtSlot = { natural, sampled: false };
        }
        if (followSlot) responsiveDocument = true;
        const release = followSlot || !!verifyAtSlot;
        preferredWidth = release || (!preferredWidth && minimum < natural && Math.abs(natural - innerWidth) <= 1) ? 0 : natural;
        minimumWidth = Math.min(minimum, preferredWidth);
        if (!release && (!measuredAt || changed)) { measuredAt = innerWidth; lastNatural = natural; }
        lastViewport = innerWidth;
      }
      // Read viewport-relative sizes only at the independently measured slot.
      if (inline && followSlot && atSlot) preferredWidth = centeredWidth(body);
    } else if (viewport) { minimumWidth = preferredWidth = lastViewport = measuredAt = 0; followSlot = awaitSlot = responsiveDocument = false; verifyAtSlot = undefined; }
    // Detect a flow document echoing a fraction or offset of its own fitted
    // height. Keep its horizontal policy independent. Real content changes at
    // unchanged viewport geometry must still be allowed to grow or shrink.
    if (viewport || holdingHeight || !lastHeight || lastHeight.width !== innerWidth) useRoomHeight = false;
    else if (lastHeight.content !== height) {
      if (lastHeight.viewport === innerHeight) useRoomHeight = false;
      else if (Math.abs(innerHeight - lastHeight.content) <= 1 &&
        (Math.abs((height - innerHeight) - (lastHeight.content - lastHeight.viewport)) <= 1 ||
         Math.abs(height - innerHeight * lastHeight.content / lastHeight.viewport) <= 1)) useRoomHeight = true;
    }
    // A scrollbar can wrap a line, then disappear once the frame grows. Keep
    // the fit that removed it if shrinking would restore the exact clipped size.
    holdingHeight = !viewport && lastHeight?.width === innerWidth && clientWidth > lastHeight.clientWidth
      && lastHeight.content === innerHeight && lastHeight.viewport === height && height < innerHeight;
    if (holdingHeight) height = innerHeight;
    else lastHeight = viewport ? undefined : { width: innerWidth, clientWidth, viewport: innerHeight, content: height };
    const next = [viewport ? 'viewport' : useRoomHeight ? 'room' : height, preferredWidth, minimumWidth].join(':');
    if (next !== previous && (viewport || height > 0)) {
      previous = next; send({ kind: 'resize', viewport, useRoomHeight, height, viewportHeight: innerHeight, preferredWidth, minimumWidth });
    }
  };
  const schedule = () => { if (!scheduled) scheduled = requestAnimationFrame(measure); };
  addEventListener('error', event => { if (event.message) send({ kind: 'error', message: event.message }); });
  addEventListener('unhandledrejection', event => send({ kind: 'error', message: String(event.reason) }));
  for (const name of ['pointerdown', 'keydown', 'input']) document.addEventListener(name, () => send({ kind: 'interaction' }), { passive: true });
  const start = () => {
    const observer = new ResizeObserver(schedule);
    observer.observe(document.body); observer.observe(document.documentElement);
    // Width-only replacements may not resize either observed box (for example,
    // changing text in a single-line button). The bridge probes html.style, so
    // observe authored content below it, never the bridge's own measurements.
    // Playback clocks and scrubbers mutate on every frame. For long pages,
    // coalesce these hints until quiet. ResizeObserver still reports layout
    // changes immediately, even during continuous playback.
    let deferred = 0;
    const content = new MutationObserver(() => {
      clearTimeout(deferred);
      if (!holdingHeight && lastHeight && lastHeight.content > lastHeight.viewport + 1) deferred = window.setTimeout(schedule, 150);
      else schedule();
    });
    const atOrigin = () => { if (pendingWidth && !scrollX && !scrollY) schedule(); };
    addEventListener('scroll', atOrigin, { passive: true });
    content.observe(document.body, { childList: true, subtree: true, characterData: true, attributes: true,
      attributeFilter: ['class', 'style', 'width', 'height', 'hidden', 'open'] });
    document.addEventListener('load', schedule, true);
    document.fonts?.addEventListener('loadingdone', schedule);
    addEventListener('resize', schedule);
    addEventListener('pagehide', event => {
      if (event.persisted) return;
      observer.disconnect(); content.disconnect(); cancelAnimationFrame(scheduled);
      clearTimeout(deferred); removeEventListener('scroll', atOrigin);
      document.removeEventListener('load', schedule, true); document.fonts?.removeEventListener('loadingdone', schedule);
      removeEventListener('resize', schedule);
    });
    send({ kind: 'ready' });
    schedule();
  };
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start, { once: true });
  else start();
}

/** Only a user-operated host view sends this event to its own sandbox. No reverse action channel. */
function installDesignView() {
  addEventListener('message', event => {
    const data = event.data;
    if (event.source !== parent || data?.type !== 'achbit:preview-view') return;
    if (typeof data.page === 'string') {
      for (const node of document.querySelectorAll<HTMLElement>('[data-achbit-page]')) node.hidden = node.dataset.achbitPage !== data.page;
    }
    dispatchEvent(new CustomEvent('achbit:preview-change', { detail: { page: data.page, values: data.values } }));
  });
}

export function interactivePreviewDocument(content: string, inline = false) {
  const document = new DOMParser().parseFromString(content, 'text/html');
  const design = parsePreviewDesign(document.querySelector('script[type="application/json"]#achbit-preview-design')?.textContent);
  // Inspect the original markup before width probes leave inline styles behind.
  const plain = !document.querySelector('style, link[rel~="stylesheet"], [style], [bgcolor], [text], [color], meta[name="color-scheme"]');
  const bridge = document.createElement('script');
  bridge.textContent = imageRenderer + ';\n(' + installPreviewBridge.toString() + ')(' + renderElementPng.toString() + ',htmlToImage.toSvg,' + rasterizeSvg.toString() + ',' + inline + ');';
  bridge.textContent += ';(' + installPreviewTheme.toString() + ')(' + plain + ');';
  bridge.textContent += ';(' + installLocalPreviewForms.toString() + ')();';
  bridge.textContent += ';(' + installPreviewChecks.toString() + ')(' + previewControlLimit + ');';
  if (design) bridge.textContent += ';(' + installDesignView.toString() + ')();';
  document.head.prepend(bridge);
  return { srcDoc: '<!doctype html>\n' + document.documentElement.outerHTML, design };
}
