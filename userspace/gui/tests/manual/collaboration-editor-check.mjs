import assert from 'node:assert/strict';

// TCR: .task-artifacts/T-069-GUI_Design_Audit-20261210/plugin-architecture/修复-TCR.md
export async function checkCollaborationEditors({ navigate, evaluate, until, click, key, cmd, record }) {
  const form = 'dialog[open].project-editor-layer';
  const visibleForm = 'document.querySelector(' + JSON.stringify(form) + ')';
  const waitGuard = state => until(state === 'clean' ? 'window.editorFixture.guards().length === 0' :
    'window.editorFixture.guards().length === 1 && window.editorFixture.guards()[0].busy === ' + (state === 'saving'));
  const waitSaved = async () => { await until('!' + visibleForm); await waitGuard('clean'); };
  const submit = () => click(form + ' button[type="submit"]');
  async function write(selector, value) {
    await evaluate(`(() => {
      const field = document.querySelector(${JSON.stringify(form + ' ' + selector)});
      if (field instanceof HTMLSelectElement) {
        field.value = ${JSON.stringify(value)};
        field.dispatchEvent(new Event('change', {bubbles:true}));
      } else {
        Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), 'value').set.call(field, ${JSON.stringify(value)});
        field.dispatchEvent(new Event('input', {bubbles:true}));
      }
    })()`);
  }
  const valueOf = selector => evaluate('document.querySelector(' + JSON.stringify(form + ' ' + selector) + ').value');
  const finish = success => evaluate('window.editorFixture.finish(' + success + ')');
  const view = async (editor, lang = 'en-US') => {
    await navigate('settings-layout', { editor, lang });
    await until('window.editorFixture');
  };

  const cases = [
    ['member', 'input[data-editor-focus]', 'Revised name', 'member.save'],
    ['dispatch', 'textarea', 'Review the draft', 'task.create'],
    ['review', 'input[type="number"]', '420', 'reviewRoute.save'],
    ['template', 'input[data-editor-focus]', 'Revised team', 'template.save'],
    ['apply', 'select[data-editor-focus]', 'template', 'template.apply'],
    ['registration', 'input[data-editor-focus]', 'Revised runner', 'registry.save'],
    ['duty', 'input[data-editor-focus]', 'Revised duty', 'rule.save'],
  ];
  for (const [editor, selector, revised, command] of cases) {
    await view(editor);
    if (editor === 'review') { await click('.project-review-routes > summary'); await click('.project-governance-row button'); }
    if (editor === 'template' || editor === 'registration') {
      await until("Array.from(document.querySelectorAll('.project-registry-layout button')).some(b => b.textContent.trim() === 'Edit')");
      await evaluate("Array.from(document.querySelectorAll('.project-registry-layout button')).find(b => b.textContent.trim() === 'Edit').click()");
    }
    await until(visibleForm); await waitGuard('clean');
    const original = await valueOf(selector);
    await write(selector, revised); await waitGuard('dirty');
    assert.equal(await evaluate('window.editorFixture.refresh().status'), 'needsUser');
    await write(selector, original); await waitGuard('clean');
    await write(selector, revised);
    if (editor === 'dispatch') await write('select', 'member');
    if (editor === 'duty') {
      await evaluate('window.editorFixture.requestReload()'); await until("document.querySelectorAll('dialog[open]').length === 2");
      await click('dialog[aria-label="Reload interface"] footer button'); assert.equal(await valueOf(selector), revised);
    }
    await submit(); await waitGuard('saving');
    assert.equal(await evaluate('window.editorFixture.requests.at(-1).action'), command);
    await finish(false); await until(visibleForm + '.querySelector("[role=alert]")'); await waitGuard('dirty');
    assert.equal(await valueOf(selector), revised);
    await submit(); await waitGuard('saving'); await finish(true); await waitSaved();
    await record('reload-guard-' + editor, { command, unchanged: true, reverted: true, blockedDuringSave: true, failedDraftRetained: true }, true);
  }

  const events = ['message.sent', 'run.settled', 'agent.task.completed', 'source.received'];
  const eventField = 'select:has(option[value="message.sent"])';
  for (const lang of ['zh-CN', 'en-US']) {
    await view('duty', lang); await until(visibleForm);
    const choices = await evaluate(`[...document.querySelector(${JSON.stringify(form + ' ' + eventField)}).options].filter(o => o.value).map(o => [o.value, o.textContent])`);
    assert.deepEqual(choices.map(([id]) => id), events);
    assert.ok(choices.every(([id,label]) => label && id !== label));
    assert.equal(await valueOf(eventField), 'message.sent');
    for (const [i, id] of events.entries()) {
      await write(eventField, id); await submit(); await waitGuard('saving');
      assert.equal(await evaluate('window.editorFixture.requests.at(-1).entity.eventType'), id);
      await finish(i === events.length - 1);
      if (i < events.length - 1) await until(visibleForm + '.getAttribute("open") !== null && ' + visibleForm + '.querySelector("[role=alert]")');
    }
    await waitSaved(); await record('duty-event-ids-' + lang, { ids: events, labels: choices.map(([, label]) => label) }, true);
  }
  await view('policy');
  const toggle = ".collaboration-settings input[role='switch']";
  await until('document.querySelector(' + JSON.stringify(toggle) + ')');
  const help = await evaluate(`document.querySelector(${JSON.stringify(toggle)}).getAttribute('aria-describedby').split(' ').map(id => document.getElementById(id).textContent)`);
  assert.equal(help.length, 2); assert.ok(help.every(Boolean)); assert.match(help[1], /registered/i);
  await record('team-policy-context', {help}, true);

  await view('reasoning'); await until("document.querySelector('#before')");
  await evaluate("document.querySelector('#before').focus()"); await key('Tab');
  const active = () => evaluate("document.activeElement.matches('input[type=radio]:checked') && document.activeElement.value");
  assert.equal(await active(), 'segments');
  for (const [name, keyCode, expected] of [['ArrowDown',40,'slider'], ['ArrowUp',38,'segments'], ['ArrowLeft',37,'slider'],
    ['ArrowRight',39,'segments'], ['End',35,'slider'], ['Home',36,'segments']]) {
    for (const type of ['keyDown','keyUp']) await cmd('Input.dispatchKeyEvent',{type,key:name,code:name,windowsVirtualKeyCode:keyCode});
    await until(`document.activeElement.matches('input:checked') && document.activeElement.value === ${JSON.stringify(expected)}`);
  }
  await key('Tab'); assert.equal(await evaluate('document.activeElement.id'), 'after');
  await key('Tab', 'Tab', 8); assert.equal(await active(), 'segments');
  await record('reasoning-radio-keyboard', {oneTabStop:true,bothAxes:true,homeEnd:true}, true);
}
