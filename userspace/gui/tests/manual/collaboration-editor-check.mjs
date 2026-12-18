import assert from 'node:assert/strict';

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
    ['apply', 'select[data-editor-focus]', 'team:template', 'template.apply'],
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
    if (['member','review','duty'].includes(editor)) {
      assert.equal(await evaluate('window.editorFixture.requests.at(-1).rememberAsDefault'), false);
      assert.equal(await evaluate('window.editorFixture.requests.at(-1).scopeSessionId'), 'session');
    }
    await finish(false); await until(visibleForm + '.querySelector("[role=alert]")'); await waitGuard('dirty');
    assert.equal(await valueOf(selector), revised);
    if (['review','duty'].includes(editor)) {
      await click(form + ' .project-check');
      await record('team-default-choice-' + editor, {explicit: true}, true);
    }
    await submit(); await waitGuard('saving');
    if (['review','duty'].includes(editor)) assert.equal(await evaluate('window.editorFixture.requests.at(-1).rememberAsDefault'), true);
    if (editor === 'apply') assert.equal(await evaluate('window.editorFixture.requests.at(-1).rememberAsDefault'),false);
    await finish(true); await waitSaved();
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

  await click('.project-duty > summary');
  await click('.project-duty .project-item button:last-child');
  await until("document.querySelector('.project-duty .project-policy-feedback')?.textContent.includes('Eligible')");
  await evaluate('window.editorFixture.changeRule()');
  await until("document.querySelector('.project-duty .project-item strong')?.textContent === 'Updated'");
  assert.equal(await evaluate("!!document.querySelector('.project-duty .project-policy-feedback')"),false);
  await record('rule-preview-revision',{obsoleteResultRemoved:true},true);

  await view('model','zh-CN');
  await until("document.querySelector('.project-member-model select')");
  await record('member-model-scope', {language:'zh-CN'}, true);
  await evaluate(`(()=>{const el=document.querySelector('.project-member-model select');el.value='model:sample';el.dispatchEvent(new Event('change',{bubbles:true}));})()`);
  await until('window.editorFixture.requests.length');
  const modelSave=await evaluate('window.editorFixture.requests.at(-1)');
  assert.equal(modelSave.action,'member.save');
  assert.equal(modelSave.scopeSessionId,'session');
  assert.equal(modelSave.rememberAsDefault,false);
  assert.equal(modelSave.entity.model,'sample');
  await finish(true);

  for (const [lang, prompt] of [['zh-CN','按需求和验收标准独立审查'], ['en-US','Review independently against the request']]) {
    await view('bus', lang);
    await until("document.querySelector('.project-classic-entry')");
    await click('.project-classic-entry');
    await until(visibleForm);
    await click(form + ' .project-member-section > summary');
    const reviewer = '.project-member-fields label:last-child textarea';
    const value = await valueOf(reviewer);
    assert.ok(value.startsWith(prompt));
    await until("document.querySelector('dialog[open] .project-member-fields label:last-child textarea')?.getClientRects().length");
    await click(form + ' ' + reviewer);
    await record('classic-reviewer-prompt-' + lang, {visible:true,prompt:value}, true);
    for (const edit of ['Review the interface only', '']) {
      await write(reviewer, edit);
      assert.equal(await valueOf(reviewer),edit);
    }
  }

  await view('bus');
  await until("document.querySelector('.project-bus-heading')");
  await click('.project-bus-heading');
  const eventRows = "document.querySelectorAll('.project-bus-event')";
  await until(eventRows + '.length === 100');
  const filter = '.project-bus-filter > button';
  const reset = '.project-bus-filter-menu button[type="button"]';
  const member = '.project-bus-filter-menu input[type="checkbox"]';
  await click(filter);
  assert.equal(await evaluate(`!!document.querySelector('${reset}')`), false);
  await cmd('Input.insertText', { text: 'Assignment' });
  await until(`document.querySelector('${reset}')`);
  await click(reset);
  await until(`document.activeElement === document.querySelector('${filter}')`);
  await click(filter);
  await click(member);
  assert.ok(await evaluate(`!!document.querySelector('${reset}')`));
  await click('.project-bus-filter-menu button[type="submit"]');
  await click(filter);
  assert.ok(await evaluate(`document.querySelector('${member}').checked`));
  await click(member);
  await click(reset);
  await until(eventRows + '.length === 100');
  await click(filter);
  await record('bus-cleared-filter', {}, await evaluate(`!document.querySelector('${reset}') && !document.querySelector('${member}').checked`));
  await key('Escape');
  await click('.project-bus-tools button:nth-child(2)');
  await until(eventRows + '.length === 80');
  const bounds = async () => evaluate(`[...${eventRows}].map(e=>e.querySelector('.project-event-summary > span:last-child').textContent)`);
  assert.deepEqual(await bounds(), Array.from({length:80},(_,i)=>'Assignment #'+(101-i)));
  await record('bus-filter-latest',{latest:101,first:22},true);
  await click('.project-bus > button');
  await until(eventRows + '.length === 101');
  await evaluate('window.editorFixture.append()');
  await until(eventRows + '.length === 102');
  assert.deepEqual(await bounds(), Array.from({length:102},(_,i)=>'Assignment #'+(102-i)));
  assert.equal(await evaluate("!!document.querySelector('.project-bus > button')"),false);
  await record('bus-older-and-live',{latest:102,first:1,count:102},true);
  await evaluate('window.editorFixture.append(120)');
  await until(eventRows + '.length === 181');
  assert.deepEqual(await bounds(), [...Array.from({length:80},(_,i)=>'Assignment #'+(222-i)),
    ...Array.from({length:101},(_,i)=>'Assignment #'+(101-i))]);
  await click('.project-bus > button');
  await until(eventRows + '.length === 222');
  assert.deepEqual(await bounds(), Array.from({length:222},(_,i)=>'Assignment #'+(222-i)));
  const recovered = (await bounds()).length;
  await record('bus-bounded-tail-and-gap',{pinned:101,tail:80,recovered},recovered === 222);

  await view('reasoning'); await until("document.querySelector('#before')");
  await evaluate("document.querySelector('#before').focus()"); await key('Tab');
  const atTrigger = "document.activeElement.matches('[data-ui-action=\"settings.reasoningControl.open-style\"]')";
  const active = "document.activeElement.matches('[role=option]') && document.activeElement.dataset.choice";
  assert.ok(await evaluate(atTrigger + " && document.activeElement.textContent === 'Slider'"));
  await key('Enter');
  await until(`${active} === 'slider' && document.activeElement.getAttribute('aria-selected') === 'true'`);
  for (const [name, keyCode, expected] of [['ArrowDown',40,'segments'], ['ArrowUp',38,'slider'], ['ArrowLeft',37,'segments'],
    ['ArrowRight',39,'slider'], ['End',35,'segments'], ['Home',36,'slider']]) {
    for (const type of ['keyDown','keyUp']) await cmd('Input.dispatchKeyEvent',{type,key:name,code:name,windowsVirtualKeyCode:keyCode});
    await until(`${active} === ${JSON.stringify(expected)}`);
    assert.equal(await evaluate("document.querySelector('[role=option][aria-selected=true]').dataset.choice"), 'slider');
  }
  await key('End'); await key('Escape');
  await until(atTrigger + " && document.activeElement.textContent === 'Slider'");
  await key('Enter'); await key('End'); await key('Enter');
  await until(atTrigger + " && document.activeElement.textContent === 'Segmented buttons'");
  await key('Enter');
  await until(`${active} === 'segments' && document.activeElement.getAttribute('aria-selected') === 'true'`);
  await key('Home'); await key('Enter');
  await until(atTrigger + " && document.activeElement.textContent === 'Slider'");
  await key('Tab'); assert.equal(await evaluate('document.activeElement.id'), 'after');
  await key('Tab', 'Tab', 8); assert.ok(await evaluate(atTrigger));
  await record('reasoning-picker-keyboard', {oneTabStop:true,bothAxes:true,homeEnd:true,escape:true,committed:true}, true);
}
