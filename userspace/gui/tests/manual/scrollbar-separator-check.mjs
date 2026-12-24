import assert from 'node:assert/strict';

// Run against a mounted workbench (also usable by a packaged WebView driver).
// Neither action is simulated with scrollTop assignment or JS pointer events.
export async function checkScrollbarSeparator({ cmd, evaluate, frame, record }, {
  scroller = '#achbit-navigation-content', separator = '.achbit-gui-navigation-resize', name = 'navigation-scrollbar-owner',
} = {}) {
  const state = () => evaluate(`(() => {
    const s = document.querySelector(${JSON.stringify(scroller)}), h = document.querySelector(${JSON.stringify(separator)});
    const r = s.getBoundingClientRect(), d = h.getBoundingClientRect();
    const gutter = s.offsetWidth - s.clientWidth - (parseFloat(getComputedStyle(s).borderLeftWidth) || 0) - (parseFloat(getComputedStyle(s).borderRightWidth) || 0);
    const x = r.right - Math.max(2, gutter / 2), y = r.top + (s.scrollTop + s.clientHeight / 2) * s.clientHeight / s.scrollHeight;
    return { x, y, hx: d.left + d.width / 2, gutter, edge: r.right, divider: d.left, scroll: s.scrollTop,
      range: s.scrollHeight - s.clientHeight, width: Number(h.getAttribute('aria-valuenow')),
      resizing: document.body.classList.contains('pane-resizing'), hitSeparator: h.contains(document.elementFromPoint(x, y)) };
  })()`);
  const mouse = (type, x, y, held = false) => cmd('Input.dispatchMouseEvent', { type, x, y,
    buttons: held ? 1 : 0, button: held || type === 'mouseReleased' ? 'left' : 'none', ...(type === 'mouseMoved' ? {} : { clickCount: 1 }) });
  const before = await state(); assert.ok(before.range > 150, 'the actual pane must overflow');
  const dy = before.scroll > before.range / 2 ? -48 : 48;
  // Start ON the thumb, not next to it. Hold through idle and cross the seam while dragging.
  await mouse('mouseMoved', before.x, before.y); await mouse('mousePressed', before.x, before.y, true);
  let held;
  try {
    await mouse('mouseMoved', before.x, before.y + dy, true); await frame();
    await mouse('mouseMoved', before.hx + 12, before.y + dy * 1.5, true); await frame();
    await new Promise(resolve => setTimeout(resolve, 1550)); held = await state();
  } finally { await mouse('mouseReleased', before.hx + 12, before.y + dy * 1.5); await frame(); }
  const drag = await state();
  // Conversely, a press in the separator may cross back over the thumb without scrolling.
  const dx = drag.width >= 350 ? -32 : 32;
  await mouse('mouseMoved', drag.hx, drag.y); await mouse('mousePressed', drag.hx, drag.y, true);
  let ownsResize;
  try { await frame(); ownsResize = (await state()).resizing; await mouse('mouseMoved', drag.hx + dx, drag.y + 20, true); await frame(); }
  finally { await mouse('mouseReleased', drag.hx + dx, drag.y + 20); await frame(); }
  const resized = await state();
  const evidence = { before, held, drag, resized, ownsResize };
  const pass = before.edge <= before.divider + .5 && !before.hitSeparator && !held.resizing && !drag.resizing && drag.width === before.width
    && Math.abs(drag.scroll - before.scroll) > 10 && ownsResize && resized.width !== drag.width && !resized.resizing && resized.scroll === drag.scroll;
  await record(name, evidence, pass);
  assert.ok(pass, name + ': the starting control must own the whole drag');
}

export async function checkWorkbenchScrollbarOwners(controls) {
  const { cmd, navigate, until, frame, click, evaluate } = controls;
  await cmd('Emulation.setDeviceMetricsOverride', { width: 1440, height: 850, deviceScaleFactor: 1, mobile: false });
  await navigate('send-echo', { scene: 'navigation' });
  await until("document.querySelector('#achbit-navigation-content')?.scrollHeight > document.querySelector('#achbit-navigation-content')?.clientHeight + 150");
  await checkScrollbarSeparator(controls);
  // The directory truncates its rows, so vertical scrolling must not paint a bottom bar.
  const horizontal = await evaluate(`(() => {
    const s = document.querySelector('#achbit-navigation-content');
    return { overflowX: getComputedStyle(s).overflowX, bar: s.offsetHeight - s.clientHeight,
      clipped: s.scrollWidth - s.clientWidth, gutter: s.offsetWidth - s.clientWidth };
  })()`);
  const horizontalPass = horizontal.overflowX === 'hidden' && horizontal.bar === 0 && horizontal.gutter > 0;
  await controls.record('navigation-horizontal-scrollbar', horizontal, horizontalPass);
  assert.ok(horizontalPass, 'the navigation directory must draw only its vertical scrollbar');
  const divider = "document.querySelector('.achbit-gui-navigation-resize')";
  const seam = await evaluate(`(() => {
    const handle = ${divider}, list = document.querySelector('#achbit-navigation-content');
    const pane = handle.parentElement.getBoundingClientRect(), grip = handle.getBoundingClientRect();
    const bounds = list.getBoundingClientRect();
    const y = bounds.top + bounds.height / 2;
    return { gap: pane.right - bounds.right, grip: grip.width,
      lastColumn: list.contains(document.elementFromPoint(Math.round(bounds.right) - 1, y)),
      firstColumn: handle.contains(document.elementFromPoint(Math.round(grip.left), y)),
      lineInset: parseFloat(getComputedStyle(handle, '::before').right), edge: pane.right - grip.right };
  })()`);
  const adjacent = seam.grip > 0 && seam.gap <= 6.5 && Math.abs(seam.gap - seam.grip) < .5
    && seam.lineInset === 0 && seam.edge === 0 && seam.lastColumn && seam.firstColumn;
  await controls.record('navigation-edge-alignment', seam, adjacent);
  assert.ok(adjacent, 'the desktop grip separates the scrollbar from a line on the pane seam');
  const width = () => evaluate(`Number(${divider}.getAttribute('aria-valuenow'))`);
  const beforeKeys = await width(); await evaluate(`${divider}.focus()`);
  await controls.key('ArrowLeft'); assert.ok(await width() < beforeKeys, 'keyboard still resizes the focused separator');
  await controls.key('ArrowRight'); assert.equal(await width(), beforeKeys);
  await navigate('reader-workbench'); await until("document.querySelector('.reader-tab--active')");
  if (!await evaluate("!!document.querySelector('.reader-tree-panel:not([hidden]) .reader-tree-resize')")) await click('[data-ui-action="reader.controls.toggle-tree"]');
  await until("document.querySelector('.reader-tree-resize')"); await frame();
  const layout = await evaluate(`(() => { const rect = s => document.querySelector(s).getBoundingClientRect();
    const chat = rect('.local-agent__viewport'), split = rect('.reader-resize'), reader = rect('.local-agent__reader'),
      pages = rect('.reader-panes'), tree = rect('.reader-tree-resize'), list = rect('.resource-tree');
    return { split: [chat.right, split.left, split.right, reader.left], tree: [pages.right, tree.left, tree.right, list.left] };
  })()`);
  for (const [label, [left, start, end, right]] of Object.entries(layout)) {
    const pass = end > start && start >= left - .5 && end <= right + .5;
    await controls.record('disjoint-reader-' + label, [left, start, end, right], pass);
    assert.ok(pass, label + ' must not overlap either neighboring pane');
  }
}
