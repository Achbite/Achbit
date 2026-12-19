import assert from 'node:assert/strict';

// A production workbench/store; only the peer's published facts and command receipts are controlled.
export async function checkApprovalMessages({ navigate, evaluate, click, key, type, cmd, frame, until, record }) {
  const action = id => `[data-ui-action="composer.controls.${id}"]`;
  const input = action('input'), message = action('show-message'), permission = action('show-approval'), decision = action('show-text-decision');
  const q = s => `document.querySelector(${JSON.stringify(s)})`, f='window.echoFixture';
  const set = (phase, kind) => evaluate(`${f}.setApproval(${JSON.stringify(phase)},${JSON.stringify(kind) ?? 'undefined'})`);
  const value = () => evaluate(`${q(input)}.value`);
  const card = '.local-agent__decision-card .local-agent__decision', answer = '.local-agent__question-card textarea';
  const stacked = async () => {
    await until(`${q(card)} && ${q(input)}`);
    assert.equal(await evaluate(`!!${q(message)}`), false);
    assert.ok(await evaluate(`${q(card)}.getBoundingClientRect().bottom <= ${q(input)}.getBoundingClientRect().top && !${q(input)}.disabled`));
  };
  const write = async () => { await click(message); await until(`document.activeElement === ${q(input)} && ${q(message)}.getAttribute('aria-pressed')==='true'`); await frame(); };
  await navigate('send-echo', {scene:'approval-message'});
  await set('human'); await until(q('[data-ui-action="composer.decision.allow"]'));
  // Focusing the card never replaces or submits the ordinary draft.
  await stacked();
  await type(input,'保留这条普通草稿');
  const selection = () => evaluate(`[${q(input)}.selectionStart,${q(input)}.selectionEnd,${q(input)}.selectionDirection]`);
  await evaluate(`${q(input)}.setSelectionRange(2,5,'backward')`); await evaluate(`${q(card)}.focus()`);
  await until(q('[data-ui-action="composer.decision.deny"]'));
  await evaluate(`${q(input)}.focus()`); await frame();
  assert.equal(await value(),'保留这条普通草稿');
  const restored = await selection();
  for (const eventType of ['keyDown', 'keyUp']) {
    await cmd('Input.dispatchKeyEvent', { type: eventType, key: 'ArrowLeft', code: 'ArrowLeft', windowsVirtualKeyCode: 37, modifiers: 8 });
  }
  assert.deepEqual({restored, extended: await selection()}, {restored: [2,5,'backward'], extended: [1,5,'backward']},
    'After returning to the draft, Shift+Left must extend from the original caret');
  let sent=0;
  const queue = async (text, enter=false) => {
    await type(input,text); if (enter) await key('Enter'); else await click(action('submit'));
    try { await until(`${f}.command()`); } catch (error) {
      await record('approval-message-missing-command', await evaluate(`({text:${q(input)}?.value,actions:${f}.attempts(),pressed:${q(message)}?.getAttribute('aria-pressed'),disabled:${q(action('submit'))}?.disabled,errors:[...document.querySelectorAll('[role="alert"],.local-agent__error')].map(el=>el.textContent),surface:document.querySelector('.local-agent__composer-content')?.innerText})`), false);
      throw error;
    }
    const outgoing=await evaluate(`${f}.command()`);
    // Keep the first receipt pending while a redundant key is delivered.
    await key('Enter'); await frame(); sent++;
    assert.deepEqual(await evaluate(`${f}.attempts().map(c=>c.type)`),Array(sent).fill('message.submit'));
    assert.equal(outgoing.text,text); assert.equal(outgoing.runId,'run:fixture'); assert.equal(outgoing.sessionId,'session:echo');
    assert.equal(outgoing.planMode,undefined); assert.equal(outgoing.profileId,undefined);
    await evaluate(`${f}.commit();${f}.reply()`); await until(`document.querySelectorAll('[data-ui-action="composer.queued-input.open"]').length === ${sent}`);
    assert.equal(await evaluate(`${f}.permission()`),'approval:fixture-read');
  };
  await queue('继续审查；这不是允许或拒绝。',true); await stacked();
  await record('approval-message-human-queue',{attempts:await evaluate(`${f}.attempts()`),permission:await evaluate(`${f}.permission()`)},true);
  for(const kind of ['question','plan']) {
    await set('human',kind); await until(q(decision)); await click(decision);
    const editor = kind === 'question' ? answer : input;
    await until(q(editor)); await type(editor,'只给这个决定的草稿');
    if(kind==='plan') await write();
    else {
      assert.ok(await evaluate(`${q(editor)} !== ${q(input)} && ${q(editor)}.getBoundingClientRect().bottom < ${q(input)}.getBoundingClientRect().top`));
      await click(permission); await stacked();
    }
    assert.equal(await value(),''); await queue(`/plan 留在队列 ${kind}`);
    await click(decision); await until(`${q(editor)}?.value === '只给这个决定的草稿'`);
    await click(permission); assert.ok(await evaluate(`!!${q('[data-ui-action="composer.decision.deny"]')}`));
    await record(`approval-message-separate-${kind}`,{pending:await evaluate(`${f}.permission()`),commands:sent},true);
  }
  await set('automatic'); await until(q(input)); assert.equal(await evaluate(`!!${q(permission)}`),false);
  await queue('自动审查也不阻止留言',true);
  await type(input,'交接草稿'); await evaluate(`void (window.originalApprovalEditor=${q(input)})`);
  await cmd('Input.imeSetComposition',{text:'bu',selectionStart:2,selectionEnd:2});
  await set('human'); await stacked();
  assert.ok(await evaluate(`document.activeElement===originalApprovalEditor && originalApprovalEditor===${q(input)}`));
  await cmd('Input.insertText',{text:'补'}); await frame(); assert.equal(await value(),'交接草稿补');
  assert.equal(await evaluate(`${f}.attempts().length`),sent);
  await stacked(); await until(q('[data-ui-action="composer.decision.allow"]'));
  await record('approval-message-automatic-handoff-ime',{commands:sent,keptEditor:true,actualPermission:await evaluate(`${f}.permission()`)},true);

  await navigate('composer');
  await evaluate(`(() => {
    const mode = document.querySelector('select[aria-label="检查模式"]');
    mode.value = 'blocking';
    mode.dispatchEvent(new Event('change', { bubbles: true }));
  })()`);
  const question = '.local-agent__question-card';
  await until(q(question + ' .local-agent__question-choice'));
  const layout = await evaluate(`(() => {
    const card = document.querySelector('${question}');
    const markers = [...card.querySelectorAll('.local-agent__question-option-marker')];
    const rows = markers.map(marker => marker.parentElement.getBoundingClientRect());
    const form = card.querySelector('textarea')?.getBoundingClientRect();
    return {
      numbers: markers.filter(marker => marker.offsetWidth > 0).map(marker => marker.innerText),
      stacked: rows.every((r,i) => !i || r.left === rows[0].left && r.top >= rows[i-1].bottom),
      writable: !!form && form.top >= rows.at(-1).bottom && form.bottom <= card.getBoundingClientRect().bottom,
    };
  })()`);
  await record('numbered-question-and-editor', layout, layout.numbers.join() === '1,2,3' && layout.stacked && layout.writable);
  await click(question + ' .local-agent__question-choice:nth-child(2)');
  await until(`document.querySelector('.fixture-result').textContent.includes('question:debug-scope → tools')`);
}
