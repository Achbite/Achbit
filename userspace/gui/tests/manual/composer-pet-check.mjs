import assert from 'node:assert/strict';

export async function checkComposerPet({ navigate, evaluate, cmd, until, click, key, record }) {
  async function openComposer() {
    await navigate('composer', { pet: '1' });
    await evaluate(`(() => { const mode = document.querySelector('select[aria-label="检查模式"]'); mode.value = 'message'; mode.dispatchEvent(new Event('change', { bubbles: true })); })()`);
  }
  await openComposer();
  const input = '.local-agent__composer > textarea';
  const actor = '.composer-pet__actor';
  const menu = '[role="menu"].composer-pet-menu';
  const pose = "document.querySelector('.composer-pet').dataset.pose";
  const center = () => evaluate(`(() => { const r = document.querySelector('${actor}').getBoundingClientRect(); return r.left + r.width / 2; })()`);
  const draftState = () => evaluate(`(() => {
    const e = document.querySelector('${input}');
    return [e.value, document.activeElement === e, e.selectionStart, e.selectionEnd, e.selectionDirection];
  })()`);
  const mouse = (type, x, y, buttons = 0, modifiers = 0) => cmd('Input.dispatchMouseEvent', {
    type, x, y, button: 'left', buttons, clickCount: 1, modifiers,
  });
  async function clickAt(x, y, modifiers = 0) {
    await mouse('mouseMoved', x, y, 0, modifiers);
    await mouse('mousePressed', x, y, 1, modifiers);
    await mouse('mouseReleased', x, y, 0, modifiers);
  }
  async function assertParked(x) {
    await evaluate('new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)))');
    assert.notEqual(await evaluate(pose), 'travel');
    assert.equal(await center(), x);
  }
  async function arrive(x, y) {
    await clickAt(x, y);
    await until(`${pose} === 'travel'`);
    await until(`${pose} === 'rest'`);
    const arrived = await center();
    assert.ok(Math.abs(arrived - x) <= 2, 'pet reaches the marked column');
    return arrived;
  }

  await until(`document.querySelector('${actor}')`);
  // Loading the hint font moves the editor rim relative to the fixed click coordinates.
  await evaluate('document.fonts.ready.then(() => true)');
  const start = await center();
  const editorBounds = () => evaluate(`(() => {
    const r = document.querySelector('.local-agent__composer').getBoundingClientRect();
    return { left: r.left + 34, right: r.right - 34, endCap: r.right - 8, top: r.top, bottom: r.bottom };
  })()`);
  const idle = await editorBounds();
  await click(input);
  await until(`!document.querySelector('${input}').getAnimations().length &&
    !document.querySelector('${input}').closest('.local-agent__composer-shell').getAnimations().length`);
  const edge = await editorBounds();
  assert.ok(edge.top < idle.top && edge.bottom === idle.bottom, 'focus expands toward the conversation');
  const callY = edge.top - 9;
  await assertParked(start);
  assert.equal((await draftState())[1], true);
  await cmd('Input.insertText', { text: 'Keep my draft' });
  await until(`${pose} === 'alert'`);
  assert.equal(await center(), start);

  for (const dy of [2, 0, -2, -21]) {
    await clickAt(edge.left, edge.top + dy);
    await assertParked(start);
  }
  // The lower edge of the pet artwork can overlap the box. A click there still edits the draft.
  await clickAt(start, edge.top + 2);
  assert.equal((await draftState())[1], true);
  await assertParked(start);

  await evaluate(`document.querySelector('${input}').setSelectionRange(2, 6, 'backward')`);
  const draft = await draftState();
  assert.deepEqual(draft, ['Keep my draft', true, 2, 6, 'backward']);
  const first = await arrive(edge.left, callY);
  assert.deepEqual(await draftState(), draft);
  const point = await evaluate(`(() => { const r = document.querySelector('${actor}').getBoundingClientRect(); return { x:r.x+r.width/2, y:r.y+r.height/2 }; })()`);
  for (const type of ['mousePressed', 'mouseReleased']) {
    await cmd('Input.dispatchMouseEvent', { type, button: 'right', clickCount: 1, ...point });
  }
  await until(`document.querySelector('${menu}')`);
  const options = await evaluate(`[...document.querySelectorAll('${menu} [role="menuitemradio"]')].map(row=>row.textContent)`);
  assert.deepEqual(options, ['绯丸','绛渊','阿黄','四喜','花卷']);
  assert.equal(await evaluate(`document.querySelector('${menu} [aria-checked="true"]').textContent`), '绯丸');
  assert.ok(await evaluate(`document.querySelector('${menu}').textContent.includes('关闭桌宠')`));
  // Right-click the uncovered part of the same pet while the menu owns focus.
  const second = { x: point.x - 15, y: point.y - 9 };
  for (const type of ['mousePressed', 'mouseReleased']) {
    await cmd('Input.dispatchMouseEvent', { type, button: 'right', clickCount: 1, ...second });
  }
  await until(`Math.abs((document.querySelector('${menu}')?.getBoundingClientRect().left ?? -1000) - ${second.x}) < 2`);
  await key('Escape');
  await until(`!document.querySelector('${menu}')`);
  assert.deepEqual(await draftState(), draft);

  const textRow = await evaluate(`(() => {
    const field = document.querySelector('${input}'), rect = field.getBoundingClientRect(), style = getComputedStyle(field);
    return { left: rect.left + parseFloat(style.paddingLeft) + 1,
      y: rect.top + parseFloat(style.paddingTop) + parseFloat(style.lineHeight) / 2 };
  })()`);
  await clickAt(edge.right, textRow.y);
  const caret = await draftState();
  assert.equal(caret[1], true);
  assert.equal(caret[2], caret[3]);
  await assertParked(first);

  await mouse('mousePressed', textRow.left, textRow.y, 1);
  for (const offset of [8, 22, 36, 50]) await mouse('mouseMoved', textRow.left + offset, textRow.y, 1);
  await mouse('mouseReleased', textRow.left + 50, textRow.y);
  const [, focused, from, to] = await draftState();
  const selected = draft[0].slice(from, to);
  assert.ok(focused && selected.length > 1, 'native pointer drag selects draft text');
  await assertParked(first);
  const arrived = await arrive(edge.right, callY);
  assert.deepEqual((await draftState()).slice(1, 4), [true, from, to]);

  // A drag (even back to its start), a cancelled press, and a modified click all leave the pet parked.
  await mouse('mousePressed', edge.left, callY, 1);
  await mouse('mouseMoved', edge.left + 24, callY, 1);
  await mouse('mouseMoved', edge.left, callY, 1);
  await mouse('mouseReleased', edge.left, callY);
  await assertParked(arrived);
  await mouse('mousePressed', edge.left, callY, 1);
  await mouse('mouseMoved', edge.left, edge.top + 12, 1);
  await mouse('mouseReleased', edge.left, edge.top + 12);
  await assertParked(arrived);
  await clickAt(edge.endCap, callY);
  await assertParked(arrived);
  await clickAt(edge.left, callY, 8); // Shift
  await assertParked(arrived);

  await record('composer-pet-above-composer-and-menu', { options, draft, selected, start, first, arrived, edge, callY }, true);
  await openComposer();
  await until(`document.querySelector('.composer-pet[data-positioned]')`);
  await assertParked(arrived);
  await record('composer-pet-position-after-reload', { arrived, restored: await center() }, true);
  await checkWorkLifecycle({ evaluate, cmd, until, click, key, record });
}

async function checkWorkLifecycle({ evaluate, cmd, until, click, key, record }) {
  const actor = '.composer-pet__actor', input = '.local-agent__composer > textarea';
  const pose = "document.querySelector('.composer-pet')?.dataset.pose";
  const expectPose = value => until(`${pose} === ${JSON.stringify(value)}`);
  async function runMode(value) {
    await evaluate(`(() => { const field = document.querySelector('select[aria-label="检查模式"]');
      field.value = ${JSON.stringify(value)}; field.dispatchEvent(new Event('change', { bubbles: true })); })()`);
  }
  const pause = ms => evaluate(`new Promise(resolve => setTimeout(resolve, ${ms}))`);
  async function menu() {
    const point = await evaluate(`(() => { const r = document.querySelector('${actor}').getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 }; })()`);
    for (const type of ['mousePressed', 'mouseReleased']) await cmd('Input.dispatchMouseEvent', { type, button: 'right', clickCount: 1, ...point });
    await until("document.querySelector('.composer-pet-menu')");
    return '.composer-pet-menu [role="menuitem"]';
  }
  await click(await menu());
  await expectPose('sleep');
  await runMode('running');
  await expectPose('working');
  const samples = await evaluate(`new Promise(resolve => {
    const rail = document.querySelector('.composer-pet'), sprite = rail.querySelector('.composer-pet__sprite');
    const states = new Set([rail.dataset.pose]), frames = new Set([sprite.style.backgroundPosition]);
    const observer = new MutationObserver(() => { states.add(rail.dataset.pose); frames.add(sprite.style.backgroundPosition); });
    observer.observe(rail, { attributes: true, attributeFilter: ['data-pose'] });
    observer.observe(sprite, { attributes: true, attributeFilter: ['style'] });
    setTimeout(() => { observer.disconnect(); resolve({ states: [...states], frames: [...frames] }); }, 9800);
  })`);
  assert.deepEqual(samples.states, ['working']);
  assert.equal(samples.frames.length, 2, 'the pet keeps working past the idle sleep deadline');
  const sleepButton = await menu();
  assert.equal(await evaluate(`document.querySelector('${sleepButton}').disabled`), true);
  await key('Escape');
  const sprite = "document.querySelector('.composer-pet__sprite').style";
  const position = () => evaluate(sprite + '.backgroundPositionX');
  await click(input); await cmd('Input.insertText', { text: 'a' });
  await expectPose('alert');
  assert.equal(await evaluate(sprite + '.backgroundSize'), '300% 100%');
  assert.ok(await evaluate(`document.querySelector('.composer-pet__sprite').getBoundingClientRect().bottom + 4 <=
    document.querySelector('.local-agent__composer').getBoundingClientRect().top`), 'the bottom keyboard row stays above the draft');
  const firstHand = await position();
  assert.ok(['0%', '50%'].includes(firstHand));
  await until(sprite + ".backgroundPositionX === '100%'");
  await cmd('Input.insertText', { text: 'b' });
  assert.equal(await position(), firstHand === '0%' ? '50%' : '0%', 'next input strikes with the opposite arm');
  await expectPose('working');
  assert.equal(await evaluate(sprite + '.backgroundSize'), '200% 500%');
  const face = await evaluate(`(() => { const r = document.querySelector('${actor}').getBoundingClientRect(); return { x:r.x + r.width / 2, y:r.y + r.height / 2 }; })()`);
  await cmd('Input.dispatchMouseEvent', { type: 'mousePressed', button: 'left', buttons: 1, clickCount: 1, ...face });
  await expectPose('scratch');
  assert.equal(await evaluate(sprite + '.backgroundSize'), '300% 400%');
  await cmd('Input.dispatchMouseEvent', { type: 'mouseReleased', button: 'left', clickCount: 1, ...face });
  await expectPose('working');
  await click(actor); await expectPose('happy');
  await runMode('waiting'); await expectPose('waiting');
  await runMode('releasing'); await expectPose('working');

  // Writing during a summon must leave the explicit movement free to arrive.
  await click(input);
  const call = await evaluate(`(() => {
    const r = document.querySelector('.local-agent__composer').getBoundingClientRect();
    const a = document.querySelector('${actor}').getBoundingClientRect();
    return { x: a.x > r.x + r.width / 2 ? r.x + 40 : r.right - 40, y:r.top - 9 };
  })()`);
  for (const type of ['mousePressed','mouseReleased']) await cmd('Input.dispatchMouseEvent', { type, button: 'left', clickCount: 1, ...call });
  await expectPose('travel');
  await cmd('Input.insertText', { text: 'b' });
  await expectPose('travel'); await expectPose('working');
  const center = await evaluate(`(() => {const r=document.querySelector('${actor}').getBoundingClientRect();return r.left+r.width/2;})()`);
  assert.ok(Math.abs(center - call.x) <= 2);

  await runMode('cancelled'); await expectPose('rest');
  await evaluate(`document.querySelector('${input}').dispatchEvent(new CompositionEvent('compositionstart', { bubbles:true }))`);
  await expectPose('alert'); await pause(2200); await expectPose('alert');
  await evaluate(`document.querySelector('${input}').dispatchEvent(new CompositionEvent('compositionend', { bubbles:true }))`);
  await expectPose('rest');
  await pause(400); await expectPose('rest');
  await pause(9000); await expectPose('sleep');
  assert.equal(await evaluate("document.querySelectorAll('.composer-pet__zzz i').length"), 3);
  await record('composer-pet-work-lifecycle', { samples, travelX: center, idleSleep: true }, true);
}
