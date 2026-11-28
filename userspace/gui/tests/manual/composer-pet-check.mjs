import assert from 'node:assert/strict';

export async function checkComposerPet({ navigate, evaluate, cmd, until, click, key, record }) {
  await navigate('composer', { pet: '1' });
  await evaluate(`(() => { const mode = document.querySelector('select[aria-label="检查模式"]'); mode.value = 'message'; mode.dispatchEvent(new Event('change', { bubbles: true })); })()`);
  const input = '.local-agent__composer > textarea';
  const actor = '.composer-pet__actor';
  const menu = '[role="menu"].composer-pet-menu';
  await until(`document.querySelector('${actor}')`);
  const start = await evaluate(`document.querySelector('${actor}').getBoundingClientRect().left`);
  await click(input);
  await until(`document.querySelector('.composer-pet').dataset.pose === 'travel' && document.querySelector('${actor}').getBoundingClientRect().left < ${start - 4}`);
  await until(`document.querySelector('.composer-pet').dataset.pose === 'rest'`);
  await cmd('Input.insertText', { text: 'Keep my draft' });
  await evaluate(`document.querySelector('${input}').setSelectionRange(2, 6, 'backward')`);
  const point = await evaluate(`(() => {const r=document.querySelector('${actor}').getBoundingClientRect(); return { x:r.x+r.width/2, y:r.y+r.height/2 };})()`);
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
  const draft = await evaluate(`(() => {const e=document.querySelector('${input}'); return [e.value,document.activeElement===e,e.selectionStart,e.selectionEnd,e.selectionDirection];})()`);
  assert.deepEqual(draft, ['Keep my draft',true,2,6,'backward']);
  const textRow = await evaluate(`(() => {
    const field = document.querySelector('${input}'), rect = field.getBoundingClientRect(), style = getComputedStyle(field);
    return { left:rect.left + parseFloat(style.paddingLeft) + 1, target:rect.left + rect.width * .3,
      y:rect.top + parseFloat(style.paddingTop) + parseFloat(style.lineHeight) / 2 };
  })()`);
  const mouse = (type, x, buttons) => cmd('Input.dispatchMouseEvent', {
    type, button:'left', buttons, clickCount:1, x, y:textRow.y,
  });
  await mouse('mousePressed', textRow.target, 1);
  await mouse('mouseReleased', textRow.target, 0);
  await until(`document.querySelector('.composer-pet').dataset.pose === 'travel'`);
  await until(`document.querySelector('.composer-pet').dataset.pose === 'rest'`);
  const center = () => evaluate(`(() => {const r=document.querySelector('${actor}').getBoundingClientRect();return r.left + r.width / 2;})()`);
  const arrived = await center();
  assert.ok(Math.abs(arrived - textRow.target) <= 2, 'settled pet reaches the clicked column');
  await mouse('mousePressed', textRow.left, 1);
  for (const offset of [8, 22, 36, 50]) await mouse('mouseMoved', textRow.left + offset, 1);
  await mouse('mouseReleased', textRow.left + 50, 0);
  await evaluate('new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)))');
  const selected = await evaluate(`(() => {const e=document.querySelector('${input}');return e.value.slice(e.selectionStart,e.selectionEnd);})()`);
  assert.ok(selected.length > 1, 'native pointer drag selects draft text');
  assert.equal(await center(), arrived);
  assert.notEqual(await evaluate(`document.querySelector('.composer-pet').dataset.pose`), 'travel');
  await record('composer-pet-writing-area-and-menu', { options, draft, selected, arrived }, true);
}
