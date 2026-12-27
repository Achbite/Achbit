import assert from 'node:assert/strict';

function questionLayout() {
  const list = document.querySelector('.project-questions');
  const card = list.querySelector('.local-agent__question');
  const prompt = card.querySelector('.local-agent__question-details');
  const options = card.querySelector('.local-agent__question-options');
  const form = card.querySelector('form').getBoundingClientRect();
  const box = list.getBoundingClientRect();
  const reachable = element => {
    const { x, y, width, height } = element.getBoundingClientRect();
    return element.contains(document.elementFromPoint(x + width / 2, y + height / 2));
  };
  const area = element => {
    const { x, y, width, height } = element.getBoundingClientRect();
    return { x: x + width / 2, y: y + height / 2, height, top: element.scrollTop, overflow: element.scrollHeight - element.clientHeight };
  };
  return { prompt: area(prompt), options: area(options), listTop: list.scrollTop, formTop: form.top,
    reachableChoices: [...options.querySelectorAll('.local-agent__question-choice')].filter(reachable).length,
    visible: form.bottom <= box.bottom + 1 && form.bottom <= card.getBoundingClientRect().bottom + 1
      && reachable(card.querySelector('textarea')) && reachable(card.querySelector('button[type=submit]'))
      && options.getBoundingClientRect().bottom <= form.top && options.clientHeight >= options.firstElementChild.offsetHeight };
}

export async function checkProjectQuestions({navigate,evaluate,click,key,type,frame,record,cmd,until}) {
  const viewport = (width, height) => cmd('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: false });
  await viewport(1200, 900);
  await navigate('composer');
  const select=mode=>evaluate(`(()=>{const s=document.querySelector('[aria-label="检查模式"]');s.value=${JSON.stringify(mode)};s.dispatchEvent(new Event('change',{bubbles:true}));})()`);
  await select('message');await frame();
  const ordinary='.local-agent__composer--message textarea';
  await type(ordinary,'保留主会话草稿 Draft v2');
  await select('project-questions');await frame();
  const question='.project-question-notice';
  const id=index=>evaluate(`document.querySelectorAll('${question}')[${index}].dataset.questionId`);
  const first=await id(0),second=await id(1);
  const row=id=>question+'[data-question-id="'+id+'"]';
  const value=selector=>evaluate(`document.querySelector(${JSON.stringify(selector)})?.value`);
  assert.equal(await value(ordinary),'保留主会话草稿 Draft v2');
  // Measure before click() can scroll a clipped answer into view.
  const layout = () => evaluate(`(${questionLayout})()`);
  const wheel = async ({ x, y }, selector) => {
    await cmd('Input.dispatchMouseEvent', { type: 'mouseWheel', x, y, deltaX: 0, deltaY: 240 });
    await until(`document.querySelector('.project-questions ${selector}').scrollTop > 0`);
    await frame();
  };
  await evaluate('document.fonts.ready.then(() => true)');
  const initial = await layout();
  await record('project-question-long', initial, initial.visible && initial.prompt.overflow > 0 && initial.options.overflow === 0);
  assert.ok(await evaluate(`document.querySelector('.project-questions .local-agent__question-details[tabindex="0"][role="region"]')?.ariaLabel`));
  await wheel(initial.prompt, '.local-agent__question-details');
  const read = await layout();
  assert.equal(read.formTop, initial.formTop);
  assert.equal(read.listTop, initial.listTop);
  assert.equal(read.options.top, 0);
  await click(row(first)+' .local-agent__question-details');
  await key('Tab');
  assert.ok(await evaluate(`document.activeElement.matches('.project-questions .local-agent__question-choice:first-child')`));
  try {
    await viewport(420, 680); await frame();
    const fitted = await layout();
    await record('project-question-fitted', fitted, fitted.visible && fitted.prompt.overflow > 0
      && fitted.options.overflow === 0 && fitted.reachableChoices === 3);
    // At this width the labels wrap, exercising independent option scrolling.
    await viewport(390, 680); await frame();
    const narrow = await layout();
    await record('project-question-narrow', narrow, narrow.visible && narrow.prompt.height > 0 && narrow.options.overflow > 0);
    await wheel(narrow.options, '.local-agent__question-options');
    const scrolled = await layout();
    assert.equal(scrolled.formTop, narrow.formTop);
    assert.equal(scrolled.listTop, narrow.listTop);
    assert.equal(scrolled.prompt.top, narrow.prompt.top);
    await type(row(first)+' textarea', '第一行\n第二行\n第三行\n第四行');
    const multiline = await layout();
    assert.ok(multiline.visible && multiline.formTop < narrow.formTop);
  } finally { await viewport(1200, 900); await frame(); }
  await type(row(first)+' textarea','我已核验原始证据 Evidence #27');
  await click(row(first)+' > summary');await click(row(second)+' > summary');
  assert.equal(await value(row(second)+' textarea'),'');
  await click(row(second)+' .local-agent__question-choice');
  assert.equal(await evaluate("document.querySelector('.fixture-result').textContent"),'问题：'+second+' → full');
  assert.equal(await evaluate(`document.querySelector(${JSON.stringify(row(second))})===null`),true);
  await click(row(first)+' > summary');
  const restored=await value(row(first)+' textarea');assert.equal(restored,'我已核验原始证据 Evidence #27');
  const single = await layout();
  await record('project-question-independent-drafts',{main:await value(ordinary),restored,first,second,single},single.visible && single.prompt.overflow > 0);
  await click(row(first)+' textarea');await key('Enter');
  assert.equal(await evaluate("document.querySelector('.fixture-result').textContent"),'问题：'+first+' → 我已核验原始证据 Evidence #27');
  assert.equal(await evaluate("document.querySelectorAll('.project-question-notice').length"),0);
  assert.equal(await value(ordinary),'保留主会话草稿 Draft v2');
}
