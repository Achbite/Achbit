import { test } from 'node:test';
import assert from 'node:assert/strict';
import { AchbitMarkAddon } from './fixtures/achbit-mark-addon.mjs';

function host(cli = false) {
  const ink = 'rgb(219, 180, 156)';
  const span = (textContent, backgroundColor = '') => ({
    textContent, style: { color: ink, backgroundColor, background: '', boxShadow: '' },
  });
  const upper = span('▄̲▀▀▄̲ ▄̲▀▀▀');
  const corner = span('▄̲', ink);
  const rows = [
    { children: [span(' '), upper, span(cli ? '   ' : '  '), span(cli ? 'Achbit CLI' : 'model')] },
    { children: [span(' '), span('█', ink), span('▀▀'), span('█', ink), span(' '), corner, span('▄▄▄'), span('  '), span('Achbit')] },
  ];
  if (cli) rows.unshift({ children: [] });
  const view = { devicePixelRatio: 2 };
  const terminal = {
    options: { fontFamily: 'Menlo, monospace', fontSize: 18, lineHeight: 1.23 },
    buffer: { active: { type: cli ? 'normal' : 'alternate', viewportY: 0 } },
    element: {
      ownerDocument: { defaultView: view },
      querySelector: selector => selector === '.xterm-rows' ? { children: rows } : null,
    },
    onRender(handler) {
      this.draw = () => handler({ start: 0, end: 29 });
      return { dispose: () => { this.draw = undefined; } };
    },
  };
  return { terminal, view, rows, upper, corner };
}

test('the optional DOM renderer only joins the brand and restores its styles on unload', () => {
  for (const cli of [true, false]) {
    const { terminal, rows, upper, corner } = host(cli);
    const before = structuredClone(rows);
    const addon = new AchbitMarkAddon();
    addon.activate(terminal);
    terminal.draw();
    assert.ok(upper.style.background);
    assert.ok(corner.style.boxShadow);
    terminal.draw();
    addon.dispose();
    assert.deepEqual(rows, before);
    assert.equal(terminal.draw, undefined);
  }
});

test('unrelated content, different metrics, and missing DOM rows stay untouched', () => {
  for (const change of [
    t => { t.options.fontSize = 14; },
    t => { t.options.lineHeight = 1; },
    t => { t.options.fontFamily = 'Other, Menlo'; },
    t => { t.element.ownerDocument.defaultView.devicePixelRatio = 1.5; },
    t => { t.element.querySelector = () => null; },
    (_, rows) => { rows[1].children[8].textContent = 'User content'; },
    (_, rows) => { rows[1].children[5].style.backgroundColor = ''; },
  ]) {
    const { terminal, rows } = host();
    change(terminal, rows);
    const before = structuredClone(rows);
    const addon = new AchbitMarkAddon();
    addon.activate(terminal);
    terminal.draw();
    assert.deepEqual(rows, before);
    addon.dispose();
  }
});

test('leaving the target display or replacing only one row removes both adjustments', () => {
  const { terminal, rows, upper, corner, view } = host();
  const addon = new AchbitMarkAddon();
  addon.activate(terminal);
  view.devicePixelRatio = 1.5;
  terminal.draw();
  assert.equal(upper.style.background, '');
  view.devicePixelRatio = 2;
  terminal.draw();
  assert.ok(upper.style.background);
  rows[0].children = [];
  terminal.draw();
  assert.equal(corner.style.boxShadow, '');
  addon.dispose();
});

test('a DOM-only redraw replaces the affected spans without leaving a stale join', () => {
  const { terminal, view, rows, upper, corner } = host();
  const watched = new Set();
  let redraw;
  view.MutationObserver = class {
    constructor(callback) { redraw = callback; }
    observe(row) { watched.add(row); }
    disconnect() { watched.clear(); }
  };
  const addon = new AchbitMarkAddon();
  addon.activate(terminal);
  assert.deepEqual([...watched], rows);
  const replacement = { ...upper, style: { ...upper.style, background: '' } };
  rows[0].children[1] = replacement;
  redraw();
  assert.ok(replacement.style.background);
  assert.equal(upper.style.background, '');
  assert.ok(corner.style.boxShadow);
  addon.dispose();
  assert.equal(watched.size, 0);
  assert.equal(replacement.style.background, '');
});

test('activation preserves the dispose hook installed by the xterm addon manager', () => {
  const { terminal, upper, corner } = host();
  const addon = new AchbitMarkAddon();
  const dispose = addon.dispose.bind(addon);
  let registered = true;
  addon.dispose = () => {
    if (registered) dispose();
    registered = false;
  };
  addon.activate(terminal);
  assert.ok(registered);
  addon.dispose();
  assert.equal(upper.style.background, '');
  assert.equal(corner.style.boxShadow, '');
  assert.equal(terminal.draw, undefined);
});
