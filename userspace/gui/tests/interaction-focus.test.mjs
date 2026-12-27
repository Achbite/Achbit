import test from 'node:test';
import assert from 'node:assert/strict';
import { createElement } from 'react';
import { fileURLToPath } from 'node:url';
import { createServer } from 'vite';
import { renderToStaticMarkup } from 'react-dom/server';
import { findReactElement, loadGuiModule } from './gui-projection-contract.mjs';

function documentFixture(t) {
  const saved = Object.fromEntries(['document', 'Element', 'HTMLElement'].map(key => [key, globalThis[key]]));
  const listeners = new Map();
  const frames = new Map();
  let nextFrame = 0;
  const document = {
    activeElement: null, body: null,
    defaultView: {
      requestAnimationFrame(callback) { const id = ++nextFrame; frames.set(id, callback); return id; },
      cancelAnimationFrame(id) { frames.delete(id); },
    },
    addEventListener(type, listener, capture) { listeners.set(type, { listener, capture }); },
    removeEventListener(type, listener, capture) {
      if (listeners.get(type)?.listener === listener && listeners.get(type)?.capture === capture) listeners.delete(type);
    },
  };
  class Element {
    isConnected = true;
    disabled = false;
    attributes = new Map();
    children = [];
    constructor(tagName = 'div') { this.ownerDocument = document; this.tagName = tagName; }
    focus() { document.activeElement = this; }
    blur() { document.activeElement = document.body; }
    closest() { return this; }
    contains(other) { return other === this || this.children.includes(other); }
    matches(selector) {
      if (selector === ':disabled') return this.disabled;
      const type = this.attributes.get('type');
      return selector.split(',').some(part => part.trim() === this.tagName || (type && part.trim() === `[type="${type}"]`));
    }
    querySelector() { return null; }
    hasAttribute(key) { return this.attributes.has(key); }
    setAttribute(key, value) { this.attributes.set(key, value); }
    removeAttribute(key) { this.attributes.delete(key); }
    scrollIntoView() { this.revealed = true; }
  }
  document.body = new Element(); document.activeElement = document.body;
  Object.assign(globalThis, { document, Element, HTMLElement: Element });
  t.after(() => Object.assign(globalThis, saved));
  return { document, listeners, frames, element: tag => new Element(tag), flushFrames() {
    const pending = [...frames.values()]; frames.clear(); pending.forEach(callback => callback());
  } };
}

test('settings share pointer/keyboard return rules and do not steal another control focus', async t => {
  const { createInteractionFocus } = await loadGuiModule(t, '/src/components/shared/interactionFocus.ts');
  const { document, element } = documentFixture(t);
  const row = element(), trigger = element(), other = element();
  const interaction = createInteractionFocus();
  row.focus(); // Safari may leave the row focused when a mouse activates its button.
  interaction.pointerDown(trigger);
  const origin = interaction.capture();
  interaction.restore(origin);
  assert.equal(document.activeElement, document.body);
  trigger.focus(); // Native dialog.close() may restore its opener before our cleanup.
  interaction.keyDown('Escape');
  assert.equal(interaction.keyboard, false, 'Escape alone must not turn a pointer interaction into keyboard navigation');
  interaction.restore(origin);
  assert.equal(document.activeElement, document.body);
  interaction.keyDown('Tab');
  interaction.restore(origin);
  assert.equal(document.activeElement, trigger);
  other.focus();
  interaction.restore(origin);
  assert.equal(document.activeElement, other);
});

test('keyboard navigation retains return focus, while a subsequent pointer interaction ends it', async t => {
  const { createInteractionFocus } = await loadGuiModule(t, '/src/components/shared/interactionFocus.ts');
  const { document, element } = documentFixture(t);
  for (const key of ['Tab', 'Enter', ' ', 'ArrowDown', 'ArrowRight']) {
    const interaction = createInteractionFocus();
    const trigger = element();
    interaction.pointerDown(trigger);
    trigger.focus();
    const origin = interaction.capture();
    interaction.keyDown(key);
    document.body.focus();
    interaction.keyDown('Escape');
    interaction.restore(origin);
    assert.equal(document.activeElement, trigger, key);
    interaction.pointerDown(trigger);
    interaction.keyDown('Escape');
    interaction.restore(origin);
    assert.equal(document.activeElement, document.body, key);
  }
});

test('return focus ignores removed or disabled openers and does not steal a newer focus', async t => {
  const { createInteractionFocus } = await loadGuiModule(t, '/src/components/shared/interactionFocus.ts');
  const { document, element } = documentFixture(t);
  const interaction = createInteractionFocus();
  const trigger = element(), other = element();
  trigger.focus();
  const origin = interaction.capture();
  document.body.focus();
  trigger.disabled = true;
  interaction.restore(origin);
  assert.equal(document.activeElement, document.body);
  trigger.disabled = false;
  trigger.isConnected = false;
  interaction.restore(origin);
  assert.equal(document.activeElement, document.body);
  trigger.isConnected = true;
  other.focus();
  interaction.restore(origin);
  assert.equal(document.activeElement, other);
});

test('document capture shares the modality with body and portal controls and removes its listeners', async t => {
  const { createInteractionFocus, installInteractionFocus } = await loadGuiModule(t, '/src/components/shared/interactionFocus.ts');
  const { document, element, listeners } = documentFixture(t);
  const interaction = createInteractionFocus();
  const stop = installInteractionFocus(document, interaction);
  t.after(stop);
  const trigger = element(), portalButton = element();
  assert.equal(listeners.get('pointerdown').capture, true);
  assert.equal(listeners.get('keydown').capture, true);
  listeners.get('pointerdown').listener({ target: trigger });
  const origin = interaction.capture();
  trigger.focus();
  listeners.get('keydown').listener({ key: 'Escape', target: document.body });
  interaction.restore(origin);
  assert.equal(document.activeElement, document.body);
  listeners.get('keydown').listener({ key: 'Tab', target: portalButton });
  interaction.restore(origin);
  assert.equal(document.activeElement, trigger);
  listeners.get('pointerdown').listener({ target: portalButton });
  listeners.get('keydown').listener({ key: 'Escape', target: portalButton });
  assert.equal(interaction.keyboard, false);
  stop();
  assert.equal(listeners.size, 0);
});

test('automatic focus, pointer editing and Escape stay quiet until keyboard navigation', async t => {
  const { createInteractionFocus, installInteractionFocus } = await loadGuiModule(t, '/src/components/shared/interactionFocus.ts');
  const { document, listeners, element } = documentFixture(t);
  const stop = installInteractionFocus(document, createInteractionFocus());
  const quiet = () => document.body.attributes.has('data-quiet-focus');
  const key = (key, isComposing = false) => listeners.get('keydown').listener({ key, isComposing });
  const field = element('input'); field.focus();
  assert.ok(quiet());
  for (const k of ['a', ' ', 'ArrowLeft', 'Enter', 'Escape']) { key(k); assert.ok(quiet()); }
  key('Tab', true); assert.ok(quiet());
  key('Tab'); assert.equal(quiet(), false);
  listeners.get('pointerdown').listener({ target: field });
  assert.ok(quiet()); assert.equal(document.activeElement, field);
  element('button').focus(); key('ArrowDown'); assert.equal(quiet(), false);
  listeners.get('pointerdown').listener({ target: field });
  stop(); assert.equal(quiet(), false);
});

test('the first handled editor arrow reveals the result, not a caret move or a later pointer target', async t => {
  const { createInteractionFocus, installInteractionFocus } = await loadGuiModule(t, '/src/components/shared/interactionFocus.ts');
  const { document, element, listeners, flushFrames } = documentFixture(t);
  const stop = installInteractionFocus(document, createInteractionFocus());
  t.after(stop);
  const quiet = () => document.body.hasAttribute('data-quiet-focus');
  const search = element('input'), result = element('button'), other = element('input');
  search.setAttribute('type', 'search');
  const rich = element(); rich.isContentEditable = true;
  const pointer = target => { listeners.get('pointerdown').listener({ target }); target.focus(); };
  const arrow = (options = {}) => {
    const event = { key: 'ArrowDown', target: document.activeElement, defaultPrevented: false, ...options };
    listeners.get('keydown').listener(event);
    // The dialog handles the key after document capture, without bubbling it back out.
    event.defaultPrevented = true;
  };
  for (const editor of [search, element('textarea'), rich]) {
    pointer(editor); arrow(); flushFrames();
    assert.ok(quiet(), 'an arrow inside an editor does not request a ring');
    assert.equal(document.activeElement, editor);
  }
  for (const composition of [{ isComposing: true }, { keyCode: 229 }]) {
    pointer(search); arrow(composition); result.focus(); flushFrames();
    assert.ok(quiet(), 'IME keys must not promote a focus change to navigation');
  }
  pointer(search); listeners.get('keydown').listener({ key: 'ArrowLeft', target: search });
  other.focus(); flushFrames();
  assert.ok(quiet(), 'an unhandled editing key must not highlight a later autofocus');
  assert.equal(document.activeElement, other);
  pointer(search); arrow(); search.blur(); flushFrames();
  assert.ok(quiet(), 'losing focus to the document is not result navigation');
  pointer(search); arrow(); result.focus(); pointer(other); flushFrames();
  assert.equal(document.activeElement, other);
  assert.ok(quiet(), 'a new pointer interaction supersedes the earlier key');
  pointer(search); arrow(); result.focus(); flushFrames();
  assert.equal(document.activeElement, result);
  assert.equal(quiet(), false, 'one ArrowDown is enough');
});

test('keyboard adjustment of a pointer-focused radio, slider or checkbox is not text editing', async t => {
  const { createInteractionFocus, installInteractionFocus } = await loadGuiModule(t, '/src/components/shared/interactionFocus.ts');
  const { document, element, listeners } = documentFixture(t);
  t.after(installInteractionFocus(document, createInteractionFocus()));
  for (const [type, key] of [['radio', 'ArrowRight'], ['range', 'ArrowLeft'], ['range', 'End'], ['checkbox', ' ']]) {
    const input = element('input'); input.setAttribute('type', type);
    listeners.get('pointerdown').listener({ target: input }); input.focus();
    assert.ok(document.body.hasAttribute('data-quiet-focus'));
    listeners.get('keydown').listener({ target: input, key });
    assert.equal(document.body.hasAttribute('data-quiet-focus'), false, `${type}: ${key}`);
    assert.equal(document.activeElement, input);
  }
});

test('closing a menu returns only its own focus and respects pointer versus keyboard dismissal', async t => {
  const { createInteractionFocus, returnFocusTo } = await loadGuiModule(t, '/src/components/shared/interactionFocus.ts');
  const { document, element } = documentFixture(t);
  const interaction = createInteractionFocus();
  const trigger = element(), menu = element(), option = element(), other = element();
  menu.children.push(option);
  interaction.pointerDown(trigger);
  option.focus();
  interaction.keyDown('Escape');
  returnFocusTo(trigger, interaction, menu);
  assert.equal(document.activeElement, document.body);
  interaction.keyDown('ArrowDown');
  option.focus();
  interaction.keyDown('Escape');
  returnFocusTo(trigger, interaction, menu);
  assert.equal(document.activeElement, trigger);
  other.focus();
  returnFocusTo(trigger, interaction, menu);
  assert.equal(document.activeElement, other);
  interaction.pointerDown(other);
  returnFocusTo(trigger, interaction, menu);
  assert.equal(document.activeElement, other);
});

test('Escape releases a pointer-focused action after dismissal without disturbing editing or keyboard focus', async t => {
  const { createInteractionFocus, installInteractionFocus } = await loadGuiModule(t, '/src/components/shared/interactionFocus.ts');
  const { document, element, listeners, frames, flushFrames } = documentFixture(t);
  const interaction = createInteractionFocus();
  const stop = installInteractionFocus(document, interaction);
  t.after(stop);
  const pointer = target => { listeners.get('pointerdown').listener({ target }); target.focus(); };
  const key = key => listeners.get('keydown').listener({ key, target: document.activeElement });
  const trigger = element('button'), other = element('button');
  pointer(trigger);
  key('Escape');
  assert.equal(document.activeElement, trigger, 'let the focused control handle dismissal first');
  flushFrames();
  assert.equal(document.activeElement, document.body, 'a surviving pointer trigger must not stay highlighted');

  for (const tag of ['input', 'textarea', 'select']) {
    const editor = element(tag);
    pointer(editor); key('Escape'); flushFrames();
    assert.equal(document.activeElement, editor, tag);
  }
  pointer(trigger); key('Tab'); key('Escape'); flushFrames();
  assert.equal(document.activeElement, trigger, 'keyboard focus remains available');
  pointer(trigger); key('Escape'); key('ArrowDown'); flushFrames();
  assert.equal(document.activeElement, trigger, 'new keyboard navigation cancels pointer cleanup');
  pointer(trigger); key('Escape'); other.focus(); flushFrames();
  assert.equal(document.activeElement, other, 'do not blur a newer focus');
  pointer(trigger); key('Escape'); pointer(trigger); flushFrames();
  assert.equal(document.activeElement, trigger, 'do not blur a new pointer interaction');
  pointer(trigger); key('Escape');
  assert.equal(frames.size, 1);
  stop();
  assert.equal(frames.size, 0, 'dispose cancels pending cleanup');
});

test('outside pointer releases only a surviving action focus after native handling', async t => {
  const { createInteractionFocus, installInteractionFocus } = await loadGuiModule(t, '/src/components/shared/interactionFocus.ts');
  const { document, element, listeners, frames, flushFrames } = documentFixture(t);
  const interaction = createInteractionFocus();
  const stop = installInteractionFocus(document, interaction); t.after(stop);
  const action = element('button'), blank = element(), other = element('button'), child = element('svg');
  action.children.push(child);
  const pointer = target => listeners.get('pointerdown').listener({ target });
  action.focus(); pointer(blank);
  assert.equal(document.activeElement, action, 'allow pointer defaults to transfer focus first');
  flushFrames(); assert.equal(document.activeElement, document.body, 'blank-space selection protection must not pin action focus');
  action.focus(); pointer(child); flushFrames(); assert.equal(document.activeElement, action, 'the same action and its SVG are not outside');
  action.focus(); pointer(other); other.focus(); flushFrames(); assert.equal(document.activeElement, other, 'keep the newly reached control');
  action.focus(); pointer(blank); listeners.get('keydown').listener({ key: 'Tab' }); flushFrames();
  assert.equal(document.activeElement, action, 'new keyboard navigation supersedes pointer cleanup');
  for (const tag of ['input', 'textarea', 'select']) {
    const editor = element(tag); editor.focus(); pointer(blank); flushFrames(); assert.equal(document.activeElement, editor, tag);
  }
  action.focus(); pointer(blank); pointer(action); flushFrames(); assert.equal(document.activeElement, action);
  action.focus(); pointer(blank); assert.equal(frames.size, 1); stop(); assert.equal(frames.size, 0);
});

test('search reveal is cleared on the next interaction and moves focus only for keyboard navigation', async t => {
  const { createInteractionFocus } = await loadGuiModule(t, '/src/components/shared/interactionFocus.ts');
  const { document, element } = documentFixture(t);
  const search = element(), row = element();
  search.focus();
  const interaction = createInteractionFocus();
  interaction.pointerDown(search); interaction.reveal(row);
  assert.equal(document.activeElement, search);
  assert.equal(row.revealed, true);
  assert.equal(row.attributes.has('data-settings-revealed'), true);
  interaction.keyDown('Escape');
  assert.equal(row.attributes.has('data-settings-revealed'), false);
  assert.equal(document.activeElement, search);
  assert.equal(interaction.keyboard, false);
  interaction.reveal(row);
  interaction.keyDown('Enter');
  assert.equal(row.attributes.has('data-settings-revealed'), false);
  interaction.reveal(row);
  assert.equal(document.activeElement, row);
  interaction.pointerDown(search);
  assert.equal(row.attributes.has('data-settings-revealed'), false);
});

test('conversation marker follows the newest message at the reading line after layout changes', async t => {
  const { activeConversationAnchor } = await loadGuiModule(t, '/src/components/local-agent/conversationNavigationPosition.ts');
  assert.equal(activeConversationAnchor([], 40), undefined);
  assert.equal(activeConversationAnchor([{ key: 'first', top: 70 }, { key: 'latest', top: 300 }], 40), 'first');
  assert.equal(activeConversationAnchor([{ key: 'first', top: -300 }, { key: 'latest', top: 41 }], 40), 'first');
  assert.equal(activeConversationAnchor([{ key: 'first', top: -301 }, { key: 'latest', top: 40 }], 40), 'latest');
});

test('manual approval focuses only an idle body in the document that owns keyboard focus', async t => {
  const effects = [];
  const effectsKey = Symbol.for('achbit.test.approval-layout-effects');
  const savedEffects = globalThis[effectsKey];
  globalThis[effectsKey] = effects;
  t.after(() => {
    if (savedEffects === undefined) delete globalThis[effectsKey];
    else globalThis[effectsKey] = savedEffects;
  });
  // SSR does not schedule layout effects. Capture only this component's real callbacks.
  const loader = await createServer({
    root: fileURLToPath(new URL('../', import.meta.url)),
    configFile: false, envFile: false, appType: 'custom',
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    optimizeDeps: { noDiscovery: true, include: [] },
    plugins: [{
      name: 'approval-focus-layout-effects',
      enforce: 'pre',
      transform(source, id) {
        if (id.endsWith('/ComposerDecisionPanels.tsx')) return source.replace("from 'react'", "from 'virtual:approval-focus-react'");
      },
      resolveId(source) {
        if (source === 'virtual:approval-focus-react') return '\0approval-focus-react';
      },
      load(id) {
        if (id === '\0approval-focus-react') return `
          export { useRef, useState } from 'react';
          export const useLayoutEffect = effect => globalThis[Symbol.for('achbit.test.approval-layout-effects')].push(effect);
        `;
      },
    }],
  });
  t.after(() => loader.close());
  const { ComposerDecisionPanels } = await loader.ssrLoadModule('/src/components/local-agent/ComposerDecisionPanels.tsx');
  const { document, element } = documentFixture(t);
  const composer = { pendingApproval: { approvalId: 'approval:focus', preview: { summary: 'Native input', effects: [], logicalTargets: [] } },
    projection: { run: { status: 'waiting' } } };
  const input = element('input');
  for (const scenario of [
    { name: 'another WebView or application owns focus', ownsFocus: false, active: document.body, expectedCalls: 0 },
    { name: 'idle foreground document keeps keyboard access', ownsFocus: true, active: document.body, expectedCalls: 1 },
    { name: 'an existing editor keeps focus', ownsFocus: true, active: input, expectedCalls: 0 },
  ]) {
    document.hasFocus = () => scenario.ownsFocus;
    document.activeElement = scenario.active;
    effects.length = 0;
    let tree;
    function Probe() { tree = ComposerDecisionPanels({ language: 'en-US', composer }); return null; }
    renderToStaticMarkup(createElement(Probe));
    const approval = findReactElement(tree, node => node.type === 'section' && node.props.className === 'local-agent__decision');
    const focusCalls = [];
    const panel = element('section');
    panel.focus = options => { focusCalls.push(options); document.activeElement = panel; };
    approval.props.ref.current = panel;
    assert.ok(effects.length, 'run the real component layout effects, which server rendering normally omits');
    for (const effect of effects) effect();
    assert.equal(focusCalls.length, scenario.expectedCalls, scenario.name);
    assert.equal(document.activeElement, scenario.expectedCalls ? panel : scenario.active, scenario.name);
    if (scenario.expectedCalls) assert.deepEqual(focusCalls, [{ preventScroll: true }]);
  }
});

test('pointer-opened panels keep neutral focus while keyboard opening still focuses the intended control', async t => {
  const { createInteractionFocus, focusOpenedPanel } = await loadGuiModule(t, '/src/components/shared/interactionFocus.ts');
  const { document, element } = documentFixture(t);
  const interaction = createInteractionFocus(), trigger = element('button'), panel = element(), current = element('button');
  interaction.pointerDown(trigger);
  focusOpenedPanel(panel, current, interaction);
  assert.equal(panel.attributes.has('data-neutral-focus'), true);
  assert.equal(document.activeElement, panel, 'opening from the mouse must not highlight an unrelated action');
  interaction.keyDown('Meta');
  focusOpenedPanel(panel, current, interaction);
  assert.equal(document.activeElement, panel, 'a modifier alone does not imply keyboard navigation');
  interaction.keyDown('Tab');
  focusOpenedPanel(panel, current, interaction);
  assert.equal(document.activeElement, current);
  assert.equal(panel.attributes.has('data-neutral-focus'), false);
  current.disabled = true;
  focusOpenedPanel(panel, current, interaction);
  assert.equal(document.activeElement, panel, 'a disabled initial control must not lose panel keyboard access');
  current.disabled = false;
  focusOpenedPanel(panel, null, interaction);
  assert.equal(document.activeElement, panel, 'an empty page still accepts Escape');
  focusOpenedPanel(panel, current, null);
  assert.equal(document.activeElement, panel, 'an unknown input method must not invent a selected action');
});

test('content viewers focus their scrollable content after opening rather than the first toolbar action', async t => {
  const { showContentDialog } = await loadGuiModule(t, '/src/components/shared/interactionFocus.ts');
  const { document, element } = documentFixture(t);
  const save = element('button'), content = element('div');
  let opened = false;
  const dialog = { showModal() { opened = true; save.focus(); } };
  showContentDialog(dialog, content);
  assert.equal(opened, true);
  assert.equal(document.activeElement, content);
  assert.equal(content.attributes.has('data-viewer-focus'), true);
  assert.notEqual(document.activeElement, save);
  save.focus();
  assert.equal(document.activeElement, save, 'toolbar actions remain keyboard reachable');
});
