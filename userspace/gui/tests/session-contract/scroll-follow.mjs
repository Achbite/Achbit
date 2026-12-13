import assert from 'node:assert/strict';
import test from 'node:test';
import { loadGuiModule } from '../gui-projection-contract.mjs';

test('conversation batches layout corrections and samples reader movement before restoring', async t => {
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const { useConversationViewport } = await loadGuiModule(t, '/src/components/local-agent/useConversationViewport.ts');
  const previousWindow = globalThis.window;
  const frames = new Map(); let sequence = 0;
  globalThis.window = { requestAnimationFrame(fn) { frames.set(++sequence, fn); return sequence; }, cancelAnimationFrame(id) { frames.delete(id); } };
  t.after(() => { globalThis.window = previousWindow; });
  let viewport;
  function Probe() {
    viewport = useConversationViewport({ sessionId: 'batch', projection: { sessionId: 'batch' }, loading: false,
      presentationLayoutKey: '', assistantDraftLayoutKey: '', timelineExtentKey: '' });
    return null;
  }
  renderToStaticMarkup(createElement(Probe));
  let anchorTop = 400;
  const body = { scrollTop: 500, scrollHeight: 2000, clientHeight: 500,
    getBoundingClientRect: () => ({ top: 0 }), querySelectorAll: () => [anchor] };
  const anchor = { dataset: { conversationAnchor: 'reading' }, hidden: false,
    getBoundingClientRect: () => ({ top: anchorTop - body.scrollTop, bottom: anchorTop + 1000 - body.scrollTop }) };
  viewport.bodyRef.current = body;
  viewport.setLatestFollowMode(false);
  anchorTop += 100;
  for (let i = 0; i < 20; i++) viewport.preserveReadingPosition();
  assert.equal(frames.size, 1, 'all changed rows and the transcript share one correction frame');
  const flush = () => { const pending = [...frames.values()]; frames.clear(); pending.forEach(fn => fn()); };
  flush();
  assert.equal(body.scrollTop, 600, 'the saved reading anchor keeps its offset after growth above it');
  viewport.preserveReadingPosition();
  body.scrollTop = 720;
  flush();
  assert.equal(body.scrollTop, 720, 'native reader movement during the pending frame wins');
  assert.equal(frames.size, 0);
});

test('process disclosure keeps its clicked location through expansion and collapse', async t => {
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const { useConversationViewport } = await loadGuiModule(t, '/src/components/local-agent/useConversationViewport.ts');
  const previousWindow = globalThis.window;
  const frames = new Map(); let sequence = 0;
  globalThis.window = { requestAnimationFrame(fn) { frames.set(++sequence, fn); return sequence; }, cancelAnimationFrame(id) { frames.delete(id); } };
  t.after(() => { globalThis.window = previousWindow; });
  const flush = () => { const pending = [...frames.values()]; frames.clear(); pending.forEach(fn => fn()); };
  let viewport;
  function Probe() {
    viewport = useConversationViewport({ sessionId: 'disclosure', projection: { sessionId: 'disclosure' }, loading: false,
      presentationLayoutKey: '', assistantDraftLayoutKey: '', timelineExtentKey: '' });
    return null;
  }
  renderToStaticMarkup(createElement(Probe));
  let processHeight = 0, disclosureTop = 600;
  const body = { scrollTop: 500, scrollHeight: 2000, clientHeight: 500,
    getBoundingClientRect: () => ({ top: 0 }), querySelectorAll: () => [toggle, answer] };
  const toggle = { dataset: { conversationAnchor: 'round:disclosure' }, hidden: false,
    getBoundingClientRect: () => ({ top: disclosureTop - body.scrollTop, bottom: disclosureTop + 30 - body.scrollTop }) };
  const answer = { dataset: { conversationAnchor: 'answer' }, hidden: false,
    getBoundingClientRect: () => ({ top: 650 + processHeight - body.scrollTop, bottom: 2000 + processHeight - body.scrollTop }) };
  viewport.bodyRef.current = body;
  viewport.anchorDisclosure(toggle);
  processHeight = 900; body.scrollHeight += 900;
  viewport.preserveReadingPosition(); flush();
  assert.equal(body.scrollTop, 500, 'expanding puts the process below its button rather than preserving the final answer');
  disclosureTop += 40; body.scrollHeight += 40;
  viewport.preserveReadingPosition(); flush();
  assert.equal(toggle.getBoundingClientRect().top, 100, 'late layout measurements retain the clicked anchor');
  viewport.anchorDisclosure(toggle);
  body.scrollHeight -= processHeight; processHeight = 0;
  viewport.preserveReadingPosition(); flush();
  assert.equal(toggle.getBoundingClientRect().top, 100, 'collapsing keeps the same control visible');
  viewport.anchorDisclosure(toggle);
  processHeight = 800; body.scrollHeight += 800;
  viewport.preserveReadingPosition(); flush();
  body.scrollTop += 180;
  viewport.bodyHandlers.onScroll({ target: body, currentTarget: body });
  processHeight += 50; body.scrollHeight += 50;
  viewport.preserveReadingPosition(); flush();
  assert.equal(body.scrollTop, 770, 'after scrolling, the new reading anchor replaces the disclosure');
});

test('conversation reading intent survives native scroll deliveries and layout growth', async (t) => {
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const { useConversationViewport } = await loadGuiModule(t, '/src/components/local-agent/useConversationViewport.ts');
  const previousWindow = globalThis.window;
  const frames = new Map();
  let nextFrame = 0;
  globalThis.window = {
    requestAnimationFrame(callback) { frames.set(++nextFrame, callback); return nextFrame; },
    cancelAnimationFrame(id) { frames.delete(id); },
  };
  t.after(() => { if (previousWindow === undefined) delete globalThis.window; else globalThis.window = previousWindow; });
  const flushFrames = () => {
    const pending = [...frames.values()];
    frames.clear();
    for (const callback of pending) callback(0);
  };
  let viewport;
  function Probe() {
    viewport = useConversationViewport({ sessionId: 'session:reading', loading: false,
      projection: { sessionId: 'session:reading' }, presentationLayoutKey: '', assistantDraftLayoutKey: '', timelineExtentKey: '' });
    return null;
  }
  renderToStaticMarkup(createElement(Probe));
  let top = 1_000;
  let height = 1_500;
  let anchorTop = 900;
  const anchor = {
    dataset: { conversationAnchor: 'plan:reading' },
    getClientRects: () => [{}],
    getBoundingClientRect: () => ({ top: anchorTop - top, bottom: anchorTop - top + 800 }),
  };
  const body = {
    clientHeight: 500,
    get scrollTop() { return top; },
    set scrollTop(value) { top = Math.max(0, Math.min(value, height - this.clientHeight)); },
    get scrollHeight() { return height; },
    set scrollHeight(value) { height = value; this.scrollTop = top; },
    getBoundingClientRect: () => ({ top: 0 }),
    querySelectorAll: () => [anchor],
  };
  viewport.bodyRef.current = body;
  const deliverScroll = () => viewport.bodyHandlers.onScroll({ target: body, currentTarget: body });
  viewport.setLatestFollowMode(true);
  viewport.preserveReadingPosition();
  viewport.bodyHandlers.onWheel({ target: body, deltaY: -140 });
  body.scrollTop = 860;
  flushFrames();
  assert.equal(top, 860, 'a pending follow frame yields to native movement even before its scroll callback arrives');

  body.scrollTop = 790;
  viewport.preserveReadingPosition();
  flushFrames();
  assert.equal(top, 790, 'continued keyboard or inertial movement cannot be restored to the previous sample');
  anchorTop += 160;
  body.scrollHeight += 160;
  viewport.preserveReadingPosition();
  flushFrames();
  assert.equal(top, 950, 'growth above the reader compensates layout using the latest reader anchor');
  assert.equal(anchor.getBoundingClientRect().top, 110);
  deliverScroll();
  viewport.preserveReadingPosition();
  flushFrames();
  assert.equal(top, 950, 'a delayed callback from the programmatic correction does not become reader movement');

  body.scrollTop = 990;
  deliverScroll();
  anchorTop += 80;
  body.scrollHeight += 80;
  viewport.preserveReadingPosition();
  flushFrames();
  assert.equal(top, 1_070, 'a native scroll callback records the next reading position without wheel or touch flags');

  body.scrollTop = body.scrollHeight - body.clientHeight;
  deliverScroll();
  body.scrollHeight += 100;
  viewport.preserveReadingPosition();
  flushFrames();
  assert.equal(top, 1_340, 'reader arrival at the actual tail resumes following new content');
  body.scrollHeight = 1_500;
  deliverScroll();
  body.scrollHeight += 60;
  viewport.preserveReadingPosition();
  flushFrames();
  assert.equal(top, 1_060, 'browser shrink clamping preserves existing follow ownership');

  viewport.setLatestFollowMode(false);
  body.scrollTop = 800;
  deliverScroll();
  viewport.scrollToLatest();
  flushFrames();
  assert.equal(top, 1_060, 'the explicit latest action resumes following after detached reading');
  assert.equal(frames.size, 0);
});

test('conversation follows decision layout changes and final output until the reader moves away', async (t) => {
  const { createElement } = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const { useConversationViewport } = await loadGuiModule(t, '/src/components/local-agent/useConversationViewport.ts');
  const previousWindow = globalThis.window;
  const frames = new Map();
  let nextFrame = 0;
  globalThis.window = {
    requestAnimationFrame(callback) { frames.set(++nextFrame, callback); return nextFrame; },
    cancelAnimationFrame(id) { frames.delete(id); },
    getComputedStyle(node) { return node.style; },
  };
  t.after(() => { if (previousWindow === undefined) delete globalThis.window; else globalThis.window = previousWindow; });
  const flushFrames = () => {
    const pending = [...frames.values()]; frames.clear();
    for (const callback of pending) callback(0);
  };
  let viewport;
  function Probe() {
    viewport = useConversationViewport({ sessionId: 'session:decisions', loading: false,
      projection: { sessionId: 'session:decisions' }, presentationLayoutKey: '', assistantDraftLayoutKey: '', timelineExtentKey: '' });
    return null;
  }
  renderToStaticMarkup(createElement(Probe));
  let top = 1_000, height = 1_500, writes = 0;
  const body = { clientHeight: 500,
    get scrollTop() { return top; },
    set scrollTop(value) { writes++; top = Math.max(0, Math.min(value, height - this.clientHeight)); },
    get scrollHeight() { return height; },
    getBoundingClientRect: () => ({ top: 0 }), querySelectorAll: () => [], closest: () => null,
  };
  viewport.bodyRef.current = body;
  viewport.setLatestFollowMode(true);
  const deliverScroll = () => viewport.bodyHandlers.onScroll({ target: body, currentTarget: body });
  for (const decision of ['permission', 'plan', 'question']) {
    // Removing a decision first grows the viewport and clamps native scrollTop;
    // restoring the input and appending output then changes the extent again.
    body.clientHeight = 700; top = height - body.clientHeight;
    body.clientHeight = 500; height += 100;
    deliverScroll();
    viewport.preserveReadingPosition(); viewport.preserveReadingPosition();
    assert.equal(frames.size, 1, `${decision}: resize and scroll share one frame`);
    flushFrames();
    assert.equal(top, height - body.clientHeight, `${decision}: layout clamping cannot detach the reader`);
  }
  height += 800;
  viewport.preserveReadingPosition(); flushFrames();
  assert.equal(top, height - body.clientHeight, 'final output remains visible after completion');
  const completedWrites = writes;
  deliverScroll(); viewport.preserveReadingPosition(); flushFrames();
  assert.equal(writes, completedWrites, 'programmatic feedback does not rewrite an already clamped tail');
  assert.equal(frames.size, 0, 'idle layout does not keep scheduling itself');

  const code = { parentElement: body, clientHeight: 100, scrollHeight: 400, scrollTop: 100,
    style: { overflowY: 'auto' } };
  viewport.bodyHandlers.onWheel({ target: code, deltaY: -20 });
  height += 100; viewport.preserveReadingPosition(); flushFrames();
  assert.equal(top, height - body.clientHeight, 'scrolling a code block does not detach the conversation');

  viewport.preserveReadingPosition();
  viewport.bodyHandlers.onKeyDown({ target: body, currentTarget: body, key: 'PageUp' });
  top -= 200; const readingTop = top;
  flushFrames();
  assert.equal(top, readingTop, 'keyboard intent wins over an already queued follow frame');
  height += 100; viewport.preserveReadingPosition(); flushFrames();
  assert.equal(top, readingTop, 'new final content does not steal the history position');
  viewport.scrollToLatest(); flushFrames();
  assert.equal(top, height - body.clientHeight, 'explicit latest resumes the tail');

  viewport.bodyHandlers.onTouchStart({ touches: [{ clientY: 200 }] });
  viewport.bodyHandlers.onTouchMove({ target: body, touches: [{ clientY: 250 }] });
  top -= 50; deliverScroll(); height += 100; viewport.preserveReadingPosition(); flushFrames();
  assert.equal(top, height - body.clientHeight - 150, 'touch reading is retained through further output');
  assert.equal(frames.size, 0);
});
