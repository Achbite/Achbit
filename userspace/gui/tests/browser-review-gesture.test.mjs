import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import vm from 'node:vm';

const script = await readFile(new URL('../../../shells/shared/native_browser/review.js', import.meta.url), 'utf8');
const plain = value => JSON.parse(JSON.stringify(value));

function harness(t, { inModal = false, crypto = { randomUUID: () => 'annotation:one' } } = {}) {
  let now = 0, timerId = 0, host, root;
  const timers = new Map();
  class Node {
    constructor() { this.style = { setProperty(key, value) { this[key] = value; } }; this.hidden = false; this.value = ''; this.listeners = new Map(); this.captured = new Set(); this.children = []; this.offsetWidth = 300; this.offsetHeight = 190; }
    addEventListener(type, callback, options) {
      const listeners = this.listeners.get(type) ?? new Set(); listeners.add(callback); this.listeners.set(type, listeners);
      options?.signal?.addEventListener('abort', () => listeners.delete(callback), { once: true });
    }
    emit(type, detail = {}) {
      const event = { button: 0, isPrimary: true, pointerId: 1, clientX: 100, clientY: 120,
        preventDefault() { this.defaultPrevented = true; }, stopPropagation() {}, composedPath: () => [], ...detail };
      for (const listener of this.listeners.get(type) ?? []) listener(event);
      return event;
    }
    append(node) { this.children.push(node); }
    prepend(node) { this.children.unshift(node); }
    remove() { this.removed = true; }
    showPopover() { this.raised = true; }
    focus() { this.focused = true; }
    requestSubmit() { this.emit('submit'); }
    hasPointerCapture(id) { return this.captured.has(id); }
    setPointerCapture(id) { this.captured.add(id); }
    releasePointerCapture(id) { this.captured.delete(id); this.emit('lostpointercapture', { pointerId: id }); }
    attachShadow() { root = new Node(); return root; }
    set innerHTML(_value) {
      this.elements = Object.fromEntries(['.box', '.editor', 'textarea', '.hint', '[data-cancel]', 'button[type=submit]'].map(key => [key, new Node()]));
      this.elements['.box'].hidden = this.elements['.editor'].hidden = true;
    }
    querySelector(selector) { return this.elements[selector]; }
  }
  const document = new Node(), window = new Node();
  const target = { nodeType: 1, id: 'card', localName: 'article', innerText: 'Task content',
    getBoundingClientRect: () => ({ x: 50, y: 70, right: 350, bottom: 270, width: 300, height: 200 }) };
  const modal = inModal ? new Node() : null;
  target.closest = selector => selector === 'dialog:modal' ? modal : null;
  document.documentElement = new Node();
  document.createElement = () => { const node = new Node(); host ??= node; return node; };
  document.elementFromPoint = () => target;
  document.querySelector = () => target;
  document.getSelection = () => ({ removeAllRanges() {} });
  const context = { document, window, innerWidth: 800, innerHeight: 600, scrollX: 0, scrollY: 0,
    location: { href: 'file:///review.html' }, CSS: { escape: value => value }, AbortController,
    crypto,
    setTimeout(callback, delay) { const id = ++timerId; timers.set(id, { callback, at: now + delay }); return id; },
    clearTimeout(id) { timers.delete(id); },
  };
  const start = vm.runInNewContext(script, context);
  start({ reviewId: 'review:one', labels: { annotation: 'Annotate', comment: 'Comment', hint: 'Click or drag' } });
  t.after(() => window.__achbitReview.dispose());
  const shield = root.children[0], box = root.querySelector('.box'), editor = root.querySelector('.editor'), input = root.querySelector('textarea');
  return { window, document, modal, shield, box, editor, input, host, timers,
    tick(ms) {
      now += ms;
      for (const [id, timer] of [...timers]) if (timer.at <= now) { timers.delete(id); timer.callback(); }
    },
    save() { assert.equal(editor.hidden, false, 'valid selection must open the comment editor'); input.value = 'Keep this area'; editor.emit('submit'); return plain(window.__achbitReview.pending); },
  };
}

test('annotation click preserves element evidence, saves once and clears on matching acknowledgement', t => {
  const h = harness(t);
  h.shield.emit('pointerdown'); h.shield.emit('pointerup');
  const note = h.save();
  assert.equal(note.mode, 'element'); assert.equal(note.selector, '#card'); assert.equal(note.comment, 'Keep this area');
  assert.deepEqual(note.rect, { x: 50, y: 70, width: 300, height: 200 });
  h.window.__achbitReview.acknowledge('other'); assert.ok(h.window.__achbitReview.pending);
  h.window.__achbitReview.acknowledge(note.id);
  assert.equal(h.window.__achbitReview.pending, null); assert.equal(h.box.hidden, true); assert.equal(h.input.value, '');
});

test('picking an icon inside a control captures the labelled control box', t => {
  const h = harness(t);
  const control = { nodeType: 1, id: 'back', localName: 'button', innerText: '',
    getAttribute: key => key === 'aria-label' ? 'Back' : null,
    getBoundingClientRect: () => ({ x: 20, y: 30, right: 60, bottom: 70 }) };
  h.document.elementFromPoint = () => ({ localName: 'path', closest: () => control });
  h.shield.emit('pointerdown'); h.shield.emit('pointerup');
  const note = h.save();
  assert.equal(note.selector, '#back'); assert.equal(note.tag, 'button'); assert.equal(note.text, 'Back');
  assert.deepEqual(note.rect, { x: 20, y: 30, width: 40, height: 40 });
});

test('review belongs to the active modal and does not close it on Escape', t => {
  const h = harness(t, { inModal: true });
  assert.deepEqual(h.modal.children, [h.host]);
  assert.equal(h.host.popover, 'manual'); assert.equal(h.host.raised, true);
  h.shield.emit('pointerdown'); h.shield.emit('pointerup');
  assert.equal(h.save().selector, '#card');
  assert.equal(h.document.emit('keydown', { key: 'Escape' }).defaultPrevented, true);
  assert.equal(h.host.removed, true); assert.ok(!h.modal.removed);
});

test('annotation paints feedback immediately on pointerdown', t => {
  const h = harness(t); h.shield.emit('pointerdown');
  assert.equal(h.box.hidden, false); assert.equal(h.box.style.width, '300px');
});

test('annotation direct drag does not require waiting for the long-press timer', t => {
  const h = harness(t); h.shield.emit('pointerdown'); h.tick(80);
  h.shield.emit('pointermove', { clientX: 210, clientY: 220 }); h.shield.emit('pointerup', { clientX: 210, clientY: 220 });
  const note = h.save(); assert.equal(note.mode, 'region'); assert.equal(note.selector, null);
  assert.deepEqual(note.rect, { x: 100, y: 120, width: 110, height: 100 });
});

test('movement before the hold threshold continues region selection instead of cancelling it', t => {
  const h = harness(t); h.shield.emit('pointerdown'); h.tick(100);
  h.shield.emit('pointermove', { clientX: 112, clientY: 130 }); h.tick(500);
  h.shield.emit('pointermove', { clientX: 240, clientY: 280 }); h.shield.emit('pointerup', { clientX: 240, clientY: 280 });
  assert.deepEqual(h.save().rect, { x: 100, y: 120, width: 140, height: 160 });
});

test('stationary or slightly jittering holds still open a valid element editor', t => {
  for (const offset of [0, 4]) {
    const h = harness(t); h.shield.emit('pointerdown'); h.shield.emit('pointermove', { clientX: 100 + offset, clientY: 120 + offset }); h.tick(600);
    h.shield.emit('pointerup', { clientX: 100 + offset, clientY: 120 + offset });
    assert.equal(h.save().mode, 'element', 'holding without a deliberate drag must not select a zero/tiny region');
  }
});

test('hold then drag supports reverse selection and clips to viewport', t => {
  const h = harness(t); h.shield.emit('pointerdown'); h.tick(600);
  h.shield.emit('pointermove', { clientX: -20, clientY: -30 }); h.shield.emit('pointerup', { clientX: -20, clientY: -30 });
  assert.deepEqual(h.save().rect, { x: 0, y: 0, width: 100, height: 120 });
});

test('secondary pointers cannot start or interrupt the active selection', t => {
  const h = harness(t);
  h.shield.emit('pointerdown', { pointerId: 2, isPrimary: false }); assert.equal(h.shield.hasPointerCapture(2), false);
  h.shield.emit('pointerdown'); h.shield.emit('pointermove', { pointerId: 2, clientX: 400, clientY: 400 });
  h.shield.emit('pointercancel', { pointerId: 2 });
  h.shield.emit('lostpointercapture', { pointerId: 2 });
  assert.equal(h.shield.hasPointerCapture(1), true);
  h.shield.emit('pointerup'); assert.equal(h.save().mode, 'element');
});

test('pointer cancellation, capture loss and window blur release gesture resources', t => {
  for (const reason of ['pointercancel', 'lostpointercapture', 'blur']) {
    const h = harness(t); h.shield.emit('pointerdown');
    if (reason === 'blur') h.window.emit(reason);
    else if (reason === 'lostpointercapture') h.shield.releasePointerCapture(1);
    else h.shield.emit(reason);
    assert.equal(h.shield.hasPointerCapture(1), false, `${reason} releases before pointerup`);
    assert.equal(h.timers.size, 0, `${reason} cancels the hold`);
    h.tick(600); h.shield.emit('pointerup');
    assert.equal(h.editor.hidden, true, reason); assert.equal(h.shield.hasPointerCapture(1), false, reason); assert.equal(h.timers.size, 0, reason);
  }
});

test('annotation suppresses the native context menu and Escape disposes the overlay', t => {
  const h = harness(t);
  assert.equal(h.shield.emit('contextmenu').defaultPrevented, true);
  h.shield.emit('pointerdown'); h.document.emit('keydown', { key: 'Escape' }); h.tick(600);
  assert.equal(h.host.removed, true); assert.equal(h.window.__achbitReview.active, false); assert.equal(h.window.__achbitReview.exitReason, 'escape');
  assert.equal(h.timers.size, 0); assert.equal(h.shield.hasPointerCapture(1), false);
});


test('HTTP pages without randomUUID can submit and acknowledge distinct review notes', t => {
  let calls = 0;
  const h = harness(t, { crypto: { getRandomValues(bytes) {
    assert.equal(bytes.length, 16);
    return bytes.fill(calls++ ? 0xff : 0);
  } } });
  const pick = () => {
    h.shield.emit('pointerdown'); h.shield.emit('pointerup');
    return h.save();
  };
  const one = pick();
  assert.equal(one.id, '00000000-0000-4000-8000-000000000000');
  assert.equal(one.comment, 'Keep this area');
  h.window.__achbitReview.acknowledge(one.id);
  const two = pick();
  assert.equal(two.id, 'ffffffff-ffff-4fff-bfff-ffffffffffff');
  h.window.__achbitReview.acknowledge(one.id);
  assert.equal(h.window.__achbitReview.pending.id, two.id);
  h.window.__achbitReview.acknowledge(two.id);
  assert.equal(h.window.__achbitReview.pending, null);
  assert.equal(calls, 2);
});

test('multiline input, IME confirmation and duplicate submit keep the first confirmed note', t => {
  const h = harness(t);
  h.shield.emit('pointerdown'); h.shield.emit('pointerup');
  h.input.value = '第一行\n第二行'; h.input.emit('input');
  h.input.emit('compositionstart');
  h.input.emit('keydown', {key:'Enter', ctrlKey:true});
  h.document.emit('keydown', {key:'Escape'});
  assert.ok(h.window.__achbitReview.active);
  h.input.emit('compositionend');
  h.input.emit('keydown', {key:'Enter', keyCode:229, metaKey:true});
  h.input.emit('keydown', {key:'Enter', isComposing:true, metaKey:true});
  assert.equal(h.input.emit('keydown', {key:'Enter'}).defaultPrevented, undefined);
  assert.equal(h.window.__achbitReview.pending, null);
  h.input.emit('keydown', {key:'Enter', metaKey:true});
  h.input.value = 'duplicate submit';
  h.editor.emit('submit');
  assert.equal(h.window.__achbitReview.pending.comment, '第一行\n第二行');
});

test('resizing an area requires re-selection and retains the draft until explicit cancellation', t => {
  const h = harness(t);
  h.shield.emit('pointerdown'); h.shield.emit('pointermove', {clientX:240, clientY:200});
  h.shield.emit('pointerup', {clientX:240, clientY:200});
  h.input.value = 'unfinished'; h.input.emit('input');
  h.window.emit('resize');
  h.editor.emit('submit');
  assert.equal(h.window.__achbitReview.pending, null);
  h.shield.emit('pointerdown'); h.shield.emit('pointerup');
  assert.equal(h.input.value, 'unfinished');
  h.editor.emit('submit');
  assert.equal(h.window.__achbitReview.pending.selector, '#card');
});

test('a stale owner cannot read, end, or acknowledge a new review of the same saved note', async t => {
  const h = harness(t);
  h.shield.emit('pointerdown'); h.shield.emit('pointerup');
  const note = h.save();
  const source = await readFile(new URL('../../../shells/shared/native_browser/review_command.js', import.meta.url), 'utf8');
  const command = vm.runInNewContext(source, {window:h.window});
  const send = (action, reviewId) => plain(command({action,reviewId,id:note.id}));
  assert.deepEqual(send('reviewRead','old'),{active:false,exitReason:null,pending:null});
  send('reviewAcknowledge','old'); send('reviewEnd','old');
  assert.equal(h.window.__achbitReview.active, true);
  h.document.emit('keydown',{key:'Escape'});
  assert.deepEqual(send('reviewRead','review:one'),{active:false,exitReason:'escape',pending:note});
  send('reviewAcknowledge','review:one');
  assert.equal(send('reviewRead','review:one').pending, null);
});

test('confirmed browser notes reach the owner once before exit even when acknowledgement is retried', async t => {
  const {loadGuiModule} = await import('./gui-projection-contract.mjs');
  const {createBrowserReviewReader} = await loadGuiModule(t,'/src/components/local-agent/browserReviewDelivery.ts');
  const queue = [], receipts = [];
  let pending = {id:'one', comment:'keep it'}, failAck = true;
  const read = createBrowserReviewReader({
    isCurrent:()=>true,
    async request({action,id}) {
      if (action==='reviewRead') return {active:false,exitReason:'escape',pending};
      if (action==='hostStatus') return {captureAvailable:pending.id==='one'};
      if (action==='capture') return {contentRef:'image-one'};
      assert.equal(action,'reviewAcknowledge');
      if (failAck) { failAck=false; throw new Error('ack unavailable'); }
      receipts.push(id);
    },
    deliver(note, image) { queue.push([note.id, image]); },
  });
  assert.equal((await read()).exitReason, 'escape');
  assert.equal((await read()).exitReason, 'escape');
  pending = {id:'two',comment:'keep separately'};
  await read();
  assert.deepEqual(queue,[['one','image-one'],['two',undefined]]);
  assert.deepEqual(receipts,['one','one','two']);
});

test('a preview change during read, status, or capture leaves another session untouched', async t => {
  const {loadGuiModule} = await import('./gui-projection-contract.mjs');
  const {createBrowserReviewReader} = await loadGuiModule(t,'/src/components/local-agent/browserReviewDelivery.ts');
  for (const stop of ['reviewRead','hostStatus','capture']) {
    let current = true;
    const calls=[];
    const read=createBrowserReviewReader({
      isCurrent:()=>current, deliver:()=>assert.fail('stale callback'),
      async request({action}){
        calls.push(action);
        if (action===stop) current=false;
        return {pending:{id:'old'},active:true,captureAvailable:true,contentRef:'old-image'};
      },
    });
    assert.equal(await read(),undefined);
    assert.equal(calls.at(-1),stop);
  }
});

test('a full draft or two lost acknowledgements can retry without a new screenshot or duplicate', async t => {
  const {loadGuiModule} = await import('./gui-projection-contract.mjs');
  const {createBrowserReviewReader} = await loadGuiModule(t, '/src/components/local-agent/browserReviewDelivery.ts');
  let full = true, captures = 0, attempts = 0;
  const added = [];
  const read = createBrowserReviewReader({
    isCurrent: () => true,
    async request({action}) {
      if (action === 'reviewRead') return {active:true, pending:{id:'one'}};
      if (action === 'hostStatus') return {captureAvailable:true};
      if (action === 'capture') return {contentRef:'screenshot-' + ++captures};
      if (++attempts < 3) throw new Error('lost-' + attempts);
    },
    deliver(note, path) {
      if (full) throw new Error('full draft');
      added.push([note.id, path]);
    },
  });
  await assert.rejects(read(), /full draft/);
  assert.equal(attempts, 0);
  full = false;
  await assert.rejects(read(), /lost-1[\s\S]*lost-2/);
  assert.equal(attempts, 2);
  assert.equal((await read()).active, true);
  assert.deepEqual(added, [['one', 'screenshot-1']]);
  assert.equal(captures, 1);
});

test('toolbar exit reads the last confirmed note after native disposal and cleanup does not stop it twice', async t => {
  const {loadGuiModule} = await import('./gui-projection-contract.mjs');
  const {createBrowserReviewReader} = await loadGuiModule(t, '/src/components/local-agent/browserReviewDelivery.ts');
  const h = harness(t);
  const source = await readFile(new URL('../../../shells/shared/native_browser/review_command.js', import.meta.url), 'utf8');
  const command = vm.runInNewContext(source, {window:h.window});
  const added = [], calls = [];
  const read = createBrowserReviewReader({
    isCurrent: () => true,
    async request(input) {
      calls.push(input.action);
      if (input.action === 'hostStatus') return {captureAvailable:false};
      return plain(command({...input, reviewId:'review:one'}));
    },
    deliver(note) { added.push(note); },
  });
  assert.equal((await read()).pending, null);
  h.shield.emit('pointerdown'); h.shield.emit('pointerup');
  const note = h.save();
  assert.equal((await read({exit:true})).active, false);
  await read.stop();
  assert.deepEqual(added, [note]);
  assert.deepEqual(calls, ['reviewRead','reviewEnd','reviewRead','hostStatus','reviewAcknowledge']);
  assert.equal(h.window.__achbitReview.pending, null);
});

test('an exit failure can be retried but a changed owner cannot resume the final read', async t => {
  const {loadGuiModule} = await import('./gui-projection-contract.mjs');
  const {createBrowserReviewReader} = await loadGuiModule(t, '/src/components/local-agent/browserReviewDelivery.ts');
  let active = true, attempts = 0;
  const read = createBrowserReviewReader({
    isCurrent: () => active,
    async request({action}) {
      assert.equal(action, 'reviewEnd');
      if (++attempts === 1) throw Error('exit unavailable');
      active = false;
    },
    deliver() { assert.fail('an old preview may not deliver to the new owner'); },
  });
  await assert.rejects(read({exit:true}), /exit unavailable/);
  assert.equal(await read({exit:true}), undefined);
  await read.stop();
  assert.equal(attempts, 2);
});


test('a browser review clears hover on leave and keeps editor and confirmed markers until acknowledgement', t => {
  const h = harness(t);
  h.shield.emit('pointermove');
  assert.equal(h.box.hidden, false);
  h.shield.emit('pointerleave');
  assert.equal(h.box.hidden, true);
  h.shield.emit('pointerdown');
  h.shield.emit('pointerleave');
  assert.equal(h.box.hidden, false);
  h.shield.emit('pointerup');
  h.shield.emit('pointerleave');
  assert.equal(h.box.hidden, false);
  const note = h.save();
  h.shield.emit('pointerleave');
  assert.equal(h.box.hidden, false);
  h.window.__achbitReview.acknowledge(note.id);
  assert.equal(h.box.hidden, true);
});

test('a palette refresh belongs to the active review and keeps the current comment', async t => {
  const h = harness(t);
  const source = await readFile(new URL('../../../shells/shared/native_browser/review_command.js', import.meta.url), 'utf8');
  const command = vm.runInNewContext(source, {window: h.window});
  h.shield.emit('pointerdown'); h.shield.emit('pointerup');
  h.input.value = 'leave my draft intact';
  const refresh = (reviewId, accent) => command({ action: 'reviewRead', reviewId, palette: { accent } });
  refresh('review:one', '#5555aa');
  assert.equal(h.host.style['--review-accent'], '#5555aa');
  refresh('old', '#ababab');
  refresh('review:one', 'invalid');
  assert.equal(h.host.style['--review-accent'], '#5555aa');
  assert.equal(h.input.value, 'leave my draft intact');
  assert.equal(h.editor.hidden, false);
});
