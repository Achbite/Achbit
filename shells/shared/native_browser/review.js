(function startReview({ labels, annotation, reviewId, palette }) {
  window.__achbitReview?.dispose();
  const host = document.createElement('div');
  host.style.cssText = 'all:initial;position:fixed;inset:0;z-index:2147483647;pointer-events:none';
  // Only pass color values to the closed overlay. Older callers have no palette.
  function applyPalette(colors) {
    for (const key of ['accent', 'contrast', 'paper', 'ink', 'muted']) {
      const value = colors?.[key];
      if (typeof value === 'string' && /^#(?:[a-f0-9]{3,4}|[a-f0-9]{6}|[a-f0-9]{8})$/i.test(value)) {
        host.style.setProperty('--review-' + key, value);
      }
    }
  }
  applyPalette(palette);
  const root = host.attachShadow({ mode: 'closed' });
  root.innerHTML = `<style>
    :host {
      --accent:var(--review-accent,#1268c5); --on-accent:var(--review-contrast,#fff);
      --paper:var(--review-paper,#fff); --ink:var(--review-ink,#25282d); --muted:var(--review-muted,#656d77);
      --hover:color-mix(in srgb,var(--ink) 8%,var(--paper));
    }
    * { box-sizing:border-box; }
    .box {
      position:fixed; border:2px solid color-mix(in srgb,var(--accent) 64%,transparent);
      background:color-mix(in srgb,var(--accent) 4%,transparent); pointer-events:none; border-radius:4px;
    }
    /* Keep the confirmed target marked while the host captures it, until acknowledgement. */
    .box:has(+ .editor:not([hidden]), ~ .hint[hidden]) {
      border-color:var(--accent); background:color-mix(in srgb,var(--accent) 8%,transparent);
      box-shadow:0 0 0 1px color-mix(in srgb,var(--paper) 80%,transparent);
    }
    .box:has(+ .editor[hidden] + .hint:not([hidden])) .label { display:none; }
    .label {
      position:fixed; display:grid; place-items:center; width:19px; height:19px;
      left:clamp(2px,var(--pin-x),calc(100vw - 21px)); top:clamp(2px,var(--pin-y),calc(100vh - 21px));
      background:var(--accent); color:var(--on-accent); border:1px solid var(--paper);
      border-radius:12px; font:600 11px/1 system-ui; padding:0 3px; box-shadow:0 1px 3px #0002;
    }
    .editor {
      position:fixed; pointer-events:auto; display:flex; align-items:flex-end; gap:3px;
      width:min(296px,calc(100vw - 16px)); padding:6px 6px 6px 14px; border-radius:22px;
      border:1px solid color-mix(in srgb,var(--ink) 17%,var(--paper)); background:var(--paper); color:var(--ink);
      box-shadow:0 2px 5px #18212c0a,0 5px 18px #18212c10; font:14px/20px system-ui;
    }
    @media (forced-colors: active) {
      .editor:has(textarea:focus-visible) { outline:2px solid Highlight; }
    }
    textarea {
      flex:1; min-width:0; height:30px; max-height:min(130px,max(30px,100vh - 30px));
      padding:5px 0; margin:0; resize:none; font:inherit; color:inherit; background:transparent;
      border:0; outline:none; overflow:auto; overscroll-behavior:contain; scrollbar-width:thin;
    }
    textarea::selection { background:color-mix(in srgb,var(--accent) 22%,var(--paper)); }
    textarea::placeholder { color:var(--muted); opacity:1; }
    button { display:grid; place-items:center; width:30px; height:30px; padding:0; border:0; border-radius:50%; color:var(--muted); background:transparent; cursor:pointer; }
    button:focus-visible { outline:2px solid var(--accent); outline-offset:1px; }
    button:hover { background:var(--hover); }
    button[type=submit] { color:var(--paper); background:var(--ink); }
    button[type=submit]:hover { background:color-mix(in srgb,var(--ink) 85%,var(--paper)); }
    button[type=submit]:disabled { background:var(--hover); color:var(--muted); cursor:default; }
    svg { width:18px; height:18px; stroke:currentColor; stroke-width:1.8; stroke-linecap:round; stroke-linejoin:round; fill:none; }
    .editor:not([hidden]) + .hint { display:none; }
    .hint { position:fixed; bottom:0; left:0; right:0; padding:5px 10px; background:var(--paper); color:var(--muted); font:10px/1.4 system-ui; }
    [hidden] { display:none !important; }
  </style>
  <div class="box" hidden><span class="label">1</span></div>
  <form class="editor" role="dialog" aria-label="${labels.annotation}" hidden>
    <textarea rows="1" required aria-label="${labels.comment}" placeholder="${labels.placeholder}"></textarea>
    <button type="button" data-cancel aria-label="${labels.cancel}" title="${labels.cancel}">
      <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 6l12 12M6 18L18 6"/></svg>
    </button>
    <button type="submit" aria-label="${labels.save}" title="${labels.save}" disabled>
      <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 20V4m-7 7 7-7 7 7"/></svg>
    </button>
  </form><div class="hint"></div>`;
  // A root overlay is inert behind showModal(), regardless of z-index. Attach to
  // the hit-tested top modal and lift the shield out of its clip/transform.
  const modal = document.elementFromPoint(innerWidth / 2, innerHeight / 2)?.closest?.('dialog:modal')
    ?? document.activeElement?.closest?.('dialog:modal');
  (modal ?? document.documentElement).append(host);
  if (typeof host.showPopover === 'function') {
    host.popover = 'manual'; host.showPopover();
  }
  const box = root.querySelector('.box'), editor = root.querySelector('.editor'), input = root.querySelector('textarea');
  const hint = root.querySelector('.hint'), save = root.querySelector('button[type=submit]');
  let composing = false;
  const events = new AbortController();
  let selected = null, origin = null, pending = null, dragging = false, editingId = null, pointerId = null;
  modal?.addEventListener('close', () => dispose(), { once: true, signal: events.signal });
  const dragThreshold = 8;
  const state = { reviewId, active: true, pending: null, dispose, acknowledge, applyPalette };
  window.__achbitReview = state;
  function dispose(reason) {
    endGesture(); events.abort(); host.remove(); state.active = false;
    state.exitReason = reason === 'escape' ? 'escape' : null;
  }
  function updateHint() { hint.textContent = labels.hint; }
  function endGesture() {
    origin = null; dragging = false;
    if (pointerId !== null && shield.hasPointerCapture(pointerId)) shield.releasePointerCapture(pointerId);
    pointerId = null;
  }
  function cancel() {
    endGesture();
    editor.hidden = true; box.hidden = true; hint.hidden = false;
    selected = null; editingId = null; input.value = ''; composing = false;
  }
  function acknowledge(id) {
    if (pending?.id !== id) return;
    pending = null; state.pending = null; cancel();
  }
  function paint(rect) {
    box.hidden = false;
    box.style.setProperty('--pin-x', (rect.x - 8) + 'px');
    box.style.setProperty('--pin-y', (rect.y - 9) + 'px');
    box.style.borderColor = dragging ? 'var(--accent)' : '';
    Object.assign(box.style, { left: `${rect.x}px`, top: `${rect.y}px`, width: `${rect.width}px`, height: `${rect.height}px` });
  }
  function selector(element) {
    const parts = [];
    for (let node = element; node?.nodeType === 1; node = node.parentElement) {
      if (node.id) { parts.unshift('#' + CSS.escape(node.id)); break; }
      let part = node.localName;
      const siblings = [...(node.parentElement?.children ?? [])].filter(other => other.localName === node.localName);
      if (siblings.length > 1) part += `:nth-of-type(${siblings.indexOf(node) + 1})`;
      parts.unshift(part);
    }
    return parts.join(' > ');
  }
  function elementTarget(element) {
    if (!element) return null;
    const rect = element.getBoundingClientRect();
    const x = Math.max(0, rect.x), y = Math.max(0, rect.y);
    return { mode: 'element', rect: { x, y, width: Math.max(0, Math.min(innerWidth, rect.right) - x), height: Math.max(0, Math.min(innerHeight, rect.bottom) - y) }, selector: selector(element),
      text: (element.innerText?.trim() || element.getAttribute('aria-label') || '').trim().slice(0, 1600), tag: element.localName };
  }
  function targetAt(x, y) {
    host.style.visibility = 'hidden';
    try {
      const hit = document.elementFromPoint(x, y);
      const control = hit?.closest('button, a[href], summary, label, [role="button"], [role="tab"], [role="menuitem"]');
      return elementTarget(control ?? hit);
    }
    finally { host.style.visibility = ''; }
  }
  function region(x, y) {
    const endX = Math.max(0, Math.min(innerWidth, x)), endY = Math.max(0, Math.min(innerHeight, y));
    return { mode: 'region', rect: { x: Math.min(origin.x, endX), y: Math.min(origin.y, endY), width: Math.abs(endX - origin.x), height: Math.abs(endY - origin.y) }, selector: null, text: '', tag: null };
  }
  function positionEditor() {
    if (!selected || editor.hidden) return;
    const r = selected.rect, w = editor.offsetWidth, h = editor.offsetHeight, margin = 8, gap = 12;
    const clamp = (v, max) => Math.max(margin, Math.min(v, Math.max(margin, max)));
    const x = clamp(r.x + r.width - w, innerWidth - w - margin), y = clamp(r.y, innerHeight - h - margin);
    const candidates = [{ x, y: r.y + r.height + gap }, { x, y: r.y - h - gap }, { x: r.x + r.width + gap, y }, { x: r.x - w - gap, y }];
    const overlap = p => Math.max(0, Math.min(p.x+w,r.x+r.width)-Math.max(p.x,r.x)) * Math.max(0,Math.min(p.y+h,r.y+r.height)-Math.max(p.y,r.y));
    const chosen = candidates.find(p => p.x >= margin && p.y >= margin && p.x+w <= innerWidth-margin && p.y+h <= innerHeight-margin)
      ?? candidates.map(p => ({ x: clamp(p.x,innerWidth-w-margin), y: clamp(p.y,innerHeight-h-margin) })).sort((a,b) => overlap(a)-overlap(b))[0];
    Object.assign(editor.style, { left: `${chosen.x}px`, top: `${chosen.y}px` });
  }
  function openEditor() {
    if (!selected || selected.rect.width < 2 || selected.rect.height < 2) return;
    editor.hidden = false;
    fitEditor();
    input.focus({ preventScroll: true });
  }
  function fitEditor() {
    save.disabled = !input.value.trim();
    // Measure wrapped lines at the actual pane width. CSS caps tall drafts.
    input.style.height = '30px';
    input.style.height = input.scrollHeight + 'px';
    positionEditor();
  }
  function inComposition(event) {
    return composing || event.isComposing || event.keyCode === 229;
  }
  input.addEventListener('input', fitEditor);
  input.addEventListener('compositionstart', () => { composing = true; });
  input.addEventListener('compositionend', () => { composing = false; });
  input.addEventListener('keydown', event => {
    if (event.key !== 'Enter' || inComposition(event) || !(event.metaKey || event.ctrlKey)) return;
    event.preventDefault();
    if (!save.disabled && !event.repeat) editor.requestSubmit();
  });
  editor.addEventListener('keydown', event => event.stopPropagation());
  const shield = document.createElement('div');
  shield.style.cssText = 'position:fixed;inset:0;pointer-events:auto;cursor:crosshair;touch-action:none;user-select:none';
  root.prepend(shield);
  function clearHover() {
    if (origin || !editor.hidden || pending) return;
    selected = null;
    box.hidden = true;
  }
  shield.addEventListener('pointerleave', clearHover);
  shield.addEventListener('pointermove', event => {
    if (!editor.hidden || pending) return;
    if (origin) {
      if (event.pointerId !== pointerId) return;
      // A deliberate drag starts immediately. Holding first still works, but
      // early movement cannot cancel selection or turn it into another click.
      if (Math.hypot(event.clientX-origin.x,event.clientY-origin.y) >= dragThreshold) dragging = true;
      selected = dragging ? region(event.clientX,event.clientY) : targetAt(origin.x,origin.y);
    } else selected = targetAt(event.clientX,event.clientY);
    if (selected) paint(selected.rect); else box.hidden = true;
  });
  shield.addEventListener('pointerdown', event => {
    if (event.button !== 0 || event.isPrimary === false || origin || !editor.hidden || pending) return;
    event.preventDefault(); event.stopPropagation(); document.getSelection()?.removeAllRanges();
    pointerId = event.pointerId; shield.setPointerCapture(pointerId); origin = { x: event.clientX, y: event.clientY }; dragging = false;
    selected = targetAt(event.clientX,event.clientY);
    if (selected) paint(selected.rect); else box.hidden = true;
  });
  shield.addEventListener('pointerup', event => {
    if (event.pointerId !== pointerId || !shield.hasPointerCapture(event.pointerId)) return;
    event.preventDefault(); event.stopPropagation();
    if (origin && dragging) {
      const candidate = region(event.clientX,event.clientY);
      // A hold, small jitter or a degenerate line must still yield an editable
      // target rather than silently leaving an invisible zero-area selection.
      selected = candidate.rect.width >= 2 && candidate.rect.height >= 2 ? candidate : targetAt(origin.x,origin.y);
    }
    endGesture();
    if (selected) { paint(selected.rect); openEditor(); }
  });
  shield.addEventListener('pointercancel', event => { if (event.pointerId === pointerId) cancel(); });
  shield.addEventListener('contextmenu', event => event.preventDefault());
  shield.addEventListener('lostpointercapture', event => { if (event.pointerId === pointerId && origin) cancel(); });
  shield.addEventListener('wheel', event => event.preventDefault(), { passive: false });
  root.querySelector('[data-cancel]').addEventListener('click', cancel);
  function newAnnotationId() {
    if (typeof crypto.randomUUID === 'function') return crypto.randomUUID();
    // This script runs in the inspected page. HTTP development servers can
    // still supply random bytes even when secure-context APIs are absent.
    const bytes = crypto.getRandomValues(new Uint8Array(16));
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    const hex = Array.from(bytes, value => value.toString(16).padStart(2, '0')).join('');
    return [hex.slice(0, 8), hex.slice(8, 12), hex.slice(12, 16), hex.slice(16, 20), hex.slice(20)].join('-');
  }
  editor.addEventListener('submit', event => {
    event.preventDefault();
    if (pending || editor.hidden || !selected || composing || !input.value.trim()) return;
    pending = { id: editingId ?? newAnnotationId(), ...selected, url: location.href, title: document.title,
      viewport: { width: innerWidth, height: innerHeight, scrollX, scrollY }, comment: input.value.trim() };
    state.pending = pending; editor.hidden = true; hint.hidden = true;
  });
  document.addEventListener('keydown', event => {
    if (inComposition(event)) return;
    if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); dispose('escape'); }
    else if (!event.composedPath().includes(host)) { event.preventDefault(); event.stopPropagation(); }
  }, { capture: true, signal: events.signal });
  window.addEventListener('resize', () => {
    if (pending) return;
    endGesture();
    if (selected?.selector) {
      selected = elementTarget(document.querySelector(selected.selector));
      if (selected && selected.rect.width >= 2 && selected.rect.height >= 2) {
        paint(selected.rect);
        if (!editor.hidden) fitEditor();
        return;
      }
    }
    // Toolbar/layout changes can resize a native child view immediately after
    // entering annotation mode. Re-select geometry, never end the interaction.
    selected = null; box.hidden = true; editor.hidden = true;
    composing = false;
    updateHint();
  }, { signal: events.signal });
  window.addEventListener('blur', () => { if (origin) cancel(); else clearHover(); }, { signal: events.signal });
  window.addEventListener('pagehide', dispose, { signal: events.signal });
  updateHint();
  if (annotation) {
    try {
      if (annotation.url !== location.href) throw new Error(labels.pageChanged);
      if (annotation.mode === 'element') selected = elementTarget(document.querySelector(annotation.selector));
      else {
        const v = annotation.viewport;
        if (v.width !== innerWidth || v.height !== innerHeight || v.scrollX !== scrollX || v.scrollY !== scrollY)
          throw new Error(labels.viewportChanged);
        selected = { mode: 'region', rect: annotation.rect, selector: null, text: annotation.text, tag: null };
      }
      if (!selected || selected.rect.width < 2 || selected.rect.height < 2) throw new Error(labels.notVisible);
      editingId = annotation.id; input.value = annotation.comment; paint(selected.rect); openEditor();
    } catch (error) { dispose(); throw error; }
  }
  return { active: true };
})
