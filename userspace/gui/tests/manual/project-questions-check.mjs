import assert from 'node:assert/strict';

export async function checkProjectQuestions({navigate,evaluate,click,key,type,frame,record}) {
  await navigate('composer');
  const select=mode=>evaluate(`(()=>{const s=document.querySelector('[aria-label="检查模式"]');s.value=${JSON.stringify(mode)};s.dispatchEvent(new Event('change',{bubbles:true}));})()`);
  await select('message');await frame();
  const ordinary='.local-agent__composer--message textarea';
  await type(ordinary,'保留主会话草稿');
  await select('project-questions');await frame();
  const question='.project-question-notice';
  const id=index=>evaluate(`document.querySelectorAll('${question}')[${index}].dataset.questionId`);
  const first=await id(0),second=await id(1);
  const row=id=>question+'[data-question-id="'+id+'"]';
  const value=selector=>evaluate(`document.querySelector(${JSON.stringify(selector)})?.value`);
  assert.equal(await value(ordinary),'保留主会话草稿');
  await type(row(first)+' textarea','我已核验原始证据');
  await click(row(first)+' > summary');await click(row(second)+' > summary');
  assert.equal(await value(row(second)+' textarea'),'');
  await click(row(second)+' .local-agent__question-choice');
  assert.equal(await evaluate("document.querySelector('.fixture-result').textContent"),'问题：'+second+' → full');
  assert.equal(await evaluate(`document.querySelector(${JSON.stringify(row(second))})===null`),true);
  await click(row(first)+' > summary');
  const restored=await value(row(first)+' textarea');assert.equal(restored,'我已核验原始证据');
  await record('project-question-independent-drafts',{main:await value(ordinary),restored,first,second},true);
  await click(row(first)+' textarea');await key('Enter');
  assert.equal(await evaluate("document.querySelector('.fixture-result').textContent"),'问题：'+first+' → 我已核验原始证据');
  assert.equal(await evaluate("document.querySelectorAll('.project-question-notice').length"),0);
  assert.equal(await value(ordinary),'保留主会话草稿');
}
