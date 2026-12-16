import test from 'node:test';
import assert from 'node:assert/strict';
import { loadGuiModule } from './gui-projection-contract.mjs';

function boundaryFixture(t) {
  const previous = globalThis.ResizeObserver, previousMutation = globalThis.MutationObserver, observers = [], mutations = [];
  globalThis.MutationObserver = class {
    constructor(callback) { this.callback = callback; mutations.push(this); }
    observe() {} disconnect() { this.disconnected = true; }
  };
  globalThis.ResizeObserver = class {
    nodes = [];
    constructor(callback) { this.callback = callback; observers.push(this); }
    observe(node) { this.nodes.push(node); }
    unobserve(node) { this.nodes = this.nodes.filter(item => item !== node); }
    disconnect() { this.disconnected = true; }
  };
  t.after(() => { globalThis.ResizeObserver = previous; globalThis.MutationObserver = previousMutation; });
  const properties = new Map();
  let writes = 0;
  const geometry = { viewportBottom: 500, surfaceTop: 540 };
  const viewport = { clientHeight: 500,
    getBoundingClientRect: () => ({ bottom: geometry.viewportBottom }),
    style: {
      getPropertyValue: name => properties.get(name) ?? '',
      setProperty(name, value) { properties.set(name, value); writes++; },
      removeProperty: name => properties.delete(name),
    },
    set scrollTop(_value) { assert.fail('layout measurement does not own scrolling'); },
  };
  const surface = { matches: () => false, getBoundingClientRect: () => ({ top: geometry.surfaceTop, bottom: geometry.surfaceTop + 100, height: 100 }) };
  const panel = { querySelector(selector) { assert.equal(selector, ':scope > .local-agent__viewport'); return viewport; } };
  const shell = {
    matches: () => false, children: [],
    closest(selector) { assert.equal(selector, '.local-agent'); return panel; },
    querySelector(selector) { if (selector === ':scope > .conversation-change-dock') return null; assert.equal(selector, '.local-agent__composer'); return surface; },
  };
  return { geometry, viewport, surface, shell, observers, mutations, properties,
    get writes() { return writes; }, value: () => properties.get('--conversation-composer-overlap') };
}

test('transcript boundary follows the actual input through accessories, resizing and hidden Reader views', async t => {
  const { observeConversationComposerBoundary } = await loadGuiModule(t, '/src/components/local-agent/conversationComposerBoundary.ts');
  const fixture = boundaryFixture(t);
  const stop = observeConversationComposerBoundary(fixture.shell, fixture.viewport);
  t.after(stop);
  assert.equal(fixture.value(), '40px');
  assert.deepEqual(fixture.observers[0].nodes, [fixture.viewport, fixture.shell, fixture.surface]);
  const update = fixture.observers[0].callback;
  update();
  assert.equal(fixture.writes, 1, 'unchanged geometry does not rewrite layout');
  fixture.geometry.surfaceTop = 576;
  update();
  assert.equal(fixture.value(), '76px', 'accessories may wrap or include a notice, not a fixed dock height');
  Object.assign(fixture.geometry, { viewportBottom: 340, surfaceTop: 416 });
  update();
  assert.equal(fixture.value(), '76px', 'a growing input moves both boundaries without changing their gap');
  fixture.geometry.surfaceTop = 340;
  update();
  assert.equal(fixture.value(), '0px', 'no accessory space requires no overlap');
  fixture.geometry.surfaceTop = 330;
  update();
  assert.equal(fixture.value(), '0px', 'centered or overlapping input never shrinks the transcript');
  fixture.viewport.clientHeight = 0;
  fixture.geometry.surfaceTop = 600;
  update();
  assert.equal(fixture.value(), '0px', 'expanded Reader keeps the hidden conversation inactive');
  fixture.viewport.clientHeight = 340;
  fixture.geometry.surfaceTop = 380.5;
  update();
  assert.equal(fixture.value(), '40.5px', 'fractional layout boundaries retain their alignment');
  stop();
  assert.equal(fixture.observers[0].disconnected, true);
  assert.equal(fixture.properties.size, 0, 'unmount releases its owned CSS geometry');
});

test('ordinary messages fade to ten pixels above the editor bottom and keep the last answer scrollable clear of it', async t => {
  const { observeConversationComposerBoundary } = await loadGuiModule(t, '/src/components/local-agent/conversationComposerBoundary.ts');
  const f = boundaryFixture(t); f.surface.matches = s => s === '.local-agent__composer--message';
  const stop = observeConversationComposerBoundary(f.shell, f.viewport); t.after(stop);
  assert.equal(f.value(), '130px'); assert.equal(f.properties.get('--reading-clearance'), '100px');
  assert.equal(f.properties.get('--selection-scroll-inset'), '90px', 'the 40px above the editor stays selectable');
  f.geometry.surfaceTop = 504; f.observers[0].callback();
  assert.equal(f.value(), '94px');
  assert.equal(f.properties.get('--selection-scroll-inset'), '90px', 'a smaller gap does not change the selection boundary');
  f.geometry.surfaceTop = 540;
  f.shell.matches = () => true; f.observers[0].callback();
  assert.equal(f.value(), '40px'); assert.equal(f.properties.has('--reading-clearance'), false);
  assert.equal(f.properties.has('--selection-scroll-inset'), false);
});

test('only in-flow footer rows reserve reading space; hovering, pinning or expanding the list leaves its boundary unchanged', async t => {
  const { observeConversationComposerBoundary } = await loadGuiModule(t, '/src/components/local-agent/conversationComposerBoundary.ts');
  const f = boundaryFixture(t);
  const previousStyle = globalThis.getComputedStyle;
  globalThis.getComputedStyle = row => ({ position: row.position ?? 'static' });
  t.after(() => { if (previousStyle) globalThis.getComputedStyle = previousStyle; else delete globalThis.getComputedStyle; });
  let filled = false, listHeight = 0;
  const list = { getBoundingClientRect: () => ({ top: 514 - listHeight, height: listHeight, width: 400 }) };
  const dock = { get childElementCount() { return Number(filled); },
    getBoundingClientRect: () => ({ top: 508, height: 32, width: 640 }),
    querySelector: () => filled ? list : null };
  const notice = { getBoundingClientRect: () => ({ top: 502, height: 38, width: 640 }) };
  f.shell.children.push(dock);
  const original = f.shell.querySelector;
  f.shell.querySelector = selector => selector === ':scope > .conversation-change-dock' ? dock : original(selector);
  const stop = observeConversationComposerBoundary(f.shell, f.viewport); t.after(stop);
  assert.equal(f.value(), '40px');
  f.shell.children.unshift(notice); f.observers[0].callback();
  assert.equal(f.value(), '2px', 'the input is not the reading edge when a notice precedes it');
  f.shell.children.shift(); filled = true; f.mutations[0].callback();
  assert.equal(f.value(), '8px', 'a dock can gain a real control without resizing its slot');
  const writes = f.writes;
  for (listHeight of [126, 240, 126, 0]) {
    f.observers[0].callback();
    assert.equal(f.value(), '8px', 'the list can cover text but cannot resize it');
  }
  assert.equal(f.writes, writes);
  assert.ok(!f.observers[0].nodes.includes(list), 'popup size is owned by the popup, not the transcript');
  for (const position of ['absolute', 'fixed']) {
    f.shell.children.unshift({ ...list, position }); listHeight = 200;
    f.mutations[0].callback(); assert.equal(f.value(), '8px', 'a direct floating child is not a footer row either');
    f.shell.children.shift();
  }
  filled = false; f.mutations[0].callback(); assert.equal(f.value(), '40px');
  assert.ok(!f.observers[0].nodes.includes(list));
  stop(); assert.equal(f.mutations[0].disconnected, true);
});

test('a deferred UI region binds the explicit conversation viewport before its shell is attached', async t => {
  const { observeConversationComposerBoundary } = await loadGuiModule(t, '/src/components/local-agent/conversationComposerBoundary.ts');
  const fixture = boundaryFixture(t);
  fixture.shell.closest = () => null; // UiRegion's portal host is not attached during the ref commit.
  fixture.geometry.surfaceTop = 0;
  const stop = observeConversationComposerBoundary(fixture.shell, fixture.viewport);
  t.after(stop);
  assert.equal(fixture.value(), '0px', 'the owner must install measurement even before the portal has geometry');
  assert.deepEqual(fixture.observers[0].nodes, [fixture.viewport, fixture.shell, fixture.surface]);
  fixture.geometry.surfaceTop = 560;
  fixture.observers[0].callback();
  assert.equal(fixture.value(), '60px', 'later region layout stays observed');
  stop();
  assert.equal(fixture.observers[0].disconnected, true);
  assert.equal(fixture.properties.size, 0);
});

test('the Shell, approval or question stack reserves its top edge instead of extending history beneath it', async t => {
  const { observeConversationComposerBoundary } = await loadGuiModule(t, '/src/components/local-agent/conversationComposerBoundary.ts');
  const fixture = boundaryFixture(t);
  let top = 508;
  const card = { getBoundingClientRect: () => ({ top }) };
  const shell = { ...fixture.shell, querySelector: selector => selector === '.local-agent__composer-content' ? card : fixture.shell.querySelector(selector) };
  const stop = observeConversationComposerBoundary(shell, fixture.viewport, true);
  t.after(stop);
  assert.equal(fixture.value(), '8px');
  assert.deepEqual(fixture.observers[0].nodes, [fixture.viewport, shell, card]);
  fixture.geometry.surfaceTop += 120;
  fixture.observers[0].callback();
  assert.equal(fixture.value(), '8px', 'opening output must not move history over the waiting command');
  top = 503;
  fixture.observers[0].callback();
  assert.equal(fixture.value(), '3px', 'a replacement decision reuses the same mounted stack');
});

test('the first connected resize measures the composer', async t => {
  const { observeConversationComposerBoundary } = await loadGuiModule(t, '/src/components/local-agent/conversationComposerBoundary.ts');
  const f = boundaryFixture(t); f.surface.isConnected = false; f.geometry.surfaceTop = 0;
  const close = observeConversationComposerBoundary(f.shell, f.viewport); t.after(close);
  f.observers[0].callback();
  f.surface.isConnected = true; f.geometry.surfaceTop = 540;
  f.observers[0].callback(); assert.equal(f.value(), '40px');
  const writes = f.writes; f.observers[0].callback(); assert.equal(f.writes, writes);
});

test('a detached input never publishes a false zero height; its true draft size is in the first connected reading boundary', async t => {
  const {resizeComposerTextarea, observeConversationComposerBoundary}=await loadGuiModule(t,'/src/components/local-agent/conversationComposerBoundary.ts');
  const f=boundaryFixture(t);let reads=0, height=88, assigned='', mounted=false, created=0, measured;
  const writes=[]; const previous=globalThis.getComputedStyle;
  globalThis.getComputedStyle=()=>({width:'780px',maxHeight:'220px'});
  t.after(()=>{globalThis.getComputedStyle=previous;});
  const input={style:{get height(){return assigned;},set height(v){writes.push(v); assigned=v;}},value:'restored draft',isConnected:false,clientWidth:0,
    parentElement:{appendChild(n){assert.equal(n.inert,true);assert.match(n.style.cssText,/position:absolute/);assert.equal(n.value,input.value);mounted=true;}},
    ownerDocument:{createElement(){created++;measured={style:{},clientHeight:72,get scrollHeight(){assert.ok(mounted);reads++;return height;},remove(){mounted=false;}};return measured;}}};
  resizeComposerTextarea(input);assert.equal(input.style.height,'');assert.equal(reads,0);
  f.surface.isConnected=false;f.surface.querySelector=s=>{assert.equal(s,':scope > textarea');return input;};
  const stop=observeConversationComposerBoundary(f.shell,f.viewport);t.after(stop);
  f.observers[0].callback();assert.equal(reads,0);
  input.isConnected=f.surface.isConnected=true;input.clientWidth=780;
  f.observers[0].callback();assert.equal(input.style.height,'88px');assert.equal(reads,1);
  f.observers[0].callback();assert.equal(reads,1,'ordinary boundary observations do not reflow the draft every time');
  height=173;resizeComposerTextarea(input);assert.equal(input.style.height,'173px','subsequent content and width changes retain autosize');
  resizeComposerTextarea(input); assert.deepEqual(writes,['88px','173px'],'same-height typing never shrinks the live editor to measure it');
  height=290;resizeComposerTextarea(input);height=370;resizeComposerTextarea(input);
  assert.deepEqual(writes,['88px','173px','220px'],'the capped editor owns its internal scroll');
  height=72;resizeComposerTextarea(input);assert.equal(input.style.height,'','short drafts return to native rows');
  assert.equal(mounted,false);
  assert.equal(created,1,'repeated edits and restores reuse the same measuring node');
  assert.equal(measured.value,'','the detached probe does not retain draft content');
});

test('a standalone composer without a transcript installs no observer', async t => {
  const { observeConversationComposerBoundary } = await loadGuiModule(t, '/src/components/local-agent/conversationComposerBoundary.ts');
  const fixture = boundaryFixture(t);
  observeConversationComposerBoundary(fixture.shell, null)();
  observeConversationComposerBoundary({ ...fixture.shell, querySelector: () => null }, fixture.viewport)();
  assert.equal(fixture.observers.length, 0);
});
