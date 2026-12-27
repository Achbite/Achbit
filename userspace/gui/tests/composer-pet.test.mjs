import assert from 'node:assert/strict';
import test from 'node:test';
import { readFile } from 'node:fs/promises';
import { loadGuiModules } from './gui-projection-contract.mjs';

test('several pet skins can be enabled and selected by manifest ID without relaxing unrelated view conflicts', async t => {
  const [{ UiPluginRuntime }, { installedPets }] = await loadGuiModules(t, [
    '/src/ui-plugins/runtime.ts', '/src/ui-plugins/composer-pet/catalog.ts',
  ]);
  const runtime = new UiPluginRuntime(async () => ({
    apply(ctx) { for (const slot of ctx.slots) ctx.register(slot, () => ({ update() {}, dispose() {} })); },
  }), () => () => {});
  t.after(() => runtime.dispose());
  const plugin = (id, slots = ['composer.pet']) => ({
    path: '/installed/' + id, enabled: true, manifest: { id, name: id, entry: 'pet.mjs', slots }, source: id, error: null,
  });
  const a = plugin('a'), b = plugin('b');
  const petIds = () => installedPets(runtime.getSnapshot()).map(p => p.value);
  await runtime.replace([a,b]);
  assert.deepEqual(petIds(), ['plugin:a','plugin:b']);
  const first = runtime.getSnapshot().find(entry => entry.manifest.id === 'a');
  let released = 0;
  runtime.attachView(first, () => { released++; });
  await runtime.replace([{...a, enabled: false},b]);
  assert.equal(released,1);
  assert.deepEqual(petIds(),['plugin:b']);
  await runtime.replace([a,{ ...a, path: '/another/a' }]);
  assert(runtime.getSnapshot().every(entry => entry.status === 'error' && /Duplicate/.test(entry.error)));
  await runtime.replace([plugin('a', ['composer.pet','message.plain']),plugin('b',['composer.pet','message.plain'])]);
  assert(runtime.getSnapshot().every(entry => entry.status === 'error' && /slot already selected/.test(entry.error)));
});

test('all built-in pets use their original eight poses and freeze on expressive frames in reduced motion', async t => {
  const [{ BUILTIN_PETS }, { poseFrame, atlasCell, ballPosition, motions }] = await loadGuiModules(t, [
    '/src/ui-plugins/composer-pet/catalog.ts', '/src/ui-plugins/composer-pet/motion.ts',
  ]);
  for (const id of BUILTIN_PETS) {
    for (const pose of ['rest','alert','happy','sleep','look','scratch','travel','play']) {
      const still = poseFrame(id,pose,0,true);
      assert.equal(poseFrame(id,pose,1260,true), still);
      const cell = atlasCell(id,pose,still);
      assert(cell.col >= 0 && cell.col < cell.cols && cell.row >= 0 && cell.row < cell.rows);
    }
    assert.notEqual(poseFrame(id,'sleep',0,false), poseFrame(id,'sleep',1100,false));
    assert.equal(atlasCell(id,'sleep',0).row,motions[id].octopus ? 3 : 2);
    const left = ballPosition(id,100,true,160,320,-1), right = ballPosition(id,100,true,160,320,1);
    assert.equal(left.x + right.x,320);
    assert.deepEqual(left, ballPosition(id,1600,true,160,320,-1));
    const rimY = motions[id].octopus ? 20 : 16, scale = motions[id].octopus ? 2.5 : 2;
    assert.equal(left.y, (rimY - motions[id].holdAt[1]) * scale);
  }
});

test('the active conversation determines the sustained pose and older skins get supported frames', async t => {
  const [{ baselineForRun, poseFrame, skinPose }] = await loadGuiModules(t, ['/src/ui-plugins/composer-pet/motion.ts']);
  for (const status of ['running', 'releasing']) assert.equal(baselineForRun(status), 'working');
  assert.equal(baselineForRun('waiting'), 'waiting');
  for (const status of [undefined, 'completed', 'cancelled', 'failed', 'indeterminate', 'releaseFailed']) {
    assert.equal(baselineForRun(status), 'rest');
  }
  for (const [activity, pose, frames] of [['working', 'alert', [0, 1]], ['waiting', 'look', [1, 2]]]) {
    assert.deepEqual(skinPose(activity), { pose, activity });
    for (const id of ['feiwan', 'jiangyuan', 'ahuang', 'sixi', 'huajuan', 'custom']) {
      const samples = new Set([0, 650, 1300, 1700, 2500, 3300].map(ms => poseFrame(id, activity, ms, false)));
      assert.deepEqual([...samples].sort(), frames);
      assert.equal(poseFrame(id, activity, 0, true), poseFrame(id, activity, 90000, true));
    }
  }
  for (const pose of ['rest', 'alert', 'look', 'sleep', 'happy', 'travel', 'play', 'scratch']) {
    assert.deepEqual(skinPose(pose), { pose });
  }
});

test('the selected octopuses keep stored skin choices and separate input, work, waiting and scratching artwork', async t => {
  const [{ BUILTIN_PETS, canonicalPetSelection }, { atlasCell }] = await loadGuiModules(t, [
    '/src/ui-plugins/composer-pet/catalog.ts', '/src/ui-plugins/composer-pet/motion.ts',
  ]);
  assert.deepEqual(BUILTIN_PETS, ['feiwan', 'jiangyuan', 'ahuang', 'sixi', 'huajuan']);
  for (const id of ['feiwan', 'jiangyuan']) {
    for (const suffix of ['', '-beard', '-beard-hands']) assert.equal(canonicalPetSelection(id + suffix), id);
    for (const frame of [0, 1, 2]) {
      assert.deepEqual(atlasCell(id, 'alert', frame), { sheet: 'typing', row: 0, col: frame, cols: 3, rows: 1 });
      assert.deepEqual(atlasCell(id, 'scratch', frame), { sheet: 'play', row: 1, col: frame, cols: 3, rows: 4 });
    }
    for (const frame of [0, 1]) {
      assert.deepEqual(atlasCell(id, 'alert', frame, 'working'), { sheet: 'base', row: 1, col: frame, cols: 2, rows: 5 });
      assert.deepEqual(atlasCell(id, 'look', frame + 1, 'waiting'), { sheet: 'base', row: 4, col: frame, cols: 2, rows: 5 });
    }
    for (const [suffix, width, height] of [['',240,500], ['-typing',360,100], ['-play',360,400]]) {
      const png = await readFile(new URL('../src/ui-plugins/composer-pet/sprites/' + id + suffix + '.png', import.meta.url));
      assert.deepEqual([png.readUInt32BE(16), png.readUInt32BE(20)], [width,height]);
    }
  }
  for (const choice of ['off', 'ahuang', 'plugin:feiwan-beard', 'new-pet']) assert.equal(canonicalPetSelection(choice), choice);
  assert.equal(atlasCell('ahuang', 'alert', 1).sheet, 'base');
});

test('desktop taps preserve a greeting and ball play and distinguish the head and feet', async t => {
  const [{ tapReaction }] = await loadGuiModules(t, ['/src/ui-plugins/composer-pet/gestures.ts']);
  for (const [height, reaction] of [[.25, 'pat'], [.5, 'greet'], [.8, 'hop']]) {
    assert.equal(tapReaction(1, height), reaction);
    assert.equal(tapReaction(2, height), 'play');
  }
});

test('a native pet menu waits for release and never opens for a cancelled press', async t => {
  const [{ bindDesktopPetMenu }] = await loadGuiModules(t, ['/src/ui-plugins/composer-pet/gestures.ts']);
  const rail = new EventTarget(), opened = [];
  rail.setPointerCapture = () => {};
  const unbind = bindDesktopPetMenu(rail, (x, y) => opened.push([x, y]));
  t.after(unbind);
  const emit = (type, fields = {}) => rail.dispatchEvent(Object.assign(new Event(type, { cancelable: true }), {
    button: 2, pointerId: 1, clientX: 33, clientY: 41, ...fields,
  }));
  emit('pointerdown');
  emit('contextmenu');
  assert.deepEqual(opened, [], 'WebKit must receive the release before AppKit starts tracking the menu');
  emit('pointerup', { clientY: 45 });
  assert.deepEqual(opened.splice(0), [[33, 41]]);

  emit('pointerdown', { button: 0, ctrlKey: true });
  emit('contextmenu');
  emit('pointercancel');
  emit('pointerup');
  assert.deepEqual(opened, []);
  emit('pointerdown');
  emit('pointerup');
  emit('contextmenu');
  assert.deepEqual(opened, [[33, 41]], 'a menu requested after release opens immediately');
});

test('cancelling a visible cross-screen move parks the pet without saving a drop', async t => {
  const [{ desktopDrag }] = await loadGuiModules(t, ['/src/ui-plugins/composer-pet/gestures.ts']);
  const frames = new Map(), moves = [];
  let next = 0;
  const drag = desktopDrag((grab, dropped) => moves.push([grab, dropped]), {
    requestAnimationFrame(callback) { frames.set(++next, callback); return next; },
    cancelAnimationFrame(id) { frames.delete(id); },
  });
  const grab = [30, 40];
  drag.move(grab, false);
  drag.cancelMove();
  assert.equal(frames.size, 0);
  assert.deepEqual(moves, []);
  drag.move(grab, false);
  frames.get(next)();
  frames.clear();
  drag.move(grab, false);
  drag.cancelMove();
  drag.cancelMove();
  assert.equal(frames.size, 0);
  assert.deepEqual(moves.splice(0), [[grab, false], [null, false]]);
  drag.move(grab, false);
  drag.move(grab, true);
  drag.cancelMove();
  assert.equal(frames.size, 0);
  assert.deepEqual(moves, [[grab, true]]);
});

test('desktop dragging uses the initial grab, survives a long press, and cannot become a click', async t => {
  const [{ bindPetGestures }] = await loadGuiModules(t, ['/src/ui-plugins/composer-pet/gestures.ts']);
  const actor = new EventTarget(), controller = new AbortController(), calls = [];
  let captured = false;
  actor.setPointerCapture = () => { captured = true; };
  actor.hasPointerCapture = () => captured;
  actor.releasePointerCapture = () => { captured = false; };
  actor.getBoundingClientRect = () => ({ top: 20, height: 50 });
  const gestures = bindPetGestures(actor, controller.signal, {
    scratch: holding => calls.push(['scratch', holding]),
    tap: kind => calls.push(['tap', kind]),
    travel: direction => calls.push(['travel', direction]),
    drop: cancelled => calls.push(['drop', cancelled]),
  }, {
    move: (grab, dropped) => calls.push(['move', ...grab, dropped]),
    cancelMove: () => calls.push(['cancelMove']),
  });
  t.after(() => { gestures.cancel(); controller.abort(); });
  const emit = (type, screenX = 400, screenY = 600, clientX = 34) =>
    actor.dispatchEvent(Object.assign(new Event(type), {
      button: 0, detail: 1, isPrimary: true, pointerId: 4, clientX, clientY: 44, screenX, screenY,
    }));

  emit('pointerdown'); emit('pointermove', 402, 602); emit('pointerup'); emit('click');
  assert.deepEqual(calls.splice(0), [['tap', 'greet']]);
  emit('pointerdown'); emit('pointermove', 400, 620); emit('pointermove', 400, 600, 40);
  emit('pointerup'); emit('lostpointercapture'); emit('click');
  assert.equal(captured, false);
  assert.deepEqual(calls.splice(0), [
    ['travel', 0], ['move', 34, 44, false], ['travel', 0], ['move', 34, 44, false],
    ['move', 34, 44, true], ['drop', false],
  ]);

  emit('pointerdown');
  await new Promise(done => setTimeout(done, 500));
  emit('pointermove', 200, 610); emit('pointercancel'); emit('pointerup'); emit('click');
  assert.deepEqual(calls.splice(0), [
    ['scratch', true], ['travel', -1], ['move', 34, 44, false], ['cancelMove'], ['drop', true],
  ]);
  assert.equal(gestures.pressed(), false);
  assert.equal(captured, false);
  emit('pointerdown'); emit('lostpointercapture'); emit('click');
  assert.deepEqual(calls, []);
});

test('desktop typing forwards only phases and ends unfinished composition when the editor unmounts', async t => {
  const [{ observeTyping }] = await loadGuiModules(t, ['/src/ui-plugins/composer-pet/typing.ts']);
  const previous = globalThis.HTMLTextAreaElement;
  globalThis.HTMLTextAreaElement = class extends EventTarget {};
  t.after(() => {
    if (previous) globalThis.HTMLTextAreaElement = previous;
    else delete globalThis.HTMLTextAreaElement;
  });
  const editor = new HTMLTextAreaElement(), sent = [];
  editor.value = 'private draft';
  const dispose = observeTyping(editor, (...args) => sent.push(args));
  const send = name => editor.dispatchEvent(Object.assign(new Event(name), { data: editor.value }));
  send('compositionstart'); send('input'); send('compositionend'); send('focusout');
  send('compositionstart'); dispose(); send('input');
  assert.deepEqual(sent, [['compositionstart'], ['input'], ['compositionend'], ['compositionstart'], ['focusout']]);
});

test('pet lists only navigable live chats, prioritizes decisions and keeps duplicate titles addressable', async t => {
  const [{ petActivity, sameActivity }] = await loadGuiModules(t, ['/src/ui-plugins/composer-pet/activity.ts']);
  const catalog = { projects: [{ id: 'p', title: 'A & B' }], sessions: [
    { id: 'session:111111', title: 'First\nchat', projectId: 'p' },
    { id: 'session:222222', title: 'First chat', projectId: 'p' },
    { id: 'decision', title: 'Review' }, { id: 'cleanup', title: 'Closing' },
    { id: 'finished', title: 'Past' }, { id: 'missing', title: 'No data' },
  ] };
  const running = { run: { status: 'running' } };
  const statuses = {
    'session:111111': running, 'session:222222': running,
    decision: { run: { status: 'waiting', waitingReason: 'approval' } },
    cleanup: { run: { status: 'releasing' } }, finished: { run: { status: 'completed' } },
    outsideCatalog: running,
  };
  const first = petActivity(catalog, statuses, 'zh-CN');
  assert.equal(first.baseline, 'waiting');
  assert.deepEqual(first.sessions.map(s => s.id), ['decision', 'session:111111', 'session:222222', 'cleanup']);
  assert.deepEqual(first.sessions.map(s => s.heading), ['等待授权', '运行中', undefined, '正在释放资源']);
  assert.deepEqual(first.sessions.map(s => s.label), ['Review', 'First chat · A & B #111111', 'First chat · A & B #222222', 'Closing']);
  assert.equal(first.sessions[0].cardTitle, 'Review');
  assert.ok(first.sessions.slice(1).every(row => !('cardTitle' in row)));
  assert.ok(sameActivity(first, petActivity(catalog, { ...statuses, decision: { ...statuses.decision, revision: 36 } }, 'zh-CN')));
  const next = petActivity(catalog, { ...statuses, decision: { run: null } }, 'en-US');
  assert.equal(next.baseline, 'working');
  assert.equal(sameActivity(first, next), false);
  assert.equal(next.sessions[0].heading, 'Running');
  assert.equal(next.sessions[0].label, 'First chat · A & B #111111');
  assert.equal(next.sessions[0].cardTitle, 'First chat · A & B #111111');
  for (const status of ['completed', 'failed', 'cancelled', 'indeterminate', 'releaseFailed']) {
    assert.deepEqual(petActivity(catalog, { decision: { run: { status } } }, 'zh-CN'), { baseline: 'rest', sessions: [] });
  }
});

test('desktop activity shortens wide titles and adds project context only for ambiguous rows', async t => {
  const [{ petActivity, sameActivity }] = await loadGuiModules(t, ['/src/ui-plugins/composer-pet/activity.ts']);
  const sessions = [
    { id: 'first', title: 'Editor 查看已归档文档的布局', projectId: 'a' },
    { id: 'other', title: 'Editor 查看已归档文档的字体', projectId: 'b' },
  ];
  const catalog = { projects: [{ id: 'a', title: 'Notes' }, { id: 'b', title: 'Editor' }], sessions };
  const running = { run: { status: 'running' } };
  const one = petActivity(catalog, { first: running }, 'zh-CN');
  assert.deepEqual(one.sessions, [{ id: 'first', heading: '运行中', label: 'Editor 查看已归档文档…', cardTitle: 'Editor 查看已归档文档的布局' }]);
  assert.ok(sameActivity(one, petActivity({ ...catalog, projects: [] }, { first: running }, 'zh-CN')));
  const both = petActivity(catalog, { first: running, other: running }, 'zh-CN');
  assert.deepEqual(both.sessions.map(row => row.id), ['first', 'other']);
  assert.match(both.sessions[0].label, /… · Notes$/);
  assert.match(both.sessions[1].label, /… · Editor$/);
  assert.equal(both.sessions[0].cardTitle, 'Editor 查看已归档文档的布局 · Notes');
  assert.ok(!('cardTitle' in both.sessions[1]));
});

test('a rename beyond the menu budget refreshes only the pinned title, keeping it on one line', async t => {
  const [{ petActivity }, { createDesktopPetPublisher }] = await loadGuiModules(t, [
    '/src/ui-plugins/composer-pet/activity.ts', '/src/ui-plugins/composer-pet/desktopPublisher.ts',
  ]);
  const sent = [];
  const publish = createDesktopPetPublisher(assert.ifError, async next => { sent.push(next.sessions[0]); });
  const pet = { id: 'ahuang', size: 100, language: 'zh-CN', choices: [] };
  for (const end of ['布局', '样式', '样式']) {
    const catalog = { projects: [], sessions: [{ id: 's', title: `  检查桌面会话状态栏中英文\n\0 ${end} 👩‍💻  ` }] };
    await publish({ ...pet, ...petActivity(catalog, { s: { run: { status: 'running' } } }, 'zh-CN') });
  }
  assert.deepEqual(sent.map(row => row.cardTitle), ['检查桌面会话状态栏中英文 布局 👩‍💻', '检查桌面会话状态栏中英文 样式 👩‍💻']);
  assert.equal(sent[0].label, sent[1].label);
  assert.match(sent[0].label, /…$/);
});

test('pet activity groups interleaved statuses, and a changed heading alone refreshes the menu', async t => {
  const [{ petActivity, sameActivity }] = await loadGuiModules(t, ['/src/ui-plugins/composer-pet/activity.ts']);
  const catalog = { projects: [], sessions: ['a', 'b', 'c', 'd', 'e'].map(id => ({ id, title: id })) };
  const running = { run: { status: 'running' } }, releasing = { run: { status: 'releasing' } };
  const approval = { run: { status: 'waiting', waitingReason: 'approval' } };
  const statuses = { a: running, b: approval, c: releasing, d: running, e: approval };
  const result = petActivity(catalog, statuses, 'zh-CN');
  assert.deepEqual(result.sessions.map(row => [row.id, row.heading]), [
    ['b', '等待授权'], ['e', undefined], ['a', '运行中'], ['d', undefined], ['c', '正在释放资源'],
  ]);
  assert.equal(sameActivity(petActivity(catalog, { a: running }, 'zh-CN'), petActivity(catalog, { a: releasing }, 'zh-CN')), false);
});

test('pet labels keep whole graphemes, fit short titles and sanitize a blank title', async t => {
  const [{ petActivity }] = await loadGuiModules(t, ['/src/ui-plugins/composer-pet/activity.ts']);
  const label = title => petActivity({ projects: [], sessions: [{ id: 's', title }] },
    { s: { run: { status: 'running' } } }, 'en-US').sessions[0].label;
  assert.match(label('short\n\0 title'), /short title$/);
  assert.match(label('\0\n '), /New chat$/);
  assert.ok(label('a'.repeat(24)).endsWith('a'.repeat(24)));
  assert.ok(label('b'.repeat(100)).endsWith('b'.repeat(22) + '…'));
  assert.ok(label('文'.repeat(10) + '👩‍💻' + '文末').endsWith('文'.repeat(10) + '👩‍💻…'));
});

test('a readiness failure restores the embedded pet without affecting a later window', async t => {
  const [{ createDesktopPetPublisher }] = await loadGuiModules(t, ['/src/ui-plugins/composer-pet/desktopPublisher.ts']);
  const changes = [], calls = [];
  const publish = createDesktopPetPublisher(error => changes.push(error), async (appearance, failed) => {
    calls.push({ appearance, failed });
  });
  const pet = { id: 'ahuang', language: 'zh-CN', choices: [], baseline: 'rest', sessions: [] };
  await publish(pet);
  await publish({ ...pet });
  assert.equal(calls.length, 1, 'a duplicate activity notification keeps the existing channel');
  calls[0].failed('monitor unavailable');
  assert.equal(changes.at(-1), 'monitor unavailable');
  await publish(pet);
  assert.equal(calls.length, 2, 'a failed creation can be retried even with an unchanged appearance');
  assert.equal(changes.at(-1), null);
  calls[0].failed('old window');
  await publish(null);
  calls[1].failed('disabled window');
  assert.equal(changes.at(-1), null);
  assert.equal(calls.at(-1).appearance, null);
});

test('ready can fail before creation returns, or while a replacement is queued', async t => {
  const [{ createDesktopPetPublisher }] = await loadGuiModules(t, ['/src/ui-plugins/composer-pet/desktopPublisher.ts']);
  const changes = [], calls = [];
  const opening = Promise.withResolvers();
  const publish = createDesktopPetPublisher(error => changes.push(error), async (appearance, failed) => {
    calls.push(appearance.id);
    if (appearance.id === 'ahuang') {
      failed('placement failed');
      await opening.promise;
    } else throw new Error('creation rejected');
  });
  const pet = { id: 'ahuang', language: 'zh-CN', choices: [], baseline: 'rest', sessions: [] };
  const first = publish(pet);
  const second = publish({ ...pet, id: 'sixi' });
  await Promise.resolve();
  assert.deepEqual(calls, ['ahuang']);
  opening.resolve();
  await Promise.all([first, second]);
  assert.deepEqual(changes, ['placement failed', 'creation rejected']);
});

test('size changes reach the current desktop pet and survive a skin change without duplicate updates', async t => {
  const [{ createDesktopPetPublisher }] = await loadGuiModules(t, ['/src/ui-plugins/composer-pet/desktopPublisher.ts']);
  const changes = [];
  const publish = createDesktopPetPublisher(assert.ifError, async next => { changes.push([next.id, next.size]); });
  const pet = { id: 'ahuang', language: 'zh-CN', choices: [], baseline: 'rest', sessions: [] };
  for (const size of [100, 75, 75, 200]) await publish({ ...pet, size });
  await publish({ ...pet, id: 'feiwan', size: 200 });
  assert.deepEqual(changes, [['ahuang', 100], ['ahuang', 75], ['ahuang', 200], ['feiwan', 200]]);
});

test('an older setting or malformed value keeps a usable default size', async t => {
  const [{ petSize }] = await loadGuiModules(t, ['/src/ui-plugins/composer-pet/catalog.ts']);
  for (const saved of [undefined, null, '150', NaN, Infinity, 0, 74, 201, 102.5]) assert.equal(petSize(saved), 100);
  for (const saved of [75, 100, 125, 200]) assert.equal(petSize(saved), saved);
});
